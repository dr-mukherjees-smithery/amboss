use generate_core_api_macro::generating::cqrs_data::CqrsSig;
use generate_core_api_macro::shell_surface::{Supplied, view_arguments, view_kind_variants};
use proc_macro2::TokenStream;
use quote::quote;
use syn::{Ident, Result};

/// What a shell shows first and what a stale notice names, for the views of
/// `views: [...]`:
/// - `ViewKind`, the core's, with its FRB mirror;
/// - `ViewSeed`, a field per view, and `view_seed(&self, …)` on the bridge,
///   which reads every view at once through the bridge's `process_query`.
///   The function takes the arguments of the views, one per name (two views
///   naming one alike share it) — so a shell without an argument to give
///   still gets a view whose function needs one. Rust-only (`frb(ignore)`):
///   the runtime's init reads the seed and hands it to Dart with the loaded
///   runtime.
pub(crate) fn generate_view_seed(
    views: &[CqrsSig],
    bridge_type: &syn::Path,
    cqrs_module: &syn::Path,
    runtime_api_path: &syn::Path,
) -> Result<TokenStream> {
    if views.is_empty() {
        return Ok(TokenStream::new());
    }
    let variants = view_kind_variants(views);
    let fields: Vec<Ident> = views
        .iter()
        .map(|view| view.fn_ident.clone().into())
        .collect();
    let types = views.iter().map(|view| &view.output);
    let params = view_arguments(views)?.into_iter().map(|arg| {
        let ident: Ident = arg.ident.clone().into();
        let tipe = &arg.tipe;
        quote!(#ident: #tipe)
    });
    let no_supplied = Supplied::default();
    let asks = views.iter().map(|view| {
        let helper: Ident = view.fn_ident.clone().into();
        let values = no_supplied.core_values(view, true);
        quote!(#cqrs_module::ViewsQuery::#helper(executor, #(#values),*)?)
    });
    Ok(quote! {
        pub use #runtime_api_path::ViewKind;

        /// One per view function: what a stale notice names.
        #[frb_api(mirror(ViewKind), unignore)]
        pub enum ViewKindMirror {
            #(#variants),*
        }

        /// Every view once: what a shell shows first.
        pub struct ViewSeed {
            #(pub #fields: #types),*
        }

        impl #bridge_type {
            /// Every view read at once, as the shell shows them first.
            #[frb_api(ignore)]
            #[allow(clippy::clone_on_copy)]
            pub fn view_seed(
                &self,
                #(#params),*
            ) -> Result<ViewSeed, #runtime_api_path::ProcessingError> {
                let meta = QueryMeta {
                    model: "Views",
                    query: "view_seed",
                };
                <Self as QueryBridge>::process_query(self, meta, |executor| {
                    Ok(ViewSeed {
                        #(#fields: #asks),*
                    })
                })
            }
        }
    })
}
