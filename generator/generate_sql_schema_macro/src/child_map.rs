//! `HashMap<K, V>` child tables, shared by the hashmap-of-struct and the
//! singleton shapes: one row per map entry, keyed by `(parent, K)`. The
//! value is laid out either as plain NOT NULL columns — a struct (one per
//! field), a leaf, a unit-only enum — or, for an enum with payload
//! variants, as the hashmap-of-enum discriminator + nullable per-variant
//! columns. One row per key is what makes "exactly one record per key" a
//! property of the type rather than of the code around it.

use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote};
use syn::{Fields, Ident, Type};

use super::TypeRegistry;
use super::hashmap_of_enum::{
    MultiRowColumn, VariantShape, classify_enum_variants, kind_check_line, variant_load_arms,
    variant_save_arms,
};
use super::walker::{
    ChildElementColumn, build_of, classify_child_element_columns, classify_type, field_of,
    pad_right, pascal_to_snake, type_path_last_ident, walk_type,
};

pub(super) struct ChildMap {
    pub(super) field_ident: Ident,
    pub(super) table_name: String,
    pub(super) k_ty: Type,
    /// Key column: snake-case of `K`'s ident.
    pub(super) k_col: String,
    pub(super) k_sql_type: &'static str,
    pub(super) value: ChildMapValue,
}

pub(super) enum ChildMapValue {
    /// An enum with at least one payload variant: `<enum>_kind` plus
    /// nullable per-variant columns.
    Enum {
        enum_ident: Ident,
        kind_col: String,
        variants: Vec<VariantShape>,
        columns: Vec<MultiRowColumn>,
    },
    /// A struct (one NOT NULL column per field), a leaf or a unit-only
    /// enum (one NOT NULL column named after the type).
    Plain {
        element_ty: Box<Type>,
        columns: Vec<ChildElementColumn>,
    },
}

impl ChildMap {
    /// The value type as it appears in the loaded `HashMap<K, V>`.
    pub(super) fn value_ty(&self) -> TokenStream {
        match &self.value {
            ChildMapValue::Enum { enum_ident, .. } => quote!(#enum_ident),
            ChildMapValue::Plain { element_ty, .. } => quote!(#element_ty),
        }
    }

    fn value_column_names(&self) -> Vec<String> {
        match &self.value {
            ChildMapValue::Enum {
                kind_col, columns, ..
            } => std::iter::once(kind_col.clone())
                .chain(columns.iter().map(|c| c.name.clone()))
                .collect(),
            ChildMapValue::Plain { columns, .. } => {
                columns.iter().map(|c| c.name.clone()).collect()
            }
        }
    }
}

/// Classify a `HashMap<K, V>` field. `None` when `V` is not persistable or
/// a plain value column would collide with the key column (give the value
/// a distinct type — a newtype — instead).
pub(super) fn classify_child_map(
    field_ident: Ident,
    table_name: String,
    k_ty: &Type,
    v_ty: &Type,
    reg: &TypeRegistry,
) -> Option<ChildMap> {
    let k_ident = type_path_last_ident(k_ty)?;
    let k_sql_type = classify_type(k_ty, reg)?.sql_type;
    let k_col = pascal_to_snake(&k_ident);
    let v_ident = type_path_last_ident(v_ty);
    let payload_enum = v_ident
        .as_deref()
        .and_then(|ident| reg.get_enum(ident))
        .filter(|e| e.variants.iter().any(|v| !matches!(v.fields, Fields::Unit)));
    let value = match payload_enum {
        Some(enum_def) => {
            let (variants, columns) = classify_enum_variants(enum_def, reg)?;
            let ident = v_ident?;
            ChildMapValue::Enum {
                enum_ident: Ident::new(&ident, Span::call_site()),
                kind_col: format!("{}_kind", pascal_to_snake(&ident)),
                variants,
                columns,
            }
        }
        None => {
            let columns = classify_child_element_columns(v_ty, reg)?;
            if columns.iter().any(|c| c.name == k_col) {
                return None;
            }
            ChildMapValue::Plain {
                element_ty: Box::new(v_ty.clone()),
                columns,
            }
        }
    };
    Some(ChildMap {
        field_ident,
        table_name,
        k_ty: k_ty.clone(),
        k_col,
        k_sql_type,
        value,
    })
}

pub(super) fn format_child_map_table(
    map: &ChildMap,
    fk_col: &str,
    fk_sql_type: &str,
    parent_table: &str,
    parent_pk: &str,
) -> String {
    let value_names = map.value_column_names();
    let mut names: Vec<&str> = vec![fk_col, &map.k_col];
    names.extend(value_names.iter().map(String::as_str));
    let width = names.iter().map(|s| s.len()).max().unwrap_or(0);

    let mut lines = vec![
        format!(
            "    {} {} NOT NULL REFERENCES {}({}) ON DELETE CASCADE",
            pad_right(fk_col, width),
            fk_sql_type,
            parent_table,
            parent_pk,
        ),
        format!(
            "    {} {} NOT NULL",
            pad_right(&map.k_col, width),
            map.k_sql_type
        ),
    ];
    match &map.value {
        ChildMapValue::Enum {
            kind_col, columns, ..
        } => {
            lines.push(format!("    {} TEXT NOT NULL", pad_right(kind_col, width)));
            for c in columns {
                lines.push(format!(
                    "    {} {} NULL",
                    pad_right(&c.name, width),
                    c.sql_type
                ));
            }
        }
        ChildMapValue::Plain { columns, .. } => {
            for c in columns {
                lines.push(format!(
                    "    {} {} NOT NULL",
                    pad_right(&c.name, width),
                    c.sql_type
                ));
            }
        }
    }
    lines.push(format!("    PRIMARY KEY ({}, {})", fk_col, map.k_col));
    if let ChildMapValue::Enum {
        kind_col, variants, ..
    } = &map.value
    {
        lines.push(kind_check_line(kind_col, variants));
    }
    format!(
        "CREATE TABLE {} (\n{}\n);",
        map.table_name,
        lines.join(",\n")
    )
}

/// The insert statement and the per-entry loop over `map_accessor`
/// (`for (k2, value) in &<accessor>`), `parent_params` bound first.
pub(super) fn emit_child_map_insert(
    map: &ChildMap,
    reg: &TypeRegistry,
    fk_col: &str,
    parent_params: &[TokenStream],
    map_accessor: &TokenStream,
    stmt: &Ident,
) -> (String, TokenStream) {
    let mut cols = vec![fk_col.to_string(), map.k_col.clone()];
    cols.extend(map.value_column_names());
    let placeholders = (1..=cols.len())
        .map(|i| format!("?{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    let insert_sql = format!(
        "INSERT INTO {} ({}) VALUES ({placeholders})",
        map.table_name,
        cols.join(", ")
    );
    let k2_save = walk_type(&quote!((*k2)), &map.k_ty, reg)
        .expect("classifier validated K type")
        .save_expr;
    let mut leading: Vec<TokenStream> = parent_params.to_vec();
    leading.push(k2_save);
    let body = match &map.value {
        ChildMapValue::Enum {
            enum_ident,
            variants,
            columns,
            ..
        } => {
            let arms = variant_save_arms(enum_ident, variants, columns, reg, &leading, stmt);
            quote! {
                match value {
                    #(#arms)*
                }
            }
        }
        ChildMapValue::Plain {
            element_ty,
            columns,
        } => {
            let owner = type_path_last_ident(element_ty).unwrap_or_default();
            let saves: Vec<TokenStream> = columns
                .iter()
                .map(|ec| {
                    let accessor = match &ec.inner_field {
                        Some(inner) => field_of(&quote!(value), &owner, inner, reg),
                        None => quote!((*value)),
                    };
                    walk_type(&accessor, &ec.rust_type, reg)
                        .expect("classifier validated value column type")
                        .save_expr
                })
                .collect();
            quote! {
                #stmt.execute(::rusqlite::params![
                    #(#leading),*,
                    #(#saves),*
                ])?;
            }
        }
    };
    (
        insert_sql,
        quote! {
            for (k2, value) in &#map_accessor {
                #body
            }
        },
    )
}

/// The select (fk first, then the key, then the value columns) and, for
/// a `row` in scope, the bindings `let k2 = …; let value = …;`.
pub(super) fn emit_child_map_row(
    map: &ChildMap,
    reg: &TypeRegistry,
    fk_col: &str,
) -> (String, TokenStream) {
    let mut cols = vec![fk_col.to_string(), map.k_col.clone()];
    cols.extend(map.value_column_names());
    let select_sql = format!("SELECT {} FROM {}", cols.join(", "), map.table_name);
    let k2_code =
        walk_type(&quote!(__unused__), &map.k_ty, reg).expect("classifier validated K type");
    let k2_load_ty = k2_code.load_col_type;
    let k2_tmp = format_ident!("__raw_k2");
    let k2_construct = k2_code.construct_template.as_ref()(&k2_tmp);
    let value_expr = match &map.value {
        ChildMapValue::Enum {
            enum_ident,
            variants,
            columns,
            ..
        } => {
            let arms = variant_load_arms(enum_ident, variants, columns, reg, 3);
            quote! {{
                let kind: ::std::string::String = row.get(2)?;
                match kind.as_str() {
                    #(#arms)*
                    other => {
                        return ::std::result::Result::Err(
                            ::rusqlite::Error::FromSqlConversionFailure(
                                2,
                                ::rusqlite::types::Type::Text,
                                ::std::boxed::Box::new(::std::io::Error::other(
                                    ::std::format!("unknown discriminator value '{}'", other)
                                )),
                            )
                        );
                    }
                }
            }}
        }
        ChildMapValue::Plain {
            element_ty,
            columns,
        } => {
            if columns.len() == 1 && columns[0].inner_field.is_none() {
                let ec = &columns[0];
                let code = walk_type(&quote!(__unused__), &ec.rust_type, reg)
                    .expect("classifier validated value column type");
                let load_ty = code.load_col_type;
                let tmp = format_ident!("col_value");
                let construct = code.construct_template.as_ref()(&tmp);
                quote! {{
                    let #tmp: #load_ty = row.get(2)?;
                    #construct
                }}
            } else {
                let struct_ident = type_path_last_ident(element_ty)
                    .map(|s| Ident::new(&s, Span::call_site()))
                    .expect("multi-field value is a named type");
                let field_exprs: Vec<(Ident, TokenStream)> = columns
                    .iter()
                    .enumerate()
                    .map(|(pos, ec)| {
                        let inner = ec
                            .inner_field
                            .clone()
                            .expect("multi-field value column has inner_field");
                        let code = walk_type(&quote!(__unused__), &ec.rust_type, reg)
                            .expect("classifier validated value column type");
                        let load_ty = code.load_col_type;
                        let tmp = format_ident!("col_{}", inner);
                        let construct = code.construct_template.as_ref()(&tmp);
                        let row_idx = pos + 2;
                        (
                            inner,
                            quote! {{
                                let #tmp: #load_ty = row.get(#row_idx)?;
                                #construct
                            }},
                        )
                    })
                    .collect();
                build_of(&struct_ident, field_exprs, reg)
            }
        }
    };
    (
        select_sql,
        quote! {
            let #k2_tmp: #k2_load_ty = row.get(1)?;
            let k2 = #k2_construct;
            let value = #value_expr;
        },
    )
}
