use generate_core_api_macro::generating::generate_wrapping_enum::{
    WrappingEnum, generate_wrapping_enum,
};
use parse_rust_file_macro::parsing::extract_type::{PascalCaseIdent, SnakeCaseIdent};
use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::parse_quote;

use generate_core_api_macro::shell_surface::allowing_its_arguments;

pub(crate) fn generate_events_mirror(
    commands_with_path: Vec<(PascalCaseIdent, syn::Path, syn::ItemEnum)>,
    runtime_api_path: &syn::Path,
) -> TokenStream {
    if commands_with_path.is_empty() {
        return TokenStream::new();
    }

    let commands_for_wrapper: Vec<(PascalCaseIdent, &syn::Path)> = commands_with_path
        .iter()
        .map(|(ident, path, _)| (ident.clone(), path))
        .collect();

    let WrappingEnum {
        use_statements: _,
        mut wrapper,
        converters,
    } = generate_wrapping_enum(&PascalCaseIdent::from("Events"), commands_for_wrapper);

    // The bridge's own, over the bridge's command enums: no mirror of the
    // core's `Events`, whose variants hold the core's commands.
    wrapper.attrs.push(parse_quote!(#[frb_api(unignore)]));

    let wrapper_ident = &wrapper.ident;
    let into_core: Vec<TokenStream> = commands_with_path
        .iter()
        .map(|(enum_ident, path, _)| {
            quote!(#wrapper_ident::#enum_ident(inner) => #path::#enum_ident::from(inner).into())
        })
        .collect();

    let event_helpers: Vec<TokenStream> = commands_with_path
        .iter()
        .flat_map(|(enum_ident, _path, enum_item)| {
            let enum_snake = SnakeCaseIdent::from(enum_ident.clone()).to_string();
            let prefix = enum_snake.strip_suffix("_command").unwrap_or(&enum_snake);

            enum_item
                .variants
                .iter()
                .map(|variant| {
                    let variant_ident = variant.ident.clone();
                    let variant_snake = SnakeCaseIdent::from(variant.ident.clone()).to_string();
                    let fn_ident = format_ident!("{}_{}", prefix, variant_snake);
                    match &variant.fields {
                        syn::Fields::Named(fields_named) => {
                            let args: Vec<TokenStream> = fields_named
                                .named
                                .iter()
                                .map(|field| {
                                    let ident = field
                                        .ident
                                        .clone()
                                        .expect("named fields should have ident");
                                    let tipe = &field.ty;
                                    quote!(#ident: #tipe)
                                })
                                .collect();
                            let arg_idents: Vec<syn::Ident> = fields_named
                                .named
                                .iter()
                                .map(|field| {
                                    field
                                        .ident
                                        .clone()
                                        .expect("named fields should have ident")
                                })
                                .collect();
                            let allowing = allowing_its_arguments(args.len());
                            quote! {
                                #[frb_api(sync)]
                                #allowing
                                pub fn #fn_ident(#(#args),*) -> #wrapper_ident {
                                    #wrapper_ident::#enum_ident(#enum_ident::#variant_ident { #(#arg_idents),* })
                                }
                            }
                        }
                        syn::Fields::Unnamed(fields_unnamed) => {
                            let args: Vec<TokenStream> = fields_unnamed
                                .unnamed
                                .iter()
                                .enumerate()
                                .map(|(idx, field)| {
                                    let ident = format_ident!("field{idx}");
                                    let tipe = &field.ty;
                                    quote!(#ident: #tipe)
                                })
                                .collect();
                            let arg_idents: Vec<syn::Ident> = (0..fields_unnamed.unnamed.len())
                                .map(|idx| format_ident!("field{idx}"))
                                .collect();
                            let allowing = allowing_its_arguments(args.len());
                            quote! {
                                #[frb_api(sync)]
                                #allowing
                                pub fn #fn_ident(#(#args),*) -> #wrapper_ident {
                                    #wrapper_ident::#enum_ident(#enum_ident::#variant_ident(#(#arg_idents),*))
                                }
                            }
                        }
                        syn::Fields::Unit => {
                            quote! {
                                #[frb_api(sync)]
                                pub fn #fn_ident() -> #wrapper_ident {
                                    #wrapper_ident::#enum_ident(#enum_ident::#variant_ident)
                                }
                            }
                        }
                    }
                })
                .collect::<Vec<_>>()
        })
        .collect();

    quote! {
        // use statements are not needed, as we re-import the cqrs types earlier
        // #(#use_statements)*
        #wrapper
        #(#converters)*
        impl From<#wrapper_ident> for #runtime_api_path::Events {
            fn from(event: #wrapper_ident) -> Self {
                match event {
                    #(#into_core,)*
                }
            }
        }
        impl #wrapper_ident {
            #(#event_helpers)*
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The events' mirror of a model whose one command has `fields`
    /// fields, as text.
    fn mirror_of_a_command_with(fields: usize) -> String {
        let types = (0..fields).map(|_| quote!(u8));
        let commands: syn::ItemEnum = parse_quote! {
            pub enum WideModelCommand {
                Set(#(#types),*),
            }
        };
        generate_events_mirror(
            vec![(
                PascalCaseIdent::from("WideModelCommand"),
                parse_quote!(crate::wide_model),
                commands,
            )],
            &parse_quote!(crate::runtime_api),
        )
        .to_string()
    }

    // Scenario: a command of eight fields. Its helper takes eight
    // arguments – more than clippy's `too_many_arguments` takes, which
    // would fire at the app's `#[generate_frb_api(…)]`: the generated
    // helper allows the lint, with its reason. A command of seven fields
    // gets no attribute it does not need.
    #[test]
    fn a_helper_of_many_arguments_allows_clippys_lint_itself() {
        let wide = mirror_of_a_command_with(8);
        assert!(wide.contains("pub fn wide_model_set"), "{wide}");
        assert!(wide.contains("clippy :: too_many_arguments"), "{wide}");
        assert!(wide.contains("reason ="), "{wide}");
        let fitting = mirror_of_a_command_with(7);
        assert!(fitting.contains("pub fn wide_model_set"), "{fitting}");
        assert!(!fitting.contains("too_many_arguments"), "{fitting}");
    }
}
