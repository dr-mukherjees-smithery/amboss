use parse_rust_file_macro::parsing::extract_type::{PascalCaseIdent, SnakeCaseIdent};
use proc_macro2::TokenStream;
use quote::{format_ident, quote};

pub(crate) fn generate_query_bridge_impl(
    bridge_type: &syn::Path,
    parsed_queries: &[(
        PascalCaseIdent,
        Vec<generate_core_api_macro::generating::cqrs_data::Cqrs>,
        syn::Path,
    )],
    runtime_api_path: &syn::Path,
) -> TokenStream {
    use generate_core_api_macro::generating::cqrs_data::Cqrs;

    let mut functions = Vec::new();

    // Other models, fields and capabilities are handed in by the generated
    // query enum's `process` (the core macro leaves them out of the enum
    // variant and the query helper). The runtime bridge method drops them
    // too, so its signature, the FRB wire layer, and the helper call agree.
    for (model_ident, queries, base_path) in parsed_queries.iter() {
        let model_snake: SnakeCaseIdent = model_ident.clone().into();
        let model_snake_ident: syn::Ident = model_snake.clone().into();
        let query_enum_ident = PascalCaseIdent::from(format!("{model_ident}Query"));

        for query in queries.iter() {
            let Cqrs::CqrsQuery(sig) = query else {
                continue;
            };
            let fn_snake_ident: syn::Ident = sig.fn_ident.clone().into();
            let function_ident = format_ident!("{}__{}", model_snake_ident, fn_snake_ident);
            let fn_ident: syn::Ident = sig.fn_ident.clone().into();
            let output = &sig.output;
            // What travels: what the query carries – not another model, a
            // field or a capability, which the generated dispatch hands in.
            let serializable_args = sig.input.iter().filter(|arg| arg.is_event_arg());
            let args: Vec<TokenStream> = serializable_args
                .clone()
                .map(|arg| {
                    let ident: syn::Ident = arg.ident.clone().into();
                    let tipe = &arg.tipe;
                    quote!(#ident: #tipe)
                })
                .collect();
            let arg_idents: Vec<syn::Ident> = serializable_args
                .map(|arg| arg.ident.clone().into())
                .collect();

            // Async, never `frb_api(sync)`: every generated query takes the
            // model's read lock, and a sync FRB fn would wait for it on the UI
            // isolate. FRB runs the future on its worker pool instead; the
            // bridge's `process_query` itself stays sync (no await inside).
            let allowing =
                generate_core_api_macro::shell_surface::allowing_its_arguments(args.len() + 1);
            functions.push(quote! {
            #[allow(non_snake_case)]
            #allowing
            pub async fn #function_ident(&self, #(#args),*) -> Result<#output, #runtime_api_path::ProcessingError> {
                let meta = QueryMeta {
                    model: stringify!(#model_ident),
                    query: stringify!(#fn_ident),
                };
                <Self as QueryBridge>::process_query(
                    self,
                    meta,
                    |executor| {
                        #base_path::#query_enum_ident::#fn_ident(
                            executor,
                            #(#arg_idents),*
                        )
                    },
                )
            }
            });
        }
    }

    if functions.is_empty() {
        TokenStream::new()
    } else {
        quote! {
            impl #bridge_type {
                #(#functions)*
            }
        }
    }
}

pub(crate) fn generate_query_bridge_trait(runtime_api_path: &syn::Path) -> TokenStream {
    quote! {
        #[derive(Clone, Copy, Debug)]
        pub struct QueryMeta {
            pub model: &'static str,
            pub query: &'static str,
        }

        pub trait QueryBridge {
            type Runtime: #runtime_api_path::ProcessQueryRuntime;

            fn process_query<R>(
                &self,
                meta: QueryMeta,
                f: impl FnOnce(&Self::Runtime) -> Result<R, #runtime_api_path::ProcessingError>,
            ) -> Result<R, #runtime_api_path::ProcessingError>;

            fn on_query(&self, meta: QueryMeta);
        }
    }
}
