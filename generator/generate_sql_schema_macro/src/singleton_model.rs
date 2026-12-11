//! Singleton model shape: a domain model struct with **exactly one field**
//! of an enum type with two variants — one unit (`NotSet`) and one tuple
//! variant carrying a payload struct (`Set(Payload)`). Persisted as a
//! single-row table keyed on `id = 0`.
//!
//! Payload fields supported:
//! - Leaf columns: scalars / newtypes / `Option<_>` / unit-only enums /
//!   `Vec<u8>` / fixed arrays (whatever `walk_type` handles). Unit-only
//!   enums get a table-level `CHECK (<col> IN (…))`.
//! - **Groups**: a field of a named struct with **two or more** fields
//!   flattens recursively into prefixed columns
//!   (`import: ImportSettings { cutoff_ms, … }` → `import_cutoff_ms …`).
//!   Single-field structs are deliberately NOT flattened — they are
//!   newtype leaves (`fingerprint: Fingerprint { bytes }` stays column
//!   `fingerprint`); a group therefore needs ≥ 2 fields.
//! - **Child set tables**: a top-level `HashSet<T>` field becomes a child
//!   table `<table>_<field>` (FK to the singleton row, `ON DELETE
//!   CASCADE`, snapshot save = delete-all + insert). `HashSet` fields
//!   inside groups are rejected so the missing-persistence guardrail
//!   surfaces them loudly.
//!
//! The tests at the end of this file hold models of the shape.

use std::collections::HashSet as StdHashSet;
use std::iter;

use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote};
use syn::{Fields, FieldsUnnamed, Ident, Type};

use super::TypeRegistry;
use super::child_map::{
    ChildMap, classify_child_map, emit_child_map_insert, emit_child_map_row, format_child_map_table,
};
use super::walker::{
    ChildElementColumn, ColumnSpec, build_model, build_of, classify_child_element_columns,
    classify_type, field_of, hashmap_kv, hashset_inner, model_field, named_fields, pad_right,
    pascal_to_snake, split_persisted, strip_model_suffix, type_path_last_ident, walk_type,
};

/// Everything we need to know about a singleton-shaped model to emit its
/// DDL and row ops.
pub(super) struct ModelShape {
    model_ident: Ident,
    /// The `#[persist]` field on the domain model struct (e.g. `settings`).
    model_field: Ident,
    /// Fields without `#[persist]` — ephemeral state: skipped on save,
    /// `Default::default()` on load.
    skipped_fields: Vec<Ident>,
    enum_ident: Ident,
    unit_variant: Ident,
    set_variant: Ident,
    payload_struct_ident: Ident,
    /// Flattened leaf columns in depth-first declaration order (group
    /// fields contribute path-prefixed column names).
    columns: Vec<FlatColumn>,
    /// Reconstruction plan for the payload struct on load (mirrors the
    /// payload's declaration order, referencing `columns` / `child_sets`).
    load_tree: Vec<LoadNode>,
    /// Top-level `HashSet<_>` payload fields, in declaration order.
    child_sets: Vec<ChildSet>,
    /// Top-level `HashMap<_, _>` payload fields, in declaration order
    /// (emitted after the set tables).
    child_maps: Vec<ChildMap>,
    table_name: String,
}

struct FlatColumn {
    /// `_`-joined field path (e.g. `import_cutoff_ms`).
    column_name: String,
    /// Field path from the payload root (e.g. `[import, cutoff_ms]`).
    field_path: Vec<Ident>,
    rust_type: Type,
    spec: ColumnSpec,
}

struct ChildSet {
    field_ident: Ident,
    table_name: String,
    element_ty: Type,
    element_columns: Vec<ChildElementColumn>,
}

enum LoadNode {
    /// Leaf: `field: <construct(col_<column_name>)>`.
    Column { field: Ident, col: usize },
    /// Group: `field: StructIdent { <children> }`.
    Group {
        field: Ident,
        struct_ident: Ident,
        children: Vec<LoadNode>,
    },
    /// Set filled from its child table: `field: __set_<field>`.
    ChildSet { field: Ident },
    /// Map filled from its child table: `field: __map_<field>`.
    ChildMap { field: Ident },
}

impl ModelShape {
    pub(super) fn classify(model_ident: &str, reg: &TypeRegistry) -> Option<Self> {
        let struct_def = reg.get_struct(model_ident)?;
        let named = named_fields(struct_def)?;
        let (persisted, skipped_fields) = split_persisted(named)?;
        let [model_field_syn] = persisted.as_slice() else {
            return None;
        };
        let model_field = model_field_syn.ident.clone()?;
        let enum_ident_str = type_path_last_ident(&model_field_syn.ty)?;
        let enum_def = reg.get_enum(&enum_ident_str)?;
        if enum_def.variants.len() != 2 {
            return None;
        }
        let mut unit_variant: Option<Ident> = None;
        let mut set_variant: Option<Ident> = None;
        let mut payload_struct_ident: Option<Ident> = None;
        for v in &enum_def.variants {
            match &v.fields {
                Fields::Unit => unit_variant = Some(v.ident.clone()),
                Fields::Unnamed(FieldsUnnamed { unnamed, .. }) if unnamed.len() == 1 => {
                    set_variant = Some(v.ident.clone());
                    let inner_ty = &unnamed.first().unwrap().ty;
                    payload_struct_ident = Some(Ident::new(
                        &type_path_last_ident(inner_ty)?,
                        Span::call_site(),
                    ));
                }
                _ => return None,
            }
        }
        let payload_struct_ident = payload_struct_ident?;
        let table_name = pascal_to_snake(strip_model_suffix(model_ident));

        let mut columns = Vec::new();
        let mut child_sets = Vec::new();
        let mut child_maps = Vec::new();
        let load_tree = classify_payload_struct(
            &payload_struct_ident.to_string(),
            &[],
            reg,
            &table_name,
            &mut columns,
            &mut child_sets,
            &mut child_maps,
        )?;

        // Reject column-name collisions (`import_x` field next to a
        // `import: { x }` group) — better a loud classify failure than a
        // silently broken schema.
        let mut seen = StdHashSet::new();
        for c in &columns {
            if !seen.insert(c.column_name.clone()) {
                return None;
            }
        }

        Some(Self {
            model_ident: Ident::new(model_ident, Span::call_site()),
            model_field,
            skipped_fields,
            enum_ident: Ident::new(&enum_ident_str, Span::call_site()),
            unit_variant: unit_variant?,
            set_variant: set_variant?,
            payload_struct_ident,
            columns,
            load_tree,
            child_sets,
            child_maps,
            table_name,
        })
    }

    /// `<table>_id` — the FK column in every child table (constant 0).
    fn child_fk_col(&self) -> String {
        format!("{}_id", self.table_name)
    }
}

/// Walk the payload struct depth-first, collecting flat columns and child
/// set tables, returning the reconstruction tree. `prefix` is the group
/// path so far (empty at the payload root).
fn classify_payload_struct(
    struct_ident: &str,
    prefix: &[Ident],
    reg: &TypeRegistry,
    table_name: &str,
    columns: &mut Vec<FlatColumn>,
    child_sets: &mut Vec<ChildSet>,
    child_maps: &mut Vec<ChildMap>,
) -> Option<Vec<LoadNode>> {
    let s = reg.get_struct(struct_ident)?;
    let named = named_fields(s)?;
    let mut nodes = Vec::with_capacity(named.named.len());
    for f in &named.named {
        let field = f.ident.clone()?;

        // `HashSet<_>` → child table, top level only (a set inside a group
        // fails classification so the guardrail reports it).
        if let Some(element_ty) = hashset_inner(&f.ty) {
            if !prefix.is_empty() {
                return None;
            }
            let element_columns = classify_child_element_columns(element_ty, reg)?;
            child_sets.push(ChildSet {
                table_name: format!("{table_name}_{field}"),
                field_ident: field.clone(),
                element_ty: element_ty.clone(),
                element_columns,
            });
            nodes.push(LoadNode::ChildSet { field });
            continue;
        }

        // `HashMap<K, V>` → child table keyed by (0, K), top level only.
        if let Some((k_ty, v_ty)) = hashmap_kv(&f.ty) {
            if !prefix.is_empty() {
                return None;
            }
            let map = classify_child_map(
                field.clone(),
                format!("{table_name}_{field}"),
                k_ty,
                v_ty,
                reg,
            )?;
            child_maps.push(map);
            nodes.push(LoadNode::ChildMap { field });
            continue;
        }

        // Named struct with ≥ 2 fields → group, flatten recursively.
        // (Single-field structs stay newtype leaves — see module docs.)
        if let Some(inner_ident) = type_path_last_ident(&f.ty)
            && let Some(inner_struct) = reg.get_struct(&inner_ident)
            && let Some(inner_named) = named_fields(inner_struct)
            && inner_named.named.len() > 1
        {
            let mut path = prefix.to_vec();
            path.push(field.clone());
            let children = classify_payload_struct(
                &inner_ident,
                &path,
                reg,
                table_name,
                columns,
                child_sets,
                child_maps,
            )?;
            nodes.push(LoadNode::Group {
                field,
                struct_ident: Ident::new(&inner_ident, Span::call_site()),
                children,
            });
            continue;
        }

        // Leaf column.
        let spec = classify_type(&f.ty, reg)?;
        let mut path = prefix.to_vec();
        path.push(field.clone());
        let column_name = path
            .iter()
            .map(|i| i.to_string())
            .collect::<Vec<_>>()
            .join("_");
        columns.push(FlatColumn {
            column_name,
            field_path: path,
            rust_type: f.ty.clone(),
            spec,
        });
        nodes.push(LoadNode::Column {
            field,
            col: columns.len() - 1,
        });
    }
    Some(nodes)
}

pub(super) fn emit_impl_block(shape: &ModelShape, reg: &TypeRegistry) -> TokenStream {
    let model = &shape.model_ident;
    let schema = format_ddl(shape);
    let save = emit_sql_save(shape, reg);
    let load = emit_sql_load(shape, reg);
    quote! {
        impl #model {
            pub const SQL_SCHEMA: &'static str = #schema;

            #save

            #load
        }
    }
}

/// `payload.<path…>` accessor tokens for a flat column: each step
/// through the handout of the struct it reads where that has one.
fn payload_accessor(payload_struct: &Ident, path: &[Ident], reg: &TypeRegistry) -> TokenStream {
    let mut owner = payload_struct.to_string();
    let mut accessor = quote!(payload);
    for field in path {
        accessor = field_of(&accessor, &owner, field, reg);
        owner = reg
            .get_struct(&owner)
            .and_then(named_fields)
            .and_then(|named| {
                named
                    .named
                    .iter()
                    .find(|declared| declared.ident.as_ref() == Some(field))
            })
            .and_then(|declared| type_path_last_ident(&declared.ty))
            .unwrap_or_default();
    }
    accessor
}

fn emit_sql_save(shape: &ModelShape, reg: &TypeRegistry) -> TokenStream {
    let enum_ident = &shape.enum_ident;
    let unit_variant = &shape.unit_variant;
    let set_variant = &shape.set_variant;
    let model_field = model_field(&shape.model_field);
    let payload_struct = &shape.payload_struct_ident;
    let payload_field =
        |field: &Ident| field_of(&quote!(payload), &payload_struct.to_string(), field, reg);
    let table = &shape.table_name;
    let fk_col = shape.child_fk_col();

    let column_list = shape
        .columns
        .iter()
        .map(|f| f.column_name.clone())
        .collect::<Vec<_>>()
        .join(", ");
    let placeholders = (1..=shape.columns.len())
        .map(|i| format!("?{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    let insert_sql = if shape.columns.is_empty() {
        format!("INSERT OR REPLACE INTO {table} (id) VALUES (0)")
    } else {
        format!("INSERT OR REPLACE INTO {table} (id, {column_list}) VALUES (0, {placeholders})")
    };
    let delete_sql = format!("DELETE FROM {table} WHERE id = 0");

    let save_exprs: Vec<TokenStream> = shape
        .columns
        .iter()
        .map(|field| {
            let accessor = payload_accessor(payload_struct, &field.field_path, reg);
            walk_type(&accessor, &field.rust_type, reg)
                .expect("classify_payload_struct already validated this field")
                .save_expr
        })
        .collect();

    // Child tables are cleared in BOTH branches (unit variant must not
    // leave orphan elements; CASCADE would also cover it, but explicit
    // order documents intent and survives a pragma-off connection).
    let child_deletes: Vec<TokenStream> = shape
        .child_sets
        .iter()
        .map(|c| c.table_name.clone())
        .chain(shape.child_maps.iter().map(|m| m.table_name.clone()))
        .map(|table| {
            let sql = format!("DELETE FROM {table}");
            quote!(tx.execute(#sql, [])?;)
        })
        .collect();

    let mut child_inserts: Vec<TokenStream> = Vec::new();
    for (idx, child) in shape.child_sets.iter().enumerate() {
        let child_table = &child.table_name;
        let mut cols = vec![fk_col.clone()];
        for ec in &child.element_columns {
            cols.push(ec.name.clone());
        }
        let placeholders = (1..=child.element_columns.len())
            .map(|i| format!("?{i}"))
            .collect::<Vec<_>>()
            .join(", ");
        let insert_sql = format!(
            "INSERT INTO {child_table} ({}) VALUES (0, {placeholders})",
            cols.join(", ")
        );
        let stmt_ident = format_ident!("child_stmt_{}", idx);
        let field = payload_field(&child.field_ident);
        let element_owner = type_path_last_ident(&child.element_ty).unwrap_or_default();
        let element_saves: Vec<TokenStream> = child
            .element_columns
            .iter()
            .map(|ec| {
                let accessor = match &ec.inner_field {
                    Some(inner) => field_of(&quote!(element), &element_owner, inner, reg),
                    None => quote!((*element)),
                };
                walk_type(&accessor, &ec.rust_type, reg)
                    .expect("classify_child_element_columns validated element column type")
                    .save_expr
            })
            .collect();
        child_inserts.push(quote! {
            let mut #stmt_ident = tx.prepare(#insert_sql)?;
            for element in &#field {
                #stmt_ident.execute(::rusqlite::params![
                    #(#element_saves),*
                ])?;
            }
        });
    }

    for (idx, map) in shape.child_maps.iter().enumerate() {
        let stmt_ident = format_ident!("child_map_stmt_{}", idx);
        let (insert_sql, insert_loop) = emit_child_map_insert(
            map,
            reg,
            &fk_col,
            &[quote!(0)],
            &payload_field(&map.field_ident),
            &stmt_ident,
        );
        child_inserts.push(quote! {
            let mut #stmt_ident = tx.prepare(#insert_sql)?;
            #insert_loop
        });
    }

    quote! {
        /// Persist this model's state into SQL inside the given transaction.
        ///
        /// Unit variant → row + child rows deleted; tuple variant →
        /// singleton row (id = 0) upserted and child set tables rewritten
        /// (snapshot semantics). Generated by the singleton-model shape
        /// (stage 4b).
        pub fn sql_save(&self, tx: &::rusqlite::Transaction<'_>) -> ::rusqlite::Result<()> {
            #(#child_deletes)*
            match &#model_field {
                #enum_ident::#unit_variant => {
                    tx.execute(#delete_sql, [])?;
                }
                #enum_ident::#set_variant(payload) => {
                    tx.execute(
                        #insert_sql,
                        ::rusqlite::params![
                            #(#save_exprs),*
                        ],
                    )?;
                    #(#child_inserts)*
                }
            }
            Ok(())
        }
    }
}

fn emit_sql_load(shape: &ModelShape, reg: &TypeRegistry) -> TokenStream {
    let model = &shape.model_ident;
    let enum_ident = &shape.enum_ident;
    let unit_variant = &shape.unit_variant;
    let set_variant = &shape.set_variant;
    let model_field = &shape.model_field;
    let skipped_fields = &shape.skipped_fields;
    let payload_struct = &shape.payload_struct_ident;
    let table = &shape.table_name;

    let column_list = shape
        .columns
        .iter()
        .map(|f| f.column_name.clone())
        .collect::<Vec<_>>()
        .join(", ");
    let select_sql = if shape.columns.is_empty() {
        format!("SELECT id FROM {table} WHERE id = 0")
    } else {
        format!("SELECT {column_list} FROM {table} WHERE id = 0")
    };

    // Raw column values cross the row scope as a tuple so the child-table
    // selects (which need fresh statements on `tx`) can run before the
    // payload is constructed.
    let mut col_vars: Vec<Ident> = Vec::new();
    let mut col_types: Vec<TokenStream> = Vec::new();
    let mut col_bindings: Vec<TokenStream> = Vec::new();
    for (idx, field) in shape.columns.iter().enumerate() {
        let col_var = format_ident!("col_{}", field.column_name);
        let code =
            walk_type(&quote!(__unused__), &field.rust_type, reg).expect("already validated");
        let col_type = code.load_col_type;
        col_bindings.push(quote! {
            let #col_var: #col_type = row.get(#idx)?;
        });
        col_vars.push(col_var);
        col_types.push(col_type_tokens(shape, reg, idx));
    }

    let row_to_tuple = if shape.columns.is_empty() {
        quote!(::std::option::Option::Some(()))
    } else {
        quote! {
            {
                #(#col_bindings)*
                ::std::option::Option::Some((#(#col_vars,)*))
            }
        }
    };
    let tuple_ty = if shape.columns.is_empty() {
        quote!(())
    } else {
        quote!((#(#col_types,)*))
    };
    let tuple_pattern = if shape.columns.is_empty() {
        quote!(())
    } else {
        quote!((#(#col_vars,)*))
    };
    let row_binding = if shape.columns.is_empty() {
        quote!(_)
    } else {
        quote!(row)
    };

    // Child set loaders: fill `__set_<field>` locals before construction.
    let mut child_loaders: Vec<TokenStream> = Vec::new();
    for child in &shape.child_sets {
        let field = &child.field_ident;
        let set_var = format_ident!("__set_{}", field);
        let element_ty = &child.element_ty;
        let col_list = child
            .element_columns
            .iter()
            .map(|c| c.name.clone())
            .collect::<Vec<_>>()
            .join(", ");
        let child_select_sql = format!("SELECT {} FROM {}", col_list, child.table_name);

        let element_expr: TokenStream =
            if child.element_columns.len() == 1 && child.element_columns[0].inner_field.is_none() {
                let ec = &child.element_columns[0];
                let col_code = walk_type(&quote!(__unused__), &ec.rust_type, reg)
                    .expect("classify_child_element_columns validated element column type");
                let load_ty = col_code.load_col_type.clone();
                let tmp = format_ident!("col_elem");
                let construct = col_code.construct_from(&tmp);
                quote! {{
                    let #tmp: #load_ty = row.get(0)?;
                    #construct
                }}
            } else {
                let struct_ident = type_path_last_ident(element_ty)
                    .map(|s| Ident::new(&s, Span::call_site()))
                    .expect("multi-field element is a named type");
                let mut field_exprs: Vec<(Ident, TokenStream)> = Vec::new();
                for (pos, ec) in child.element_columns.iter().enumerate() {
                    let inner_ident = ec
                        .inner_field
                        .clone()
                        .expect("multi-field element column has inner_field");
                    let col_code = walk_type(&quote!(__unused__), &ec.rust_type, reg)
                        .expect("classify_child_element_columns validated element column type");
                    let load_ty = col_code.load_col_type.clone();
                    let tmp = format_ident!("col_{}", inner_ident);
                    let construct = col_code.construct_from(&tmp);
                    field_exprs.push((
                        inner_ident,
                        quote! {{
                            let #tmp: #load_ty = row.get(#pos)?;
                            #construct
                        }},
                    ));
                }
                build_of(&struct_ident, field_exprs, reg)
            };

        child_loaders.push(quote! {
            let mut #set_var: ::std::collections::HashSet<#element_ty> =
                ::std::collections::HashSet::new();
            {
                let mut stmt = tx.prepare(#child_select_sql)?;
                let mut rows = stmt.query([])?;
                while let ::std::option::Option::Some(row) = rows.next()? {
                    let element = #element_expr;
                    #set_var.insert(element);
                }
            }
        });
    }

    let fk_col = shape.child_fk_col();
    for map in &shape.child_maps {
        let field = &map.field_ident;
        let map_var = format_ident!("__map_{}", field);
        let k_ty = &map.k_ty;
        let v_ty = map.value_ty();
        let (select_sql, row_bindings) = emit_child_map_row(map, reg, &fk_col);
        child_loaders.push(quote! {
            let mut #map_var: ::std::collections::HashMap<#k_ty, #v_ty> =
                ::std::collections::HashMap::new();
            {
                let mut stmt = tx.prepare(#select_sql)?;
                let mut rows = stmt.query([])?;
                while let ::std::option::Option::Some(row) = rows.next()? {
                    #row_bindings
                    #map_var.insert(k2, value);
                }
            }
        });
    }

    let payload = build_of(
        payload_struct,
        construct_nodes(&shape.load_tree, shape, reg),
        reg,
    );
    let loaded = build_model(
        model,
        &[(model_field.clone(), quote!(my_field))],
        skipped_fields,
    );

    quote! {
        /// Load this model out of SQL inside the given transaction. Row
        /// absent → the unit variant. Generated by the singleton-model
        /// shape (stage 4b).
        pub fn sql_load(tx: &::rusqlite::Transaction<'_>) -> ::rusqlite::Result<Self> {
            let __main_row: ::std::option::Option<#tuple_ty> = {
                let mut stmt = tx.prepare(#select_sql)?;
                let mut rows = stmt.query([])?;
                match rows.next()? {
                    ::std::option::Option::None => ::std::option::Option::None,
                    ::std::option::Option::Some(#row_binding) => #row_to_tuple,
                }
            };
            let my_field = match __main_row {
                ::std::option::Option::None => #enum_ident::#unit_variant,
                ::std::option::Option::Some(#tuple_pattern) => {
                    #(#child_loaders)*
                    #enum_ident::#set_variant(#payload)
                }
            };
            ::std::result::Result::Ok(#loaded)
        }
    }
}

/// The raw (pre-construct) tuple slot type for column `idx`.
fn col_type_tokens(shape: &ModelShape, reg: &TypeRegistry, idx: usize) -> TokenStream {
    walk_type(&quote!(__unused__), &shape.columns[idx].rust_type, reg)
        .expect("already validated")
        .load_col_type
}

/// The `(field, <expr>)` initializers for a level of the load tree.
fn construct_nodes(
    nodes: &[LoadNode],
    shape: &ModelShape,
    reg: &TypeRegistry,
) -> Vec<(Ident, TokenStream)> {
    nodes
        .iter()
        .map(|node| match node {
            LoadNode::Column { field, col } => {
                let column = &shape.columns[*col];
                let col_var = format_ident!("col_{}", column.column_name);
                let construct = walk_type(&quote!(__unused__), &column.rust_type, reg)
                    .expect("already validated")
                    .construct_from(&col_var);
                (field.clone(), construct)
            }
            LoadNode::Group {
                field,
                struct_ident,
                children,
            } => {
                let inner = construct_nodes(children, shape, reg);
                (field.clone(), build_of(struct_ident, inner, reg))
            }
            LoadNode::ChildSet { field } => {
                let set_var = format_ident!("__set_{}", field);
                (field.clone(), quote!(#set_var))
            }
            LoadNode::ChildMap { field } => {
                let map_var = format_ident!("__map_{}", field);
                (field.clone(), quote!(#map_var))
            }
        })
        .collect()
}

// ----- DDL ---------------------------------------------------------------

fn format_ddl(shape: &ModelShape) -> String {
    let mut tables = Vec::with_capacity(1 + shape.child_sets.len());
    tables.push(format_create_table(&shape.table_name, &shape.columns));
    for child in &shape.child_sets {
        tables.push(format_child_table(shape, child));
    }
    for map in &shape.child_maps {
        tables.push(format_child_map_table(
            map,
            &shape.child_fk_col(),
            "INTEGER",
            &shape.table_name,
            "id",
        ));
    }
    tables.join("\n\n")
}

fn format_create_table(table: &str, cols: &[FlatColumn]) -> String {
    let names: Vec<String> = iter::once("id".to_string())
        .chain(cols.iter().map(|f| f.column_name.clone()))
        .collect();
    let name_width = names.iter().map(|s| s.len()).max().unwrap_or(0);
    let type_width = iter::once("INTEGER")
        .chain(cols.iter().map(|f| f.spec.sql_type))
        .map(str::len)
        .max()
        .unwrap_or(0);

    let mut lines: Vec<String> = Vec::with_capacity(cols.len() + 1);
    lines.push(format!(
        "    {} {} PRIMARY KEY CHECK (id = 0)",
        pad_right("id", name_width),
        pad_right("INTEGER", type_width),
    ));
    for f in cols {
        let constraint = if f.spec.nullable { "NULL" } else { "NOT NULL" };
        lines.push(format!(
            "    {} {} {}",
            pad_right(&f.column_name, name_width),
            pad_right(f.spec.sql_type, type_width),
            constraint,
        ));
    }
    for f in cols {
        if let Some(variants) = &f.spec.unit_enum_variants {
            let vlist = variants
                .iter()
                .map(|v| format!("'{v}'"))
                .collect::<Vec<_>>()
                .join(", ");
            lines.push(format!("    CHECK ({} IN ({vlist}))", f.column_name));
        }
    }
    format!("CREATE TABLE {} (\n{}\n);", table, lines.join(",\n"))
}

fn format_child_table(shape: &ModelShape, child: &ChildSet) -> String {
    let fk_col = shape.child_fk_col();
    let mut names: Vec<&str> = Vec::with_capacity(1 + child.element_columns.len());
    names.push(&fk_col);
    for c in &child.element_columns {
        names.push(&c.name);
    }
    let name_width = names.iter().map(|s| s.len()).max().unwrap_or(0);

    let mut lines: Vec<String> = Vec::new();
    lines.push(format!(
        "    {} INTEGER NOT NULL REFERENCES {}(id) ON DELETE CASCADE",
        pad_right(&fk_col, name_width),
        shape.table_name,
    ));
    for ec in &child.element_columns {
        lines.push(format!(
            "    {} {} NOT NULL",
            pad_right(&ec.name, name_width),
            ec.sql_type,
        ));
    }
    let pk_cols: Vec<String> = iter::once(fk_col.clone())
        .chain(child.element_columns.iter().map(|c| c.name.clone()))
        .collect();
    lines.push(format!("    PRIMARY KEY ({})", pk_cols.join(", ")));

    format!(
        "CREATE TABLE {} (\n{}\n);",
        child.table_name,
        lines.join(",\n")
    )
}

/// Test-only: returns the DDL when the shape matches, else None.
#[cfg(test)]
pub(super) fn build_schema_string(model_ident: &str, reg: &TypeRegistry) -> Option<String> {
    ModelShape::classify(model_ident, reg).map(|shape| format_ddl(&shape))
}

#[cfg(test)]
mod tests {
    use super::*;
    use parse_rust_file_macro::parsing::read_rust_files::{ParsedFile, SourceCodeString};
    use quote::format_ident;
    use syn::Path as SynPath;

    fn file(src: &str) -> ParsedFile {
        ParsedFile {
            base_path: SynPath::from(format_ident!("egal")),
            source_code: SourceCodeString(src.to_string()),
        }
    }

    fn workspace_files() -> Vec<ParsedFile> {
        vec![
            file(
                r#"
                pub struct WorkspaceModel { #[persist] pub workspace: Workspace }
                pub enum Workspace { NotSet, Set(WorkspaceInfo) }
                "#,
            ),
            file(
                r#"
                pub struct WorkspaceInfo { pub fingerprint: Fingerprint, pub name: Name, pub nickname: Option<Name> }
                pub struct Fingerprint { pub bytes: [u8; 33] }
                pub struct Name { pub name: String }
                "#,
            ),
        ]
    }

    // A settings-like singleton: nested ≥2-field group structs flatten to
    // prefixed columns; a unit-only enum gains a CHECK; a single-field
    // struct stays a newtype leaf (column keeps the FIELD name).
    fn settings_files() -> Vec<ParsedFile> {
        vec![file(
            r#"
            pub struct SettingsModel { #[persist] pub settings: Settings }
            pub enum Settings { NotSet, Set(SettingsPayload) }
            pub struct SettingsPayload { pub import: ImportSettings, pub backups: BackupSettings }
            pub struct ImportSettings {
                pub batch_size: u32,
                pub cutoff_ms: Option<i64>,
                pub arrival_policy: ArrivalPolicy,
            }
            pub struct BackupSettings { pub keep_on_this_device: bool }
            pub enum ArrivalPolicy { AutoAdd, Later, Ask }
            "#,
        )]
    }

    // A session-like singleton: top-level HashSet fields become child
    // tables (multi-field element structs flatten to one column per field).
    fn session_files() -> Vec<ParsedFile> {
        vec![file(
            r#"
            pub struct ImportSessionModel { #[persist] pub session: ImportSession }
            pub enum ImportSession { Inactive, Active(ActiveImportSession) }
            pub struct ActiveImportSession {
                pub round_index: u32,
                pub scope_item_ids: HashSet<ItemId>,
                pub decided_item_ids: HashSet<ItemId>,
            }
            pub struct ItemId { pub origin: Fingerprint, pub local_id: LocalId }
            pub struct Fingerprint { pub bytes: [u8; 33] }
            pub struct LocalId { pub id: String }
            "#,
        )]
    }

    // An archive-like singleton: top-level HashMap fields become child tables
    // keyed by (0, K) — a struct value flattens to NOT NULL columns, a
    // newtype value to one column named after it, a unit enum to TEXT.
    fn archive_files() -> Vec<ParsedFile> {
        vec![file(
            r#"
            use std::collections::HashMap;
            pub struct ArchiveModel { #[persist] pub archive: Archive }
            pub enum Archive { NotStarted, Started(ArchiveState) }
            pub struct ArchiveState {
                pub current_label: String,
                pub revisions: HashMap<Fingerprint, Revision>,
                pub list_heads: HashMap<Fingerprint, ListHead>,
                pub pinned_kinds: HashMap<Fingerprint, StorageKind>,
            }
            pub struct Revision { pub parent: Fingerprint, pub content: Vec<u8> }
            pub struct ListHead(pub Fingerprint);
            pub enum StorageKind { Local, Remote }
            pub struct Fingerprint { pub bytes: [u8; 33] }
            "#,
        )]
    }

    #[test]
    fn hashmap_payload_fields_become_child_tables_keyed_by_the_map_key() {
        let files = archive_files();
        let reg = TypeRegistry::build(files.iter()).unwrap();
        let schema = build_schema_string("ArchiveModel", &reg).expect("should emit");
        let expected_revisions = "CREATE TABLE archive_revisions (\n    \
             archive_id  INTEGER NOT NULL REFERENCES archive(id) ON DELETE CASCADE,\n    \
             fingerprint BLOB NOT NULL,\n    \
             parent      BLOB NOT NULL,\n    \
             content     BLOB NOT NULL,\n    \
             PRIMARY KEY (archive_id, fingerprint)\n);";
        assert!(
            schema.contains(expected_revisions),
            "struct value:\n{schema}"
        );
        assert!(
            schema.contains(
                "CREATE TABLE archive_list_heads (\n    \
                 archive_id  INTEGER NOT NULL REFERENCES archive(id) ON DELETE CASCADE,\n    \
                 fingerprint BLOB NOT NULL,\n    \
                 list_head   BLOB NOT NULL,\n    \
                 PRIMARY KEY (archive_id, fingerprint)\n);"
            ),
            "newtype value:\n{schema}"
        );
        assert!(
            schema
                .contains("storage_kind TEXT NOT NULL,\n    PRIMARY KEY (archive_id, fingerprint)"),
            "unit-enum value:\n{schema}"
        );
        let shape = ModelShape::classify("ArchiveModel", &reg).unwrap();
        let save = emit_sql_save(&shape, &reg).to_string();
        let load = emit_sql_load(&shape, &reg).to_string();
        assert!(save.contains("INSERT INTO archive_revisions"));
        assert!(load.contains("__map_revisions") && load.contains("insert (k2 , value)"));
    }

    #[test]
    fn emits_create_table_for_workspace_model_pattern() {
        let files = workspace_files();
        let reg = TypeRegistry::build(files.iter()).unwrap();
        let schema = build_schema_string("WorkspaceModel", &reg).expect("should emit");
        let expected = "CREATE TABLE workspace (\n    \
             id          INTEGER PRIMARY KEY CHECK (id = 0),\n    \
             fingerprint BLOB    NOT NULL,\n    \
             name        TEXT    NOT NULL,\n    \
             nickname    TEXT    NULL\n);";
        assert_eq!(schema, expected);
    }

    #[test]
    fn emits_save_load_mentions_expected_sql_for_workspace() {
        let files = workspace_files();
        let reg = TypeRegistry::build(files.iter()).unwrap();
        let shape = ModelShape::classify("WorkspaceModel", &reg).unwrap();
        let save = emit_sql_save(&shape, &reg).to_string();
        let load = emit_sql_load(&shape, &reg).to_string();
        assert!(save.contains("DELETE FROM workspace WHERE id = 0"));
        assert!(save.contains(
            "INSERT OR REPLACE INTO workspace (id, fingerprint, name, nickname) VALUES (0, ?1, ?2, ?3)",
        ));
        assert!(load.contains("SELECT fingerprint, name, nickname FROM workspace WHERE id = 0"));
    }

    #[test]
    fn flattens_group_structs_with_prefixed_columns_and_enum_check() {
        let files = settings_files();
        let reg = TypeRegistry::build(files.iter()).unwrap();
        let schema = build_schema_string("SettingsModel", &reg).expect("should emit");
        let expected = "CREATE TABLE settings (\n    \
             id                    INTEGER PRIMARY KEY CHECK (id = 0),\n    \
             import_batch_size     INTEGER NOT NULL,\n    \
             import_cutoff_ms      INTEGER NULL,\n    \
             import_arrival_policy TEXT    NOT NULL,\n    \
             backups               INTEGER NOT NULL,\n    \
             CHECK (import_arrival_policy IN ('AutoAdd', 'Later', 'Ask'))\n);";
        assert_eq!(schema, expected);
    }

    #[test]
    fn group_save_load_use_nested_accessors() {
        let files = settings_files();
        let reg = TypeRegistry::build(files.iter()).unwrap();
        let shape = ModelShape::classify("SettingsModel", &reg).unwrap();
        let save = emit_sql_save(&shape, &reg).to_string();
        let load = emit_sql_load(&shape, &reg).to_string();
        assert!(save.contains("payload . import . batch_size"));
        assert!(load.contains("ImportSettings"));
        assert!(load.contains(
            "SELECT import_batch_size, import_cutoff_ms, import_arrival_policy, backups FROM settings WHERE id = 0"
        ));
    }

    #[test]
    fn hashset_payload_fields_become_child_tables() {
        let files = session_files();
        let reg = TypeRegistry::build(files.iter()).unwrap();
        let schema = build_schema_string("ImportSessionModel", &reg).expect("should emit");
        let expected = "CREATE TABLE import_session (\n    \
             id          INTEGER PRIMARY KEY CHECK (id = 0),\n    \
             round_index INTEGER NOT NULL\n);\n\n\
             CREATE TABLE import_session_scope_item_ids (\n    \
             import_session_id INTEGER NOT NULL REFERENCES import_session(id) ON DELETE CASCADE,\n    \
             origin            BLOB NOT NULL,\n    \
             local_id          TEXT NOT NULL,\n    \
             PRIMARY KEY (import_session_id, origin, local_id)\n);\n\n\
             CREATE TABLE import_session_decided_item_ids (\n    \
             import_session_id INTEGER NOT NULL REFERENCES import_session(id) ON DELETE CASCADE,\n    \
             origin            BLOB NOT NULL,\n    \
             local_id          TEXT NOT NULL,\n    \
             PRIMARY KEY (import_session_id, origin, local_id)\n);";
        assert_eq!(schema, expected);
    }

    #[test]
    fn hashset_save_load_rewrite_child_tables() {
        let files = session_files();
        let reg = TypeRegistry::build(files.iter()).unwrap();
        let shape = ModelShape::classify("ImportSessionModel", &reg).unwrap();
        let save = emit_sql_save(&shape, &reg).to_string();
        let load = emit_sql_load(&shape, &reg).to_string();
        assert!(save.contains("DELETE FROM import_session_scope_item_ids"));
        assert!(save.contains(
            "INSERT INTO import_session_scope_item_ids (import_session_id, origin, local_id) VALUES (0, ?1, ?2)"
        ));
        // Unit variant also clears children (delete precedes the match).
        assert!(load.contains("SELECT origin, local_id FROM import_session_scope_item_ids"));
        assert!(load.contains("__set_scope_item_ids"));
    }

    #[test]
    fn rejects_hashset_inside_group() {
        let files = [file(
            r#"
            pub struct BadModel { #[persist] pub state: BadState }
            pub enum BadState { NotSet, Set(BadPayload) }
            pub struct BadPayload { pub group: BadGroup }
            pub struct BadGroup { pub a: u32, pub items: HashSet<String> }
            "#,
        )];
        let reg = TypeRegistry::build(files.iter()).unwrap();
        assert!(ModelShape::classify("BadModel", &reg).is_none());
    }

    #[test]
    fn rejects_column_name_collisions() {
        let files = [file(
            r#"
            pub struct CollideModel { #[persist] pub state: CollideState }
            pub enum CollideState { NotSet, Set(CollidePayload) }
            pub struct CollidePayload { pub import_max: u32, pub import: CollideGroup }
            pub struct CollideGroup { pub max: u32, pub other: u32 }
            "#,
        )];
        let reg = TypeRegistry::build(files.iter()).unwrap();
        assert!(ModelShape::classify("CollideModel", &reg).is_none());
    }

    #[test]
    fn skips_unknown_patterns() {
        let files = [file(
            "pub struct MultipleFieldsModel { #[persist] pub a: String, #[persist] pub b: String }",
        )];
        let reg = TypeRegistry::build(files.iter()).unwrap();
        assert!(ModelShape::classify("MultipleFieldsModel", &reg).is_none());
    }

    // Scenario: a singleton model carries session state next to its
    // persisted field — declared FIRST, without `#[persist]`. Only the
    // marked field reaches the schema; load defaults the other one.
    #[test]
    fn an_unmarked_field_is_ephemeral_wherever_it_sits() {
        let mut files = workspace_files();
        files.push(file(
            r#"
            pub struct ProbedWorkspaceModel {
                pub probed: Option<String>,
                #[persist]
                pub workspace: Workspace,
            }
            "#,
        ));
        let reg = TypeRegistry::build(files.iter()).unwrap();
        let plain = build_schema_string("WorkspaceModel", &reg).expect("should emit");
        let with_ephemeral =
            build_schema_string("ProbedWorkspaceModel", &reg).expect("should still emit");
        assert_eq!(
            with_ephemeral,
            plain.replace("workspace", "probed_workspace")
        );
        let shape = ModelShape::classify("ProbedWorkspaceModel", &reg).unwrap();
        let load = emit_impl_block(&shape, &reg).to_string().replace(' ', "");
        assert!(load.contains("*__fields.probed=::std::default::Default::default();"));
    }

    // Scenario: a model nobody marked persists nothing, so no shape
    // matches — `generate_core_api` then names the missing `#[persist]`.
    #[test]
    fn a_model_without_persist_matches_no_shape() {
        let mut files = workspace_files();
        files.push(file(
            "pub struct UnmarkedWorkspaceModel { pub workspace: Workspace }",
        ));
        let reg = TypeRegistry::build(files.iter()).unwrap();
        assert!(ModelShape::classify("UnmarkedWorkspaceModel", &reg).is_none());
    }
}
