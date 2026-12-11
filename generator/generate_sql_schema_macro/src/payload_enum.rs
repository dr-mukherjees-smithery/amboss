//! A payload enum used as a FIELD (of a hashmap-of-struct element) —
//! flattened into the parent row: one `<prefix>_kind` discriminator plus
//! nullable per-variant columns `<prefix>_<variant>_<field>`, recursively
//! (a variant field that is itself a payload enum gets its own nested
//! `_kind` and columns under the longer prefix). Every payload column is
//! NULL unless its kind says otherwise; the discriminator is NOT NULL at
//! the top level and NULL-able when nested.
//!
//! Variants may be unit or named-field; tuple variants and non-leaf field
//! types other than a nested payload enum are rejected (the classifier
//! returns `None`, so the macro errors out like for any unsupported type).

use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote};
use syn::{Fields, Ident, Type};

use super::TypeRegistry;
use super::walker::{classify_type, pascal_to_snake, type_path_last_ident, walk_type};

/// One column of a flattened payload enum, in emission order.
pub(super) struct PayloadColumn {
    pub(super) name: String,
    pub(super) sql_type: &'static str,
    pub(super) nullable: bool,
    /// `Some` → a table-level `CHECK (<name> IN (…))`.
    pub(super) check_variants: Option<Vec<String>>,
}

/// A payload enum field: the column group plus the shape needed to save
/// and load it.
pub(super) struct PayloadEnumField {
    pub(super) field_ident: Ident,
    pub(super) columns: Vec<PayloadColumn>,
    group: Group,
}

struct Group {
    enum_ident: Ident,
    /// Index of the `_kind` column in `PayloadEnumField::columns`.
    kind_col: usize,
    /// `true` when nested under another payload enum (kind is NULL-able).
    nested: bool,
    variants: Vec<Variant>,
}

struct Variant {
    ident: Ident,
    slots: Vec<Slot>,
}

enum Slot {
    Leaf {
        field: Ident,
        ty: Box<Type>,
        col: usize,
    },
    Nested {
        field: Ident,
        group: Group,
    },
}

impl PayloadEnumField {
    /// `None` unless `ty` is an enum with at least one payload variant whose
    /// fields are all leaves / newtypes / unit enums / nested payload enums.
    pub(super) fn classify(field_ident: Ident, ty: &Type, reg: &TypeRegistry) -> Option<Self> {
        let mut columns = Vec::new();
        let prefix = field_ident.to_string();
        let group = classify_group(&prefix, ty, reg, false, &mut columns)?;
        Some(Self {
            field_ident,
            columns,
            group,
        })
    }

    /// One save expression per column, in column order. Every expression
    /// is `Option`-typed except the top-level kind (a `&str`).
    pub(super) fn save_exprs(
        &self,
        accessor: &TokenStream,
        reg: &TypeRegistry,
    ) -> Vec<TokenStream> {
        let mut out: Vec<Option<TokenStream>> = (0..self.columns.len()).map(|_| None).collect();
        save_group(&self.group, accessor, reg, &mut out);
        out.into_iter()
            .map(|e| e.expect("every payload column has a save expression"))
            .collect()
    }

    /// `(bindings, construct)`: the `let col_…: … = row.get(i)?;` lines for
    /// every column (row index = `first_row_idx + position`) and the
    /// expression that rebuilds the enum value from them.
    pub(super) fn load(
        &self,
        first_row_idx: usize,
        reg: &TypeRegistry,
    ) -> (Vec<TokenStream>, TokenStream) {
        let mut bindings = Vec::with_capacity(self.columns.len());
        for (pos, col) in self.columns.iter().enumerate() {
            let row_idx = first_row_idx + pos;
            let tmp = col_tmp(&col.name);
            let load_ty = load_col_type(self, pos, reg);
            bindings.push(quote! { let #tmp: #load_ty = row.get(#row_idx)?; });
        }
        let construct = construct_group(&self.group, self, reg);
        (bindings, construct)
    }
}

fn col_tmp(name: &str) -> Ident {
    format_ident!("col_{}", name)
}

fn classify_group(
    prefix: &str,
    ty: &Type,
    reg: &TypeRegistry,
    nested: bool,
    columns: &mut Vec<PayloadColumn>,
) -> Option<Group> {
    let ident = type_path_last_ident(ty)?;
    let enum_def = reg.get_enum(&ident)?;
    if enum_def.variants.is_empty()
        || enum_def
            .variants
            .iter()
            .all(|v| matches!(v.fields, Fields::Unit))
    {
        // Unit-only enums are plain TEXT columns (walker); not ours.
        return None;
    }
    let variant_names: Vec<String> = enum_def
        .variants
        .iter()
        .map(|v| v.ident.to_string())
        .collect();
    let kind_col = columns.len();
    columns.push(PayloadColumn {
        name: format!("{prefix}_kind"),
        sql_type: "TEXT",
        nullable: nested,
        check_variants: Some(variant_names),
    });
    let mut variants = Vec::with_capacity(enum_def.variants.len());
    for variant in &enum_def.variants {
        let vsnake = pascal_to_snake(&variant.ident.to_string());
        let mut slots = Vec::new();
        match &variant.fields {
            Fields::Unit => {}
            Fields::Named(named) => {
                for f in &named.named {
                    let field = f.ident.clone()?;
                    let field_prefix = format!("{prefix}_{vsnake}_{field}");
                    if let Some(group) = classify_group(&field_prefix, &f.ty, reg, true, columns) {
                        slots.push(Slot::Nested { field, group });
                        continue;
                    }
                    let spec = classify_type(&f.ty, reg)?;
                    let col = columns.len();
                    columns.push(PayloadColumn {
                        name: field_prefix,
                        sql_type: spec.sql_type,
                        nullable: true,
                        check_variants: spec.unit_enum_variants,
                    });
                    slots.push(Slot::Leaf {
                        field,
                        ty: Box::new(f.ty.clone()),
                        col,
                    });
                }
            }
            Fields::Unnamed(_) => return None,
        }
        variants.push(Variant {
            ident: variant.ident.clone(),
            slots,
        });
    }
    Some(Group {
        enum_ident: Ident::new(&ident, Span::call_site()),
        kind_col,
        nested,
        variants,
    })
}

/// The kind: a `String` at the top level, `Option<String>` nested; every
/// other column `Option<load type of the leaf>`.
fn load_col_type(field: &PayloadEnumField, pos: usize, reg: &TypeRegistry) -> TokenStream {
    fn find(group: &Group, pos: usize, reg: &TypeRegistry) -> Option<TokenStream> {
        if group.kind_col == pos {
            return Some(if group.nested {
                quote!(::std::option::Option<::std::string::String>)
            } else {
                quote!(::std::string::String)
            });
        }
        for variant in &group.variants {
            for slot in &variant.slots {
                match slot {
                    Slot::Leaf { ty, col, .. } if *col == pos => {
                        let inner = walk_type(&quote!(__unused__), ty, reg)
                            .expect("classifier validated payload leaf type")
                            .load_col_type;
                        return Some(quote!(::std::option::Option<#inner>));
                    }
                    Slot::Leaf { .. } => {}
                    Slot::Nested { group, .. } => {
                        if let Some(found) = find(group, pos, reg) {
                            return Some(found);
                        }
                    }
                }
            }
        }
        None
    }
    find(&field.group, pos, reg).expect("every payload column belongs to a group")
}

fn save_group(
    group: &Group,
    accessor: &TokenStream,
    reg: &TypeRegistry,
    out: &mut [Option<TokenStream>],
) {
    let enum_ident = &group.enum_ident;
    // The discriminator.
    let kind_arms: Vec<TokenStream> = group
        .variants
        .iter()
        .map(|v| {
            let vid = &v.ident;
            let name = vid.to_string();
            let pat = variant_pattern(enum_ident, v);
            if group.nested {
                quote!(#pat => ::std::option::Option::Some(#name))
            } else {
                quote!(#pat => #name)
            }
        })
        .collect();
    out[group.kind_col] = Some(quote!((match &#accessor { #(#kind_arms),* })));
    // Every variant field: Some(value) in its own variant, None elsewhere.
    for variant in &group.variants {
        let vid = &variant.ident;
        for slot in &variant.slots {
            match slot {
                Slot::Leaf { field, ty, col } => {
                    let leaf_accessor = quote!((*#field));
                    let save = walk_type(&leaf_accessor, ty, reg)
                        .expect("classifier validated payload leaf type")
                        .save_expr;
                    out[*col] = Some(quote! {
                        (match &#accessor {
                            #enum_ident::#vid { #field, .. } => ::std::option::Option::Some(#save),
                            _ => ::std::option::Option::None,
                        })
                    });
                }
                Slot::Nested {
                    field,
                    group: inner,
                } => {
                    // The nested group's expressions are Option-typed already;
                    // wrap them in the outer variant match.
                    let mut inner_out: Vec<Option<TokenStream>> =
                        (0..out.len()).map(|_| None).collect();
                    save_group(inner, &quote!((*#field)), reg, &mut inner_out);
                    for (idx, expr) in inner_out.into_iter().enumerate() {
                        if let Some(expr) = expr {
                            out[idx] = Some(quote! {
                                (match &#accessor {
                                    #enum_ident::#vid { #field, .. } => #expr,
                                    _ => ::std::option::Option::None,
                                })
                            });
                        }
                    }
                }
            }
        }
    }
}

fn variant_pattern(enum_ident: &Ident, variant: &Variant) -> TokenStream {
    let vid = &variant.ident;
    if variant.slots.is_empty() {
        quote!(#enum_ident::#vid)
    } else {
        quote!(#enum_ident::#vid { .. })
    }
}

fn construct_group(group: &Group, field: &PayloadEnumField, reg: &TypeRegistry) -> TokenStream {
    let enum_ident = &group.enum_ident;
    let enum_name = enum_ident.to_string();
    let kind_tmp = col_tmp(&field.columns[group.kind_col].name);
    let kind_name = field.columns[group.kind_col].name.clone();
    let arms: Vec<TokenStream> = group
        .variants
        .iter()
        .map(|variant| {
            let vid = &variant.ident;
            let name = vid.to_string();
            if variant.slots.is_empty() {
                return quote!(#name => #enum_ident::#vid);
            }
            let inits: Vec<TokenStream> = variant
                .slots
                .iter()
                .map(|slot| match slot {
                    Slot::Leaf { field: f, ty, col } => {
                        let tmp = col_tmp(&field.columns[*col].name);
                        let col_name = field.columns[*col].name.clone();
                        let code = walk_type(&quote!(__unused__), ty, reg)
                            .expect("classifier validated payload leaf type");
                        let present = format_ident!("__present");
                        let construct = code.construct_template.as_ref()(&present);
                        quote! {
                            #f: {
                                let #present = #tmp.ok_or_else(|| missing_payload_column(#col_name))?;
                                #construct
                            }
                        }
                    }
                    Slot::Nested { field: f, group: inner } => {
                        let inner_construct = construct_group(inner, field, reg);
                        quote! { #f: #inner_construct }
                    }
                })
                .collect();
            quote!(#name => #enum_ident::#vid { #(#inits),* })
        })
        .collect();
    let dispatch = quote! {
        match __kind.as_str() {
            #(#arms),* ,
            other => {
                return ::std::result::Result::Err(
                    ::rusqlite::Error::FromSqlConversionFailure(
                        0,
                        ::rusqlite::types::Type::Text,
                        ::std::boxed::Box::new(::std::io::Error::other(
                            ::std::format!("unknown {} variant '{}'", #enum_name, other)
                        )),
                    )
                );
            }
        }
    };
    if group.nested {
        quote! {{
            let __kind = #kind_tmp.ok_or_else(|| missing_payload_column(#kind_name))?;
            #dispatch
        }}
    } else {
        quote! {{
            let __kind = #kind_tmp;
            #dispatch
        }}
    }
}

/// The helper the generated load calls when a variant's column is NULL
/// although its kind names that variant — emitted once per impl block.
pub(super) fn missing_payload_column_helper() -> TokenStream {
    quote! {
        #[allow(dead_code)]
        fn missing_payload_column(column: &str) -> ::rusqlite::Error {
            ::rusqlite::Error::FromSqlConversionFailure(
                0,
                ::rusqlite::types::Type::Null,
                ::std::boxed::Box::new(::std::io::Error::other(
                    ::std::format!("payload column '{}' is NULL for its kind", column)
                )),
            )
        }
    }
}
