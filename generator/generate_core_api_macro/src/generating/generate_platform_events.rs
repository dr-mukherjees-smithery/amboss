//! The platform events an app's commands take: a command marked
//! `#[platform_event(document_folder)]` is fired with what that capability's
//! platform observed, a burst as one `Vec`. Generated from the marks: the enum
//! `PlatformEvent` – one platform event, of whichever marked command – and
//! `impl amboss_core::CorePlatformEvents for AppCore`, which installs the sink
//! in each named capability's registry and turns a batch into the commands. The
//! queue and its worker are the runtime's
//! (`amboss_runtime::Runtime::start_platform_events`).

use parse_rust_file_macro::parsing::extract_type::{PascalCaseIdent, SnakeCaseIdent};
use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::punctuated::Punctuated;

use crate::generating::generate_amboss_core_impls::variant_arguments;
use crate::generating::generate_cqrs_api::{JOB_RUN, detect_capability_dependency_type};
use crate::parsing::basic_parsing::ParsedDomain;

/// The mark's name, read by its last path segment.
pub(crate) const PLATFORM_EVENT: &str = "platform_event";

/// A command marked `#[platform_event(…)]`.
#[derive(Debug, Clone)]
pub(crate) struct PlatformEventCommand {
    model: PascalCaseIdent,
    command: syn::Ident,
    /// `T` of the command's `Vec<T>`.
    item: syn::Type,
    /// The modules holding `platform_events::install`, in the order named.
    capabilities: Vec<syn::Path>,
}

/// The attribute `mark` of `function`, by its last path segment.
fn attribute<'a>(function: &'a syn::ImplItemFn, mark: &str) -> Option<&'a syn::Attribute> {
    function.attrs.iter().find(|attr| {
        attr.path()
            .segments
            .last()
            .is_some_and(|segment| segment.ident == mark)
    })
}

/// `T` of `Vec<T>`.
fn vec_item(ty: &syn::Type) -> Option<&syn::Type> {
    let syn::Type::Path(path) = ty else {
        return None;
    };
    let last = path.path.segments.last()?;
    if last.ident != "Vec" {
        return None;
    }
    let syn::PathArguments::AngleBracketed(arguments) = &last.arguments else {
        return None;
    };
    match (arguments.args.first(), arguments.args.len()) {
        (Some(syn::GenericArgument::Type(item)), 1) => Some(item),
        _ => None,
    }
}

/// The module a mark names: a capability of Amboss by its name
/// (`document_folder`), or a path to a module of the app's own.
fn capability_module(named: &syn::Path) -> syn::Path {
    match named.get_ident() {
        Some(capability) => syn::parse_quote!(amboss_capabilities::#capability),
        None => named.clone(),
    }
}

/// Every command marked `#[platform_event(…)]`, in the order `parsed_domains`
/// come in – the models by name –, a model's in its file's order.
pub(crate) fn platform_event_commands(
    parsed_domains: &[ParsedDomain],
    capabilities: &[PascalCaseIdent],
) -> syn::Result<Vec<PlatformEventCommand>> {
    let commands = parsed_domains
        .iter()
        .flat_map(|domain| {
            domain
                .ast
                .items
                .iter()
                .filter_map(|item| match item {
                    syn::Item::Impl(item_impl) => Some(&item_impl.items),
                    _ => None,
                })
                .flatten()
                .filter_map(|item| match item {
                    syn::ImplItem::Fn(function) => Some(function),
                    _ => None,
                })
                .filter_map(move |function| {
                    attribute(function, PLATFORM_EVENT).map(|attr| (domain, function, attr))
                })
        })
        .map(|(domain, function, attr)| {
            platform_event_command(&domain.domain_model_ident, function, attr, capabilities)
        })
        .collect::<syn::Result<Vec<_>>>()?;
    check_once(&commands)?;
    Ok(commands)
}

fn platform_event_command(
    model: &PascalCaseIdent,
    function: &syn::ImplItemFn,
    attr: &syn::Attribute,
    capabilities: &[PascalCaseIdent],
) -> syn::Result<PlatformEventCommand> {
    let name = &function.sig.ident;
    let refused = |why: &str| Err(syn::Error::new_spanned(name, format!("`{name}`: {why}")));
    let named = attr
        .parse_args_with(Punctuated::<syn::Path, syn::Token![,]>::parse_terminated)
        .ok()
        .filter(|named| !named.is_empty())
        .ok_or_else(|| {
            syn::Error::new_spanned(
                attr,
                "`#[platform_event(…)]` names the capabilities whose platform events the command takes: `#[platform_event(document_folder)]`, `#[platform_event(wire, nearby)]`, a module of the app's own by its path – `#[platform_event(crate::platform::keys)]`",
            )
        })?;
    if attribute(function, "ordered").is_some() {
        return refused(
            "an `#[platform_event]` command cannot be `#[ordered]`: only the core fires it, there is no shell order to keep",
        );
    }
    let takes_run = function.sig.inputs.iter().any(|input| match input {
        syn::FnArg::Typed(typed) => detect_capability_dependency_type(&typed.ty, capabilities)
            .is_some_and(|dependency| dependency.trait_ident.to_string() == JOB_RUN),
        syn::FnArg::Receiver(_) => false,
    });
    if takes_run {
        return refused(
            "an `#[platform_event]` command takes no `run: &JobRun`: it is fired when its platform events land, outside every run",
        );
    }
    // Any receiver – `&mut self`, `&self`, fields, none – but a command's
    // result: a query has no variant of the model's commands to fire.
    let is_command = match &function.sig.output {
        syn::ReturnType::Type(_, ty) => returns_event_outcome(ty),
        syn::ReturnType::Default => false,
    };
    if !is_command {
        return refused(
            "an `#[platform_event]` function is a command: it returns `Result<EventOutcome, _>`",
        );
    }
    let mut arguments = variant_arguments(function, model);
    let item = match (arguments.next(), arguments.next()) {
        (Some((_, ty)), None) => vec_item(ty).cloned(),
        _ => None,
    };
    let Some(item) = item else {
        return refused(
            "an `#[platform_event]` command takes its platform events as its one argument, a `Vec<…>` – beside its models and capabilities: `events: Vec<DocumentFolderEvent>`",
        );
    };
    Ok(PlatformEventCommand {
        model: model.clone(),
        command: name.clone(),
        item,
        capabilities: named.iter().map(capability_module).collect(),
    })
}

/// `Result<EventOutcome, _>`: a command's result.
fn returns_event_outcome(ty: &syn::Type) -> bool {
    let syn::Type::Path(path) = ty else {
        return false;
    };
    path.path.segments.last().is_some_and(|result| {
        result.ident == "Result"
            && matches!(&result.arguments, syn::PathArguments::AngleBracketed(arguments)
                if matches!(arguments.args.first(), Some(syn::GenericArgument::Type(syn::Type::Path(ok)))
                    if ok.path.segments.last().is_some_and(|ok| ok.ident == "EventOutcome")))
    })
}

/// A registry has one sink: a capability is named once, by one command;
/// and a marked command's name is its variant of `PlatformEvent`, so no two
/// share one.
fn check_once(commands: &[PlatformEventCommand]) -> syn::Result<()> {
    let key = |path: &syn::Path| quote!(#path).to_string().replace(' ', "");
    let mut taken: Vec<(String, &PlatformEventCommand)> = Vec::new();
    for command in commands {
        if let Some(other) = commands
            .iter()
            .take_while(|other| !std::ptr::eq(*other, command))
            .find(|other| other.command == command.command)
        {
            return Err(syn::Error::new_spanned(
                &command.command,
                format!(
                    "two `#[platform_event]` commands are named `{}` (`{}`'s and `{}`'s): the name is the platform event's variant, rename one",
                    command.command, other.model, command.model
                ),
            ));
        }
        for capability in &command.capabilities {
            let capability = key(capability);
            if let Some((_, first)) = taken.iter().find(|(named, _)| *named == capability) {
                return Err(syn::Error::new_spanned(
                    &command.command,
                    format!(
                        "the platform events of `{capability}` are taken twice, by `{}::{}` and `{}::{}`: a capability's platform events go to one command",
                        first.model, first.command, command.model, command.command
                    ),
                ));
            }
            taken.push((capability, command));
        }
    }
    Ok(())
}

/// `PlatformEvent` and `impl CorePlatformEvents for AppCore`; nothing for an
/// app without a marked command.
pub(crate) fn generate_platform_events(commands: &[PlatformEventCommand]) -> TokenStream {
    if commands.is_empty() {
        return TokenStream::new();
    }
    let variant = |command: &PlatformEventCommand| -> syn::Ident {
        PascalCaseIdent::from(SnakeCaseIdent::from(command.command.clone())).into()
    };
    let variants = commands.iter().map(|command| {
        let (variant, item) = (variant(command), &command.item);
        let doc = format!(
            " One platform event of `{}::{}`.",
            command.model, command.command
        );
        quote!(#[doc = #doc] #variant(#item),)
    });
    let installs = commands.iter().flat_map(|command| {
        let (variant, item) = (variant(command), &command.item);
        command.capabilities.iter().map(move |capability| {
            quote! {
                {
                    let sink = ::std::sync::Arc::clone(&sink);
                    #capability::platform_events::install(::std::sync::Arc::new(move |event| {
                        sink(PlatformEvent::#variant(<#item as ::std::convert::From<_>>::from(event)))
                    }));
                }
            }
        })
    });
    let batches: Vec<syn::Ident> = commands
        .iter()
        .map(|command| format_ident!("{}", command.command))
        .collect();
    let items = commands.iter().map(|command| &command.item);
    let sorted = commands.iter().zip(&batches).map(|(command, batch)| {
        let variant = variant(command);
        quote!(PlatformEvent::#variant(event) => #batch.push(event),)
    });
    let fired = commands.iter().zip(&batches).map(|(command, batch)| {
        let variant = variant(command);
        let command_enum = format_ident!("{}Command", command.model.to_string());
        quote! {
            if !#batch.is_empty() {
                commands.push(Events::from(#command_enum::#variant(#batch)));
            }
        }
    });
    quote! {
        /// One platform event as the runtime's queue carries it: what a
        /// platform observed, for the command marked `#[platform_event(…)]`
        /// that takes it.
        #[derive(Debug, Clone)]
        pub enum PlatformEvent {
            #(#variants)*
        }

        impl amboss_core::CorePlatformEvents for AppCore {
            type PlatformEvent = PlatformEvent;

            fn install_platform_event_sinks(
                sink: ::std::sync::Arc<dyn Fn(PlatformEvent) + Send + Sync>,
            ) {
                #(#installs)*
            }

            fn commands_of(batch: Vec<PlatformEvent>) -> Vec<Events> {
                #(let mut #batches: Vec<#items> = Vec::new();)*
                for event in batch {
                    match event {
                        #(#sorted)*
                    }
                }
                let mut commands: Vec<Events> = Vec::new();
                #(#fired)*
                commands
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use parse_rust_file_macro::parsing::extract_type::PascalCaseIdent;
    use quote::quote;
    use syn::parse_quote;

    use super::{generate_platform_events, platform_event_commands};
    use crate::parsing::basic_parsing::ParsedDomain;

    fn domain(model: &str, source: &str) -> ParsedDomain {
        ParsedDomain {
            base_path: parse_quote!(crate::domain),
            ast: syn::parse_str(source).expect("the model's file parses"),
            domain_model_ident: PascalCaseIdent::from(model),
            exported_idents: Vec::new(),
        }
    }

    /// What the marks of `sources` – each a model's impl – generate.
    fn generated(sources: &[(&str, &str)]) -> syn::Result<String> {
        let domains: Vec<ParsedDomain> = sources
            .iter()
            .map(|(model, source)| domain(model, source))
            .collect();
        let capabilities = [PascalCaseIdent::from("ClockEffects")];
        platform_event_commands(&domains, &capabilities)
            .map(|commands| generate_platform_events(&commands).to_string())
    }

    const LISTS: &str = "impl TodoListsModel {
        #[amboss_generator::platform_event(document_folder)]
        pub fn folder_changed(&mut self, events: Vec<DocumentFolderEvent>, clock: &impl ClockEffects) -> Result<EventOutcome, E> {}
        pub fn rename(&mut self, title: String) {}
    }";
    const BACKUP: &str = "impl BackupModel {
        #[platform_event(store)]
        pub fn backup_changed(&mut self, lists: &TodoListsModel, events: Vec<StoreEvent>) -> Result<EventOutcome, E> {}
    }";

    fn holds(generated: &str, tokens: proc_macro2::TokenStream) {
        assert!(
            generated.contains(&tokens.to_string()),
            "missing {tokens}: {generated}"
        );
    }

    // Scenario: the lists' command takes the document folder's platform
    // events, the backup's the store's. Generated: one platform event of
    // either as `PlatformEvent`, the sink installed in each capability's
    // registry of Amboss – the platform event wrapped as its command's –, and a
    // batch as one command per model with platform events in it, the lists'
    // first: the order the models come in.
    #[test]
    fn a_marked_command_gets_its_capabilitys_platform_events() {
        let generated = generated(&[("TodoListsModel", LISTS), ("BackupModel", BACKUP)])
            .expect("well-formed marks");
        holds(
            &generated,
            quote!(
                FolderChanged(DocumentFolderEvent),
                #[doc = " One platform event of `BackupModel::backup_changed`."]
                BackupChanged(StoreEvent),
            ),
        );
        holds(
            &generated,
            quote! {
                amboss_capabilities::document_folder::platform_events::install(::std::sync::Arc::new(move |event| {
                    sink(PlatformEvent::FolderChanged(<DocumentFolderEvent as ::std::convert::From<_>>::from(event)))
                }));
            },
        );
        holds(
            &generated,
            quote!(amboss_capabilities::store::platform_events::install),
        );
        holds(
            &generated,
            quote! {
                if !folder_changed.is_empty() {
                    commands.push(Events::from(TodoListsModelCommand::FolderChanged(folder_changed)));
                }
                if !backup_changed.is_empty() {
                    commands.push(Events::from(BackupModelCommand::BackupChanged(backup_changed)));
                }
            },
        );
    }

    // Scenario: one command takes the platform events of two capabilities – the
    // wire's and the nearby channel's, as its own type – and of a module
    // of the app's own: three installs into one variant, in the order
    // named.
    #[test]
    fn one_command_takes_several_capabilities_platform_events() {
        let generated = generated(&[(
            "PeerModel",
            "impl PeerModel {
                #[platform_event(wire, nearby, crate::platform::keys)]
                pub fn arrived(&mut self, events: Vec<OutsideEvent>) -> Result<EventOutcome, E> {}
            }",
        )])
        .expect("well-formed marks");
        let installs: Vec<usize> = [
            quote!(amboss_capabilities::wire::platform_events::install),
            quote!(amboss_capabilities::nearby::platform_events::install),
            quote!(crate::platform::keys::platform_events::install),
        ]
        .iter()
        .map(|install| {
            generated
                .find(&install.to_string())
                .unwrap_or_else(|| panic!("missing {install}: {generated}"))
        })
        .collect();
        assert!(installs.is_sorted(), "installed in the order named");
        assert_eq!(
            generated
                .matches(
                    &quote!(sink(PlatformEvent::Arrived(
                        <OutsideEvent as ::std::convert::From<_>>::from(event)
                    )))
                    .to_string()
                )
                .count(),
            3
        );
    }

    // Scenario: an app without a marked command gets no `PlatformEvent` and no
    // `CorePlatformEvents`: its runtime has no platform events to start.
    #[test]
    fn without_a_mark_nothing_is_generated() {
        let generated = generated(&[(
            "TodoListsModel",
            "impl TodoListsModel { pub fn rename(&mut self, title: String) {} }",
        )])
        .expect("no mark");
        assert!(generated.is_empty());
    }

    // Scenario: marks that cannot be wired are refused, each saying why: no
    // capability named; no `Vec` of platform events, or a second argument; a
    // query; an ordered command; a step of a run; a capability two
    // commands take, or one names twice; two commands of one name.
    #[test]
    fn a_mark_that_cannot_be_wired_is_refused() {
        let mark = "#[amboss_generator::platform_event(document_folder)]";
        let takes = "events: Vec<DocumentFolderEvent>";
        for (replaced, with, message) in [
            (
                mark,
                "#[platform_event]",
                "names the capabilities whose platform events",
            ),
            (
                mark,
                "#[platform_event()]",
                "names the capabilities whose platform events",
            ),
            (takes, "event: DocumentFolderEvent", "a `Vec<…>`"),
            (
                "-> Result<EventOutcome, E> {}\n        pub fn rename",
                "-> Result<u32, E> {}\n        pub fn rename",
                "returns `Result<EventOutcome, _>`",
            ),
            (
                takes,
                "events: Vec<DocumentFolderEvent>, again: bool",
                "its one argument",
            ),
            (
                mark,
                "#[ordered] #[platform_event(document_folder)]",
                "cannot be `#[ordered]`",
            ),
            (
                takes,
                "events: Vec<DocumentFolderEvent>, run: &amboss_core::JobRun",
                "takes no `run: &JobRun`",
            ),
            (
                mark,
                "#[platform_event(document_folder, document_folder)]",
                "are taken twice",
            ),
        ] {
            assert!(LISTS.contains(replaced), "the fixture holds {replaced}");
            let refused = generated(&[("TodoListsModel", &LISTS.replace(replaced, with))])
                .expect_err("the mark is refused")
                .to_string();
            assert!(refused.contains(message), "{with}: {refused}");
        }
        let twice = generated(&[
            ("TodoListsModel", LISTS),
            ("BackupModel", &BACKUP.replace("store", "document_folder")),
        ])
        .expect_err("one capability, two commands")
        .to_string();
        assert!(
            twice.contains("the platform events of `amboss_capabilities::document_folder` are taken twice, by `TodoListsModel::folder_changed` and `BackupModel::backup_changed`"),
            "{twice}"
        );
        let same_name = generated(&[
            ("TodoListsModel", LISTS),
            (
                "BackupModel",
                &BACKUP.replace("backup_changed", "folder_changed"),
            ),
        ])
        .expect_err("two commands of one name")
        .to_string();
        assert!(same_name.contains("two `#[platform_event]` commands are named `folder_changed`"));
    }
}
