//! HashMap-of-struct shape: `HashMap<K, struct V>` where `V`
//! is a struct with scalar / newtype / `Option<_>` / `HashSet<_>` /
//! `HashMap<K2, enum>` / unit-only-enum fields. Emits a main table keyed
//! by `K` plus one child table per `HashSet<_>` or `HashMap<_, _>` field,
//! scoped by parent PK with `ON DELETE CASCADE`.
//!
//! The tests at the end of this file hold a model of the shape.
//!
//! Special cases:
//! - If `V` has a field typed `K`, it's the "self-key" field: populated
//!   from the map key on load, skipped on save.
//! - Unit-only enum fields become TEXT columns with a table-level CHECK.
//! - A payload enum field flattens into the main row: `<field>_kind` plus
//!   nullable `<field>_<variant>_<inner>` columns, recursively for a
//!   variant field that is itself a payload enum (`payload_enum.rs`).
//! - `HashSet<T>` elements: multi-field struct → one column per field;
//!   leaf → one column named after the type.
//! - `HashMap<K2, E>` with `E` an enum (unit, tuple or named variants,
//!   payload structs inlined): one row per entry keyed by
//!   `(parent PK, K2)`, the value laid out like the hashmap-of-enum shape
//!   — a `<enum>_kind` discriminator plus nullable per-variant columns.
//!   One row per key is what makes "exactly one record per target" a
//!   property of the type, not of the code around it.

use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote};
use syn::{Ident, Type};

use super::TypeRegistry;
use super::child_map::{
    ChildMap, classify_child_map, emit_child_map_insert, emit_child_map_row, format_child_map_table,
};
use super::payload_enum::{PayloadEnumField, missing_payload_column_helper};
use super::walker::{
    ChildElementColumn, ColumnSpec, build_model, build_of, classify_child_element_columns,
    classify_type, field_of, field_of_mut, hashmap_kv, hashset_inner, model_field, named_fields,
    pad_right, pascal_to_snake, split_persisted, strip_model_suffix, type_path_last_ident,
    walk_type,
};

pub(super) struct HashMapOfStructShape {
    model_ident: Ident,
    model_field: Ident,
    /// Fields without `#[persist]` — ephemeral state: skipped on save,
    /// `Default::default()` on load.
    skipped_fields: Vec<Ident>,
    table_name: String,
    /// V's ident (e.g. `TodoList`).
    v_ident: Ident,
    /// Snake-case of V's ident (e.g. `todo_list`).
    v_snake: String,
    /// K type (e.g. `ListId`).
    k_ty: Type,
    /// PK column name on the main table.
    pk_name: String,
    pk_sql_type: &'static str,
    /// V's self-key field (same type as K). `None` if V has no such field.
    self_key_field: Option<Ident>,
    /// Main-table fields of V in declaration order (minus the self-key and
    /// the child-table fields): one column each, or a payload-enum group.
    main_fields: Vec<MainField>,
    /// `HashSet<_>` and `HashMap<_, enum>` child tables, in struct
    /// declaration order.
    child_tables: Vec<ChildTable>,
}

#[allow(clippy::large_enum_variant)] // a handful of plans per model, built once at compile time
enum ChildTable {
    Set(ChildSetTable),
    Map(ChildMap),
}

impl ChildTable {
    fn field_ident(&self) -> &Ident {
        match self {
            ChildTable::Set(set) => &set.field_ident,
            ChildTable::Map(map) => &map.field_ident,
        }
    }
    fn table_name(&self) -> &str {
        match self {
            ChildTable::Set(set) => &set.table_name,
            ChildTable::Map(map) => &map.table_name,
        }
    }
}

struct MainStructColumn {
    field_ident: Ident,
    rust_type: Type,
    spec: ColumnSpec,
}

impl MainStructColumn {
    fn column_name(&self) -> String {
        self.field_ident.to_string()
    }
}

enum MainField {
    Column(Box<MainStructColumn>),
    PayloadEnum(PayloadEnumField),
}

/// One emitted main-table column: name, SQL type, NULL-ability, CHECK list.
struct MainColumnDdl {
    name: String,
    sql_type: &'static str,
    nullable: bool,
    check_variants: Option<Vec<String>>,
}

impl MainField {
    fn ddl_columns(&self) -> Vec<MainColumnDdl> {
        match self {
            MainField::Column(col) => vec![MainColumnDdl {
                name: col.column_name(),
                sql_type: col.spec.sql_type,
                nullable: col.spec.nullable,
                check_variants: col.spec.unit_enum_variants.clone(),
            }],
            MainField::PayloadEnum(field) => field
                .columns
                .iter()
                .map(|c| MainColumnDdl {
                    name: c.name.clone(),
                    sql_type: c.sql_type,
                    nullable: c.nullable,
                    check_variants: c.check_variants.clone(),
                })
                .collect(),
        }
    }
}

struct ChildSetTable {
    field_ident: Ident,
    table_name: String,
    element_ty: Type,
    element_columns: Vec<ChildElementColumn>,
}

impl HashMapOfStructShape {
    pub(super) fn classify(model_ident: &str, reg: &TypeRegistry) -> Option<Self> {
        let struct_def = reg.get_struct(model_ident)?;
        let named = named_fields(struct_def)?;
        let (persisted, skipped_fields) = split_persisted(named)?;
        let [field] = persisted.as_slice() else {
            return None;
        };
        let model_field = field.ident.clone()?;
        let (k_ty, v_ty) = hashmap_kv(&field.ty)?;

        let k_ident_str = type_path_last_ident(k_ty)?;
        let pk_sql_type = classify_type(k_ty, reg)?.sql_type;
        let v_ident_str = type_path_last_ident(v_ty)?;

        // V must be a struct (not an enum). Enum V is handled by MultiRowShape.
        let v_struct = reg.get_struct(&v_ident_str)?;
        let v_named = named_fields(v_struct)?;

        let mut main_fields = Vec::new();
        let mut child_tables = Vec::new();
        let mut self_key_field: Option<Ident> = None;
        let v_snake = pascal_to_snake(&v_ident_str);

        for f in &v_named.named {
            let field_ident = f.ident.clone()?;
            let field_ty = f.ty.clone();

            // Field of type K → the self-key field.
            if type_path_last_ident(&field_ty).as_deref() == Some(&k_ident_str) {
                self_key_field = Some(field_ident);
                continue;
            }

            // HashSet<_> → child table.
            if let Some(element_ty) = hashset_inner(&field_ty) {
                let element_columns = classify_child_element_columns(element_ty, reg)?;
                child_tables.push(ChildTable::Set(ChildSetTable {
                    table_name: format!("{v_snake}_{field_ident}"),
                    field_ident,
                    element_ty: element_ty.clone(),
                    element_columns,
                }));
                continue;
            }

            // HashMap<K2, V> → child table keyed by (parent, K2).
            if let Some((k2_ty, v_ty)) = hashmap_kv(&field_ty) {
                let map = classify_child_map(
                    field_ident.clone(),
                    format!("{v_snake}_{field_ident}"),
                    k2_ty,
                    v_ty,
                    reg,
                )?;
                child_tables.push(ChildTable::Map(map));
                continue;
            }

            // A payload enum as a field → kind + per-variant columns in this row.
            if let Some(payload) = PayloadEnumField::classify(field_ident.clone(), &field_ty, reg) {
                main_fields.push(MainField::PayloadEnum(payload));
                continue;
            }

            let spec = classify_type(&field_ty, reg)?;
            main_fields.push(MainField::Column(Box::new(MainStructColumn {
                field_ident,
                rust_type: field_ty,
                spec,
            })));
        }

        let pk_name = self_key_field
            .as_ref()
            .map(|id| id.to_string())
            .unwrap_or_else(|| pascal_to_snake(&k_ident_str));

        Some(Self {
            model_ident: Ident::new(model_ident, Span::call_site()),
            model_field,
            skipped_fields,
            table_name: pascal_to_snake(strip_model_suffix(model_ident)),
            v_ident: Ident::new(&v_ident_str, Span::call_site()),
            v_snake,
            k_ty: k_ty.clone(),
            pk_name,
            pk_sql_type,
            self_key_field,
            main_fields,
            child_tables,
        })
    }

    /// Every main-table column after the PK, in emission order.
    fn main_column_ddls(&self) -> Vec<MainColumnDdl> {
        self.main_fields
            .iter()
            .flat_map(MainField::ddl_columns)
            .collect()
    }

    fn main_column_names(&self) -> Vec<String> {
        self.main_column_ddls()
            .into_iter()
            .map(|c| c.name)
            .collect()
    }

    /// `<v_snake>_id` — the FK column in every child table.
    fn child_fk_col(&self) -> String {
        format!("{}_id", self.v_snake)
    }
}

// ----- DDL --------------------------------------------------------------

fn format_hashmap_of_struct_ddl(shape: &HashMapOfStructShape) -> String {
    let mut tables = Vec::new();
    tables.push(format_hashmap_of_struct_main_table(shape));
    for child in &shape.child_tables {
        tables.push(match child {
            ChildTable::Set(set) => format_hashmap_of_struct_child_table(shape, set),
            ChildTable::Map(map) => format_child_map_table(
                map,
                &shape.child_fk_col(),
                shape.pk_sql_type,
                &shape.table_name,
                &shape.pk_name,
            ),
        });
    }
    tables.join("\n\n")
}

fn format_hashmap_of_struct_main_table(shape: &HashMapOfStructShape) -> String {
    let columns = shape.main_column_ddls();
    let mut all_names: Vec<&str> = Vec::with_capacity(1 + columns.len());
    all_names.push(&shape.pk_name);
    for c in &columns {
        all_names.push(&c.name);
    }
    let name_width = all_names.iter().map(|s| s.len()).max().unwrap_or(0);
    let all_types: Vec<&str> = std::iter::once(shape.pk_sql_type)
        .chain(columns.iter().map(|c| c.sql_type))
        .collect();
    let type_width = all_types.iter().map(|s| s.len()).max().unwrap_or(0);

    let mut lines: Vec<String> = Vec::with_capacity(columns.len() + 1);
    lines.push(format!(
        "    {} {} NOT NULL PRIMARY KEY",
        pad_right(&shape.pk_name, name_width),
        pad_right(shape.pk_sql_type, type_width),
    ));
    for col in &columns {
        let constraint = if col.nullable { "NULL" } else { "NOT NULL" };
        lines.push(format!(
            "    {} {} {}",
            pad_right(&col.name, name_width),
            pad_right(col.sql_type, type_width),
            constraint,
        ));
    }
    for col in &columns {
        if let Some(variants) = &col.check_variants {
            let vlist = variants
                .iter()
                .map(|v| format!("'{v}'"))
                .collect::<Vec<_>>()
                .join(", ");
            let name_str = &col.name;
            lines.push(format!("    CHECK ({name_str} IN ({vlist}))"));
        }
    }
    format!(
        "CREATE TABLE {} (\n{}\n);",
        shape.table_name,
        lines.join(",\n")
    )
}

fn format_hashmap_of_struct_child_table(
    shape: &HashMapOfStructShape,
    child: &ChildSetTable,
) -> String {
    let fk_col = shape.child_fk_col();
    let mut names: Vec<&str> = Vec::with_capacity(1 + child.element_columns.len());
    names.push(&fk_col);
    for c in &child.element_columns {
        names.push(&c.name);
    }
    let name_width = names.iter().map(|s| s.len()).max().unwrap_or(0);

    let mut lines: Vec<String> = Vec::new();
    lines.push(format!(
        "    {} {} NOT NULL REFERENCES {}({}) ON DELETE CASCADE",
        pad_right(&fk_col, name_width),
        shape.pk_sql_type,
        shape.table_name,
        shape.pk_name,
    ));
    for ec in &child.element_columns {
        lines.push(format!(
            "    {} {} NOT NULL",
            pad_right(&ec.name, name_width),
            ec.sql_type,
        ));
    }
    let pk_cols: Vec<String> = std::iter::once(fk_col.clone())
        .chain(child.element_columns.iter().map(|c| c.name.clone()))
        .collect();
    lines.push(format!("    PRIMARY KEY ({})", pk_cols.join(", ")));

    format!(
        "CREATE TABLE {} (\n{}\n);",
        child.table_name,
        lines.join(",\n")
    )
}

// ----- save / load ------------------------------------------------------

pub(super) fn emit_hashmap_of_struct_impl_block(
    shape: &HashMapOfStructShape,
    reg: &TypeRegistry,
) -> TokenStream {
    let model = &shape.model_ident;
    let schema = format_hashmap_of_struct_ddl(shape);
    let save = emit_hashmap_of_struct_sql_save(shape, reg);
    let load = emit_hashmap_of_struct_sql_load(shape, reg);
    quote! {
        impl #model {
            pub const SQL_SCHEMA: &'static str = #schema;

            #save

            #load
        }
    }
}

fn emit_hashmap_of_struct_sql_save(
    shape: &HashMapOfStructShape,
    reg: &TypeRegistry,
) -> TokenStream {
    let model_field = model_field(&shape.model_field);
    let main_table = &shape.table_name;
    let fk_col = shape.child_fk_col();
    let v_name = shape.v_ident.to_string();
    let v_field = |field: &Ident| field_of(&quote!(v), &v_name, field, reg);

    let main_col_names: Vec<String> = std::iter::once(shape.pk_name.clone())
        .chain(shape.main_column_names())
        .collect();
    let main_placeholders = (1..=main_col_names.len())
        .map(|i| format!("?{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    let main_insert_sql = format!(
        "INSERT INTO {main_table} ({}) VALUES ({main_placeholders})",
        main_col_names.join(", ")
    );
    let main_delete_sql = format!("DELETE FROM {main_table}");

    let pk_code = walk_type(&quote!((*k)), &shape.k_ty, reg).expect("classifier validated K type");
    let pk_save = pk_code.save_expr;

    let main_saves: Vec<TokenStream> = shape
        .main_fields
        .iter()
        .flat_map(|field| match field {
            MainField::Column(col) => {
                let accessor = v_field(&col.field_ident);
                vec![
                    walk_type(&accessor, &col.rust_type, reg)
                        .expect("classifier validated main column type")
                        .save_expr,
                ]
            }
            MainField::PayloadEnum(payload) => {
                payload.save_exprs(&v_field(&payload.field_ident), reg)
            }
        })
        .collect();

    let mut child_deletes: Vec<TokenStream> = Vec::new();
    let mut child_prepares: Vec<TokenStream> = Vec::new();
    let mut child_inserts: Vec<TokenStream> = Vec::new();

    for (idx, child) in shape.child_tables.iter().enumerate() {
        let child_table = child.table_name();
        let child_delete_sql = format!("DELETE FROM {child_table}");
        child_deletes.push(quote!(tx.execute(#child_delete_sql, [])?;));
        let stmt_ident = format_ident!("child_stmt_{}", idx);

        let child = match child {
            ChildTable::Set(set) => set,
            ChildTable::Map(map) => {
                let (insert_sql, insert_loop) = emit_child_map_insert(
                    map,
                    reg,
                    &fk_col,
                    std::slice::from_ref(&pk_save),
                    &v_field(&map.field_ident),
                    &stmt_ident,
                );
                child_prepares.push(quote! {
                    let mut #stmt_ident = tx.prepare(#insert_sql)?;
                });
                child_inserts.push(insert_loop);
                continue;
            }
        };

        let mut cols = vec![fk_col.clone()];
        for ec in &child.element_columns {
            cols.push(ec.name.clone());
        }
        let placeholders = (1..=cols.len())
            .map(|i| format!("?{i}"))
            .collect::<Vec<_>>()
            .join(", ");
        let insert_sql = format!(
            "INSERT INTO {child_table} ({}) VALUES ({placeholders})",
            cols.join(", ")
        );

        child_prepares.push(quote! {
            let mut #stmt_ident = tx.prepare(#insert_sql)?;
        });

        let iter_accessor = v_field(&child.field_ident);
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
                    .expect("classifier validated element column type")
                    .save_expr
            })
            .collect();
        let pk_save_for_child = pk_save.clone();

        child_inserts.push(quote! {
            for element in &#iter_accessor {
                #stmt_ident.execute(::rusqlite::params![
                    #pk_save_for_child,
                    #(#element_saves),*
                ])?;
            }
        });
    }

    quote! {
        /// Persist this model's state into SQL inside the given transaction.
        /// Snapshot semantics: clears main + child tables, reinserts every
        /// entry. Generated by the hashmap-of-struct shape (stage 4d.a/b).
        pub fn sql_save(&self, tx: &::rusqlite::Transaction<'_>) -> ::rusqlite::Result<()> {
            // Child tables first so FK constraints stay happy even without
            // CASCADE (the schema enables CASCADE, but explicit order
            // documents intent and survives a future schema tweak).
            #(#child_deletes)*
            tx.execute(#main_delete_sql, [])?;

            let mut main_stmt = tx.prepare(#main_insert_sql)?;
            #(#child_prepares)*

            for (k, v) in &#model_field {
                main_stmt.execute(::rusqlite::params![
                    #pk_save,
                    #(#main_saves),*
                ])?;
                #(#child_inserts)*
            }
            ::std::result::Result::Ok(())
        }
    }
}

fn emit_hashmap_of_struct_sql_load(
    shape: &HashMapOfStructShape,
    reg: &TypeRegistry,
) -> TokenStream {
    let model = &shape.model_ident;
    let model_field = &shape.model_field;
    let skipped_fields = &shape.skipped_fields;
    let main_table = &shape.table_name;
    let fk_col = shape.child_fk_col();
    let v_ident = &shape.v_ident;
    let v_name = v_ident.to_string();

    let main_col_names: Vec<String> = std::iter::once(shape.pk_name.clone())
        .chain(shape.main_column_names())
        .collect();
    let main_select_sql = format!("SELECT {} FROM {main_table}", main_col_names.join(", "));

    let pk_code =
        walk_type(&quote!(__unused__), &shape.k_ty, reg).expect("classifier validated K type");
    let pk_load_ty = pk_code.load_col_type.clone();
    let pk_tmp = format_ident!("__raw_pk");
    let pk_construct = pk_code.construct_template.as_ref()(&pk_tmp);

    let mut main_col_bindings: Vec<TokenStream> = Vec::new();
    let mut v_field_inits: Vec<(Ident, TokenStream)> = Vec::new();
    let mut row_idx = 1; // PK sits at position 0
    for field in &shape.main_fields {
        match field {
            MainField::Column(col) => {
                let field = &col.field_ident;
                let col_code = walk_type(&quote!(__unused__), &col.rust_type, reg)
                    .expect("classifier validated main column type");
                let load_ty = col_code.load_col_type.clone();
                let tmp = format_ident!("col_{}", field);
                let construct = col_code.construct_template.as_ref()(&tmp);
                main_col_bindings.push(quote! {
                    let #tmp: #load_ty = row.get(#row_idx)?;
                });
                v_field_inits.push((field.clone(), construct));
                row_idx += 1;
            }
            MainField::PayloadEnum(payload) => {
                let field = &payload.field_ident;
                let (bindings, construct) = payload.load(row_idx, reg);
                main_col_bindings.extend(bindings);
                v_field_inits.push((field.clone(), construct));
                row_idx += payload.columns.len();
            }
        }
    }
    // The NULL-payload helper only where a payload-enum field can need it,
    // so shapes without one generate exactly what they generated before.
    let payload_helper = if shape
        .main_fields
        .iter()
        .any(|f| matches!(f, MainField::PayloadEnum(_)))
    {
        missing_payload_column_helper()
    } else {
        quote!()
    };
    if let Some(self_key_field) = &shape.self_key_field {
        v_field_inits.push((self_key_field.clone(), quote!(key.clone())));
    }
    for child in &shape.child_tables {
        let field = child.field_ident();
        v_field_inits.push((
            field.clone(),
            match child {
                ChildTable::Set(_) => quote!(::std::collections::HashSet::new()),
                ChildTable::Map(_) => quote!(::std::collections::HashMap::new()),
            },
        ));
    }

    let mut child_loaders: Vec<TokenStream> = Vec::new();
    for child in &shape.child_tables {
        let child_table = child.table_name();
        let fk_load_ty = pk_load_ty.clone();
        let fk_tmp = format_ident!("__raw_fk");
        let fk_construct = pk_code.construct_template.as_ref()(&fk_tmp);

        let child = match child {
            ChildTable::Set(set) => set,
            ChildTable::Map(map) => {
                let entry_field = field_of_mut(&quote!(entry), &v_name, &map.field_ident, reg);
                let (select_sql, row_bindings) = emit_child_map_row(map, reg, &fk_col);
                child_loaders.push(quote! {
                    {
                        let mut stmt = tx.prepare(#select_sql)?;
                        let mut rows = stmt.query([])?;
                        while let ::std::option::Option::Some(row) = rows.next()? {
                            let #fk_tmp: #fk_load_ty = row.get(0)?;
                            let fk = #fk_construct;
                            #row_bindings
                            if let ::std::option::Option::Some(entry) = map.get_mut(&fk) {
                                #entry_field.insert(k2, value);
                            }
                        }
                    }
                });
                continue;
            }
        };
        let mut col_list = vec![fk_col.clone()];
        for ec in &child.element_columns {
            col_list.push(ec.name.clone());
        }
        let child_select_sql = format!("SELECT {} FROM {child_table}", col_list.join(", "));

        let element_expr: TokenStream =
            if child.element_columns.len() == 1 && child.element_columns[0].inner_field.is_none() {
                let ec = &child.element_columns[0];
                let col_code = walk_type(&quote!(__unused__), &ec.rust_type, reg)
                    .expect("classifier validated element column type");
                let load_ty = col_code.load_col_type.clone();
                let tmp = format_ident!("col_elem");
                let construct = col_code.construct_template.as_ref()(&tmp);
                quote! {{
                    let #tmp: #load_ty = row.get(1)?;
                    #construct
                }}
            } else {
                let struct_ident = type_path_last_ident(&child.element_ty)
                    .map(|s| Ident::new(&s, Span::call_site()))
                    .expect("multi-field element is a named type");
                let mut field_exprs: Vec<(Ident, TokenStream)> = Vec::new();
                for (pos, ec) in child.element_columns.iter().enumerate() {
                    let row_idx = pos + 1; // +1 for FK
                    let inner_ident = ec
                        .inner_field
                        .clone()
                        .expect("multi-field element column has inner_field");
                    let col_code = walk_type(&quote!(__unused__), &ec.rust_type, reg)
                        .expect("classifier validated element column type");
                    let load_ty = col_code.load_col_type.clone();
                    let tmp = format_ident!("col_{}", inner_ident);
                    let construct = col_code.construct_template.as_ref()(&tmp);
                    field_exprs.push((
                        inner_ident,
                        quote! {{
                            let #tmp: #load_ty = row.get(#row_idx)?;
                            #construct
                        }},
                    ));
                }
                build_of(&struct_ident, field_exprs, reg)
            };

        let entry_field = field_of_mut(&quote!(entry), &v_name, &child.field_ident, reg);
        child_loaders.push(quote! {
            {
                let mut stmt = tx.prepare(#child_select_sql)?;
                let mut rows = stmt.query([])?;
                while let ::std::option::Option::Some(row) = rows.next()? {
                    let #fk_tmp: #fk_load_ty = row.get(0)?;
                    let fk = #fk_construct;
                    let element = #element_expr;
                    if let ::std::option::Option::Some(entry) = map.get_mut(&fk) {
                        #entry_field.insert(element);
                    }
                    // orphan rows (FK with no parent) are silently dropped —
                    // they can't happen under FK CASCADE but we don't want a
                    // panic if the DB is ever opened with pragma off.
                }
            }
        });
    }

    let v_value = build_of(v_ident, v_field_inits, reg);
    let loaded = build_model(model, &[(model_field.clone(), quote!(map))], skipped_fields);

    quote! {
        /// Load every row of the main + child tables into a fresh model.
        /// Generated by the hashmap-of-struct shape (stage 4d.a/b).
        pub fn sql_load(tx: &::rusqlite::Transaction<'_>) -> ::rusqlite::Result<Self> {
            #payload_helper
            let mut map: ::std::collections::HashMap<_, #v_ident> =
                ::std::collections::HashMap::new();

            {
                let mut stmt = tx.prepare(#main_select_sql)?;
                let mut rows = stmt.query([])?;
                while let ::std::option::Option::Some(row) = rows.next()? {
                    let #pk_tmp: #pk_load_ty = row.get(0)?;
                    let key = #pk_construct;
                    #(#main_col_bindings)*
                    let value = #v_value;
                    map.insert(key, value);
                }
            }

            #(#child_loaders)*

            ::std::result::Result::Ok(#loaded)
        }
    }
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

    fn lists_files() -> Vec<ParsedFile> {
        vec![file(
            r#"
            use std::collections::{HashMap, HashSet};
            pub struct TodoListsModel { #[persist] pub todo_lists: HashMap<ListId, TodoList> }
            pub struct TodoList {
                pub id: ListId,
                pub name: Option<String>,
                pub share_with: HashSet<Fingerprint>,
                pub reminders: HashMap<Fingerprint, Reminder>,
                pub sync_states: HashMap<Fingerprint, SyncState>,
                pub priorities: HashMap<Fingerprint, Priority>,
            }
            pub enum Reminder { Due(DueReminder), Sent(SentReminder), Dismissed }
            pub struct SyncState { pub version: u64, pub payload: Vec<u8> }
            pub enum Priority { High, Low }
            pub struct DueReminder { pub version: u64, pub digest: Vec<u8> }
            pub struct SentReminder { pub version: u64, pub receipt_digest: Vec<u8> }
            pub struct ListId { pub id: Uuid }
            pub struct Fingerprint { pub bytes: [u8; 33] }
            "#,
        )]
    }

    // Scenario: a hashmap-of-struct model carries session state without
    // `#[persist]`, next to its marked map. The schema is the one-field
    // model's; load defaults the unmarked field.
    #[test]
    fn an_unmarked_field_is_ephemeral_wherever_it_sits() {
        let mut files = lists_files();
        files.push(file(
            r#"
            use std::collections::HashMap;
            pub struct ProbedListsModel {
                pub seen: HashMap<String, i64>,
                #[persist]
                pub todo_lists: HashMap<ListId, TodoList>,
                pub scheduled: bool,
            }
            "#,
        ));
        let reg = TypeRegistry::build(files.iter()).unwrap();
        let plain = HashMapOfStructShape::classify("TodoListsModel", &reg)
            .map(|shape| format_hashmap_of_struct_ddl(&shape))
            .expect("should emit");
        let shape = HashMapOfStructShape::classify("ProbedListsModel", &reg)
            .expect("should still classify");
        assert_eq!(
            format_hashmap_of_struct_ddl(&shape),
            plain.replace("todo_lists", "probed_lists")
        );
        let load = emit_hashmap_of_struct_impl_block(&shape, &reg)
            .to_string()
            .replace(' ', "");
        assert!(load.contains("*__fields.seen=::std::default::Default::default();"));
        assert!(load.contains("*__fields.scheduled=::std::default::Default::default();"));
    }

    // A `HashMap<K2, enum>` field becomes one child table keyed by
    // (parent, K2) with the enum laid out as kind + nullable per-variant
    // columns — one row per key, so "one record per target" is structural.
    #[test]
    fn emits_child_map_table_for_hashmap_of_enum_field() {
        let files = lists_files();
        let reg = TypeRegistry::build(files.iter()).unwrap();
        let shape = HashMapOfStructShape::classify("TodoListsModel", &reg)
            .expect("shape classifies with a map-of-enum child");
        let ddl = format_hashmap_of_struct_ddl(&shape);
        let w = "sent_0_receipt_digest".len();
        let expected = format!(
            "CREATE TABLE todo_list_reminders (\n{}\n);",
            [
                format!(
                    "    {} BLOB NOT NULL REFERENCES todo_lists(id) ON DELETE CASCADE",
                    pad_right("todo_list_id", w)
                ),
                format!("    {} BLOB NOT NULL", pad_right("fingerprint", w)),
                format!("    {} TEXT NOT NULL", pad_right("reminder_kind", w)),
                format!("    {} INTEGER NULL", pad_right("due_0_version", w)),
                format!("    {} BLOB NULL", pad_right("due_0_digest", w)),
                format!("    {} INTEGER NULL", pad_right("sent_0_version", w)),
                format!("    {} BLOB NULL", pad_right("sent_0_receipt_digest", w)),
                "    PRIMARY KEY (todo_list_id, fingerprint)".to_string(),
                "    CHECK (reminder_kind IN ('Due', 'Sent', 'Dismissed'))".to_string(),
            ]
            .join(",\n")
        );
        assert!(
            ddl.contains(&expected),
            "child map table missing or different:\n{ddl}\n--- expected ---\n{expected}"
        );
        // Declaration order: the set table precedes the map tables.
        assert!(
            ddl.find("todo_list_share_with").unwrap() < ddl.find("todo_list_reminders").unwrap()
        );
        // A struct value: one NOT NULL column per field, no discriminator.
        let w = "todo_list_id".len();
        let expected_states = format!(
            "CREATE TABLE todo_list_sync_states (\n{}\n);",
            [
                format!(
                    "    {} BLOB NOT NULL REFERENCES todo_lists(id) ON DELETE CASCADE",
                    pad_right("todo_list_id", w)
                ),
                format!("    {} BLOB NOT NULL", pad_right("fingerprint", w)),
                format!("    {} INTEGER NOT NULL", pad_right("version", w)),
                format!("    {} BLOB NOT NULL", pad_right("payload", w)),
                "    PRIMARY KEY (todo_list_id, fingerprint)".to_string(),
            ]
            .join(",\n")
        );
        assert!(
            ddl.contains(&expected_states),
            "plain struct value table:\n{ddl}"
        );
        // A unit-only enum value: one TEXT column named after the type.
        assert!(
            ddl.contains("CREATE TABLE todo_list_priorities (")
                && ddl.contains(
                    "    priority     TEXT NOT NULL,\n    PRIMARY KEY (todo_list_id, fingerprint)"
                ),
            "unit-enum value table:\n{ddl}"
        );
        let save = emit_hashmap_of_struct_sql_save(&shape, &reg).to_string();
        let load = emit_hashmap_of_struct_sql_load(&shape, &reg).to_string();
        assert!(save.contains("INSERT INTO todo_list_reminders"));
        assert!(load.contains("FROM todo_list_reminders"));
        assert!(
            load.contains("insert (k2 , value)"),
            "map load inserts by key: {load}"
        );
    }

    // A payload enum used as a FIELD of the element flattens into the main
    // row: `<field>_kind` NOT NULL + one nullable column per variant field,
    // and a variant field that is itself a payload enum nests under the
    // longer prefix with a NULL-able kind of its own. A projects model's
    // `ProjectEntry { stage: Stage }` shape.
    #[test]
    fn emits_payload_enum_field_as_kind_plus_nullable_columns_recursively() {
        let files = [file(
            r#"
            use std::collections::HashMap;
            pub struct ProjectsModel { #[persist] pub projects: HashMap<ProjectKey, ProjectEntry> }
            pub struct ProjectEntry { pub name: Name, pub nickname: Option<Name>, pub stage: Stage }
            pub enum Stage {
                Done,
                Planned,
                Assigned { by: ProjectKey },
                Stalled { reason: StallReason },
                Paused { previous_stage: PreviousStage },
            }
            pub enum StallReason { MissingInput, Conflict }
            pub enum PreviousStage { Done, Planned, Assigned { by: ProjectKey }, Stalled { reason: StallReason } }
            pub struct ProjectKey(pub Fingerprint);
            pub struct Fingerprint { pub bytes: [u8; 33] }
            pub struct Name(pub String);
            "#,
        )];
        let reg = TypeRegistry::build(files.iter()).unwrap();
        let shape = HashMapOfStructShape::classify("ProjectsModel", &reg)
            .expect("a payload-enum field classifies");
        let ddl = format_hashmap_of_struct_ddl(&shape);
        let w = "stage_paused_previous_stage_stalled_reason".len();
        let expected = format!(
            "CREATE TABLE projects (\n{}\n);",
            [
                format!("    {} BLOB NOT NULL PRIMARY KEY", pad_right("project_key", w)),
                format!("    {} TEXT NOT NULL", pad_right("name", w)),
                format!("    {} TEXT NULL", pad_right("nickname", w)),
                format!("    {} TEXT NOT NULL", pad_right("stage_kind", w)),
                format!("    {} BLOB NULL", pad_right("stage_assigned_by", w)),
                format!("    {} TEXT NULL", pad_right("stage_stalled_reason", w)),
                format!("    {} TEXT NULL", pad_right("stage_paused_previous_stage_kind", w)),
                format!("    {} BLOB NULL", pad_right("stage_paused_previous_stage_assigned_by", w)),
                format!("    {} TEXT NULL", pad_right("stage_paused_previous_stage_stalled_reason", w)),
                "    CHECK (stage_kind IN ('Done', 'Planned', 'Assigned', 'Stalled', 'Paused'))".to_string(),
                "    CHECK (stage_stalled_reason IN ('MissingInput', 'Conflict'))".to_string(),
                "    CHECK (stage_paused_previous_stage_kind IN ('Done', 'Planned', 'Assigned', 'Stalled'))".to_string(),
                "    CHECK (stage_paused_previous_stage_stalled_reason IN ('MissingInput', 'Conflict'))".to_string(),
            ]
            .join(",\n")
        );
        assert_eq!(ddl, expected, "payload enum field DDL:\n{ddl}");
        let save = emit_hashmap_of_struct_sql_save(&shape, &reg).to_string();
        let load = emit_hashmap_of_struct_sql_load(&shape, &reg).to_string();
        assert!(
            save.contains("stage_paused_previous_stage_stalled_reason"),
            "{save}"
        );
        assert!(
            load.contains("\"Paused\" => Stage :: Paused"),
            "load dispatches on kind: {load}"
        );
        assert!(load.contains("missing_payload_column"), "{load}");
    }
}
