use crate::generating::try_new::{TryNewInfo, collect_try_new_signatures};
use crate::parsing::parse_types::ParsedTypes;
use proc_macro2::TokenStream;
use quote::quote;
use std::collections::HashSet;

/// Generate `#[frb_api(external)]` impl markers exposing constructors like `try_new` and `default`
/// so flutter_rust_bridge can call into external types defined in other crates.
pub(crate) fn generate_external_fn_markers(
    parsed_types: &ParsedTypes,
) -> (TokenStream, Vec<TryNewInfo>) {
    let base_path = &parsed_types.base_path;

    let public_idents: Vec<&syn::Ident> = parsed_types
        .pub_structs
        .iter()
        .map(|s| &s.ident)
        .chain(parsed_types.pub_enums.iter().map(|e| &e.ident))
        .collect();

    let try_new_signatures = collect_try_new_signatures(parsed_types);
    let default_idents = collect_default_idents(parsed_types);
    let mut try_new_infos = Vec::new();

    let impls: Vec<TokenStream> = public_idents
        .iter()
        .filter_map(|ident| {
            let ident_string = ident.to_string();
            let mut fns = Vec::new();

            if let Some((_vis, signature)) = try_new_signatures.get(&ident_string) {
                try_new_infos.push(TryNewInfo {
                    base_path: base_path.clone(),
                    ident: ident_string.clone(),
                    signature: signature.clone(),
                });
            }

            if default_idents.contains(&ident_string) {
                let default_sig: syn::Signature = syn::parse_quote! {
                    fn default() -> Self
                };
                fns.push(quote! {
                    #[flutter_rust_bridge::frb(external, sync)]
                    pub #default_sig {}
                });
            }

            if fns.is_empty() {
                None
            } else {
                Some(quote! {
                    #[flutter_rust_bridge::frb(external)]
                    impl #base_path::#ident {
                        #(#fns)*
                    }
                })
            }
        })
        .collect();

    (quote! { #(#impls)* }, try_new_infos)
}

fn collect_default_idents(parsed_types: &ParsedTypes) -> HashSet<String> {
    let mut defaults = HashSet::new();

    parsed_types
        .pub_structs
        .iter()
        .filter(|item| derives_default(&item.attrs))
        .for_each(|item| {
            defaults.insert(item.ident.to_string());
        });

    parsed_types
        .pub_enums
        .iter()
        .filter(|item| derives_default(&item.attrs))
        .for_each(|item| {
            defaults.insert(item.ident.to_string());
        });

    for item in parsed_types.ast.items.iter() {
        if let syn::Item::Impl(item_impl) = item
            && let Some((_, trait_path, _)) = &item_impl.trait_
            && trait_path.is_ident("Default")
            && let syn::Type::Path(type_path) = &*item_impl.self_ty
            && let Some(ident) = type_path.path.segments.last()
        {
            defaults.insert(ident.ident.to_string());
        }
    }

    defaults
}

fn derives_default(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| {
        if !attr.path().is_ident("derive") {
            return false;
        }

        let mut has_default = false;
        let _ = attr.parse_nested_meta(|nested| {
            if nested.path.is_ident("Default") {
                has_default = true;
            }
            Ok(())
        });
        has_default
    })
}
