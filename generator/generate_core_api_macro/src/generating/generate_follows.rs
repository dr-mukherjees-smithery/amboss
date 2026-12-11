//! Declared follow-ups: a command marked `#[follows(count,
//! OutsideModel::ring)]` names the commands that may follow it – its own
//! model's by the function's name, another model's as `Model::function`.
//! It returns an outcome of its follow-up type, `EventOutcome<<Model>
//! <Command>FollowUps>`, an enum with a variant per command named (the
//! own model's `Count(u64)`, another's `OutsideModelRing(u64)`, the
//! command's event arguments): a follow-up or an `on_result` closure of
//! that outcome names those commands, or it does not compile. A command
//! without the mark returns `EventOutcome` and may name any event.

use parse_rust_file_macro::parsing::extract_type::PascalCaseIdent;
use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::punctuated::Punctuated;

use crate::generating::cqrs_data::{Cqrs, CqrsSig};
use crate::generating::generate_watching::{attribute, functions};
use crate::parsing::basic_parsing::{ParsedDomain, ParsedModel};

/// The mark of a command that declares its follow-ups.
pub(crate) const FOLLOWS: &str = "follows";

/// A command a declared follow-up names: its model, its function, the
/// types of its event arguments.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Target {
    pub(crate) model: PascalCaseIdent,
    pub(crate) command: syn::Ident,
    pub(crate) arguments: Vec<syn::Type>,
}

impl Target {
    /// Its variant in the follow-up type of a command of `own`: the
    /// command's name, another model's prefixed with that model.
    fn variant(&self, own: &PascalCaseIdent) -> syn::Ident {
        let command = PascalCaseIdent::from(self.command.to_string());
        if self.model == *own {
            command.into()
        } else {
            format_ident!("{}{}", self.model.to_string(), command.to_string())
        }
    }

    /// Its variant in its model's command enum.
    fn command_variant(&self) -> syn::Ident {
        PascalCaseIdent::from(self.command.to_string()).into()
    }
}

/// A command marked `#[follows(…)]` and the commands it names, in the
/// mark's order.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Follows {
    pub(crate) model: PascalCaseIdent,
    pub(crate) command: syn::Ident,
    pub(crate) targets: Vec<Target>,
}

impl Follows {
    /// `<Model><Command>FollowUps`, its follow-up type.
    pub(crate) fn type_ident(&self) -> syn::Ident {
        follow_up_type(&self.model, &self.command)
    }
}

/// The follow-up type of `model`'s `command`.
fn follow_up_type(model: &PascalCaseIdent, command: &syn::Ident) -> syn::Ident {
    format_ident!(
        "{}{}FollowUps",
        model.to_string(),
        PascalCaseIdent::from(command.to_string()).to_string()
    )
}

/// The type argument of `EventOutcome<…>`, if the outcome has one.
fn outcome_argument(output: &syn::Type) -> Option<&syn::Type> {
    let syn::Type::Path(path) = output else {
        return None;
    };
    let last = path.path.segments.last()?;
    match &last.arguments {
        syn::PathArguments::AngleBracketed(arguments) => {
            arguments.args.iter().find_map(|argument| match argument {
                syn::GenericArgument::Type(tipe) => Some(tipe),
                _ => None,
            })
        }
        _ => None,
    }
}

/// Whether `tipe` names `ident`, by its last path segment.
fn names(tipe: &syn::Type, ident: &syn::Ident) -> bool {
    matches!(tipe, syn::Type::Path(path)
        if path.path.segments.last().is_some_and(|last| last.ident == *ident && last.arguments.is_empty()))
}

/// The command `named` in the mark of a command of `own`: `function` of
/// the own model, `Model::function` of another (or of the own).
fn target(
    named: &syn::Path,
    own: &PascalCaseIdent,
    parsed_models: &[ParsedModel],
) -> Result<Target, String> {
    let segments: Vec<&syn::Ident> = named
        .segments
        .iter()
        .map(|segment| &segment.ident)
        .collect();
    let (model, command) = match segments.as_slice() {
        [command] => (own.clone(), *command),
        [model, command] => (PascalCaseIdent::from(model.to_string()), *command),
        _ => {
            return Err(format!(
                "`{}`: name a command of this model by its function (`count`), another model's as `Model::function`",
                quote!(#named).to_string().replace(' ', "")
            ));
        }
    };
    let Some(parsed) = parsed_models.iter().find(|parsed| parsed.ident == model) else {
        return Err(format!("`{model}` is no model of this app"));
    };
    let is = |cqrs: &[Cqrs]| -> Option<CqrsSig> {
        cqrs.iter()
            .map(Cqrs::signature)
            .find(|signature| *command == signature.fn_ident.to_string())
            .cloned()
    };
    if let Some(signature) = is(&parsed.cqrs_commands) {
        return Ok(Target {
            model,
            command: command.clone(),
            arguments: signature
                .input
                .iter()
                .filter(|arg| arg.is_event_arg())
                .map(|arg| arg.tipe.clone())
                .collect(),
        });
    }
    if is(&parsed.cqrs_queries).is_some() {
        return Err(format!(
            "`{model}::{command}` is a query: only a command follows"
        ));
    }
    Err(format!("`{model}` has no command `{command}`"))
}

/// Every command marked `#[follows(…)]`, the models by name and a model's
/// in its file's order, with the commands it names.
///
/// # Errors
/// A mark without its list, a name that is no command of the app – a
/// query, an unknown model or function –, a command named twice, two
/// names that make one variant; a marked function that is no command or
/// does not return an outcome of its follow-up type; a command returning
/// an outcome of a follow-up type without the mark.
pub(crate) fn follows(
    parsed_domains: &[ParsedDomain],
    parsed_models: &[ParsedModel],
) -> syn::Result<Vec<Follows>> {
    let marked: Vec<Follows> = parsed_domains
        .iter()
        .flat_map(|domain| {
            functions(domain)
                .filter_map(|function| attribute(function, FOLLOWS).map(|mark| (function, mark)))
                .map(move |(function, mark)| (domain, function, mark))
        })
        .map(|(domain, function, mark)| marked_follows(domain, function, mark, parsed_models))
        .collect::<syn::Result<_>>()?;
    undeclared(parsed_models, &marked)?;
    Ok(marked)
}

/// The follow-ups `function` of `domain`'s model declares in `mark`.
fn marked_follows(
    domain: &ParsedDomain,
    function: &syn::ImplItemFn,
    mark: &syn::Attribute,
    parsed_models: &[ParsedModel],
) -> syn::Result<Follows> {
    let own = &domain.domain_model_ident;
    let name = &function.sig.ident;
    let refused = |why: String| syn::Error::new_spanned(name, format!("`{own}::{name}`: {why}"));
    let syn::Meta::List(list) = &mark.meta else {
        return Err(refused(
            "`#[follows(…)]` names the commands that may follow: `#[follows(count, OtherModel::ring)]` – `#[follows()]` when none may".to_string(),
        ));
    };
    let named = list
        .parse_args_with(Punctuated::<syn::Path, syn::Token![,]>::parse_terminated)
        .map_err(|error| refused(format!("`#[follows(…)]` names commands: {error}")))?;
    let signature = parsed_models
        .iter()
        .find(|parsed| parsed.ident == *own)
        .into_iter()
        .flat_map(|parsed| &parsed.cqrs_commands)
        .map(Cqrs::signature)
        .find(|signature| *name == signature.fn_ident.to_string())
        .ok_or_else(|| {
            refused(
                "only a command declares its follow-ups – it returns `Result<EventOutcome<…>, _>`"
                    .to_string(),
            )
        })?;
    let follows = Follows {
        model: own.clone(),
        command: name.clone(),
        targets: named
            .iter()
            .map(|named| target(named, own, parsed_models).map_err(&refused))
            .collect::<syn::Result<_>>()?,
    };
    let type_ident = follows.type_ident();
    if !outcome_argument(&signature.output).is_some_and(|argument| names(argument, &type_ident)) {
        return Err(refused(format!(
            "a command that declares its follow-ups returns an outcome of its follow-up type: `Result<EventOutcome<{type_ident}>, _>`"
        )));
    }
    let mut seen: Vec<(String, String)> = Vec::new();
    for target in &follows.targets {
        let key = (target.model.to_string(), target.command.to_string());
        if seen.contains(&key) {
            return Err(refused(format!(
                "`{}::{}` is named twice",
                target.model, target.command
            )));
        }
        seen.push(key);
    }
    let mut variants: Vec<String> = Vec::new();
    for target in &follows.targets {
        let variant = target.variant(own).to_string();
        if variants.contains(&variant) {
            return Err(refused(format!(
                "two of its follow-ups make the variant `{type_ident}::{variant}`: name one by its model, `{own}::…`, or rename a command"
            )));
        }
        variants.push(variant);
    }
    Ok(follows)
}

/// Refuses a command that returns an outcome of a follow-up type but
/// declares none.
fn undeclared(parsed_models: &[ParsedModel], marked: &[Follows]) -> syn::Result<()> {
    parsed_models
        .iter()
        .flat_map(|parsed| {
            parsed
                .cqrs_commands
                .iter()
                .map(Cqrs::signature)
                .map(move |signature| (parsed, signature))
        })
        .filter(|(_, signature)| outcome_argument(&signature.output).is_some())
        .find(|(parsed, signature)| {
            !marked.iter().any(|follows| {
                follows.model == parsed.ident && follows.command == signature.fn_ident.to_string()
            })
        })
        .map_or(Ok(()), |(parsed, signature)| {
            let command: syn::Ident = signature.fn_ident.clone().into();
            Err(syn::Error::new_spanned(
                &signature.output,
                format!(
                    "`{}::{command}` returns an outcome of a follow-up type but declares none: mark it `#[amboss_generator::follows(…)]` – its type is `{}` –, or return `EventOutcome`",
                    parsed.ident,
                    follow_up_type(&parsed.ident, &command)
                ),
            ))
        })
}

/// Each command's follow-up type: the enum, its conversion into `Events`,
/// the constructors of its outcomes and what an `on_result` closure of
/// them may return.
pub(crate) fn generate_follow_up_types(follows: &[Follows]) -> TokenStream {
    let types = follows.iter().map(|follows| {
        let ident = follows.type_ident();
        let doc = format!(
            "What may follow `{}::{}`: the commands its `#[follows(…)]` names.",
            follows.model, follows.command
        );
        let variants = follows.targets.iter().map(|target| {
            let variant = target.variant(&follows.model);
            let arguments = &target.arguments;
            if arguments.is_empty() {
                quote!(#variant)
            } else {
                quote!(#variant(#(#arguments),*))
            }
        });
        let arms = follows.targets.iter().map(|target| {
            let variant = target.variant(&follows.model);
            let commands = format_ident!("{}Command", target.model.to_string());
            let command = target.command_variant();
            let values: Vec<syn::Ident> = (0..target.arguments.len())
                .map(|at| format_ident!("arg{at}"))
                .collect();
            if values.is_empty() {
                quote!(#ident::#variant => Events::from(#commands::#command))
            } else {
                quote!(#ident::#variant(#(#values),*) => Events::from(#commands::#command(#(#values),*)))
            }
        });
        quote! {
            #[doc = #doc]
            #[derive(Clone, Debug, Serialize, Deserialize)]
            pub enum #ident {
                #(#variants,)*
            }

            impl From<#ident> for Events {
                fn from(follow_up: #ident) -> Self {
                    match follow_up {
                        #(#arms),*
                    }
                }
            }

            impl #ident {
                /// An outcome to name calls on and follow-ups of this type,
                /// ended by `no_further_follow_ups()`.
                pub fn plan() -> OutcomeBuilderEffectsTrigger<(), Self> {
                    OutcomeBuilderEffectsTrigger::new(OutcomeBuilder::new(Vec::new()))
                }

                pub fn no_further_follow_ups() -> EventOutcome<Self> {
                    OutcomeBuilder::new(Vec::new()).complete()
                }

                /// As [`EventOutcome::follow_up_events_in_sequence`].
                pub fn follow_up_events_in_sequence<I, E>(events: I) -> OutcomeBuilderEffectsTrigger<(), Self>
                where
                    I: IntoIterator<Item = E>,
                    E: Into<Self>,
                {
                    Self::plan().follow_up_events_in_sequence(events)
                }

                /// As [`EventOutcome::follow_up_events_in_parallel`].
                pub fn follow_up_events_in_parallel<I, E>(events: I) -> OutcomeBuilderEffectsTrigger<(), Self>
                where
                    I: IntoIterator<Item = E>,
                    E: Into<Self>,
                {
                    Self::plan().follow_up_events_in_parallel(events)
                }

                /// As [`EventOutcome::follow_up_events_once_saved`].
                pub fn follow_up_events_once_saved<I, E>(events: I) -> OutcomeBuilderEffectsTrigger<(), Self>
                where
                    I: IntoIterator<Item = E>,
                    E: Into<Self>,
                {
                    Self::plan().follow_up_events_once_saved(events)
                }
            }

            impl IntoFollowUps<#ident> for #ident {
                fn into_follow_ups(self) -> Vec<Events> {
                    vec![self.into()]
                }
            }

            impl IntoFollowUps<#ident> for Vec<#ident> {
                fn into_follow_ups(self) -> Vec<Events> {
                    self.into_iter().map(Into::into).collect()
                }
            }

            impl<const N: usize> IntoFollowUps<#ident> for [#ident; N] {
                fn into_follow_ups(self) -> Vec<Events> {
                    self.into_iter().map(Into::into).collect()
                }
            }
        }
    });
    quote!(#(#types)*)
}

#[cfg(test)]
mod tests {
    use parse_rust_file_macro::parsing::read_rust_files::{ParsedFile, SourceCodeString};
    use pretty_assertions::assert_eq;
    use syn::parse_quote;

    use super::*;
    use crate::parsing::basic_parsing::{parse_domains, parse_models};

    const BELL: &str = r#"
        #[derive(Default, amboss_generator::Model)]
        pub struct BellModel {
            #[ephemeral]
            pub rings: u32,
        }
        pub enum BellModelProcessingError { Refused }
        #[amboss_generator::model]
        impl BellModel {
            pub fn ring(&mut self, times: u32) -> Result<EventOutcome, BellModelProcessingError> { todo!() }
            pub fn rings(&self) -> Result<u32, BellModelProcessingError> { todo!() }
        }
    "#;

    /// A ledger model whose `impl` holds `functions`, beside the bell.
    fn ledger_with(functions: &str) -> String {
        format!(
            r#"
            #[derive(Default, amboss_generator::Model)]
            pub struct LedgerModel {{
                #[ephemeral]
                pub entries: Vec<u32>,
            }}
            pub enum LedgerModelProcessingError {{ Refused }}
            #[amboss_generator::model]
            impl LedgerModel {{
                pub fn note(&mut self, value: u32, twice: bool) -> Result<EventOutcome, LedgerModelProcessingError> {{ todo!() }}
                pub fn clear(&mut self) -> Result<EventOutcome, LedgerModelProcessingError> {{ todo!() }}
                {functions}
            }}
            "#
        )
    }

    fn follows_in(functions: &str) -> syn::Result<Vec<Follows>> {
        let files = [
            ("bell_model", BELL.to_string()),
            ("ledger_model", ledger_with(functions)),
        ]
        .map(|(module, source)| ParsedFile {
            base_path: syn::parse_str(&format!("crate::{module}")).expect("a path"),
            source_code: SourceCodeString(source),
        });
        let domains = parse_domains(&files);
        let models = parse_models(&domains)?;
        follows(&domains, &models)
    }

    fn refusal(functions: &str) -> String {
        follows_in(functions)
            .err()
            .map(|error| error.to_string())
            .unwrap_or_default()
    }

    // Scenario: a ledger command declares two follow-ups, its own model's
    // `note` by the function's name and the bell's `ring` by its model's:
    // each with its event arguments' types, in the mark's order.
    #[test]
    fn a_mark_names_the_commands_that_may_follow() {
        let follows = follows_in(
            "#[amboss_generator::follows(note, BellModel::ring)]
             pub fn tally(&mut self) -> Result<EventOutcome<LedgerModelTallyFollowUps>, LedgerModelProcessingError> { todo!() }",
        )
        .expect("declared follow-ups");
        assert_eq!(
            follows,
            vec![Follows {
                model: PascalCaseIdent::from("LedgerModel"),
                command: parse_quote!(tally),
                targets: vec![
                    Target {
                        model: PascalCaseIdent::from("LedgerModel"),
                        command: parse_quote!(note),
                        arguments: vec![parse_quote!(u32), parse_quote!(bool)],
                    },
                    Target {
                        model: PascalCaseIdent::from("BellModel"),
                        command: parse_quote!(ring),
                        arguments: vec![parse_quote!(u32)],
                    },
                ],
            }]
        );
    }

    // Scenario: the follow-up type of that command – a variant per command
    // named, the own model's by its name, the bell's prefixed – turns
    // each into the command it names.
    #[test]
    fn the_follow_up_type_has_a_variant_per_command_named() {
        let follows = follows_in(
            "#[amboss_generator::follows(note, BellModel::ring, clear)]
             pub fn tally(&mut self) -> Result<EventOutcome<LedgerModelTallyFollowUps>, LedgerModelProcessingError> { todo!() }",
        )
        .expect("declared follow-ups");
        let generated = generate_follow_up_types(&follows).to_string();
        for expected in [
            quote!(
                pub enum LedgerModelTallyFollowUps {
                    Note(u32, bool),
                    BellModelRing(u32),
                    Clear,
                }
            ),
            quote!(LedgerModelTallyFollowUps::Note(arg0, arg1) => Events::from(LedgerModelCommand::Note(arg0, arg1))),
            quote!(LedgerModelTallyFollowUps::BellModelRing(arg0) => Events::from(BellModelCommand::Ring(arg0))),
            quote!(LedgerModelTallyFollowUps::Clear => Events::from(LedgerModelCommand::Clear)),
            quote!(impl IntoFollowUps<LedgerModelTallyFollowUps> for LedgerModelTallyFollowUps),
        ] {
            assert!(
                generated.contains(&expected.to_string()),
                "{expected}\nnot in\n{generated}"
            );
        }
    }

    // Scenario: `#[follows()]` declares that nothing follows: an empty
    // type, its outcome names no follow-up.
    #[test]
    fn an_empty_mark_declares_that_nothing_follows() {
        let follows = follows_in(
            "#[amboss_generator::follows()]
             pub fn tally(&mut self) -> Result<EventOutcome<LedgerModelTallyFollowUps>, LedgerModelProcessingError> { todo!() }",
        )
        .expect("declared follow-ups");
        assert!(follows[0].targets.is_empty());
    }

    // Scenario: what a declaration may not be – each refused, naming the
    // command and why.
    #[test]
    fn a_declaration_that_cannot_hold_is_refused() {
        let returns_typed = "-> Result<EventOutcome<LedgerModelTallyFollowUps>, LedgerModelProcessingError> { todo!() }";
        let cases = [
            (
                format!("#[amboss_generator::follows(BellModel::rings)] pub fn tally(&mut self) {returns_typed}"),
                "`LedgerModel::tally`: `BellModel::rings` is a query",
            ),
            (
                format!("#[amboss_generator::follows(BellModel::chime)] pub fn tally(&mut self) {returns_typed}"),
                "`BellModel` has no command `chime`",
            ),
            (
                format!("#[amboss_generator::follows(ShelfModel::shelve)] pub fn tally(&mut self) {returns_typed}"),
                "`ShelfModel` is no model of this app",
            ),
            (
                format!("#[amboss_generator::follows(crate::BellModel::ring)] pub fn tally(&mut self) {returns_typed}"),
                "`crate::BellModel::ring`: name a command",
            ),
            (
                format!("#[amboss_generator::follows(note, LedgerModel::note)] pub fn tally(&mut self) {returns_typed}"),
                "`LedgerModel::note` is named twice",
            ),
            (
                format!("#[amboss_generator::follows] pub fn tally(&mut self) {returns_typed}"),
                "names the commands that may follow",
            ),
            (
                "#[amboss_generator::follows(note)] pub fn tally(&mut self) -> Result<EventOutcome, LedgerModelProcessingError> { todo!() }".to_string(),
                "returns an outcome of its follow-up type: `Result<EventOutcome<LedgerModelTallyFollowUps>, _>`",
            ),
            (
                "#[amboss_generator::follows(note)] pub fn tally(&mut self) -> Result<EventOutcome<LedgerModelNoteFollowUps>, LedgerModelProcessingError> { todo!() }".to_string(),
                "`Result<EventOutcome<LedgerModelTallyFollowUps>, _>`",
            ),
            (
                "#[amboss_generator::follows(note)] pub fn tally(&self) -> Result<u32, LedgerModelProcessingError> { todo!() }".to_string(),
                "only a command declares its follow-ups",
            ),
            (
                format!("pub fn tally(&mut self) {returns_typed}"),
                "`LedgerModel::tally` returns an outcome of a follow-up type but declares none",
            ),
        ];
        for (function, why) in cases {
            let refused = refusal(&function);
            assert!(refused.contains(why), "{function}: {refused}");
        }
    }
}
