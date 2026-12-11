//! HashMap-of-enum shape: `HashMap<K, enum V>` where `V`'s
//! variants each carry payloads (tuple or named). Emits one row per map
//! entry: PK from `K` (newtype-unwrapped), value encoded via a
//! discriminator column + nullable per-variant columns.
//!
//! The tests at the end of this file hold a model of the shape.

use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote};
use syn::{Fields, FieldsUnnamed, Ident, ItemEnum, Type, TypePath};

use super::TypeRegistry;
use super::walker::{
    build_model, build_of, classify_type, field_of, hashmap_kv, is_nullable_leaf, model_field,
    named_fields, pad_right, pascal_to_snake, split_persisted, strip_model_suffix,
    type_path_last_ident, walk_type,
};

pub(super) struct MultiRowShape {
    table_name: String,
    model_ident: Ident,
    /// Name of the field on the model struct (e.g. `items`).
    model_field: Ident,
    /// Fields without `#[persist]` — ephemeral state: skipped on save,
    /// `Default::default()` on load.
    skipped_fields: Vec<Ident>,
    /// Key type (e.g. `ItemId`).
    k_ty: Type,
    /// Enum ident for the value (e.g. `TodoItem`).
    enum_ident: Ident,
    /// PK column name: scanned from variant payloads, else snake-case of K.
    pk_name: String,
    /// PK column SQL type (walked through newtype/array → BLOB / TEXT / INTEGER).
    pk_sql_type: &'static str,
    /// Discriminator column name: `<enum_ident_snake>_kind`.
    kind_col: String,
    /// Per-variant shape info (in declaration order).
    variants: Vec<VariantShape>,
    /// Generated variant columns in declaration order (across all variants).
    columns: Vec<MultiRowColumn>,
}

pub(super) struct VariantShape {
    pub(super) ident: Ident,
    kind: VariantKind,
    slots: Vec<VariantSlot>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum VariantKind {
    Unit,
    Tuple,
    Named,
}

struct VariantSlot {
    /// Identifier used to bind the slot in match patterns.
    /// - Tuple slots: synthetic `payload_0`, `payload_1`, …
    /// - Named slots: the original field ident.
    binding: Ident,
    ty: Type,
    column_indices: Vec<usize>,
    /// One per `column_indices` entry: None for leaf/newtype; Some(field_ident)
    /// when the slot is an inlined nested struct and the column maps to that
    /// inner field.
    inner_fields: Vec<Option<Ident>>,
}

pub(super) struct MultiRowColumn {
    pub(super) name: String,
    pub(super) sql_type: &'static str,
    pub(super) rust_type: Type,
}

impl MultiRowShape {
    pub(super) fn classify(model_ident: &str, reg: &TypeRegistry) -> Option<Self> {
        let struct_def = reg.get_struct(model_ident)?;
        let named = named_fields(struct_def)?;
        // The one `#[persist]` field is the map; every other field is
        // ephemeral and never reaches the schema.
        let (persisted, skipped_fields) = split_persisted(named)?;
        let [field] = persisted.as_slice() else {
            return None;
        };
        let model_field = field.ident.clone()?;
        let (k_ty, v_ty) = hashmap_kv(&field.ty)?;

        let k_ident_str = type_path_last_ident(k_ty)?;
        let pk_sql_type = classify_type(k_ty, reg)?.sql_type;

        let v_ident_str = type_path_last_ident(v_ty)?;
        let enum_def = reg.get_enum(&v_ident_str)?;

        // PK column name: scan enum variants for a struct payload containing
        // a field whose type matches K — use that field's name. Falls back to
        // snake_case of K's ident if no match.
        let pk_name = infer_pk_name(&k_ident_str, enum_def, reg)
            .unwrap_or_else(|| pascal_to_snake(&k_ident_str));
        let kind_col = format!("{}_kind", pascal_to_snake(&v_ident_str));

        let (variants, columns) = classify_enum_variants(enum_def, reg)?;

        Some(Self {
            table_name: pascal_to_snake(strip_model_suffix(model_ident)),
            model_ident: Ident::new(model_ident, Span::call_site()),
            model_field,
            skipped_fields,
            k_ty: k_ty.clone(),
            enum_ident: Ident::new(&v_ident_str, Span::call_site()),
            pk_name,
            pk_sql_type,
            kind_col,
            variants,
            columns,
        })
    }
}

/// Lay out an enum's variants as discriminator + nullable per-variant
/// columns: every variant slot (tuple position or named field) becomes
/// one column, or one per inner field for a multi-field struct slot.
/// Shared by the hashmap-of-enum model shape and the `HashMap<K, enum>`
/// child tables of the hashmap-of-struct shape.
pub(super) fn classify_enum_variants(
    enum_def: &ItemEnum,
    reg: &TypeRegistry,
) -> Option<(Vec<VariantShape>, Vec<MultiRowColumn>)> {
    let mut variants = Vec::new();
    let mut columns = Vec::new();
    for variant in &enum_def.variants {
        let vname = variant.ident.clone();
        let vsnake = pascal_to_snake(&vname.to_string());
        let (kind, slots) = match &variant.fields {
            Fields::Unit => (VariantKind::Unit, Vec::new()),
            Fields::Unnamed(FieldsUnnamed { unnamed, .. }) => {
                let mut slots = Vec::with_capacity(unnamed.len());
                for (idx, f) in unnamed.iter().enumerate() {
                    let binding = format_ident!("payload_{}", idx);
                    let (col_indices, inner_fields) = emit_variant_columns(
                        &vsnake,
                        &format!("{}", idx),
                        &f.ty,
                        reg,
                        &mut columns,
                    )?;
                    slots.push(VariantSlot {
                        binding,
                        ty: f.ty.clone(),
                        column_indices: col_indices,
                        inner_fields,
                    });
                }
                (VariantKind::Tuple, slots)
            }
            Fields::Named(n) => {
                let mut slots = Vec::with_capacity(n.named.len());
                for f in &n.named {
                    let fname_ident = f.ident.clone()?;
                    let fname = fname_ident.to_string();
                    let (col_indices, inner_fields) =
                        emit_variant_columns(&vsnake, &fname, &f.ty, reg, &mut columns)?;
                    slots.push(VariantSlot {
                        binding: fname_ident,
                        ty: f.ty.clone(),
                        column_indices: col_indices,
                        inner_fields,
                    });
                }
                (VariantKind::Named, slots)
            }
        };
        variants.push(VariantShape {
            ident: vname,
            kind,
            slots,
        });
    }
    Some((variants, columns))
}

/// The `CHECK (<kind_col> IN ('V1', …))` line for a variant layout.
pub(super) fn kind_check_line(kind_col: &str, variants: &[VariantShape]) -> String {
    let kinds = variants
        .iter()
        .map(|v| format!("'{}'", v.ident))
        .collect::<Vec<_>>()
        .join(", ");
    format!("    CHECK ({kind_col} IN ({kinds}))")
}

/// One `match` arm per variant for the save side: `#pattern => {
/// #stmt.execute(params![leading…, kind, columns…])?; }` — columns a
/// variant does not own are bound `None` of their load type.
pub(super) fn variant_save_arms(
    enum_ident: &Ident,
    variants: &[VariantShape],
    columns: &[MultiRowColumn],
    reg: &TypeRegistry,
    leading_params: &[TokenStream],
    stmt: &Ident,
) -> Vec<TokenStream> {
    let mut match_arms: Vec<TokenStream> = Vec::with_capacity(variants.len());
    for variant in variants {
        let vname_str = variant.ident.to_string();
        let pattern = variant_destructure_pattern(enum_ident, variant);

        let mut param_exprs: Vec<TokenStream> = leading_params.to_vec();
        param_exprs.push(quote!(#vname_str));

        for (col_idx, col) in columns.iter().enumerate() {
            let mut owned = None;
            for slot in &variant.slots {
                if let Some(pos) = slot.column_indices.iter().position(|i| *i == col_idx) {
                    owned = Some((slot, pos));
                    break;
                }
            }
            if let Some((slot, pos)) = owned {
                let binding = &slot.binding;
                let accessor = match &slot.inner_fields[pos] {
                    Some(inner) => field_of(
                        &quote!(#binding),
                        &type_path_last_ident(&slot.ty).unwrap_or_default(),
                        inner,
                        reg,
                    ),
                    None => quote!((*#binding)),
                };
                let col_code = walk_type(&accessor, &col.rust_type, reg)
                    .expect("classifier validated column type");
                let save = if is_nullable_leaf(&col.rust_type) {
                    col_code.save_expr
                } else {
                    let inner = col_code.save_expr;
                    quote!(::std::option::Option::Some(#inner))
                };
                param_exprs.push(save);
            } else {
                let none_code = walk_type(&quote!(__unused__), &col.rust_type, reg)
                    .expect("classifier validated column type");
                let load_ty = none_code.load_col_type;
                param_exprs.push(quote!(::std::option::Option::<#load_ty>::None));
            }
        }

        match_arms.push(quote! {
            #pattern => {
                #stmt.execute(::rusqlite::params![
                    #(#param_exprs),*
                ])?;
            }
        });
    }
    match_arms
}

/// One `match` arm per variant for the load side — `"Variant" => {
/// bindings…; construct }` — reading each variant column at
/// `col_idx + col_offset` from a `row` in scope.
pub(super) fn variant_load_arms(
    enum_ident: &Ident,
    variants: &[VariantShape],
    columns: &[MultiRowColumn],
    reg: &TypeRegistry,
    col_offset: usize,
) -> Vec<TokenStream> {
    let mut arms: Vec<TokenStream> = Vec::with_capacity(variants.len());
    for variant in variants {
        let vname_str = variant.ident.to_string();

        let mut slot_bindings: Vec<TokenStream> = Vec::new();
        for slot in &variant.slots {
            let slot_binding = &slot.binding;
            let build_expr: TokenStream = if slot.column_indices.len() == 1
                && slot.inner_fields[0].is_none()
            {
                let col_idx = slot.column_indices[0];
                let row_idx = col_idx + col_offset;
                let ty = &slot.ty;
                let label = columns[col_idx].name.clone();
                let col_code = walk_type(&quote!(__unused__), ty, reg)
                    .expect("classifier validated slot type");
                let load_ty = col_code.load_col_type;
                let tmp = format_ident!("col");
                let construct = col_code.construct_template.as_ref()(&tmp);
                if is_nullable_leaf(ty) {
                    // Option slot (or a value kept in a file): the column
                    // is legitimately NULL for the absent case — read it
                    // as-is (`load_ty` is already `Option<_>`), never
                    // enforce non-null.
                    quote! {{
                        let #tmp: #load_ty = row.get::<_, #load_ty>(#row_idx)?;
                        #construct
                    }}
                } else {
                    quote! {{
                        let opt: ::std::option::Option<#load_ty> =
                            row.get::<_, ::std::option::Option<#load_ty>>(#row_idx)?;
                        let #tmp: #load_ty = match opt {
                            ::std::option::Option::Some(x) => x,
                            ::std::option::Option::None => {
                                return ::std::result::Result::Err(
                                    ::rusqlite::Error::FromSqlConversionFailure(
                                        #row_idx,
                                        ::rusqlite::types::Type::Null,
                                        ::std::boxed::Box::new(::std::io::Error::other(
                                            ::std::format!(
                                                "expected column '{}' to be non-null for this {} variant",
                                                #label,
                                                #vname_str,
                                            )
                                        )),
                                    )
                                );
                            }
                        };
                        #construct
                    }}
                }
            } else {
                let struct_ident = type_path_last_ident(&slot.ty)
                    .map(|s| Ident::new(&s, Span::call_site()))
                    .expect("inlined slot has struct type");
                let mut inner_field_exprs: Vec<(Ident, TokenStream)> = Vec::new();
                for (pos, col_idx) in slot.column_indices.iter().enumerate() {
                    let inner_ident = slot.inner_fields[pos]
                        .clone()
                        .expect("inlined slot has inner field");
                    let row_idx = col_idx + col_offset;
                    let col = &columns[*col_idx];
                    let col_ty = &col.rust_type;
                    let label = col.name.clone();
                    let col_code = walk_type(&quote!(__unused__), col_ty, reg)
                        .expect("classifier validated column type");
                    let load_ty = col_code.load_col_type;
                    let tmp = format_ident!("col");
                    let construct = col_code.construct_template.as_ref()(&tmp);
                    let read_expr = if is_nullable_leaf(col_ty) {
                        quote! {{
                            let #tmp: #load_ty =
                                row.get::<_, #load_ty>(#row_idx)?;
                            #construct
                        }}
                    } else {
                        quote! {{
                            let opt: ::std::option::Option<#load_ty> =
                                row.get::<_, ::std::option::Option<#load_ty>>(#row_idx)?;
                            let #tmp: #load_ty = match opt {
                                ::std::option::Option::Some(x) => x,
                                ::std::option::Option::None => {
                                    return ::std::result::Result::Err(
                                        ::rusqlite::Error::FromSqlConversionFailure(
                                            #row_idx,
                                            ::rusqlite::types::Type::Null,
                                            ::std::boxed::Box::new(::std::io::Error::other(
                                                ::std::format!(
                                                    "expected column '{}' to be non-null for this {} variant",
                                                    #label,
                                                    #vname_str,
                                                )
                                            )),
                                        )
                                    );
                                }
                            };
                            #construct
                        }}
                    };
                    inner_field_exprs.push((inner_ident, read_expr));
                }
                build_of(&struct_ident, inner_field_exprs, reg)
            };
            slot_bindings.push(quote! {
                let #slot_binding = #build_expr;
            });
        }

        let rebuild = variant_construct_expr(enum_ident, variant);
        arms.push(quote! {
            #vname_str => {
                #(#slot_bindings)*
                #rebuild
            }
        });
    }
    arms
}

/// Emit the columns generated by a single variant-position slot.
/// Multi-field structs inline (one column per inner field, suffixed
/// `_<inner_field>`); leaves collapse to a single column with the slot
/// label alone.
fn emit_variant_columns(
    variant_snake: &str,
    slot_label: &str,
    ty: &Type,
    reg: &TypeRegistry,
    out: &mut Vec<MultiRowColumn>,
) -> Option<(Vec<usize>, Vec<Option<Ident>>)> {
    if let Type::Path(TypePath { path, .. }) = ty
        && let Some(ident) = path.segments.last().map(|s| s.ident.to_string())
        && let Some(s) = reg.get_struct(&ident)
        && let Fields::Named(n) = &s.fields
        && n.named.len() > 1
    {
        let mut indices = Vec::with_capacity(n.named.len());
        let mut inner_fields = Vec::with_capacity(n.named.len());
        for inner in &n.named {
            let inner_ident = inner.ident.clone()?;
            let col_name = format!("{}_{}_{}", variant_snake, slot_label, inner_ident);
            let spec = classify_type(&inner.ty, reg)?;
            indices.push(out.len());
            out.push(MultiRowColumn {
                name: col_name,
                sql_type: spec.sql_type,
                rust_type: inner.ty.clone(),
            });
            inner_fields.push(Some(inner_ident));
        }
        return Some((indices, inner_fields));
    }
    let spec = classify_type(ty, reg)?;
    let idx = out.len();
    out.push(MultiRowColumn {
        name: format!("{}_{}", variant_snake, slot_label),
        sql_type: spec.sql_type,
        rust_type: ty.clone(),
    });
    Some((vec![idx], vec![None]))
}

/// Scan the enum's variant payloads for a nested struct field whose type
/// matches `k_ident`. Returns that field's name (used as the PK column).
fn infer_pk_name(k_ident: &str, enum_def: &ItemEnum, reg: &TypeRegistry) -> Option<String> {
    for variant in &enum_def.variants {
        let tuple_tys: Vec<&Type> = match &variant.fields {
            Fields::Unnamed(FieldsUnnamed { unnamed, .. }) => {
                unnamed.iter().map(|f| &f.ty).collect()
            }
            Fields::Named(n) => n.named.iter().map(|f| &f.ty).collect(),
            Fields::Unit => continue,
        };
        for ty in tuple_tys {
            if let Some(ident) = type_path_last_ident(ty)
                && let Some(s) = reg.get_struct(&ident)
                && let Fields::Named(n) = &s.fields
            {
                for inner in &n.named {
                    if let Some(inner_ty_ident) = type_path_last_ident(&inner.ty)
                        && inner_ty_ident == k_ident
                        && let Some(name) = &inner.ident
                    {
                        return Some(name.to_string());
                    }
                }
            }
        }
    }
    None
}

fn format_multi_row_table(shape: &MultiRowShape) -> String {
    let mut all_names: Vec<&str> = Vec::with_capacity(2 + shape.columns.len());
    all_names.push(&shape.pk_name);
    all_names.push(&shape.kind_col);
    for c in &shape.columns {
        all_names.push(&c.name);
    }
    let name_width = all_names.iter().map(|s| s.len()).max().unwrap_or(0);

    let mut lines: Vec<String> = Vec::new();
    lines.push(format!(
        "    {} {} NOT NULL PRIMARY KEY",
        pad_right(&shape.pk_name, name_width),
        shape.pk_sql_type,
    ));
    lines.push(format!(
        "    {} TEXT NOT NULL",
        pad_right(&shape.kind_col, name_width),
    ));
    for c in &shape.columns {
        lines.push(format!(
            "    {} {} NULL",
            pad_right(&c.name, name_width),
            c.sql_type,
        ));
    }
    lines.push(kind_check_line(&shape.kind_col, &shape.variants));

    format!(
        "CREATE TABLE {} (\n{}\n);",
        shape.table_name,
        lines.join(",\n")
    )
}

pub(super) fn emit_multirow_impl_block(shape: &MultiRowShape, reg: &TypeRegistry) -> TokenStream {
    let model = &shape.model_ident;
    let schema = format_multi_row_table(shape);
    let save = emit_multirow_sql_save(shape, reg);
    let load = emit_multirow_sql_load(shape, reg);
    quote! {
        impl #model {
            pub const SQL_SCHEMA: &'static str = #schema;

            #save

            #load
        }
    }
}

fn emit_multirow_sql_save(shape: &MultiRowShape, reg: &TypeRegistry) -> TokenStream {
    let model_field = model_field(&shape.model_field);
    let enum_ident = &shape.enum_ident;
    let table = &shape.table_name;

    let mut col_list: Vec<String> = Vec::with_capacity(2 + shape.columns.len());
    col_list.push(shape.pk_name.clone());
    col_list.push(shape.kind_col.clone());
    for c in &shape.columns {
        col_list.push(c.name.clone());
    }
    let placeholders = (1..=col_list.len())
        .map(|i| format!("?{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    let insert_sql = format!(
        "INSERT OR REPLACE INTO {table} ({}) VALUES ({placeholders})",
        col_list.join(", ")
    );
    let delete_sql = format!("DELETE FROM {table}");

    let pk_code = walk_type(&quote!((*k)), &shape.k_ty, reg).expect("classifier validated K type");
    let pk_save = pk_code.save_expr;
    let stmt = format_ident!("stmt");
    let match_arms = variant_save_arms(
        enum_ident,
        &shape.variants,
        &shape.columns,
        reg,
        &[pk_save],
        &stmt,
    );

    quote! {
        /// Persist this model's state into SQL inside the given transaction.
        /// Snapshot semantics: clears the table, then inserts one row per
        /// map entry. Generated by the hashmap-of-enum shape (stage 4c.b).
        pub fn sql_save(&self, tx: &::rusqlite::Transaction<'_>) -> ::rusqlite::Result<()> {
            tx.execute(#delete_sql, [])?;
            let mut stmt = tx.prepare(#insert_sql)?;
            for (k, v) in &#model_field {
                match v {
                    #(#match_arms)*
                }
            }
            ::std::result::Result::Ok(())
        }
    }
}

fn emit_multirow_sql_load(shape: &MultiRowShape, reg: &TypeRegistry) -> TokenStream {
    let model = &shape.model_ident;
    let model_field = &shape.model_field;
    let skipped_fields = &shape.skipped_fields;
    let enum_ident = &shape.enum_ident;
    let table = &shape.table_name;

    let mut cols: Vec<String> = Vec::with_capacity(2 + shape.columns.len());
    cols.push(shape.pk_name.clone());
    cols.push(shape.kind_col.clone());
    for c in &shape.columns {
        cols.push(c.name.clone());
    }
    let select_sql = format!("SELECT {} FROM {}", cols.join(", "), table);

    let arms = variant_load_arms(enum_ident, &shape.variants, &shape.columns, reg, 2);

    let pk_code =
        walk_type(&quote!(__unused__), &shape.k_ty, reg).expect("classifier validated K type");
    let pk_load_ty = pk_code.load_col_type;
    let pk_tmp = format_ident!("__raw_pk");
    let pk_construct = pk_code.construct_template.as_ref()(&pk_tmp);

    let loaded = build_model(model, &[(model_field.clone(), quote!(map))], skipped_fields);

    quote! {
        /// Load every row of `#table` into a fresh model. Generated by
        /// the hashmap-of-enum shape (stage 4c.b).
        pub fn sql_load(tx: &::rusqlite::Transaction<'_>) -> ::rusqlite::Result<Self> {
            let mut stmt = tx.prepare(#select_sql)?;
            let mut rows = stmt.query([])?;
            let mut map = ::std::collections::HashMap::new();
            while let ::std::option::Option::Some(row) = rows.next()? {
                let #pk_tmp: #pk_load_ty = row.get(0)?;
                let key = #pk_construct;
                let kind: ::std::string::String = row.get(1)?;
                let value = match kind.as_str() {
                    #(#arms)*
                    other => {
                        return ::std::result::Result::Err(
                            ::rusqlite::Error::FromSqlConversionFailure(
                                1,
                                ::rusqlite::types::Type::Text,
                                ::std::boxed::Box::new(::std::io::Error::other(
                                    ::std::format!("unknown discriminator value '{}'", other)
                                )),
                            )
                        );
                    }
                };
                map.insert(key, value);
            }
            ::std::result::Result::Ok(#loaded)
        }
    }
}

/// Build the destructure pattern for a variant: `Enum::Variant` (unit),
/// `Enum::Variant(payload_0, payload_1)` (tuple), or
/// `Enum::Variant { field_a, field_b }` (named).
fn variant_destructure_pattern(enum_ident: &Ident, variant: &VariantShape) -> TokenStream {
    let vident = &variant.ident;
    match variant.kind {
        VariantKind::Unit => quote!(#enum_ident::#vident),
        VariantKind::Tuple => {
            let bindings: Vec<&Ident> = variant.slots.iter().map(|s| &s.binding).collect();
            quote!(#enum_ident::#vident(#(#bindings),*))
        }
        VariantKind::Named => {
            let bindings: Vec<&Ident> = variant.slots.iter().map(|s| &s.binding).collect();
            quote!(#enum_ident::#vident { #(#bindings),* })
        }
    }
}

/// Build the construction expression for a variant given that each slot's
/// value is already in a local binding matching `slot.binding`.
fn variant_construct_expr(enum_ident: &Ident, variant: &VariantShape) -> TokenStream {
    let vident = &variant.ident;
    match variant.kind {
        VariantKind::Unit => quote!(#enum_ident::#vident),
        VariantKind::Tuple => {
            let bindings: Vec<&Ident> = variant.slots.iter().map(|s| &s.binding).collect();
            quote!(#enum_ident::#vident(#(#bindings),*))
        }
        VariantKind::Named => {
            let bindings: Vec<&Ident> = variant.slots.iter().map(|s| &s.binding).collect();
            quote!(#enum_ident::#vident { #(#bindings),* })
        }
    }
}

/// Test-only: returns the CREATE TABLE body when the shape matches, else None.
#[cfg(test)]
pub(super) fn build_schema_string(model_ident: &str, reg: &TypeRegistry) -> Option<String> {
    MultiRowShape::classify(model_ident, reg).map(|shape| format_multi_row_table(&shape))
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

    fn tasks_files() -> Vec<ParsedFile> {
        vec![
            file(
                r#"
                use std::collections::HashMap;
                pub struct TasksModel { #[persist] pub tasks: HashMap<Fingerprint, TaskEntry> }
                pub enum TaskEntry {
                    Done(Task),
                    Open(Task),
                    Delegated(Task, Fingerprint),
                    DelegatedUnknown(Fingerprint, Fingerprint),
                    Archived(Task),
                }
                "#,
            ),
            file(
                r#"
                pub struct Task { pub fingerprint: Fingerprint, pub name: Name, pub nickname: Option<Name> }
                pub struct Fingerprint { pub bytes: [u8; 33] }
                pub struct Name { pub name: String }
                "#,
            ),
        ]
    }

    // Scenario: a hashmap-of-enum model carries session state without
    // `#[persist]` — declared BEFORE the map. The marked map stays the
    // persisted shape; the other field is skipped on save and defaulted on
    // load, so the schema is the one-field model's.
    #[test]
    fn an_unmarked_field_is_ephemeral_wherever_it_sits() {
        let mut files = tasks_files();
        files.push(file(
            r#"
            use std::collections::HashMap;
            pub struct EphemeralTasksModel {
                #[serde(default)]
                pub announced: HashMap<Fingerprint, String>,
                #[persist]
                pub tasks: HashMap<Fingerprint, TaskEntry>,
            }
            "#,
        ));
        let reg = TypeRegistry::build(files.iter()).unwrap();
        let plain = build_schema_string("TasksModel", &reg).expect("should emit");
        let with_ephemeral =
            build_schema_string("EphemeralTasksModel", &reg).expect("should still emit");
        assert_eq!(
            with_ephemeral,
            plain.replace("CREATE TABLE tasks (", "CREATE TABLE ephemeral_tasks (")
        );
        let shape = MultiRowShape::classify("EphemeralTasksModel", &reg).unwrap();
        let load = emit_multirow_impl_block(&shape, &reg)
            .to_string()
            .replace(' ', "");
        assert!(load.contains("*__fields.announced=::std::default::Default::default();"));
    }

    #[test]
    fn emits_create_table_for_tasks_model_pattern() {
        let files = tasks_files();
        let reg = TypeRegistry::build(files.iter()).unwrap();
        let schema = build_schema_string("TasksModel", &reg).expect("should emit");
        let expected = "CREATE TABLE tasks (\n    \
             fingerprint             BLOB NOT NULL PRIMARY KEY,\n    \
             task_entry_kind         TEXT NOT NULL,\n    \
             done_0_fingerprint      BLOB NULL,\n    \
             done_0_name             TEXT NULL,\n    \
             done_0_nickname         TEXT NULL,\n    \
             open_0_fingerprint      BLOB NULL,\n    \
             open_0_name             TEXT NULL,\n    \
             open_0_nickname         TEXT NULL,\n    \
             delegated_0_fingerprint BLOB NULL,\n    \
             delegated_0_name        TEXT NULL,\n    \
             delegated_0_nickname    TEXT NULL,\n    \
             delegated_1             BLOB NULL,\n    \
             delegated_unknown_0     BLOB NULL,\n    \
             delegated_unknown_1     BLOB NULL,\n    \
             archived_0_fingerprint  BLOB NULL,\n    \
             archived_0_name         TEXT NULL,\n    \
             archived_0_nickname     TEXT NULL,\n    \
             CHECK (task_entry_kind IN ('Done', 'Open', 'Delegated', 'DelegatedUnknown', 'Archived'))\n);";
        assert_eq!(schema, expected);
    }

    #[test]
    fn emits_save_load_mentions_expected_sql_for_tasks() {
        let files = tasks_files();
        let reg = TypeRegistry::build(files.iter()).unwrap();
        let shape = MultiRowShape::classify("TasksModel", &reg).unwrap();
        let save = emit_multirow_sql_save(&shape, &reg).to_string();
        let load = emit_multirow_sql_load(&shape, &reg).to_string();
        assert!(
            save.contains("DELETE FROM tasks"),
            "save should clear the table: {save}",
        );
        assert!(
            save.contains("INSERT OR REPLACE INTO tasks"),
            "save should upsert into tasks: {save}",
        );
        assert!(
            load.contains("SELECT") && load.contains("FROM tasks"),
            "load should SELECT FROM tasks: {load}",
        );
    }
}
