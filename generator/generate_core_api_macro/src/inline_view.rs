//! The views of a capability: traits beside the capability's own, each
//! holding some of its methods and implemented for every implementor –
//! what `#[amboss_generator::capability]` makes.
//!
//! - The **inline view** holds its `#[effect(inline)]` methods only. A
//!   command, a query or a view takes a capability by it (`crypto: &impl
//!   InlineCryptoEffects`), so a method that is not inline – one that
//!   blocks, asks the user, writes – cannot be called under the model
//!   locks: it is no method of the argument.
//! - The **read view** holds its `#[effect(inline)]` and its
//!   `#[effect(read)]` methods. Only a view or a query that borrows no model
//!   takes a capability by it (`gallery: &mut impl
//!   ReadMediaLibraryEffects`): it holds no model lock, so a read that takes
//!   its time keeps no command waiting on a model – and it can call no write
//!   and no action.
//!
//! Each view lives in a module of its own beside the trait
//! (`inline_crypto_effects::InlineCryptoEffects`,
//! `read_media_library_effects::ReadMediaLibraryEffects`): a glob import of
//! the contract (`use amboss_capabilities::crypto::*`) brings the modules,
//! not the views, so a call on a concrete implementor (`mock.sign(…)`)
//! never finds the method twice. A domain file imports a view by its path.

use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::{FnArg, ItemTrait, Pat, TraitItem, TraitItemFn};

use parse_rust_file_macro::parsing::extract_type::SnakeCaseIdent;

use crate::generating::generate_cqrs_api::{INLINE_VIEW_PREFIX, READ_VIEW_PREFIX};
use crate::parsing::parse_effects::{EffectKind, effect_mark};

/// The trait as written and, when it has an `#[effect(inline)]` method,
/// its inline view `Inline<Trait>`; when it has an `#[effect(read)]`
/// method, its read view `Read<Trait>` – each with its blanket
/// implementation.
pub fn capability_impl(item: TokenStream) -> syn::Result<TokenStream> {
    let capability: ItemTrait = syn::parse2(item)?;
    if !capability.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(
            &capability.generics,
            "`#[capability]` makes no view of a generic trait",
        ));
    }
    let marked = capability
        .items
        .iter()
        .filter_map(|item| match item {
            TraitItem::Fn(method) => Some(method),
            _ => None,
        })
        .map(|method| effect_mark(&capability.ident, method).map(|mark| (method, mark.kind)))
        .collect::<syn::Result<Vec<_>>>()?;
    let of_kinds = |kinds: &[EffectKind]| -> Vec<&TraitItemFn> {
        marked
            .iter()
            .filter(|(_, kind)| kinds.contains(kind))
            .map(|(method, _)| *method)
            .collect()
    };
    let inline = of_kinds(&[EffectKind::Inline]);
    let has_read = marked.iter().any(|(_, kind)| *kind == EffectKind::Read);
    let name = &capability.ident;
    let inline_view = if inline.is_empty() {
        TokenStream::new()
    } else {
        view(
            &capability,
            INLINE_VIEW_PREFIX,
            &inline,
            format!(
                "The inline view of [`{name}`]: its `#[effect(inline)]` methods only – what a \
                 command, a query or a view may call inside the domain call, under the model \
                 locks. Every `{name}` is one."
            ),
        )?
    };
    let read_view = if has_read {
        view(
            &capability,
            READ_VIEW_PREFIX,
            &of_kinds(&[EffectKind::Inline, EffectKind::Read]),
            format!(
                "The read view of [`{name}`]: its `#[effect(inline)]` and `#[effect(read)]` \
                 methods – what a view or a query that borrows no model may call, under no \
                 model lock; no write, no action. Every `{name}` is one."
            ),
        )?
    } else {
        TokenStream::new()
    };
    Ok(quote! {
        #capability

        #inline_view

        #read_view
    })
}

/// The view `<prefix><Trait>` of `capability` holding `methods`, in its
/// module `<prefix>_<trait>`, implemented for every implementor.
fn view(
    capability: &ItemTrait,
    prefix: &str,
    methods: &[&TraitItemFn],
    about: String,
) -> syn::Result<TokenStream> {
    let name = &capability.ident;
    let visibility = &capability.vis;
    let view = format_ident!("{prefix}{name}");
    let module = view_module_of(prefix, name);
    let declared = methods.iter().map(|method| {
        let docs = method
            .attrs
            .iter()
            .filter(|attr| attr.path().is_ident("doc"));
        let signature = &method.sig;
        quote!(#(#docs)* #signature;)
    });
    let delegated = methods
        .iter()
        .map(|method| delegated(name, method))
        .collect::<syn::Result<Vec<_>>>()?;
    let kind = prefix.to_lowercase();
    let module_about = format!("The {kind} view of [`{name}`], [`{module}::{view}`].");
    Ok(quote! {
        #[doc = #module_about]
        #visibility mod #module {
            #[allow(unused_imports)]
            use super::*;

            #[doc = #about]
            pub trait #view {
                #(#declared)*
            }

            impl<Capability: super::#name + ?Sized> #view for Capability {
                #(#delegated)*
            }
        }
    })
}

/// The module holding a capability's inline view: `inline_crypto_effects`
/// for `CryptoEffects`.
pub(crate) fn view_module(capability: &syn::Ident) -> syn::Ident {
    view_module_of(INLINE_VIEW_PREFIX, capability)
}

/// The module holding a capability's read view:
/// `read_media_library_effects` for `MediaLibraryEffects`.
pub(crate) fn read_view_module(capability: &syn::Ident) -> syn::Ident {
    view_module_of(READ_VIEW_PREFIX, capability)
}

fn view_module_of(prefix: &str, capability: &syn::Ident) -> syn::Ident {
    let snake = SnakeCaseIdent::from(capability.clone());
    format_ident!("{}_{}", prefix.to_lowercase(), snake.to_string())
}

/// The view's method, handing on to the capability's.
fn delegated(capability: &syn::Ident, method: &TraitItemFn) -> syn::Result<TokenStream> {
    let signature = &method.sig;
    let name = &signature.ident;
    let arguments = signature
        .inputs
        .iter()
        .map(|input| match input {
            FnArg::Receiver(_) => Ok(quote!(self)),
            FnArg::Typed(typed) => match &*typed.pat {
                Pat::Ident(pat) => {
                    let ident = &pat.ident;
                    Ok(quote!(#ident))
                }
                other => Err(syn::Error::new_spanned(
                    other,
                    "a view's method's parameter is a plain name: the view hands it on",
                )),
            },
        })
        .collect::<syn::Result<Vec<_>>>()?;
    let awaited = signature.asyncness.map(|_| quote!(.await));
    Ok(quote! {
        #signature {
            <Self as super::#capability>::#name(#(#arguments),*) #awaited
        }
    })
}

#[cfg(test)]
mod tests {
    use quote::quote;

    use super::capability_impl;

    fn flat(tokens: proc_macro2::TokenStream) -> String {
        tokens.to_string()
    }

    // Scenario: a keystore's capability: a signature is computed at once
    // (inline), a key is deleted behind a blocking call (a write), the
    // user's presence asked (an action). Its inline view holds the
    // signature only – the documentation kept, the mark not – and every
    // keystore is one, each method handed on to the capability's. The view
    // is in a module of its own, out of a glob import's reach.
    #[test]
    fn the_inline_view_holds_the_inline_methods_only() {
        let made = flat(
            capability_impl(quote! {
                pub trait KeyEffects {
                    /// Signs `payload`.
                    #[effect(inline)]
                    fn sign(&mut self, tag: String, payload: Vec<u8>) -> Result<Vec<u8>, KeyError>;
                    #[effect(write)]
                    fn delete_key(&mut self, tag: String) -> Result<(), KeyError>;
                    #[effect(action)]
                    fn confirm_presence(&mut self) -> Result<bool, KeyError>;
                }
            })
            .expect("a marked trait"),
        );
        let view = flat(quote! {
            pub mod inline_key_effects {
                #[allow(unused_imports)]
                use super::*;
                #[doc = "The inline view of [`KeyEffects`]: its `#[effect(inline)]` methods only – what a command, a query or a view may call inside the domain call, under the model locks. Every `KeyEffects` is one."]
                pub trait InlineKeyEffects {
                    #[doc = r" Signs `payload`."]
                    fn sign(&mut self, tag: String, payload: Vec<u8>) -> Result<Vec<u8>, KeyError>;
                }
                impl<Capability: super::KeyEffects + ?Sized> InlineKeyEffects for Capability {
                    fn sign(&mut self, tag: String, payload: Vec<u8>) -> Result<Vec<u8>, KeyError> {
                        <Self as super::KeyEffects>::sign(self, tag, payload)
                    }
                }
            }
        });
        assert!(made.contains(&view), "{made}");
        assert!(made.contains("pub trait KeyEffects"), "{made}");
        let (_, after_capability) = made.split_once("InlineKeyEffects").expect("the view");
        assert!(!after_capability.contains("delete_key"), "{made}");
        assert!(!after_capability.contains("confirm_presence"), "{made}");
    }

    // Scenario: a folder's capability that only writes: nothing of it may be
    // an argument, so no view is made – the trait stays as written. A method
    // without a mark is refused here as everywhere.
    #[test]
    fn a_capability_without_an_inline_or_a_read_method_has_no_view() {
        let folder = quote! {
            pub trait FolderEffects {
                #[effect(write)]
                fn put(&self, name: String) -> Result<(), FolderError>;
            }
        };
        assert_eq!(
            flat(capability_impl(folder.clone()).expect("a marked trait")),
            flat(folder)
        );
        let error = capability_impl(quote! {
            pub trait FolderEffects {
                fn list(&self) -> Result<Vec<String>, FolderError>;
            }
        })
        .expect_err("unmarked")
        .to_string();
        assert!(
            error.contains("does not say what kind of effect it is"),
            "{error}"
        );
    }

    // Scenario: a gallery's capability: whether trash is kept is answered at
    // once (inline), a photo's bytes are read from the library (a read, `&mut
    // self` as the platform's handle needs), a photo is deleted behind the
    // user's dialog (an action), one saved (a write). Its read view holds the
    // inline answer and the read – their documentation kept, the marks not –,
    // never the action or the write; its inline view the inline answer only.
    // Each is in a module of its own and every gallery is one.
    #[test]
    fn the_read_view_holds_the_inline_and_the_read_methods() {
        let made = flat(
            capability_impl(quote! {
                pub trait GalleryEffects {
                    #[effect(inline)]
                    fn keeps_trash(&mut self) -> bool;
                    /// The photo's bytes.
                    #[effect(read)]
                    fn photo(&mut self, id: String) -> Result<Vec<u8>, GalleryError>;
                    #[effect(action)]
                    fn delete(&mut self, id: String) -> Result<(), GalleryError>;
                    #[effect(write)]
                    fn save(&mut self, bytes: Vec<u8>) -> Result<String, GalleryError>;
                }
            })
            .expect("a marked trait"),
        );
        let read = flat(quote! {
            pub mod read_gallery_effects {
                #[allow(unused_imports)]
                use super::*;
                #[doc = "The read view of [`GalleryEffects`]: its `#[effect(inline)]` and `#[effect(read)]` methods – what a view or a query that borrows no model may call, under no model lock; no write, no action. Every `GalleryEffects` is one."]
                pub trait ReadGalleryEffects {
                    fn keeps_trash(&mut self) -> bool;
                    #[doc = r" The photo's bytes."]
                    fn photo(&mut self, id: String) -> Result<Vec<u8>, GalleryError>;
                }
                impl<Capability: super::GalleryEffects + ?Sized> ReadGalleryEffects for Capability {
                    fn keeps_trash(&mut self) -> bool {
                        <Self as super::GalleryEffects>::keeps_trash(self)
                    }
                    fn photo(&mut self, id: String) -> Result<Vec<u8>, GalleryError> {
                        <Self as super::GalleryEffects>::photo(self, id)
                    }
                }
            }
        });
        assert!(made.contains(&read), "{made}");
        let (inline, read_part) = made
            .split_once("pub mod read_gallery_effects")
            .expect("the read view's module");
        assert!(inline.contains("pub mod inline_gallery_effects"), "{made}");
        let (_, inline_view) = inline
            .split_once("InlineGalleryEffects")
            .expect("the inline view");
        assert!(!inline_view.contains("fn photo"), "{made}");
        for kept_out in ["fn delete", "fn save"] {
            let (_, after_trait) = made
                .split_once("pub trait GalleryEffects")
                .expect("the trait");
            let (_, views) = after_trait.split_once("pub mod").expect("the views");
            assert!(!views.contains(kept_out), "{kept_out} in a view: {made}");
        }
        assert!(read_part.contains("ReadGalleryEffects"), "{made}");
    }

    // Scenario: a folder's capability that only reads: no inline method, so
    // no inline view – its read view holds the read.
    #[test]
    fn a_capability_that_only_reads_has_its_read_view_alone() {
        let made = flat(
            capability_impl(quote! {
                pub trait FolderEffects {
                    #[effect(read)]
                    fn list(&self) -> Result<Vec<String>, FolderError>;
                }
            })
            .expect("a marked trait"),
        );
        assert!(!made.contains("inline_folder_effects"), "{made}");
        assert!(made.contains("pub mod read_folder_effects"), "{made}");
        assert!(made.contains("pub trait ReadFolderEffects"), "{made}");
    }
}
