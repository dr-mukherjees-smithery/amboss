use crate::parsing::parse_effects::ParsedEffect;
use proc_macro2::TokenStream;
use quote::{format_ident, quote};

pub(crate) fn generate_app_capabilities_trait_impls(
    parsed_effects: &[ParsedEffect],
) -> TokenStream {
    if parsed_effects.is_empty() {
        return quote! {
            pub trait AppCapabilities {
                fn as_app_capabilities(&self) -> &AppCapabilitiesImpl;
            }

            impl AppCapabilities for AppCapabilitiesImpl {
                fn as_app_capabilities(&self) -> &AppCapabilitiesImpl {
                    self
                }
            }
        };
    }

    let capability_idents: Vec<syn::Ident> = parsed_effects
        .iter()
        .map(|effect| format_ident!("{}Capability", effect.trait_ident.to_string()))
        .collect();

    let trait_bounds =
        parsed_effects
            .iter()
            .zip(capability_idents.iter())
            .map(|(effect, capability_ident)| {
                let trait_ident: syn::Ident = effect.trait_ident.clone().into();
                quote! { #capability_ident: #trait_ident + Send + Sync + 'static }
            });

    let assoc_types =
        parsed_effects
            .iter()
            .zip(capability_idents.iter())
            .map(|(effect, capability_ident)| {
                let trait_ident: syn::Ident = effect.trait_ident.clone().into();
                quote! { type #capability_ident: #trait_ident + Send + Sync + 'static; }
            });

    let assoc_defs = capability_idents.iter().map(|capability_ident| {
        quote! { type #capability_ident = #capability_ident; }
    });

    let self_capability_refs = capability_idents.iter().map(|capability_ident| {
        quote! { Self::#capability_ident }
    });

    quote! {
        pub trait AppCapabilities {
            #(#assoc_types)*

            fn as_app_capabilities(&self) -> &AppCapabilitiesImpl<#(#self_capability_refs),*>;
        }

        impl<#(#capability_idents),*> AppCapabilities for AppCapabilitiesImpl<#(#capability_idents),*>
        where
            #(#trait_bounds),*
        {
            #(#assoc_defs)*

            fn as_app_capabilities(&self) -> &AppCapabilitiesImpl<#(#capability_idents),*> {
                self
            }
        }
    }
}
