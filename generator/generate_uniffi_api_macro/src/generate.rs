use generate_core_api_macro::generating::cqrs_data::CqrsSig;
use generate_core_api_macro::parsing::parse_views::parse_views;
use generate_core_api_macro::shell_surface::{
    Docs, Model, Supplied, allowing_its_arguments, answers_a_model, argument_free_views,
    check_internals, check_skipped, docs_of, is_shell_command, parse_model, shell_functions,
    view_kind_variants,
};
use parse_rust_file_macro::parsing::extract_type::{PascalCaseIdent, SnakeCaseIdent};
use parse_rust_file_macro::parsing::parse_source::parse_source;
use parse_rust_file_macro::parsing::read_rust_files::ParsedFile;
use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::{Ident, ItemMod, Path, Result, Type};

use crate::parse_macro_args::GenerateUniffiApiArgs;

/// What the macro is told beyond the functions themselves.
struct Context<'a> {
    bridge: &'a Ident,
    cqrs_module: &'a Path,
    runtime_api: &'a Path,
    error: &'a Path,
    supplied: &'a Supplied,
}

/// The annotated module with the bridge's generated items appended: the
/// conversion traits, the shell's events, the view kinds and the exported
/// view and query functions.
pub(crate) fn generate(
    args: &GenerateUniffiApiArgs,
    model_files: &[ParsedFile],
    view_files: &[ParsedFile],
    module: ItemMod,
) -> Result<TokenStream> {
    let Some((brace, items)) = module.content else {
        return Err(syn::Error::new_spanned(
            &module.ident,
            "generate_uniffi_api needs an inline module (`mod x { … }`): it brings the core's \
             types into scope, the generated items are added to it",
        ));
    };
    let context = Context {
        bridge: &args.bridge,
        cqrs_module: &args.cqrs_module,
        runtime_api: &args.runtime_api,
        error: &args.error,
        supplied: &args.supplied,
    };

    let models = model_files
        .iter()
        .map(parse_model)
        .collect::<Result<Vec<_>>>()?;
    check_skipped(&models, &args.skip)?;
    check_internals(&models)?;
    let commands = shell_functions(
        &models,
        &args.skip,
        |model| &model.commands,
        is_shell_command,
    );
    let queries = shell_functions(
        &models,
        &args.skip,
        |model| &model.queries,
        |_, query| !answers_a_model(query, &models),
    );
    let views = parse_views(view_files, None)?.views;
    let view_docs = view_files
        .iter()
        .map(|file| parse_source(&file.source_code.0))
        .collect::<Result<Vec<_>>>()?
        .iter()
        .flat_map(|ast| &ast.items)
        .filter_map(|item| match item {
            syn::Item::Fn(function) => {
                Some((function.sig.ident.to_string(), docs_of(&function.attrs)))
            }
            _ => None,
        })
        .collect::<Docs>();

    let conversions = generate_conversions(&context);
    let events = generate_events(&commands, &context);
    let view_kind = generate_view_kind(&views, &context);
    let (view_seed, view_seed_function) = generate_view_seed(&views, &context);
    let query_functions = queries
        .iter()
        .flat_map(|(model, functions)| {
            let prefix = shell_name(&model.ident).to_string();
            let query_enum = format_ident!("{}Query", model.ident.to_string());
            functions
                .iter()
                .map(|query| {
                    generate_query_function(
                        &SnakeCaseIdent::from(prefix.as_str()).to_string(),
                        &query_enum,
                        query,
                        &model.docs,
                        &context,
                    )
                })
                .collect::<Vec<_>>()
        })
        .chain(views.iter().map(|view| {
            generate_query_function(
                "views",
                &format_ident!("ViewsQuery"),
                view,
                &view_docs,
                &context,
            )
        }))
        .collect::<Vec<_>>();
    let bridge = context.bridge;
    let exported = if query_functions.is_empty() {
        TokenStream::new()
    } else {
        quote! {
            #[uniffi::export]
            impl #bridge {
                #view_seed_function
                #(#query_functions)*
            }
        }
    };

    let attrs = &module.attrs;
    let vis = &module.vis;
    let ident = &module.ident;
    let mut tokens = TokenStream::new();
    brace.surround(&mut tokens, |inner| {
        inner.extend(quote! {
            #(#items)*
            #conversions
            #events
            #view_kind
            #view_seed
            #exported
        });
    });
    Ok(quote! {
        #(#attrs)*
        #vis mod #ident #tokens
    })
}

/// `TodoModel` is `Todo` to the shell.
fn shell_name(model: &PascalCaseIdent) -> Ident {
    let name = model.to_string();
    format_ident!("{}", name.strip_suffix("Model").unwrap_or(&name))
}

fn generate_conversions(context: &Context) -> TokenStream {
    let error = context.error;
    let runtime_api = context.runtime_api;
    quote! {
        /// What a core value is to the shell: the type that crosses the
        /// bridge for it.
        pub trait ToShell {
            type Shell;
            fn to_shell(self) -> Self::Shell;
        }

        /// The core value a shell value stands for; a value that is none is
        /// the bridge's error.
        pub trait FromShell: Sized {
            type Shell;
            fn from_shell(shell: Self::Shell) -> ::core::result::Result<Self, #error>;
        }

        macro_rules! crosses_as_itself {
            ($($plain:ty),*) => {$(
                impl ToShell for $plain {
                    type Shell = $plain;
                    fn to_shell(self) -> $plain {
                        self
                    }
                }
                impl FromShell for $plain {
                    type Shell = $plain;
                    fn from_shell(shell: $plain) -> ::core::result::Result<Self, #error> {
                        Ok(shell)
                    }
                }
            )*};
        }
        crosses_as_itself!(bool, u8, i8, u16, i16, u32, i32, u64, i64, f32, f64, String);

        impl<T: ToShell> ToShell for Vec<T> {
            type Shell = Vec<T::Shell>;
            fn to_shell(self) -> Self::Shell {
                self.into_iter().map(ToShell::to_shell).collect()
            }
        }
        impl<T: FromShell> FromShell for Vec<T> {
            type Shell = Vec<T::Shell>;
            fn from_shell(shell: Self::Shell) -> ::core::result::Result<Self, #error> {
                shell.into_iter().map(T::from_shell).collect()
            }
        }
        impl<T: ToShell> ToShell for Option<T> {
            type Shell = Option<T::Shell>;
            fn to_shell(self) -> Self::Shell {
                self.map(ToShell::to_shell)
            }
        }
        impl<T: FromShell> FromShell for Option<T> {
            type Shell = Option<T::Shell>;
            fn from_shell(shell: Self::Shell) -> ::core::result::Result<Self, #error> {
                shell.map(T::from_shell).transpose()
            }
        }

        /// How the generated view and query functions reach the runtime:
        /// off the caller's thread, since a query waits for its model's
        /// lock. `ask` may be called again (a model that was recovering), so
        /// it borrows what it passes.
        pub trait QueryBridge {
            type Runtime: #runtime_api::ProcessQueryRuntime;

            fn process_query<R: Send + 'static>(
                &self,
                ask: impl Fn(&Self::Runtime) -> ::core::result::Result<R, #runtime_api::ProcessingError>
                    + Send
                    + 'static,
            ) -> impl ::core::future::Future<Output = ::core::result::Result<R, #error>> + Send;
        }
    }
}

fn shell_type(tipe: &Type, to_shell: bool) -> TokenStream {
    if to_shell {
        quote!(<#tipe as ToShell>::Shell)
    } else {
        quote!(<#tipe as FromShell>::Shell)
    }
}

/// The commands a shell may emit: one enum per model, its variants named
/// after the commands with the arguments the shell passes, and `Event` over
/// them — converted into the core's `Events`.
fn generate_events(commands: &[(&Model, Vec<&CqrsSig>)], context: &Context) -> TokenStream {
    let cqrs_module = context.cqrs_module;
    let runtime_api = context.runtime_api;
    let error = context.error;
    if commands.is_empty() {
        // No shell command yet: an event the shells can name and never
        // make, so the bridge's `process_event` builds.
        return quote! {
            /// What a shell fires: a command of one of the models – none yet.
            #[derive(Debug, Clone, uniffi::Enum)]
            pub enum Event {}

            impl TryFrom<Event> for #runtime_api::Events {
                type Error = #error;

                fn try_from(event: Event) -> ::core::result::Result<Self, Self::Error> {
                    match event {}
                }
            }
        };
    }

    let per_model = commands.iter().map(|(model, functions)| {
        let shell_enum = format_ident!("{}Command", shell_name(&model.ident));
        let core_enum = format_ident!("{}Command", model.ident.to_string());
        let variants = functions.iter().map(|command| {
            let variant = PascalCaseIdent::from(command.fn_ident.clone());
            let docs = model
                .docs
                .get(&command.fn_ident.to_string())
                .cloned()
                .unwrap_or_default();
            let fields: Vec<TokenStream> = context
                .supplied
                .shell_args(command)
                .map(|arg| {
                    let ident: Ident = arg.ident.clone().into();
                    let tipe = shell_type(&arg.tipe, false);
                    quote!(#ident: #tipe)
                })
                .collect();
            if fields.is_empty() {
                quote!(#(#docs)* #variant)
            } else {
                quote!(#(#docs)* #variant { #(#fields),* })
            }
        });
        let arms = functions.iter().map(|command| {
            let variant = PascalCaseIdent::from(command.fn_ident.clone());
            let idents: Vec<Ident> = context
                .supplied
                .shell_args(command)
                .map(|arg| arg.ident.clone().into())
                .collect();
            let conversions = context.supplied.shell_args(command).map(|arg| {
                let ident: Ident = arg.ident.clone().into();
                let tipe = &arg.tipe;
                quote!(let #ident = <#tipe as FromShell>::from_shell(#ident)?;)
            });
            let values = context.supplied.core_values(command, false);
            let pattern = if idents.is_empty() {
                quote!(#shell_enum::#variant)
            } else {
                quote!(#shell_enum::#variant { #(#idents),* })
            };
            let core = if values.is_empty() {
                quote!(#cqrs_module::#core_enum::#variant)
            } else {
                quote!(#cqrs_module::#core_enum::#variant(#(#values),*))
            };
            quote! {
                #pattern => {
                    #(#conversions)*
                    #core
                }
            }
        });
        quote! {
            #[derive(Debug, Clone, uniffi::Enum)]
            pub enum #shell_enum {
                #(#variants),*
            }

            impl TryFrom<#shell_enum> for #cqrs_module::#core_enum {
                type Error = #error;

                fn try_from(command: #shell_enum) -> ::core::result::Result<Self, Self::Error> {
                    Ok(match command {
                        #(#arms)*
                    })
                }
            }
        }
    });

    let wrapper_variants = commands.iter().map(|(model, _)| {
        let variant = shell_name(&model.ident);
        let shell_enum = format_ident!("{}Command", variant);
        quote!(#variant(#shell_enum))
    });
    let wrapper_arms = commands.iter().map(|(model, _)| {
        let variant = shell_name(&model.ident);
        let core_enum = format_ident!("{}Command", model.ident.to_string());
        quote! {
            Event::#variant(command) => #cqrs_module::#core_enum::try_from(command)?.into()
        }
    });

    quote! {
        #(#per_model)*

        /// What a shell fires: a command of one of the models.
        #[derive(Debug, Clone, uniffi::Enum)]
        pub enum Event {
            #(#wrapper_variants),*
        }

        impl TryFrom<Event> for #runtime_api::Events {
            type Error = #error;

            fn try_from(event: Event) -> ::core::result::Result<Self, Self::Error> {
                Ok(match event {
                    #(#wrapper_arms),*
                })
            }
        }
    }
}

/// The shell's `ViewKind`, the core's by name, and the views a step's
/// flags made stale as the shell is told them.
fn generate_view_kind(views: &[CqrsSig], context: &Context) -> TokenStream {
    // No view yet: the kinds are there, empty – the core's are too.
    let runtime_api = context.runtime_api;
    let variants = view_kind_variants(views);
    quote! {
        /// One per view function: what a stale notice names.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, uniffi::Enum)]
        pub enum ViewKind {
            #(#variants),*
        }

        impl From<#runtime_api::ViewKind> for ViewKind {
            fn from(view: #runtime_api::ViewKind) -> Self {
                match view {
                    #(#runtime_api::ViewKind::#variants => ViewKind::#variants),*
                }
            }
        }

        /// The views a step's flags made stale: the step's stale notice.
        pub fn dirty_views(flags: &[#runtime_api::UpdatedModelsFlag]) -> Vec<ViewKind> {
            #runtime_api::dirty_views(flags)
                .into_iter()
                .map(ViewKind::from)
                .collect()
        }
    }
}

/// `<prefix>_<function>(&self, shell args) -> Result<shell view, error>`:
/// the arguments become core values, the generated query helper is asked,
/// the answer becomes the shell's.
fn generate_query_function(
    prefix: &str,
    query_enum: &Ident,
    query: &CqrsSig,
    docs: &Docs,
    context: &Context,
) -> TokenStream {
    let cqrs_module = context.cqrs_module;
    let error = context.error;
    let function = format_ident!("{prefix}_{}", query.fn_ident);
    let helper: Ident = query.fn_ident.clone().into();
    let docs = docs
        .get(&query.fn_ident.to_string())
        .cloned()
        .unwrap_or_default();
    let params = context.supplied.shell_args(query).map(|arg| {
        let ident: Ident = arg.ident.clone().into();
        let tipe = shell_type(&arg.tipe, false);
        quote!(#ident: #tipe)
    });
    let conversions = context.supplied.shell_args(query).map(|arg| {
        let ident: Ident = arg.ident.clone().into();
        let tipe = &arg.tipe;
        quote!(let #ident = <#tipe as FromShell>::from_shell(#ident)?;)
    });
    let values = context.supplied.core_values(query, true);
    let output = shell_type(&query.output, true);
    let allowing = allowing_its_arguments(context.supplied.shell_args(query).count() + 1);
    quote! {
        #(#docs)*
        #allowing
        pub async fn #function(&self, #(#params),*) -> ::core::result::Result<#output, #error> {
            #(#conversions)*
            <Self as QueryBridge>::process_query(self, move |runtime| {
                #cqrs_module::#query_enum::#helper(runtime, #(#values),*)
            })
            .await
            .map(ToShell::to_shell)
        }
    }
}

/// `ViewSeed`, a field per view the shell passes nothing to, and
/// `view_seed()`, which reads them in one ask: what a shell shows first.
fn generate_view_seed(views: &[CqrsSig], context: &Context) -> (TokenStream, TokenStream) {
    let seeded = argument_free_views(views, context.supplied);
    if seeded.is_empty() {
        return (TokenStream::new(), TokenStream::new());
    }
    let cqrs_module = context.cqrs_module;
    let error = context.error;
    let fields: Vec<Ident> = seeded
        .iter()
        .map(|view| view.fn_ident.clone().into())
        .collect();
    let types = seeded.iter().map(|view| shell_type(&view.output, true));
    let asks = seeded.iter().map(|view| {
        let helper: Ident = view.fn_ident.clone().into();
        let values = context.supplied.core_values(view, true);
        quote!(#cqrs_module::ViewsQuery::#helper(runtime, #(#values),*)?)
    });
    let record = quote! {
        /// Every view a shell passes nothing to, read at once: what it
        /// shows first.
        #[derive(uniffi::Record)]
        pub struct ViewSeed {
            #(pub #fields: #types),*
        }
    };
    // A tuple with a comma after each element: one view alone is a
    // one-tuple, not a parenthesised `Ok(ask?)`.
    let function = quote! {
        /// Every view the shell passes nothing to, read in one ask.
        pub async fn view_seed(&self) -> ::core::result::Result<ViewSeed, #error> {
            let (#(#fields,)*) = <Self as QueryBridge>::process_query(self, move |runtime| {
                Ok((#(#asks,)*))
            })
            .await?;
            Ok(ViewSeed {
                #(#fields: ToShell::to_shell(#fields)),*
            })
        }
    };
    (record, function)
}
