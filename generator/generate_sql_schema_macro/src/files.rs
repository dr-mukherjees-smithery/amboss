//! The values a model keeps in files ([`FILE_BYTES`], `amboss_core::FileBytes`):
//! a visit of each, wherever it sits in the model's persisted fields –
//! through `Option`, a map's values, a `Vec`, a struct's fields (a
//! validated one's through its handout), an enum's variants. The runtime's
//! save names each by its key and writes its file before the rows; the
//! start lands the files it read on the values that wait for them.
//!
//! Emitted only for a model that holds one:
//!
//! ```ignore
//! impl <Model> {
//!     pub fn amboss_files(&self, visit: &mut dyn FnMut(&FileBytes)) { … }
//!     pub fn amboss_files_mut(&mut self, visit: &mut dyn FnMut(&mut FileBytes)) { … }
//! }
//! ```
//!
//! A value kept in a file cannot be a set's element or a map's key – those
//! are hashed, not changed in place –: the model is refused.

use std::collections::BTreeSet;

use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote};
use syn::{Fields, Ident, Type};

use super::TypeRegistry;
use super::walker::{
    field_of, field_of_mut, hashmap_kv, hashset_inner, named_fields, option_inner, split_persisted,
    type_path_last_ident,
};

/// The type whose values a model keeps in files: matched by its name, as
/// `Vec<u8>` and `Uuid` are.
pub(crate) const FILE_BYTES: &str = "FileBytes";

/// Whether `ty` is the value kept in a file.
pub(crate) fn is_file_bytes(ty: &Type) -> bool {
    option_inner(ty).is_none() && type_path_last_ident(ty).is_some_and(|name| name == FILE_BYTES)
}

/// Whether the model `model_ident` holds a value kept in a file in a
/// persisted field; `Err` when one sits where it cannot be visited.
pub fn holds_files(model_ident: &str, reg: &TypeRegistry) -> Result<bool, String> {
    Ok(!persisted_visits(model_ident, reg, Access::Shared)?.is_empty())
}

/// The visits of a model that holds a value kept in a file, wrapped as the
/// shapes wrap their impls (the stored types' modules imported); none for
/// one that holds none. `Err` when one sits where it cannot be visited.
pub fn emit_files_impl(model_ident: &str, reg: &TypeRegistry) -> Result<TokenStream, String> {
    let shared = persisted_visits(model_ident, reg, Access::Shared)?;
    if shared.is_empty() {
        return Ok(TokenStream::new());
    }
    let unique = persisted_visits(model_ident, reg, Access::Unique)?;
    let model = Ident::new(model_ident, Span::call_site());
    let use_globs: Vec<TokenStream> = reg
        .import_paths()
        .iter()
        .map(|path| {
            quote! {
                #[allow(unused_imports)]
                use #path::*;
            }
        })
        .collect();
    Ok(quote! {
        const _: () = {
            #(#use_globs)*

            impl #model {
                /// Every value of the persisted fields kept in a file.
                #[allow(clippy::match_single_binding, reason = "an enum's every variant is visited alike")]
                pub fn amboss_files(&self, visit: &mut dyn FnMut(&::amboss_core::FileBytes)) {
                    #(#shared)*
                }

                /// Every value of the persisted fields kept in a file, to
                /// change: named by its key in a save's snapshot, landed
                /// after the start's read.
                #[allow(clippy::match_single_binding, reason = "an enum's every variant is visited alike")]
                pub fn amboss_files_mut(
                    &mut self,
                    visit: &mut dyn FnMut(&mut ::amboss_core::FileBytes),
                ) {
                    #(#unique)*
                }
            }
        };
    })
}

/// How a visit reaches a value: read, or to change.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Access {
    Shared,
    Unique,
}

/// A visit per persisted field that reaches a value kept in a file.
fn persisted_visits(
    model_ident: &str,
    reg: &TypeRegistry,
    access: Access,
) -> Result<Vec<TokenStream>, String> {
    let Some((persisted, _)) = reg
        .get_struct(model_ident)
        .and_then(named_fields)
        .and_then(split_persisted)
    else {
        return Ok(Vec::new());
    };
    let mut walk = Walk {
        reg,
        access,
        fresh: 0,
        visiting: BTreeSet::new(),
    };
    let mut visits = Vec::new();
    for field in persisted {
        let Some(name) = field.ident.as_ref() else {
            continue;
        };
        let key = quote!(FieldKey { _sealed: () });
        let place = match access {
            Access::Shared => quote!((*self.amboss_fields(#key).#name)),
            Access::Unique => quote!((*self.amboss_fields_mut(#key).#name)),
        };
        walk.visiting.insert(model_ident.to_string());
        if let Some(visit) = walk.of(&place, &field.ty)? {
            visits.push(visit);
        }
    }
    Ok(visits)
}

struct Walk<'a> {
    reg: &'a TypeRegistry,
    access: Access,
    /// The bindings made so far, each a name of its own.
    fresh: usize,
    /// The types on the way to this one: one met again is not entered.
    visiting: BTreeSet<String>,
}

impl Walk<'_> {
    fn binding(&mut self) -> Ident {
        self.fresh += 1;
        format_ident!("__file_{}", self.fresh)
    }

    /// The visit of every value kept in a file that the place `place` of
    /// type `ty` holds; none when it holds none.
    fn of(&mut self, place: &TokenStream, ty: &Type) -> Result<Option<TokenStream>, String> {
        if is_file_bytes(ty) {
            return Ok(Some(match self.access {
                Access::Shared => quote!(visit(&#place);),
                Access::Unique => quote!(visit(&mut #place);),
            }));
        }
        if let Some(inner) = option_inner(ty) {
            let binding = self.binding();
            return Ok(self.of(&quote!((*#binding)), inner)?.map(|visit| {
                let reached = match self.access {
                    Access::Shared => quote!(#place.as_ref()),
                    Access::Unique => quote!(#place.as_mut()),
                };
                quote! {
                    if let ::std::option::Option::Some(#binding) = #reached {
                        #visit
                    }
                }
            }));
        }
        if let Some((key, value)) = hashmap_kv(ty) {
            self.refuse_inside(key, "a map's key")?;
            let binding = self.binding();
            return Ok(self.of(&quote!((*#binding)), value)?.map(|visit| {
                let values = match self.access {
                    Access::Shared => quote!(#place.values()),
                    Access::Unique => quote!(#place.values_mut()),
                };
                quote! {
                    for #binding in #values {
                        #visit
                    }
                }
            }));
        }
        if let Some(element) = hashset_inner(ty) {
            self.refuse_inside(element, "a set's element")?;
            return Ok(None);
        }
        let Some(name) = type_path_last_ident(ty) else {
            return Ok(None);
        };
        if name == "Vec" {
            let Some(element) = vec_element(ty) else {
                return Ok(None);
            };
            let binding = self.binding();
            return Ok(self.of(&quote!((*#binding)), element)?.map(|visit| {
                let elements = match self.access {
                    Access::Shared => quote!(#place.iter()),
                    Access::Unique => quote!(#place.iter_mut()),
                };
                quote! {
                    for #binding in #elements {
                        #visit
                    }
                }
            }));
        }
        if !self.visiting.insert(name.clone()) {
            return Ok(None);
        }
        let visit = if let Some(item) = self.reg.get_struct(&name) {
            self.of_struct(place, &name, &item.fields.clone())?
        } else if let Some(item) = self.reg.get_enum(&name) {
            self.of_enum(place, &name, &item.clone())?
        } else {
            None
        };
        self.visiting.remove(&name);
        Ok(visit)
    }

    fn of_struct(
        &mut self,
        place: &TokenStream,
        owner: &str,
        fields: &Fields,
    ) -> Result<Option<TokenStream>, String> {
        let mut visits = Vec::new();
        for (index, field) in fields.iter().enumerate() {
            let inner = match &field.ident {
                Some(name) => self.field(place, owner, name),
                None => self.field(place, owner, &syn::Index::from(index)),
            };
            if let Some(visit) = self.of(&inner, &field.ty)? {
                visits.push(visit);
            }
        }
        Ok((!visits.is_empty()).then(|| quote!(#(#visits)*)))
    }

    fn of_enum(
        &mut self,
        place: &TokenStream,
        name: &str,
        item: &syn::ItemEnum,
    ) -> Result<Option<TokenStream>, String> {
        let enum_ident = Ident::new(name, Span::call_site());
        let mut arms = Vec::new();
        for variant in &item.variants {
            let variant_ident = &variant.ident;
            let mut bindings = Vec::new();
            let mut visits = Vec::new();
            for (index, field) in variant.fields.iter().enumerate() {
                let binding = self.binding();
                if let Some(visit) = self.of(&quote!((*#binding)), &field.ty)? {
                    visits.push(visit);
                    bindings.push((index, field.ident.clone(), Some(binding)));
                } else {
                    bindings.push((index, field.ident.clone(), None));
                }
            }
            if visits.is_empty() {
                continue;
            }
            let pattern = match &variant.fields {
                Fields::Named(_) => {
                    let named: Vec<TokenStream> = bindings
                        .iter()
                        .filter_map(|(_, field, binding)| {
                            let field = field.as_ref()?;
                            let binding = binding.as_ref()?;
                            Some(quote!(#field: #binding))
                        })
                        .collect();
                    quote!(#enum_ident::#variant_ident { #(#named,)* .. })
                }
                Fields::Unnamed(_) => {
                    let positions: Vec<TokenStream> = bindings
                        .iter()
                        .map(|(_, _, binding)| match binding {
                            Some(binding) => quote!(#binding),
                            None => quote!(_),
                        })
                        .collect();
                    quote!(#enum_ident::#variant_ident(#(#positions),*))
                }
                Fields::Unit => continue,
            };
            arms.push(quote!(#pattern => { #(#visits)* }));
        }
        if arms.is_empty() {
            return Ok(None);
        }
        let matched = match self.access {
            Access::Shared => quote!(&#place),
            Access::Unique => quote!(&mut #place),
        };
        Ok(Some(quote! {
            match #matched {
                #(#arms)*
                _ => {}
            }
        }))
    }

    /// The place of a struct's field, through its handout where it has one.
    fn field(&self, place: &TokenStream, owner: &str, field: &impl quote::ToTokens) -> TokenStream {
        match self.access {
            Access::Shared => field_of(place, owner, field, self.reg),
            Access::Unique => field_of_mut(place, owner, field, self.reg),
        }
    }

    /// `ty` – a set's element, a map's key – may hold no value kept in a
    /// file.
    fn refuse_inside(&mut self, ty: &Type, what: &str) -> Result<(), String> {
        let mut probe = Walk {
            reg: self.reg,
            access: Access::Shared,
            fresh: 0,
            visiting: self.visiting.clone(),
        };
        match probe.of(&quote!(__probe), ty)? {
            None => Ok(()),
            Some(_) => Err(format!(
                "a value kept in a file (`{FILE_BYTES}`) cannot be {what} (`{}`): it is hashed, \
                 not changed in place – keep it in a map's value or a struct's field",
                quote!(#ty).to_string().replace(' ', "")
            )),
        }
    }
}

/// `T` of `Vec<T>`.
fn vec_element(ty: &Type) -> Option<&Type> {
    let Type::Path(path) = ty else {
        return None;
    };
    let segment = path.path.segments.last()?;
    let syn::PathArguments::AngleBracketed(args) = &segment.arguments else {
        return None;
    };
    args.args.iter().find_map(|arg| match arg {
        syn::GenericArgument::Type(ty) => Some(ty),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use parse_rust_file_macro::parsing::read_rust_files::{ParsedFile, SourceCodeString};
    use syn::Path as SynPath;

    fn file(src: &str) -> ParsedFile {
        ParsedFile {
            base_path: SynPath::from(format_ident!("egal")),
            source_code: SourceCodeString(src.to_string()),
        }
    }

    fn registry(src: &str) -> TypeRegistry {
        TypeRegistry::build([file(src)].iter()).expect("parses")
    }

    const ALBUM: &str = r#"
        use std::collections::HashMap;
        pub struct AlbumModel {
            #[persist]
            pub photos: HashMap<PhotoId, Photo>,
            #[ephemeral]
            pub shown: Option<FileBytes>,
        }
        pub struct PhotoId(pub u64);
        pub enum Photo {
            Here(Kept),
            Gone { at_ms: i64, last: Common },
            Asked,
        }
        pub struct Kept { pub name: String, pub thumbnail: FileBytes }
        pub struct Common { pub thumbnail: FileBytes, pub at_ms: i64 }
        pub struct PlainModel { #[persist] pub names: HashMap<PhotoId, String> }
    "#;

    fn compact(tokens: &TokenStream) -> String {
        tokens.to_string().replace(' ', "")
    }

    // Scenario: an album keeps each photo's thumbnail in a file – in a
    // tuple variant's struct and in a named variant's nested struct. The
    // visit reaches both through the map's values and the variants; the
    // unit variant and an ephemeral field are not visited. A model of
    // plain values holds none and gets no visit.
    #[test]
    fn the_visit_reaches_every_value_kept_in_a_file() {
        let reg = registry(ALBUM);
        assert_eq!(holds_files("AlbumModel", &reg), Ok(true));
        assert_eq!(holds_files("PlainModel", &reg), Ok(false));
        assert!(
            emit_files_impl("PlainModel", &reg)
                .expect("no refusal")
                .is_empty()
        );

        let emitted = compact(&emit_files_impl("AlbumModel", &reg).expect("no refusal"));
        assert!(
            emitted.contains(
                "for__file_1in(*self.amboss_fields_mut(FieldKey{_sealed:()}).photos).values_mut()"
            ),
            "{emitted}"
        );
        assert!(
            emitted.contains("Photo::Here(__file_2)=>{visit(&mut(*__file_2).thumbnail);}"),
            "{emitted}"
        );
        assert!(
            emitted.contains("Photo::Gone{last:__file_4,..}=>{visit(&mut(*__file_4).thumbnail);}"),
            "{emitted}"
        );
        assert!(
            emitted.contains("visit(&(*__file_2).thumbnail);"),
            "the shared visit reads: {emitted}"
        );
        assert!(!emitted.contains("shown"), "{emitted}");
        assert!(!emitted.contains("Asked"), "{emitted}");
    }

    // Scenario: a thumbnail kept in a file as a set's element, or as a
    // map's key: hashed, it cannot be changed in place – the model is
    // refused with what to do instead.
    #[test]
    fn a_value_kept_in_a_file_is_no_set_element_nor_map_key() {
        let reg = registry(
            r#"
            use std::collections::{HashMap, HashSet};
            pub struct SetModel { #[persist] pub kept: HashMap<u64, Shelf> }
            pub struct Shelf { pub thumbnails: HashSet<Thumb>, pub name: String }
            pub struct Thumb { pub bytes: FileBytes, pub at: u64 }
            pub struct KeyModel { #[persist] pub kept: HashMap<Thumb, String> }
            "#,
        );
        let refused = holds_files("SetModel", &reg).expect_err("refused");
        assert!(refused.contains("a set's element"), "{refused}");
        let refused = holds_files("KeyModel", &reg).expect_err("refused");
        assert!(refused.contains("a map's key"), "{refused}");
    }
}
