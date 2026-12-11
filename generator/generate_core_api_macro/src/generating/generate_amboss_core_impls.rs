use parse_rust_file_macro::parsing::extract_type::{PascalCaseIdent, SnakeCaseIdent};
use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote};

use crate::generating::cqrs_data::ArgSource;
use crate::parsing::basic_parsing::ParsedDomain;
use crate::parsing::field_params::arg_source;
use crate::parsing::parse_effects::ParsedEffect;
use crate::parsing::parse_macro_args::OrderGroupCount;

/// The persistence contract the runtime writes the state through.
const PERSISTENCE_TRAIT: &str = "PersistenceEffects";

/// `AppCore` and the `amboss_core` impls of the generated API, so the
/// Amboss runtime can run the app. `CoreCapabilities` only when the
/// persistence contract is among the effects — without it the runtime has
/// nowhere to write the state.
pub(crate) fn generate_amboss_core_impls(
    parsed_effects: &[ParsedEffect],
    parsed_domains: &[ParsedDomain],
    declared_groups: Option<&[OrderGroupCount]>,
    jobs: &[syn::Ident],
    watchers: &[crate::generating::generate_watching::Watching],
    save_standing_viewed: bool,
) -> syn::Result<TokenStream> {
    // The flag of the saving's standing, if a view borrows it.
    let save_standing_flag = if save_standing_viewed {
        quote!(Some(UpdatedModelsFlag::SaveStanding))
    } else {
        quote!(None)
    };
    let effect_traits: Vec<PascalCaseIdent> = parsed_effects
        .iter()
        .map(|effect| effect.trait_ident.clone())
        .collect();
    let ordered = parsed_domains
        .iter()
        .map(|domain| ordered_commands(&domain.domain_model_ident, &domain.ast))
        .collect::<syn::Result<Vec<_>>>()?
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
    check_order_groups(&ordered)?;
    check_declared_groups(&ordered, declared_groups)?;
    let jobs_due =
        crate::generating::generate_jobs::generate_jobs_due(parsed_domains, &effect_traits, jobs)?;
    let events = crate::generating::generate_platform_events::generate_platform_events(
        &crate::generating::generate_platform_events::platform_event_commands(
            parsed_domains,
            &effect_traits,
        )?,
    );
    let watchers_of = crate::generating::generate_watching::generate_watchers_of(watchers);
    let core_impls = amboss_core_impls_with(
        &effect_traits,
        &ordered,
        &jobs_due,
        &watchers_of,
        &save_standing_flag,
    );
    Ok(quote! {
        #core_impls
        #events
    })
}

/// A command marked `#[ordered]`: its model, its name, the group it keeps
/// its order in, for `by_id = arg` or `by_id = (arg, arg)` those arguments
/// – the id, one value or several as a database's composite key –, and
/// whether the same command received next supersedes it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct OrderedCommand {
    pub(crate) model: PascalCaseIdent,
    pub(crate) command: syn::Ident,
    pub(crate) group: String,
    /// The group is named (`#[ordered(group)]`), not the command's own.
    pub(crate) named: bool,
    /// The arguments that make the id, in the order named; empty: the
    /// group keeps one order.
    pub(crate) by_id: Vec<OrderedBy>,
    pub(crate) superseded: bool,
}

impl OrderedCommand {
    /// The id's types as written, `ListId` or `(ListId, u32)`;
    /// None: no id.
    fn id_type(&self) -> Option<String> {
        match self.by_id.as_slice() {
            [] => None,
            [only] => Some(only.ty.clone()),
            parts => Some(format!(
                "({})",
                parts
                    .iter()
                    .map(|part| part.ty.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        }
    }

    /// The id's arguments as named, `path` or `path, page`; None: no id.
    fn id_arguments(&self) -> Option<String> {
        (!self.by_id.is_empty()).then(|| {
            self.by_id
                .iter()
                .map(|part| part.argument.to_string())
                .collect::<Vec<_>>()
                .join(", ")
        })
    }
}

/// An argument of an ordered command's id: its place in the command's
/// variant, its name and its type as written.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct OrderedBy {
    pub(crate) place: usize,
    pub(crate) argument: syn::Ident,
    pub(crate) ty: String,
}

/// Every order group is ordered by one id type – one type, or the same
/// types in the same order for a composite id – or by nothing: a command
/// of it ordered by another type – its hash another – or by nothing – the
/// group's one order – would keep no order with the others. Types are
/// compared as written (`ListId` and `ids::ListId` differ).
pub(crate) fn check_order_groups(ordered: &[OrderedCommand]) -> syn::Result<()> {
    order_groups(ordered)
        .into_iter()
        .try_for_each(|(group, members)| {
            let by_type = |command: &OrderedCommand| {
                if command.by_id.is_empty() {
                    return "nothing".to_string();
                }
                command
                    .by_id
                    .iter()
                    .map(|part| format!("`{}: {}`", part.argument, part.ty))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let first = members[0];
            match members
                .iter()
                .find(|command| command.id_type() != first.id_type())
            {
                None => Ok(()),
                Some(other) => Err(syn::Error::new(
                    Span::call_site(),
                    format!(
                        "Different types in order group `{group}`: `{}::{}` orders by {}, `{}::{}` by {}",
                        first.model,
                        first.command,
                        by_type(first),
                        other.model,
                        other.command,
                        by_type(other),
                    ),
                )),
            }
        })
}

/// Each named order group is declared with its count of commands in
/// `generate_core_api`'s `order_groups: [edits = 9]` – so a command
/// marked into a group by mistake, or left out, fails the build, and the
/// error lists the group's commands. Required as soon as a group is
/// named; a bare `#[ordered]` is a group of its own, never declared.
pub(crate) fn check_declared_groups(
    ordered: &[OrderedCommand],
    declared: Option<&[OrderGroupCount]>,
) -> syn::Result<()> {
    let named = order_groups(ordered)
        .into_iter()
        .filter(|(_, members)| members[0].named)
        .collect::<Vec<_>>();
    let listed = |members: &[&OrderedCommand]| {
        members
            .iter()
            .map(|member| {
                let by = member
                    .id_arguments()
                    .map(|arguments| format!(" by_id {arguments}"))
                    .unwrap_or_default();
                format!("\n  {}::{}{by}", member.model, member.command)
            })
            .collect::<String>()
    };
    let Some(declared) = declared else {
        if named.is_empty() {
            return Ok(());
        }
        let counts = named
            .iter()
            .map(|(group, members)| format!("{group} = {}", members.len()))
            .collect::<Vec<_>>()
            .join(", ");
        let groups = named
            .iter()
            .map(|(group, members)| format!("\n{group}{}", listed(members)))
            .collect::<String>();
        return Err(syn::Error::new(
            Span::call_site(),
            format!(
                "Order groups without their counts: add `order_groups: [{counts}]` to `generate_core_api`, after checking each group holds the commands it should:{groups}"
            ),
        ));
    };
    let errors = named
        .iter()
        .filter_map(|(group, members)| {
            match declared.iter().find(|declared| declared.name == group) {
                None => Some(syn::Error::new(
                    Span::call_site(),
                    format!(
                        "Order group `{group}` is not in `order_groups: [...]` of `generate_core_api`: add `{group} = {}` – its commands:{}",
                        members.len(),
                        listed(members)
                    ),
                )),
                Some(declared) if declared.count != members.len() => Some(syn::Error::new(
                    declared.name.span(),
                    format!(
                        "Order group `{group}` has {} commands, `order_groups:` says {}:{}",
                        members.len(),
                        declared.count,
                        listed(members)
                    ),
                )),
                Some(_) => None,
            }
        })
        .chain(declared.iter().enumerate().filter_map(|(place, group)| {
            if declared[..place].iter().any(|before| before.name == group.name) {
                Some(syn::Error::new(
                    group.name.span(),
                    format!("Order group `{}` is declared twice in `order_groups:`", group.name),
                ))
            } else if named.iter().all(|(name, _)| group.name != name) {
                Some(syn::Error::new(
                    group.name.span(),
                    format!(
                        "Order group `{0}` in `order_groups:` has no command marked `#[ordered({0})]`",
                        group.name
                    ),
                ))
            } else {
                None
            }
        }))
        .reduce(|mut all, error| {
            all.combine(error);
            all
        });
    errors.map_or(Ok(()), Err)
}

/// The order groups in the order their first command comes, each with
/// its commands.
fn order_groups(ordered: &[OrderedCommand]) -> Vec<(&str, Vec<&OrderedCommand>)> {
    ordered.iter().fold(Vec::new(), |mut groups, command| {
        match groups
            .iter_mut()
            .find(|(group, _): &&mut (&str, Vec<&OrderedCommand>)| *group == command.group)
        {
            Some((_, members)) => members.push(command),
            None => groups.push((command.group.as_str(), vec![command])),
        }
        groups
    })
}

/// The generated `ORDER_GROUPS`: every order group with its commands.
fn order_groups_const(ordered: &[OrderedCommand]) -> TokenStream {
    let groups = order_groups(ordered).into_iter().map(|(group, members)| {
        let by = match members[0].id_type() {
            Some(ty) => quote!(Some(#ty)),
            None => quote!(None),
        };
        let members = members.iter().map(|member| {
            let command = format!("{}::{}", member.model, member.command);
            let by = match member.id_arguments() {
                Some(arguments) => quote!(Some(#arguments)),
                None => quote!(None),
            };
            let superseded = member.superseded;
            quote!(amboss_core::OrderMember { command: #command, by_id: #by, superseded: #superseded })
        });
        quote!(amboss_core::OrderGroup { name: #group, by_id: #by, members: &[#(#members),*] })
    });
    quote! {
        /// The order groups the `#[ordered]` marks configure: which commands
        /// keep the order the shell emitted their events in together. Print them
        /// to check a group holds the commands it should.
        pub const ORDER_GROUPS: &[amboss_core::OrderGroup] = &[#(#groups),*];
    }
}

/// The commands of `model` marked `#[ordered]`, `#[ordered(group)]`,
/// `#[ordered(group, by_id = arg)]`, `#[ordered(by_id = (arg, arg))]`, each
/// also with `superseded` last: a bare mark is a group of the command's
/// own. Models, fields and capabilities are left out of the count of an id
/// argument's place, as of the command's variant. One also marked
/// `#[internal]` is a compile error – only the shell's events have an
/// order to keep –, as is a `by_id` naming no argument.
pub(crate) fn ordered_commands(
    model: &PascalCaseIdent,
    ast: &syn::File,
) -> syn::Result<Vec<OrderedCommand>> {
    let mark = |function: &syn::ImplItemFn, name: &str| {
        function
            .attrs
            .iter()
            .find(|attr| {
                attr.path()
                    .segments
                    .last()
                    .is_some_and(|segment| segment.ident == name)
            })
            .cloned()
    };
    ast.items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Impl(item_impl) => Some(&item_impl.items),
            _ => None,
        })
        .flatten()
        .filter_map(|item| match item {
            syn::ImplItem::Fn(function) => mark(function, "ordered").map(|attr| (function, attr)),
            _ => None,
        })
        .map(|(function, attr)| {
            if mark(function, "internal").is_some() {
                return Err(syn::Error::new_spanned(
                    &function.sig.ident,
                    "an `#[internal]` command cannot be `#[ordered]`: only the core fires it, there is no shell order to keep",
                ));
            }
            let OrderMark {
                group,
                by_id,
                superseded,
            } = order_mark(&attr)?;
            let by_id = by_id
                .iter()
                .map(|by| {
                    variant_arguments(function, model)
                        .enumerate()
                        .find(|(_, (argument, _))| argument == by)
                        .map(|(place, (argument, ty))| OrderedBy {
                            place,
                            argument,
                            ty: quote!(#ty).to_string(),
                        })
                        .ok_or_else(|| {
                            syn::Error::new_spanned(
                                by,
                                format!(
                                    "`by_id = {by}` names no argument of `{}` the shell hands in",
                                    function.sig.ident
                                ),
                            )
                        })
                })
                .collect::<syn::Result<Vec<_>>>()?;
            Ok(OrderedCommand {
                model: model.clone(),
                command: function.sig.ident.clone(),
                named: group.is_some(),
                group: group.map_or_else(
                    || format!("{model}::{}", function.sig.ident),
                    |group| group.to_string(),
                ),
                by_id,
                superseded,
            })
        })
        .collect()
}

/// What an `#[ordered(…)]` mark names.
#[derive(Default)]
struct OrderMark {
    group: Option<syn::Ident>,
    by_id: Vec<syn::Ident>,
    superseded: bool,
}

/// The group, the `by_id` arguments and the `superseded` flag of an
/// `#[ordered(…)]` mark, in that order, each optional.
fn order_mark(attr: &syn::Attribute) -> syn::Result<OrderMark> {
    let refused = |spanned: &dyn quote::ToTokens| {
        syn::Error::new_spanned(
            spanned,
            "`#[ordered]` takes a group, the id to order by – an argument, or several in parentheses – and `superseded`, in that order: `#[ordered]`, `#[ordered(edits)]`, `#[ordered(edits, by_id = list)]`, `#[ordered(by_id = (list, item), superseded)]`",
        )
    };
    if matches!(attr.meta, syn::Meta::Path(_)) {
        return Ok(OrderMark::default());
    }
    let parts = attr
        .parse_args_with(syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated)
        .map_err(|_| refused(attr))?;
    parts
        .iter()
        .try_fold(OrderMark::default(), |mark, part| match part {
            syn::Meta::Path(path) if path.is_ident("superseded") && !mark.superseded => {
                Ok(OrderMark {
                    superseded: true,
                    ..mark
                })
            }
            syn::Meta::Path(path)
                if mark.group.is_none() && mark.by_id.is_empty() && !mark.superseded =>
            {
                path.get_ident()
                    .map(|ident| OrderMark {
                        group: Some(ident.clone()),
                        ..OrderMark::default()
                    })
                    .ok_or_else(|| refused(path))
            }
            syn::Meta::NameValue(value)
                if value.path.is_ident("by_id") && mark.by_id.is_empty() && !mark.superseded =>
            {
                let argument = |part: &syn::Expr| match part {
                    syn::Expr::Path(path) => path.path.get_ident().cloned(),
                    _ => None,
                };
                let by_id = match &value.value {
                    syn::Expr::Tuple(tuple) => tuple.elems.iter().map(argument).collect(),
                    syn::Expr::Paren(paren) => argument(&paren.expr).map(|ident| vec![ident]),
                    single => argument(single).map(|ident| vec![ident]),
                };
                match by_id {
                    Some(by_id) if !by_id.is_empty() => Ok(OrderMark { by_id, ..mark }),
                    _ => Err(refused(value)),
                }
            }
            other => Err(refused(other)),
        })
}

/// The names and types of `function`'s arguments its command's variant
/// holds: what the shell hands in, not the models, fields or capabilities
/// the call is given.
pub(crate) fn variant_arguments<'a>(
    function: &'a syn::ImplItemFn,
    model: &'a PascalCaseIdent,
) -> impl Iterator<Item = (syn::Ident, &'a syn::Type)> + 'a {
    function
        .sig
        .inputs
        .iter()
        .filter_map(move |input| match input {
            syn::FnArg::Typed(typed) => match (&*typed.pat, arg_source(typed, Some(model))) {
                (syn::Pat::Ident(pat), Ok(ArgSource::Event)) => {
                    Some((pat.ident.clone(), &*typed.ty))
                }
                _ => None,
            },
            syn::FnArg::Receiver(_) => None,
        })
}

#[cfg(test)]
fn amboss_core_impls(effect_traits: &[PascalCaseIdent]) -> TokenStream {
    amboss_core_impls_with(
        effect_traits,
        &[],
        &quote!(Vec::new()),
        &crate::generating::generate_watching::generate_watchers_of(&[]),
        &quote!(None),
    )
}

fn amboss_core_impls_with(
    effect_traits: &[PascalCaseIdent],
    ordered: &[OrderedCommand],
    jobs_due: &TokenStream,
    watchers_of: &TokenStream,
    save_standing_flag: &TokenStream,
) -> TokenStream {
    let capabilities_impl = capabilities_impl(effect_traits, jobs_due);
    // `Events` boxes each model's command: one arm per model, its
    // commands' arms matched on the command inside.
    let mut ordered_by_model: Vec<(syn::Ident, Vec<TokenStream>)> = Vec::new();
    for OrderedCommand {
        model,
        command,
        group,
        by_id,
        superseded,
        ..
    } in ordered
    {
        let commands = format_ident!("{}Command", model.to_string());
        let variant: syn::Ident =
            PascalCaseIdent::from(SnakeCaseIdent::from(command.clone())).into();
        let supersedable = if *superseded {
            let name = format!("{model}::{command}");
            quote!(Some(#name))
        } else {
            quote!(None)
        };
        let arm = match by_id.as_slice() {
            [] => quote! {
                #commands::#variant { .. } => Some(amboss_core::Ordered { key: amboss_core::OrderKey::of(#group), supersedable: #supersedable }),
            },
            [OrderedBy { place, .. }] => {
                let before = (0..*place).map(|_| quote!(_));
                quote! {
                    #commands::#variant(#(#before,)* by_id, ..) => Some(amboss_core::Ordered { key: amboss_core::OrderKey::by_id(#group, by_id), supersedable: #supersedable }),
                }
            }
            parts => {
                // A composite id: each part bound at its place in the
                // variant, hashed together in the order named.
                let binder = |part: usize| format_ident!("by_id_{part}");
                let last = parts.iter().map(|part| part.place).max().unwrap_or(0);
                let fields = (0..=last).map(|place| {
                    match parts.iter().position(|part| part.place == place) {
                        Some(part) => {
                            let binder = binder(part);
                            quote!(#binder)
                        }
                        None => quote!(_),
                    }
                });
                let id = (0..parts.len()).map(binder);
                quote! {
                    #commands::#variant(#(#fields,)* ..) => Some(amboss_core::Ordered { key: amboss_core::OrderKey::by_id(#group, &(#(#id),*)), supersedable: #supersedable }),
                }
            }
        };
        match ordered_by_model
            .iter_mut()
            .find(|(model_commands, _)| *model_commands == commands)
        {
            Some((_, arms)) => arms.push(arm),
            None => ordered_by_model.push((commands, vec![arm])),
        }
    }
    let ordered_arms = ordered_by_model.iter().map(|(commands, arms)| {
        quote! {
            Events::#commands(command) => match command.as_ref() {
                #(#arms)*
                _ => None,
            },
        }
    });
    let order_groups = order_groups_const(ordered);
    let ordered_body = if ordered.is_empty() {
        quote!(None)
    } else {
        quote! {
            match self {
                #(#ordered_arms)*
                _ => None,
            }
        }
    };
    quote! {
        /// The app, as the Amboss runtime sees it.
        pub struct AppCore;

        impl amboss_core::Core for AppCore {
            type State = AppState;
            type Event = Events;
            type Query = Queries;
            type QueryOutcome = QueryOutcome;
            type Flag = UpdatedModelsFlag;
            type ModelKind = ModelKind;
            type Outcome = EventOutcome;
            type Error = ProcessingError;
        }

        impl amboss_core::CoreFlag<AppCore> for UpdatedModelsFlag {
            fn containing_model(&self) -> Option<ModelKind> {
                UpdatedModelsFlag::containing_model(self)
            }

            fn save_standing() -> Option<Self> {
                #save_standing_flag
            }

            fn persisted_model(&self) -> Option<ModelKind> {
                UpdatedModelsFlag::persisted_model(self)
            }
        }

        impl amboss_core::CoreOutcome<AppCore> for EventOutcome {
            fn take_updated_models(&mut self) -> Vec<UpdatedModelsFlag> {
                std::mem::take(&mut self.updated_models_flag)
            }

            fn take_saving_requests(&mut self) -> Vec<amboss_core::SavingRequest> {
                EventOutcome::take_saving_requests(self)
            }

            fn names_a_step(&self) -> bool {
                !self.follow_up_plan().is_empty()
            }
        }

        impl amboss_core::CoreError for ProcessingError {
            fn not_persisted(error: String, url: String) -> Self {
                ProcessingError::NotPersisted { error, url }
            }

            fn step_panicked(message: String) -> Self {
                ProcessingError::StepPanicked { message }
            }

            fn not_opened(reason: amboss_core::OpenFailure, error: String) -> Self {
                ProcessingError::NotOpened {
                    reason: reason.name().to_string(),
                    error,
                }
            }

            fn run_without_end(job: &'static str, steps: usize) -> Self {
                ProcessingError::RunWithoutEnd {
                    job: job.to_string(),
                    steps: u32::try_from(steps).unwrap_or(u32::MAX),
                }
            }

            fn is_model_recovering(&self) -> bool {
                matches!(self, ProcessingError::ModelRecovering { .. })
            }
        }

        impl amboss_core::CoreFlat for AppCore {
            fn event_from_flat(bytes: &[u8]) -> Result<Events, ProcessingError> {
                Events::from_flat(bytes)
            }

            fn query_from_flat(bytes: &[u8]) -> Result<Queries, ProcessingError> {
                Queries::from_flat(bytes)
            }

            fn outcome_to_flat(outcome: &QueryOutcome) -> Result<Vec<u8>, ProcessingError> {
                // A shell's bytes name only queries whose results cross
                // (`Queries::from_flat`): one that does not was asked typed.
                outcome.to_flat().ok_or_else(|| ProcessingError::Malformed {
                    reason: String::from("the query's result does not cross to the shells"),
                })
            }

            fn error_to_flat(error: &ProcessingError) -> Vec<u8> {
                error.to_flat()
            }

            fn stale_views(flags: &[UpdatedModelsFlag]) -> Vec<u16> {
                dirty_views(flags).into_iter().map(ViewKind::to_u16).collect()
            }

            fn open_views_from_flat(bytes: &[u8]) -> Result<Vec<OpenView>, ProcessingError> {
                open_views_from_flat(bytes)
            }

            fn open_answer_to_flat(
                opened: Result<Vec<OpenedView>, amboss_core::OpenFailed<ProcessingError>>,
            ) -> Vec<u8> {
                open_answer_to_flat(&OpenOutcome::from(opened))
            }
        }

        impl amboss_core::CoreEvent<AppCore> for Events {
            fn ordered_on(&self) -> Option<amboss_core::Ordered> {
                #ordered_body
            }

            fn watchers_of(changed: &[UpdatedModelsFlag]) -> Vec<amboss_core::Watcher<Events>> {
                #watchers_of
            }
        }

        #order_groups

        #capabilities_impl
    }
}

fn capabilities_impl(effect_traits: &[PascalCaseIdent], jobs_due: &TokenStream) -> TokenStream {
    let Some(persistence) = effect_traits
        .iter()
        .find(|effect| effect.to_string() == PERSISTENCE_TRAIT)
    else {
        return TokenStream::new();
    };
    let type_params: Vec<syn::Ident> = effect_traits
        .iter()
        .map(|effect| format_ident!("{}Capability", effect.to_string()))
        .collect();
    let bounds: Vec<TokenStream> = effect_traits
        .iter()
        .zip(&type_params)
        .map(|(effect, param)| {
            let effect: syn::Ident = effect.clone().into();
            quote!(#param: #effect + Send + Sync + 'static)
        })
        .collect();
    let persistence_param = format_ident!("{}Capability", persistence.to_string());
    let persistence_field = syn::Ident::new("persistence_effects", Span::call_site());
    quote! {
        impl<#(#type_params),*> amboss_core::CoreCapabilities<AppCore>
            for AppCapabilitiesImpl<#(#type_params),*>
        where
            #(#bounds),*
        {
            type Persistence = #persistence_param;

            fn persistence(&self) -> &parking_lot::RwLock<#persistence_param> {
                &self.#persistence_field
            }

            fn process_event(
                &self,
                event: Events,
                state: &AppState,
            ) -> Result<EventOutcome, ProcessingError> {
                Event::process(event, state, self)
            }

            fn process_query(
                &self,
                query: Queries,
                state: &AppState,
            ) -> Result<QueryOutcome, ProcessingError> {
                Query::process(query, state, self)
            }

            fn view_to_flat(
                &self,
                kind: u16,
                args: &[u8],
                state: &AppState,
            ) -> Result<amboss_core::flat::Finished, ProcessingError> {
                view_to_flat(kind, args, state, self)
            }

            fn jobs_due(&self, state: &AppState) -> Vec<amboss_core::JobAsk<Events>> {
                #jobs_due
            }

            fn run_calls(
                self: &std::sync::Arc<Self>,
                outcome: &mut EventOutcome,
                actions: &amboss_core::ActionsInFlight,
            ) -> impl std::future::Future<Output = Result<Vec<FollowUp>, ProcessingError>> {
                outcome.run_calls(self, actions)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use parse_rust_file_macro::parsing::extract_type::PascalCaseIdent;
    use quote::quote;

    use super::amboss_core_impls;

    // Scenario: an app with the persistence contract among two effects.
    // Its capabilities run on the Amboss runtime: persistence is the
    // persistence contract's slot, the events run through the generated
    // `Event::process`.
    #[test]
    fn capabilities_with_persistence_run_on_the_runtime() {
        let generated = amboss_core_impls(&[
            PascalCaseIdent::from("CryptoEffects"),
            PascalCaseIdent::from("PersistenceEffects"),
        ])
        .to_string();
        let header = quote! {
            impl<CryptoEffectsCapability, PersistenceEffectsCapability> amboss_core::CoreCapabilities<AppCore>
                for AppCapabilitiesImpl<CryptoEffectsCapability, PersistenceEffectsCapability>
            where
                CryptoEffectsCapability: CryptoEffects + Send + Sync + 'static,
                PersistenceEffectsCapability: PersistenceEffects + Send + Sync + 'static
        };
        let persistence = quote! {
            type Persistence = PersistenceEffectsCapability;

            fn persistence(&self) -> &parking_lot::RwLock<PersistenceEffectsCapability> {
                &self.persistence_effects
            }
        };
        for expected in [header, persistence] {
            assert!(
                generated.contains(&expected.to_string()),
                "missing {expected}: {generated}"
            );
        }
        assert!(
            generated.contains("pub struct AppCore"),
            "generated: {generated}"
        );
        assert!(
            generated.contains(&quote!(Event::process(event, state, self)).to_string()),
            "generated: {generated}"
        );
    }

    // Scenario: an app without the persistence contract. The core types
    // are named, but its capabilities do not run on the runtime.
    #[test]
    fn without_persistence_no_capabilities_impl() {
        let generated = amboss_core_impls(&[PascalCaseIdent::from("CryptoEffects")]).to_string();
        assert!(
            generated.contains("impl amboss_core :: Core for AppCore"),
            "generated: {generated}"
        );
        assert!(
            !generated.contains("CoreCapabilities"),
            "generated: {generated}"
        );
    }

    // Scenario: an app with the persistence contract. The shells' bytes are
    // the generated readers and writers: a command and a query read from
    // their messages, a result and an error written, the views a step made
    // stale named by their `u16`; a pull's view is the generated
    // `view_to_flat`, with the capabilities a query takes.
    #[test]
    fn the_shells_bytes_are_the_generated_readers_and_writers() {
        let generated =
            amboss_core_impls(&[PascalCaseIdent::from("PersistenceEffects")]).to_string();
        for expected in [
            quote!(impl amboss_core::CoreFlat for AppCore),
            quote!(Events::from_flat(bytes)),
            quote!(Queries::from_flat(bytes)),
            quote!(outcome.to_flat()),
            quote!(error.to_flat()),
            quote!(
                dirty_views(flags)
                    .into_iter()
                    .map(ViewKind::to_u16)
                    .collect()
            ),
            quote!(view_to_flat(kind, args, state, self)),
            quote!(open_views_from_flat(bytes)),
            quote!(open_answer_to_flat(&OpenOutcome::from(opened))),
        ] {
            assert!(
                generated.contains(&expected.to_string()),
                "missing {expected}: {generated}"
            );
        }
    }

    // Scenario: the runtime's own errors map to the generated variants.
    #[test]
    fn the_runtime_errors_are_the_generated_variants() {
        let generated = amboss_core_impls(&[]).to_string();
        for variant in [
            quote!(ProcessingError::NotPersisted),
            quote!(ProcessingError::StepPanicked { message }),
            quote!(ProcessingError::NotOpened {
                reason: reason.name().to_string(),
                error,
            }),
            quote!(ProcessingError::RunWithoutEnd),
            quote!(matches!(self, ProcessingError::ModelRecovering { .. })),
        ] {
            assert!(
                generated.contains(&variant.to_string()),
                "missing {variant}: {generated}"
            );
        }
    }

    // Scenario: a model's commands marked `#[ordered]` are its shell's
    // ordered events: bare, a command is a group of its own; named, the
    // group's commands share one order; `by_id = list`, the group keeps one
    // order per list – read at the argument's place in the command's
    // variant, other models' and capabilities' arguments not counted;
    // `superseded`, the command names itself as supersedable. Every other
    // command is ordered on nothing; a flag before the group or `by` is
    // refused. A named group is shared across models; `ORDER_GROUPS` lists
    // every group with its commands.
    #[test]
    fn an_ordered_command_is_ordered_in_its_group() {
        let ast: syn::File = syn::parse_quote! {
            impl TodoModel {
                #[ordered]
                pub fn set_sorting(&mut self, sorted: bool) {}
                #[amboss_generator::ordered(lists, by_id = list, superseded)]
                pub fn move_to(&mut self, lists: &TodoListsModel, list: ListId, position: u32, clock: &impl ClockEffects) {}
                #[ordered(by_id = list)]
                pub fn open_list(&mut self, list: ListId) {}
                pub fn forget(&mut self, list: ListId) {}
            }
        };
        let model = PascalCaseIdent::from("TodoModel");
        let ordered = super::ordered_commands(&model, &ast).expect("well-formed marks");
        let generated = super::amboss_core_impls_with(
            &[],
            &ordered,
            &quote!(Vec::new()),
            &quote!(Vec::new()),
            &quote!(None),
        )
        .to_string();
        // One arm per model – `Events` boxes its command –, the commands
        // matched inside.
        let model_arm =
            quote!(Events::TodoModelCommand(command) => match command.as_ref() {}).to_string();
        let model_arm = model_arm.trim_end_matches("{ }");
        assert!(generated.contains(model_arm), "{model_arm} in {generated}");
        for arm in [
            quote!(TodoModelCommand::SetSorting { .. } => Some(amboss_core::Ordered { key: amboss_core::OrderKey::of("TodoModel::set_sorting"), supersedable: None }),),
            quote!(TodoModelCommand::MoveTo(by_id, ..) => Some(amboss_core::Ordered { key: amboss_core::OrderKey::by_id("lists", by_id), supersedable: Some("TodoModel::move_to") }),),
            quote!(TodoModelCommand::OpenList(by_id, ..) => Some(amboss_core::Ordered { key: amboss_core::OrderKey::by_id("TodoModel::open_list", by_id), supersedable: None }),),
        ] {
            assert!(generated.contains(&arm.to_string()), "{arm} in {generated}");
        }
        assert!(!generated.contains("Forget"), "unmarked: not ordered");
        let listed = quote! {
            pub const ORDER_GROUPS: &[amboss_core::OrderGroup] = &[
                amboss_core::OrderGroup { name: "TodoModel::set_sorting", by_id: None, members: &[amboss_core::OrderMember { command: "TodoModel::set_sorting", by_id: None, superseded: false }] },
                amboss_core::OrderGroup { name: "lists", by_id: Some("ListId"), members: &[amboss_core::OrderMember { command: "TodoModel::move_to", by_id: Some("list"), superseded: true }] },
                amboss_core::OrderGroup { name: "TodoModel::open_list", by_id: Some("ListId"), members: &[amboss_core::OrderMember { command: "TodoModel::open_list", by_id: Some("list"), superseded: false }] }
            ];
        };
        assert!(
            generated.contains(&listed.to_string()),
            "{listed} in {generated}"
        );
        assert!(
            amboss_core_impls(&[])
                .to_string()
                .contains("fn ordered_on (& self) -> Option < amboss_core :: Ordered > { None }"),
            "no mark: nothing ordered"
        );

        for (refused_mark, says) in [
            (quote!(#[ordered(by_id = item)]), "names no argument"),
            (quote!(#[ordered(by = list)]), "`#[ordered]` takes"),
            (
                quote!(#[ordered(lists, after = list)]),
                "`#[ordered]` takes",
            ),
        ] {
            let ast: syn::File = syn::parse_quote! {
                impl TodoModel {
                    #refused_mark
                    pub fn move_to(&mut self, list: ListId) {}
                }
            };
            let refused = super::ordered_commands(&model, &ast).expect_err("refused");
            assert!(refused.to_string().contains(says), "{refused}");
        }

        // A group's commands across models, all by one type: one order.
        // One by another type, or by nothing, keeps no order with the
        // others – refused, naming both.
        let lists = PascalCaseIdent::from("TodoListsModel");
        let groups = |lists_ast: syn::File| {
            let todo: syn::File = syn::parse_quote! {
                impl TodoModel {
                    #[ordered(edits, by_id = list)]
                    pub fn show_item(&mut self, list: ListId, item: u32) {}
                }
            };
            [(model.clone(), todo), (lists.clone(), lists_ast)]
                .iter()
                .map(|(model, ast)| super::ordered_commands(model, ast))
                .collect::<syn::Result<Vec<_>>>()
                .map(|ordered| ordered.concat())
                .and_then(|ordered| super::check_order_groups(&ordered))
        };
        groups(syn::parse_quote! {
            impl TodoListsModel {
                #[ordered(edits, by_id = of_list)]
                pub fn undo(&mut self, of_list: ListId) {}
            }
        })
        .expect("one type, whatever the argument's name");
        for (lists_ast, says) in [
            (
                syn::parse_quote! {
                    impl TodoListsModel {
                        #[ordered(edits, by_id = item)]
                        pub fn set_text(&mut self, list: ListId, item: u32) {}
                    }
                },
                "Different types in order group `edits`: `TodoModel::show_item` orders by `list: ListId`, `TodoListsModel::set_text` by `item: u32`",
            ),
            (
                syn::parse_quote! {
                    impl TodoListsModel {
                        #[ordered(edits)]
                        pub fn tidy(&mut self) {}
                    }
                },
                "`TodoListsModel::tidy` by nothing",
            ),
        ] {
            let refused = groups(lists_ast).expect_err("refused");
            assert!(refused.to_string().contains(says), "{refused}");
        }

        let both: syn::File = syn::parse_quote! {
            impl TodoModel {
                #[internal]
                #[ordered]
                pub fn settle(&mut self) {}
            }
        };
        let refused = super::ordered_commands(&model, &both).expect_err("refused");
        assert!(
            refused.to_string().contains("cannot be `#[ordered]`"),
            "{refused}"
        );
    }

    // Scenario: an item's edits keep their order per list and item – a
    // composite id, as a database's key of several columns: the mark names
    // both arguments, the event's key hashes both in the order named,
    // wherever they stand in the command's variant; the group lists the
    // id's types. A group's commands must name the same types in the same
    // order.
    #[test]
    fn an_id_of_several_arguments_orders_by_all_of_them() {
        let ast: syn::File = syn::parse_quote! {
            impl TodoListsModel {
                #[ordered(item, by_id = (list, item))]
                pub fn set_text(&mut self, list: ListId, text: String, item: u32) {}
                #[ordered(item, by_id = (item, list))]
                pub fn clear_item(&mut self, item: u32, list: ListId) {}
            }
        };
        let model = PascalCaseIdent::from("TodoListsModel");
        let ordered = super::ordered_commands(&model, &ast).expect("well-formed marks");
        let generated = super::amboss_core_impls_with(
            &[],
            &ordered[..1],
            &quote!(Vec::new()),
            &quote!(Vec::new()),
            &quote!(None),
        )
        .to_string();
        let arm = quote!(TodoListsModelCommand::SetText(by_id_0, _, by_id_1, ..) => Some(amboss_core::Ordered { key: amboss_core::OrderKey::by_id("item", &(by_id_0, by_id_1)), supersedable: None }),);
        assert!(generated.contains(&arm.to_string()), "{arm} in {generated}");
        let listed = quote!(amboss_core::OrderGroup {
            name: "item",
            by_id: Some("(ListId, u32)"),
            members: &[amboss_core::OrderMember {
                command: "TodoListsModel::set_text",
                by_id: Some("list, item"),
                superseded: false
            }]
        });
        assert!(
            generated.contains(&listed.to_string()),
            "{listed} in {generated}"
        );
        let refused = super::check_order_groups(&ordered).expect_err("the ids differ");
        assert!(
            refused.to_string().contains(
                "`TodoListsModel::set_text` orders by `list: ListId`, `item: u32`, `TodoListsModel::clear_item` by `item: u32`, `list: ListId`"
            ),
            "{refused}"
        );
    }

    // Scenario: each named order group is declared with its count
    // (`order_groups: [lists = 2]`). The counts right – it builds; a group
    // with a command more, or one undeclared, or no section at all – the
    // error lists the group's commands, so the programmer sees which; a
    // declared group no command names, or one declared twice, is refused.
    // A bare `#[ordered]` is never declared.
    #[test]
    fn a_named_order_group_is_declared_with_its_count() {
        let ast: syn::File = syn::parse_quote! {
            impl TodoModel {
                #[ordered]
                pub fn set_sorting(&mut self, sorted: bool) {}
                #[ordered(lists, by_id = list)]
                pub fn show_item(&mut self, list: ListId, item: u32) {}
                #[ordered(lists, by_id = list)]
                pub fn sort(&mut self, list: ListId) {}
            }
        };
        let model = PascalCaseIdent::from("TodoModel");
        let ordered = super::ordered_commands(&model, &ast).expect("well-formed");
        let declared = |groups: proc_macro2::TokenStream| {
            syn::parse2::<crate::parsing::parse_macro_args::GenerateCoreApiArgs>(quote! {
                order_groups: [#groups]
            })
            .expect("parsed")
            .order_groups
            .expect("declared")
        };
        super::check_declared_groups(&ordered, Some(&declared(quote!(lists = 2))))
            .expect("the counts right");
        let commands = "\n  TodoModel::show_item by_id list\n  TodoModel::sort by_id list";
        for (groups, says) in [
            (
                Some(quote!(lists = 1)),
                format!("Order group `lists` has 2 commands, `order_groups:` says 1:{commands}"),
            ),
            (
                Some(quote!()),
                format!("add `lists = 2` – its commands:{commands}"),
            ),
            (
                None,
                format!(
                    "add `order_groups: [lists = 2]` to `generate_core_api`, after checking each group holds the commands it should:\nlists{commands}"
                ),
            ),
            (
                Some(quote!(lists = 2, lits = 1)),
                "Order group `lits` in `order_groups:` has no command marked `#[ordered(lits)]`"
                    .to_string(),
            ),
            (
                Some(quote!(lists = 2, lists = 2)),
                "Order group `lists` is declared twice".to_string(),
            ),
        ] {
            let groups = groups.map(declared);
            let refused =
                super::check_declared_groups(&ordered, groups.as_deref()).expect_err("refused");
            assert!(refused.to_string().contains(&says), "{refused}");
        }
        let bare_only = &ordered[..1];
        super::check_declared_groups(bare_only, None).expect("no named group, nothing to declare");
    }
}
