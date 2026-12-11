//! Shared type walker + classifier used by every shape module.
//!
//! `classify_type` — decides the SQL column type (BLOB / TEXT / INTEGER)
//! for a Rust type; used by DDL emission.
//!
//! `walk_type` — emits the save/load codegen tokens for a Rust type,
//! recursing through `Option<T>`, newtypes (named or tuple), fixed arrays,
//! `Vec<u8>`, `Uuid`, unit-only enums. Registry-driven: adding a new
//! newtype to a persisted type graph requires zero generator changes.

use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote};
use syn::{
    Field, Fields, FieldsNamed, GenericArgument, Ident, ItemStruct, PathArguments, Type, TypePath,
};

use super::TypeRegistry;
use super::files::is_file_bytes;

// ----- Column spec / codegen --------------------------------------------

#[derive(Clone)]
pub(super) struct ColumnSpec {
    pub(super) sql_type: &'static str,
    pub(super) nullable: bool,
    /// For unit-only enums stored as TEXT: the variant names (in declaration
    /// order). When `Some`, the DDL formatter adds a
    /// `CHECK (<col> IN ('V1', …))` table-level constraint. `None`
    /// otherwise.
    pub(super) unit_enum_variants: Option<Vec<String>>,
}

/// Code generated for a single column by [`walk_type`]. `construct_from(col)`
/// renders the load-side expression that rebuilds the field value from a
/// variable whose name is supplied at call time.
pub(super) struct ColumnCodegen {
    pub(super) save_expr: TokenStream,
    pub(super) load_col_type: TokenStream,
    /// A closure-style builder so callers pick the col binding name.
    pub(super) construct_template: Box<dyn Fn(&Ident) -> TokenStream>,
}

impl ColumnCodegen {
    pub(super) fn construct_from(&self, col: &Ident) -> TokenStream {
        (self.construct_template)(col)
    }
}

// ----- walk_type --------------------------------------------------------

pub(super) fn walk_type(
    accessor: &TokenStream,
    ty: &Type,
    reg: &TypeRegistry,
) -> Option<ColumnCodegen> {
    // A value kept in a file (`FileBytes`): a TEXT column naming the file
    // by its key, NULL when absent – nullable by itself, so never inside an
    // `Option` (`None` and absent would be one NULL). The file is the
    // runtime's: its save writes it before the row.
    if is_file_bytes(ty) {
        return Some(ColumnCodegen {
            save_expr: quote!(#accessor.amboss_column()),
            load_col_type: quote!(::std::option::Option<::std::string::String>),
            construct_template: Box::new(
                |col: &Ident| quote!(::amboss_core::FileBytes::amboss_from_column(#col)?),
            ),
        });
    }
    // Option<T>: nullable wrapper.
    if let Some(inner_ty) = option_inner(ty) {
        if is_file_bytes(inner_ty) {
            return None;
        }
        let inner_binding = format_ident!("inner");
        // Recurse with accessor `(*inner)` — the explicit deref means leaf
        // walkers that emit `&#accessor` get `&(*inner)`, i.e. a reference
        // into the underlying value (lifetime tied to the outer map), not a
        // reference to the closure's local `inner` binding (which would be
        // E0515 "returns a reference to function parameter").
        let inner_accessor = quote!((*#inner_binding));
        let inner = walk_type(&inner_accessor, inner_ty, reg)?;
        let inner_save = inner.save_expr;
        let inner_col_type = inner.load_col_type;
        let inner_template = inner.construct_template;
        return Some(ColumnCodegen {
            save_expr: quote!(#accessor.as_ref().map(|#inner_binding| #inner_save)),
            load_col_type: quote!(::std::option::Option<#inner_col_type>),
            // A `match`, not `.map(closure)`: inner templates may contain
            // `?` or `return Err(…)` (unit-enum, Uuid, array), which must
            // propagate from the enclosing load fn — inside a closure they
            // would change the closure's return type instead.
            construct_template: Box::new(move |col: &Ident| {
                let inner_col = format_ident!("{}_inner", col);
                let inner_construct = inner_template(&inner_col);
                quote! {
                    match #col {
                        ::std::option::Option::Some(#inner_col) =>
                            ::std::option::Option::Some(#inner_construct),
                        ::std::option::Option::None => ::std::option::Option::None,
                    }
                }
            }),
        });
    }
    // Fixed-size array — treated as a raw BLOB.
    if let Type::Array(arr) = ty {
        let len = arr.len.clone();
        let len_for_template = len.clone();
        return Some(ColumnCodegen {
            save_expr: quote!(&#accessor[..]),
            load_col_type: quote!(::std::vec::Vec<u8>),
            construct_template: Box::new(move |col: &Ident| {
                let len = &len_for_template;
                quote! {{
                    let __bytes: [u8; #len] = #col.as_slice().try_into().map_err(|_| {
                        ::rusqlite::Error::FromSqlConversionFailure(
                            0,
                            ::rusqlite::types::Type::Blob,
                            ::std::boxed::Box::new(::std::io::Error::other(
                                ::std::format!(
                                    "expected {} bytes, got {}",
                                    #len,
                                    #col.len()
                                ),
                            )),
                        )
                    })?;
                    __bytes
                }}
            }),
        });
    }
    let ident = type_path_last_ident(ty)?;
    if ident == "String" {
        return Some(ColumnCodegen {
            save_expr: quote!(&#accessor),
            load_col_type: quote!(::std::string::String),
            construct_template: Box::new(|col: &Ident| quote!(#col)),
        });
    }
    if matches!(
        ident.as_str(),
        "i8" | "i16" | "i32" | "i64" | "isize" | "bool"
    ) {
        let ty_ident = Ident::new(&ident, Span::call_site());
        return Some(ColumnCodegen {
            save_expr: quote!(&#accessor),
            load_col_type: quote!(#ty_ident),
            construct_template: Box::new(|col: &Ident| quote!(#col)),
        });
    }
    // Unsigned primitives: bitcast through i64 so values with the top bit
    // set (e.g. a `u64` phash) preserve their bit pattern. SQLite INTEGER
    // is signed 64-bit; rusqlite's `ToSql for u64` errors on values
    // exceeding `i64::MAX`, which would bite silently otherwise.
    if matches!(ident.as_str(), "u8" | "u16" | "u32" | "u64" | "usize") {
        let ty_ident = Ident::new(&ident, Span::call_site());
        return Some(ColumnCodegen {
            save_expr: quote!((#accessor as i64)),
            load_col_type: quote!(i64),
            construct_template: Box::new(move |col: &Ident| quote!(#col as #ty_ident)),
        });
    }
    // `Vec<u8>` → BLOB. Only Vec<u8> — other `Vec<T>` fall through to None
    // so the classifier rejects them.
    if ident == "Vec" && vec_u8_check(ty) {
        return Some(ColumnCodegen {
            save_expr: quote!(#accessor.clone()),
            load_col_type: quote!(::std::vec::Vec<u8>),
            construct_template: Box::new(|col: &Ident| quote!(#col)),
        });
    }
    // `uuid::Uuid` → BLOB(16) via `.as_bytes()` / `Uuid::from_slice`.
    if ident == "Uuid" {
        return Some(ColumnCodegen {
            save_expr: quote!(#accessor.as_bytes().to_vec()),
            load_col_type: quote!(::std::vec::Vec<u8>),
            construct_template: Box::new(move |col: &Ident| {
                quote! {{
                    ::uuid::Uuid::from_slice(&#col).map_err(|error| {
                        ::rusqlite::Error::FromSqlConversionFailure(
                            0,
                            ::rusqlite::types::Type::Blob,
                            ::std::boxed::Box::new(::std::io::Error::other(
                                ::std::format!("invalid UUID bytes: {}", error),
                            )),
                        )
                    })?
                }}
            }),
        });
    }
    // Unit-only enum → TEXT. Save/load match on the variant name; the caller
    // adds a table-level CHECK (see classify_type / format helpers).
    if let Some(variants) = unit_only_enum_variants(ty, reg) {
        let enum_ident = Ident::new(&ident, Span::call_site());
        let enum_name_lit = ident.clone();
        let save_enum_ident = enum_ident.clone();
        let save_arms: Vec<TokenStream> = variants
            .iter()
            .map(|name| {
                let vid = Ident::new(name, Span::call_site());
                quote!(#save_enum_ident::#vid => #name)
            })
            .collect();
        let load_arms: Vec<TokenStream> = variants
            .iter()
            .map(|name| {
                let vid = Ident::new(name, Span::call_site());
                quote!(#name => #enum_ident::#vid)
            })
            .collect();
        return Some(ColumnCodegen {
            save_expr: quote! {
                (match &#accessor {
                    #(#save_arms),*
                })
            },
            load_col_type: quote!(::std::string::String),
            construct_template: Box::new(move |col: &Ident| {
                quote! {{
                    match #col.as_str() {
                        #(#load_arms),* ,
                        other => {
                            return ::std::result::Result::Err(
                                ::rusqlite::Error::FromSqlConversionFailure(
                                    0,
                                    ::rusqlite::types::Type::Text,
                                    ::std::boxed::Box::new(::std::io::Error::other(
                                        ::std::format!(
                                            "unknown {} variant '{}'",
                                            #enum_name_lit,
                                            other,
                                        )
                                    )),
                                )
                            );
                        }
                    }
                }}
            }),
        });
    }
    // Newtype struct: single field (named OR unnamed), unwrap to inner.
    if let Some(s) = reg.get_struct(&ident) {
        let struct_ident = Ident::new(&ident, Span::call_site());
        let with_handout = crate::is_stored_with_handout(&ident, reg);
        match &s.fields {
            Fields::Named(n) if n.named.len() == 1 => {
                let f = n.named.first().unwrap();
                let field_ident = f.ident.clone()?;
                let inner_accessor = field_of(accessor, &ident, &field_ident, reg);
                let inner = walk_type(&inner_accessor, &f.ty, reg)?;
                let inner_template = inner.construct_template;
                return Some(ColumnCodegen {
                    save_expr: inner.save_expr,
                    load_col_type: inner.load_col_type,
                    construct_template: Box::new(move |col: &Ident| {
                        let inner_construct = inner_template(col);
                        if with_handout {
                            quote!(#struct_ident::amboss_build(#inner_construct))
                        } else {
                            quote!(#struct_ident { #field_ident: #inner_construct })
                        }
                    }),
                });
            }
            Fields::Unnamed(u) if u.unnamed.len() == 1 => {
                let f = u.unnamed.first().unwrap();
                let inner_accessor = field_of(accessor, &ident, &syn::Index::from(0), reg);
                let inner = walk_type(&inner_accessor, &f.ty, reg)?;
                let inner_template = inner.construct_template;
                return Some(ColumnCodegen {
                    save_expr: inner.save_expr,
                    load_col_type: inner.load_col_type,
                    construct_template: Box::new(move |col: &Ident| {
                        let inner_construct = inner_template(col);
                        if with_handout {
                            quote!(#struct_ident::amboss_build(#inner_construct))
                        } else {
                            quote!(#struct_ident(#inner_construct))
                        }
                    }),
                });
            }
            _ => {}
        }
    }
    None
}

// ----- the stored types' and the model's fields --------------------------
//
// The generated code lies outside the modules of the model and of what it
// stores: a struct marked `validated` is read and built through what the
// attribute hands out (its fields may be private), any other struct by its
// fields, as before.

/// The field `field` of `base`, a value of the struct `owner`, as a
/// place: through the handout where `owner` has one.
pub(super) fn field_of(
    base: &TokenStream,
    owner: &str,
    field: &impl quote::ToTokens,
    reg: &TypeRegistry,
) -> TokenStream {
    if crate::is_stored_with_handout(owner, reg) {
        quote!((*#base.amboss_fields().#field))
    } else {
        quote!(#base.#field)
    }
}

/// [`field_of`], to change it.
pub(super) fn field_of_mut(
    base: &TokenStream,
    owner: &str,
    field: &impl quote::ToTokens,
    reg: &TypeRegistry,
) -> TokenStream {
    if crate::is_stored_with_handout(owner, reg) {
        quote!((*#base.amboss_fields_mut().#field))
    } else {
        quote!(#base.#field)
    }
}

/// The struct `owner` built of `inits` (a value per field, any order):
/// through its build, the values in the fields' order, where it has one;
/// as a struct literal otherwise.
pub(super) fn build_of(
    owner: &Ident,
    inits: Vec<(Ident, TokenStream)>,
    reg: &TypeRegistry,
) -> TokenStream {
    let name = owner.to_string();
    if !crate::is_stored_with_handout(&name, reg) {
        let (fields, values): (Vec<Ident>, Vec<TokenStream>) = inits.into_iter().unzip();
        return quote!(#owner { #(#fields: #values),* });
    }
    let declared = reg
        .get_struct(&name)
        .and_then(named_fields)
        .expect("a stored type with a handout and named fields");
    let mut inits = inits;
    let values: Vec<TokenStream> = declared
        .named
        .iter()
        .filter_map(|field| field.ident.as_ref())
        .map(|field| {
            let at = inits
                .iter()
                .position(|(name, _)| name == field)
                .expect("a value for every field of the stored type");
            inits.swap_remove(at).1
        })
        .collect();
    quote!(#owner::amboss_build(#(#values),*))
}

/// The model's field `field`, read in its `sql_save` (`self`): through
/// the handout, behind the key.
pub(super) fn model_field(field: &Ident) -> TokenStream {
    quote!((*self.amboss_fields(FieldKey { _sealed: () }).#field))
}

/// The model built at the load: its `Default`, the persisted fields set
/// to what was loaded (`inits`), the ephemeral ones (`skipped`) to their
/// `Default`, through the handout behind the key.
pub(super) fn build_model(
    model: &Ident,
    inits: &[(Ident, TokenStream)],
    skipped: &[Ident],
) -> TokenStream {
    let (fields, values): (Vec<&Ident>, Vec<&TokenStream>) =
        inits.iter().map(|(field, value)| (field, value)).unzip();
    quote! {{
        let mut __model = <#model as ::std::default::Default>::default();
        {
            let __fields = __model.amboss_fields_mut(FieldKey { _sealed: () });
            #(*__fields.#fields = #values;)*
            #(*__fields.#skipped = ::std::default::Default::default();)*
        }
        __model
    }}
}

// ----- child-set element columns (shared by hashmap_of_struct + singleton)

/// One column of a `HashSet<T>` child table.
pub(super) struct ChildElementColumn {
    pub(super) name: String,
    pub(super) sql_type: &'static str,
    pub(super) rust_type: Type,
    /// If the element is a multi-field struct, this is the field ident on
    /// the element whose value the column carries. `None` for leaf /
    /// newtype / fixed-array elements.
    pub(super) inner_field: Option<Ident>,
}

/// Element of a `HashSet<T>` → columns. Multi-field structs flatten; leaves
/// collapse to a single column named after the element type.
pub(super) fn classify_child_element_columns(
    element_ty: &Type,
    reg: &TypeRegistry,
) -> Option<Vec<ChildElementColumn>> {
    if let Some(ident) = type_path_last_ident(element_ty)
        && let Some(s) = reg.get_struct(&ident)
        && let Fields::Named(n) = &s.fields
        && n.named.len() > 1
    {
        let mut cols = Vec::with_capacity(n.named.len());
        for inner in &n.named {
            let inner_ident = inner.ident.clone()?;
            let spec = classify_type(&inner.ty, reg)?;
            cols.push(ChildElementColumn {
                name: inner_ident.to_string(),
                sql_type: spec.sql_type,
                rust_type: inner.ty.clone(),
                inner_field: Some(inner_ident),
            });
        }
        return Some(cols);
    }
    let spec = classify_type(element_ty, reg)?;
    let col_name = type_path_last_ident(element_ty)
        .map(|s| pascal_to_snake(&s))
        .unwrap_or_else(|| "value".to_string());
    Some(vec![ChildElementColumn {
        name: col_name,
        sql_type: spec.sql_type,
        rust_type: element_ty.clone(),
        inner_field: None,
    }])
}

// ----- classify_type ----------------------------------------------------

pub(super) fn classify_type(ty: &Type, reg: &TypeRegistry) -> Option<ColumnSpec> {
    // A value kept in a file: the TEXT column naming it, NULL when absent.
    if is_file_bytes(ty) {
        return Some(ColumnSpec {
            sql_type: "TEXT",
            nullable: true,
            unit_enum_variants: None,
        });
    }
    if let Some(inner) = option_inner(ty) {
        if is_file_bytes(inner) {
            return None;
        }
        let mut c = classify_type(inner, reg)?;
        c.nullable = true;
        return Some(c);
    }
    if let Type::Array(_) = ty {
        return Some(ColumnSpec {
            sql_type: "BLOB",
            nullable: false,
            unit_enum_variants: None,
        });
    }
    let ident = type_path_last_ident(ty)?;
    if ident == "String" {
        return Some(ColumnSpec {
            sql_type: "TEXT",
            nullable: false,
            unit_enum_variants: None,
        });
    }
    if matches!(
        ident.as_str(),
        "i8" | "i16" | "i32" | "i64" | "u8" | "u16" | "u32" | "u64" | "isize" | "usize" | "bool"
    ) {
        return Some(ColumnSpec {
            sql_type: "INTEGER",
            nullable: false,
            unit_enum_variants: None,
        });
    }
    // `uuid::Uuid` — external crate, BLOB(16).
    if ident == "Uuid" {
        return Some(ColumnSpec {
            sql_type: "BLOB",
            nullable: false,
            unit_enum_variants: None,
        });
    }
    // `Vec<u8>` — raw bytes, BLOB.
    if ident == "Vec" && vec_u8_check(ty) {
        return Some(ColumnSpec {
            sql_type: "BLOB",
            nullable: false,
            unit_enum_variants: None,
        });
    }
    // Unit-only enum → TEXT + table-level CHECK.
    if let Some(variants) = unit_only_enum_variants(ty, reg) {
        return Some(ColumnSpec {
            sql_type: "TEXT",
            nullable: false,
            unit_enum_variants: Some(variants),
        });
    }
    // Newtype: unwrap (named or tuple single-field).
    if let Some(s) = reg.get_struct(&ident) {
        match &s.fields {
            Fields::Named(n) if n.named.len() == 1 => {
                return classify_type(&n.named.first().unwrap().ty, reg);
            }
            Fields::Unnamed(u) if u.unnamed.len() == 1 => {
                return classify_type(&u.unnamed.first().unwrap().ty, reg);
            }
            _ => {}
        }
    }
    None
}

// ----- type inspection helpers ------------------------------------------

/// Whether a column of `ty` may be NULL by itself, without its variant
/// leaving it out: an `Option`, or a value kept in a file (NULL: absent).
pub(super) fn is_nullable_leaf(ty: &Type) -> bool {
    option_inner(ty).is_some() || is_file_bytes(ty)
}

pub(super) fn named_fields(s: &ItemStruct) -> Option<&FieldsNamed> {
    if let Fields::Named(n) = &s.fields {
        Some(n)
    } else {
        None
    }
}

/// A domain model's fields split by their marker: the `#[persist]` ones
/// (declaration order) are what a shape persists; the others are
/// `#[ephemeral]` — never written, `Default::default()` on load — wherever
/// they sit in the struct (the derive `Model` refuses a field without
/// a marker, [`crate::model_derive`]). `None` when a field is unnamed.
pub(super) fn split_persisted(named: &FieldsNamed) -> Option<(Vec<&Field>, Vec<Ident>)> {
    let (persisted, ephemeral): (Vec<&Field>, Vec<&Field>) =
        named.named.iter().partition(|f| is_persisted(f));
    let ephemeral_idents = ephemeral
        .into_iter()
        .map(|f| f.ident.clone())
        .collect::<Option<Vec<_>>>()?;
    Some((persisted, ephemeral_idents))
}

pub(crate) fn is_persisted(field: &Field) -> bool {
    field.attrs.iter().any(|a| a.path().is_ident("persist"))
}

pub(crate) fn is_ephemeral(field: &Field) -> bool {
    field.attrs.iter().any(|a| a.path().is_ident("ephemeral"))
}

/// Return Some(variant_names) when `ty` resolves to an enum whose variants
/// are all `Fields::Unit`. Variant names in declaration order.
pub(super) fn unit_only_enum_variants(ty: &Type, reg: &TypeRegistry) -> Option<Vec<String>> {
    let ident = type_path_last_ident(ty)?;
    let enum_def = reg.get_enum(&ident)?;
    if enum_def.variants.is_empty() {
        return None;
    }
    if !enum_def
        .variants
        .iter()
        .all(|v| matches!(v.fields, Fields::Unit))
    {
        return None;
    }
    Some(
        enum_def
            .variants
            .iter()
            .map(|v| v.ident.to_string())
            .collect(),
    )
}

pub(super) fn type_path_last_ident(ty: &Type) -> Option<String> {
    if let Type::Path(TypePath { path, .. }) = ty {
        return path.segments.last().map(|s| s.ident.to_string());
    }
    None
}

pub(super) fn option_inner(ty: &Type) -> Option<&Type> {
    if let Type::Path(TypePath { path, .. }) = ty
        && let Some(seg) = path.segments.last()
        && seg.ident == "Option"
        && let PathArguments::AngleBracketed(args) = &seg.arguments
    {
        for arg in &args.args {
            if let GenericArgument::Type(t) = arg {
                return Some(t);
            }
        }
    }
    None
}

/// Extract (K, V) from `HashMap<K, V>`; returns None if not a HashMap.
pub(super) fn hashmap_kv(ty: &Type) -> Option<(&Type, &Type)> {
    if let Type::Path(TypePath { path, .. }) = ty {
        let seg = path.segments.last()?;
        if seg.ident != "HashMap" {
            return None;
        }
        if let PathArguments::AngleBracketed(args) = &seg.arguments {
            let mut types = args.args.iter().filter_map(|a| match a {
                GenericArgument::Type(t) => Some(t),
                _ => None,
            });
            let k = types.next()?;
            let v = types.next()?;
            return Some((k, v));
        }
    }
    None
}

/// Extract T from `HashSet<T>`.
pub(super) fn hashset_inner(ty: &Type) -> Option<&Type> {
    if let Type::Path(TypePath { path, .. }) = ty {
        let seg = path.segments.last()?;
        if seg.ident != "HashSet" {
            return None;
        }
        if let PathArguments::AngleBracketed(args) = &seg.arguments {
            for a in &args.args {
                if let GenericArgument::Type(t) = a {
                    return Some(t);
                }
            }
        }
    }
    None
}

/// True when `ty` is `Vec<u8>` specifically (not `Vec<T>` for other T).
fn vec_u8_check(ty: &Type) -> bool {
    if let Type::Path(TypePath { path, .. }) = ty
        && let Some(seg) = path.segments.last()
        && seg.ident == "Vec"
        && let PathArguments::AngleBracketed(args) = &seg.arguments
    {
        for arg in &args.args {
            if let GenericArgument::Type(Type::Path(inner)) = arg
                && let Some(inner_seg) = inner.path.segments.last()
            {
                return inner_seg.ident == "u8";
            }
        }
    }
    false
}

// ----- small string helpers ---------------------------------------------

pub(super) fn strip_model_suffix(s: &str) -> &str {
    s.strip_suffix("Model").unwrap_or(s)
}

pub(super) fn pascal_to_snake(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    for (i, c) in s.chars().enumerate() {
        if c.is_uppercase() {
            if i > 0 {
                out.push('_');
            }
            for lc in c.to_lowercase() {
                out.push(lc);
            }
        } else {
            out.push(c);
        }
    }
    out
}

pub(super) fn pad_right(s: &str, width: usize) -> String {
    format!("{s:<width$}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pascal_to_snake_roundtrip() {
        assert_eq!(pascal_to_snake("TodoLists"), "todo_lists");
        assert_eq!(pascal_to_snake("ListFile"), "list_file");
        assert_eq!(pascal_to_snake("A"), "a");
    }
}
