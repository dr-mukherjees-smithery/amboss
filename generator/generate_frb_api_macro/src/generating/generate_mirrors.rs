use proc_macro2::{Span, TokenStream};
use quote::format_ident;
use quote::quote;
use syn::{Field, LitStr, parse_quote};

use generate_core_api_macro::withheld::WITHHELD;
use parse_rust_file_macro::parsing::scan_crate::is_marked;

use crate::generating::dart_name::dart_name;
use crate::parsing::parse_types::ParsedTypes;
use std::collections::HashMap;

/// generates frb mirrors for the given structs
/// and comments which have not been converted
pub(crate) fn generate_mirrors(
    parsed_types: &ParsedTypes,
    try_new_wrappers: &HashMap<String, String>,
) -> TokenStream {
    let base_path = &parsed_types.base_path;

    // make doc strings for the comment-like lines
    let path_doc = LitStr::new(
        &format!(
            "types from {}",
            base_path
                .segments
                .iter()
                .map(|seg| seg.ident.to_string())
                .collect::<Vec<_>>()
                .join("::")
        ),
        Span::call_site(),
    );
    let private_doc = if parsed_types.private_structs.is_empty() {
        Vec::new()
    } else {
        vec![LitStr::new(
            &format!(
                "these structs are ignored as they are not pub: {}",
                parsed_types
                    .private_structs
                    .iter()
                    .map(|s| s.ident.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Span::call_site(),
        )]
    };
    let private_enum_doc = if parsed_types.private_enums.is_empty() {
        Vec::new()
    } else {
        vec![LitStr::new(
            &format!(
                "these enums are ignored as they are not pub: {}",
                parsed_types
                    .private_enums
                    .iter()
                    .map(|e| e.ident.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Span::call_site(),
        )]
    };
    let not_all_doc = if parsed_types.not_all_fields_pub_structs.is_empty() {
        Vec::new()
    } else {
        vec![LitStr::new(
            &format!(
                "these structs are ignored, as they are pub, but not all fields are pub: {}",
                parsed_types
                    .not_all_fields_pub_structs
                    .iter()
                    .map(|s| s.ident.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Span::call_site(),
        )]
    };

    let pub_struct_idents = parsed_types.pub_structs.iter().map(|s| &s.ident);
    let pub_enum_idents = parsed_types.pub_enums.iter().map(|e| &e.ident);
    let mirrored_pub_structs = parsed_types.pub_structs.iter().map(|s| {
        let s_ident = s.ident.clone();
        let mut mirrored = s.clone();
        without_persistence(&mut mirrored);
        without_withheld(&mut mirrored.attrs);
        mirrored
            .attrs
            .push(parse_quote!(#[frb_api(mirror(#s_ident), unignore)]));

        // If the struct has any fixed-size array fields (e.g. `[u8; 33]`),
        // FRB-generated `==`/`hashCode` would fall back to identity equality
        // because the Dart wrappers for fixed-size arrays
        // (`NonGrowableListView<int>`) inherit `Object.==`. Suppress the
        // auto-generated equality and inject value-equality overrides that
        // use `package:collection`'s `ListEquality`.
        let array_eq_dart_code = generate_array_field_equality_dart_code(s);
        let try_new_wrapper = try_new_wrappers.get(&type_key(base_path, &s_ident.to_string()));

        if array_eq_dart_code.is_some() {
            mirrored.attrs.push(parse_quote!(#[frb_api(non_hash)]));
            mirrored.attrs.push(parse_quote!(#[frb_api(non_eq)]));
        }

        let combined_dart_code = match (try_new_wrapper, array_eq_dart_code) {
            (Some(try_new), Some(eq_code)) => Some(format!("{eq_code}\n{try_new}")),
            (Some(try_new), None) => Some(try_new.clone()),
            (None, Some(eq_code)) => Some(eq_code),
            (None, None) => None,
        };

        if let Some(dart_code) = combined_dart_code {
            mirrored
                .attrs
                .push(parse_quote!(#[frb_api(dart_code = #dart_code)]));
        }

        mirrored.ident = format_ident!("{}Mirror", s_ident);
        mirrored
    });
    let mirrored_pub_enums = parsed_types.pub_enums.iter().map(|e| {
        let e_ident = e.ident.clone();
        let mut mirrored = e.clone();
        without_withheld(&mut mirrored.attrs);
        mirrored
            .attrs
            .push(parse_quote!(#[frb_api(mirror(#e_ident), unignore)]));
        if let Some(wrapper) = try_new_wrappers.get(&type_key(base_path, &e_ident.to_string())) {
            mirrored
                .attrs
                .push(parse_quote!(#[frb_api(dart_code = #wrapper)]));
        }
        mirrored.ident = format_ident!("{}Mirror", e_ident);
        mirrored
    });
    quote! {
        #[doc = #path_doc]
        #( #[doc = #not_all_doc] )*
        #( #[doc = #private_doc] )*
        #( #[doc = #private_enum_doc] )*
        // use #base_path::*;
        #(pub use #base_path::#pub_struct_idents;)*
        #(pub use #base_path::#pub_enum_idents;)*
        #( #mirrored_pub_structs )*
        #( #mirrored_pub_enums )*
    }
}

/// A mirror is FRB's copy of a type's shape: it does not derive `Model`
/// – whose handout names the app's `DomainModel`, which the bridge's
/// module does not hold – nor carry `#[amboss::validated]`, nor the
/// derive's field markers.
fn without_persistence(mirrored: &mut syn::ItemStruct) {
    let is_persisted = |path: &syn::Path| path.segments.last().is_some_and(|s| s.ident == "Model");
    let is_validated = |attr: &syn::Attribute| {
        attr.path()
            .segments
            .last()
            .is_some_and(|s| s.ident == "validated")
    };
    mirrored.attrs.retain(|attr| !is_validated(attr));
    mirrored.attrs.retain_mut(|attr| {
        if !attr.path().is_ident("derive") {
            return true;
        }
        let Ok(derives) = attr.parse_args_with(
            syn::punctuated::Punctuated::<syn::Path, syn::Token![,]>::parse_terminated,
        ) else {
            return true;
        };
        if !derives.iter().any(is_persisted) {
            return true;
        }
        let kept: Vec<&syn::Path> = derives.iter().filter(|path| !is_persisted(path)).collect();
        *attr = parse_quote!(#[derive(#(#kept),*)]);
        !kept.is_empty()
    });
    let is_marker = |attr: &syn::Attribute| {
        attr.path()
            .segments
            .last()
            .is_some_and(|s| s.ident == "persist" || s.ident == "ephemeral")
    };
    mirrored
        .fields
        .iter_mut()
        .for_each(|field| field.attrs.retain(|attr| !is_marker(attr)));
}

/// Nor does a mirror carry `#[amboss::withheld]`: it would write a `Debug`
/// for the mirror, in a crate that need not name the generator.
fn without_withheld(attrs: &mut Vec<syn::Attribute>) {
    attrs.retain(|attr| !is_marked(std::slice::from_ref(attr), WITHHELD));
}

fn type_key(base_path: &syn::Path, ident: &str) -> String {
    let base = quote!(#base_path).to_string().replace(' ', "");
    format!("{base}::{ident}")
}

/// This is a Workaround for https://github.com/fzyzcjy/flutter_rust_bridge/issues/3055 .
/// If `s` has at least one named field whose Rust type is a fixed-size array
/// (`[T; N]`), returns a Dart `dart_code` fragment that overrides `==` and
/// `hashCode` so the generated class compares those array fields by value
/// using `package:collection`'s `ListEquality`. Returns `None` if the struct
/// has no array fields and therefore needs no override.
///
/// The returned fragment is intended to be combined with `#[frb(non_hash)]`
/// and `#[frb(non_eq)]` on the same mirror so that FRB does not also emit its
/// default identity-based equality.
///
/// Containment cascades naturally: a struct that holds another struct (e.g.
/// `ItemId { origin: Fingerprint, .. }`) is fixed automatically as
/// long as the leaf struct (`Fingerprint`) has correct equality, because
/// FRB's auto-generated parent `==` already calls `field == other.field`.
/// Only the array-bearing leaves need an override here.
fn generate_array_field_equality_dart_code(s: &syn::ItemStruct) -> Option<String> {
    let array_fields: Vec<&Field> = s
        .fields
        .iter()
        .filter(|f| matches!(&f.ty, syn::Type::Array(_)))
        .collect();

    if array_fields.is_empty() {
        return None;
    }

    let class_name = s.ident.to_string();

    // Build the comparator and hash fragments per field. Array fields use
    // `ListEquality`; everything else uses ordinary `==` / `hashCode`.
    let field_dart_name = |(index, f): (usize, &Field)| -> String {
        // A tuple struct's positions become `field0`, `field1`, … in the
        // Dart class.
        match &f.ident {
            Some(ident) => dart_name(&ident.to_string()),
            None => format!("field{index}"),
        }
    };

    let element_dart_type = |f: &Field| -> String {
        let syn::Type::Array(arr) = &f.ty else {
            return "Object?".to_string();
        };
        crate::generating::try_new::rust_type_to_dart(&arr.elem)
    };

    let eq_clauses: Vec<String> = s
        .fields
        .iter()
        .enumerate()
        .map(|(index, f)| {
            let name = field_dart_name((index, f));
            if matches!(&f.ty, syn::Type::Array(_)) {
                let elem = element_dart_type(f);
                format!(
                    "                && const ListEquality<{elem}>().equals({name}, other.{name})"
                )
            } else {
                format!("                && {name} == other.{name}")
            }
        })
        .collect();

    let hash_clauses: Vec<String> = s
        .fields
        .iter()
        .enumerate()
        .map(|(index, f)| {
            let name = field_dart_name((index, f));
            if matches!(&f.ty, syn::Type::Array(_)) {
                let elem = element_dart_type(f);
                format!("const ListEquality<{elem}>().hash({name})")
            } else {
                format!("{name}.hashCode")
            }
        })
        .collect();

    let eq_body = eq_clauses.join("\n");
    let hash_body = if hash_clauses.is_empty() {
        "0".to_string()
    } else {
        hash_clauses.join(" ^ ")
    };

    // Leading import is hoisted into the file header by FRB's `parse_dart_code`.
    Some(format!(
        "
import 'package:collection/collection.dart';

  @override
  int get hashCode => {hash_body};

  @override
  bool operator ==(Object other) =>
      identical(this, other) ||
      other is {class_name} &&
          runtimeType == other.runtimeType
{eq_body};
"
    ))
}

#[cfg(test)]
mod tests {
    use parse_rust_file_macro::parsing::read_rust_files::{ParsedFile, SourceCodeString};

    use super::*;
    use crate::parsing::parse_types::parse_types;
    use syn::parse_quote;

    // Scenario: a struct and an enum marked `#[amboss::withheld]` are
    // mirrored without the mark – it would write a `Debug` for the mirror,
    // and the bridge's crate need not name the generator –, every other
    // attribute kept.
    #[test]
    fn a_mirror_carries_no_withheld_mark() {
        let parsed = parse_types(&[ParsedFile {
            base_path: parse_quote!(crate::domain),
            source_code: SourceCodeString(
                "#[amboss::withheld]
                 #[derive(Clone, PartialEq)]
                 pub struct SealedRoot(pub Vec<u8>);
                 #[amboss_generator::withheld]
                 #[derive(Clone)]
                 pub enum Access { Open, Word { word: String } }"
                    .to_string(),
            ),
        }]);
        let mirrors = generate_mirrors(&parsed[0], &HashMap::new());

        let file: syn::File = syn::parse2(mirrors).expect("the mirrors are items");
        let attrs: Vec<(String, Vec<String>)> = file
            .items
            .iter()
            .filter_map(|item| match item {
                syn::Item::Struct(item) => Some((&item.ident, &item.attrs)),
                syn::Item::Enum(item) => Some((&item.ident, &item.attrs)),
                _ => None,
            })
            .map(|(ident, attrs)| {
                let attrs = attrs
                    .iter()
                    .map(|attr| quote!(#attr).to_string().replace(' ', ""))
                    .collect();
                (ident.to_string(), attrs)
            })
            .collect();
        let mirror = |name: &str, of: &str, derive: &str| {
            let attrs = vec![
                derive.to_string(),
                format!("#[frb_api(mirror({of}),unignore)]"),
            ];
            (name.to_string(), attrs)
        };
        assert_eq!(
            attrs,
            [
                mirror(
                    "SealedRootMirror",
                    "SealedRoot",
                    "#[derive(Clone,PartialEq)]"
                ),
                mirror("AccessMirror", "Access", "#[derive(Clone)]"),
            ]
        );
    }

    #[test]
    fn array_field_struct_emits_list_equality_override() {
        let s: syn::ItemStruct = parse_quote! {
            pub struct PublicKey {
                pub bytes: [u8; 33],
            }
        };

        let dart = generate_array_field_equality_dart_code(&s)
            .expect("array-bearing struct should produce dart_code");

        assert!(
            dart.contains("import 'package:collection/collection.dart';"),
            "expected ListEquality import:\n{dart}"
        );
        assert!(
            dart.contains("const ListEquality<int>().equals(bytes, other.bytes)"),
            "expected ListEquality.equals call for byte array:\n{dart}"
        );
        assert!(
            dart.contains("const ListEquality<int>().hash(bytes)"),
            "expected ListEquality.hash call for byte array:\n{dart}"
        );
        assert!(
            dart.contains("other is PublicKey"),
            "expected runtimeType check against class name:\n{dart}"
        );
    }

    #[test]
    fn tuple_struct_array_field_uses_positional_dart_name() {
        let s: syn::ItemStruct = parse_quote! {
            pub struct FingerprintDigest(pub [u8; 10]);
        };

        let dart = generate_array_field_equality_dart_code(&s)
            .expect("array-bearing tuple struct should produce dart_code");

        assert!(
            dart.contains("const ListEquality<int>().equals(field0, other.field0)"),
            "expected FRB's positional field name:\n{dart}"
        );
        assert!(
            dart.contains("const ListEquality<int>().hash(field0)"),
            "expected FRB's positional field name in hashCode:\n{dart}"
        );
    }

    #[test]
    fn mixed_field_struct_uses_normal_equality_for_non_array_fields() {
        let s: syn::ItemStruct = parse_quote! {
            pub struct Mixed {
                pub bytes: [u8; 4],
                pub label: String,
            }
        };

        let dart = generate_array_field_equality_dart_code(&s)
            .expect("array-bearing struct should produce dart_code");

        assert!(
            dart.contains("&& const ListEquality<int>().equals(bytes, other.bytes)"),
            "array field should use ListEquality.equals:\n{dart}"
        );
        assert!(
            dart.contains("&& label == other.label"),
            "non-array field should use plain ==:\n{dart}"
        );
        assert!(
            dart.contains("const ListEquality<int>().hash(bytes) ^ label.hashCode"),
            "hash should xor ListEquality.hash with field hashCode:\n{dart}"
        );
    }

    #[test]
    fn snake_case_field_names_are_camel_cased_in_dart_output() {
        let s: syn::ItemStruct = parse_quote! {
            pub struct SnakeFields {
                pub raw_bytes: [u8; 8],
                pub display_name: String,
            }
        };

        let dart = generate_array_field_equality_dart_code(&s)
            .expect("array-bearing struct should produce dart_code");

        assert!(
            dart.contains("rawBytes"),
            "snake_case array field should appear as rawBytes:\n{dart}"
        );
        assert!(
            dart.contains("displayName"),
            "snake_case scalar field should appear as displayName:\n{dart}"
        );
        assert!(
            !dart.contains("raw_bytes") && !dart.contains("display_name"),
            "no snake_case identifiers should leak into Dart output:\n{dart}"
        );
    }

    #[test]
    fn struct_without_array_fields_returns_none() {
        let s: syn::ItemStruct = parse_quote! {
            pub struct PlatformId {
                pub id: String,
            }
        };

        assert!(
            generate_array_field_equality_dart_code(&s).is_none(),
            "structs without array fields should not get an override"
        );
    }

    #[test]
    fn struct_with_nested_struct_field_returns_none() {
        // ItemId contains ListKey (which has a byte array), but
        // ItemId itself has no direct array field. The cascade through
        // FRB's auto-generated parent equality handles this case, so the
        // macro should only override the leaf.
        let s: syn::ItemStruct = parse_quote! {
            pub struct ItemId {
                pub list: ListKey,
                pub number: u32,
            }
        };

        assert!(
            generate_array_field_equality_dart_code(&s).is_none(),
            "non-leaf structs should rely on FRB's auto-generated cascade"
        );
    }
}
