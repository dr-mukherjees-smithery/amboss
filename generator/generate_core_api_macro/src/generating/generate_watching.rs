//! Watching: a function watches the fields it borrows `&` – a model
//! borrowed whole (`&self`, `&OtherModel`) all of that model's, a
//! `#[field]` parameter its field. A view watches by nature (`ViewKind::
//! watches`, its stale notice); a command marked `#[watch]` is a
//! **watcher**: after a step whose flags cover what it watches the runtime
//! fires it (`amboss_core::CoreEvent::watchers_of`). There is no list to
//! write: its `&` parameters are the list, and what it borrows `&mut` it
//! changes, never watches – `&mut` and `Ok` count as a change always.

use parse_rust_file_macro::parsing::extract_type::PascalCaseIdent;
use proc_macro2::TokenStream;
use quote::{format_ident, quote};

use crate::generating::cqrs_data::{ArgSource, Cqrs, CqrsSig, Receiver};
use crate::generating::generate_event_outcome::field_flag_ident;
use crate::parsing::basic_parsing::{ParsedDomain, ParsedModel};

/// The mark of a watcher.
pub(crate) const WATCH: &str = "watch";

/// What a function borrows of a model: the model whole, or one field of it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Touch {
    pub(crate) model: String,
    pub(crate) field: Option<String>,
}

impl Touch {
    fn whole(model: &impl std::fmt::Display) -> Self {
        Self {
            model: model.to_string(),
            field: None,
        }
    }

    /// Whether a change of `self` reaches `other`, as
    /// `UpdatedModelsFlag::covers`: the same, a field of the model the
    /// other is whole, the whole model of the other's field.
    pub(crate) fn covers(&self, other: &Touch) -> bool {
        self.model == other.model
            && (self.field.is_none() || other.field.is_none() || self.field == other.field)
    }

    /// The flag that names it, `UpdatedModelsFlag::<this>`.
    fn flag(&self) -> syn::Ident {
        match &self.field {
            Some(field) => field_flag_ident(&self.model, field),
            None => format_ident!("{}", self.model),
        }
    }
}

impl std::fmt::Display for Touch {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.field {
            Some(field) => write!(formatter, "{}.{field}", self.model),
            None => write!(formatter, "{}", self.model),
        }
    }
}

/// The model a borrowed argument names (`&Model`, `&mut Model`) – one of
/// `models` – and whether it is borrowed `&mut`.
fn borrowed_model(ty: &syn::Type, models: &[String]) -> Option<(String, bool)> {
    match ty {
        syn::Type::Reference(reference) => match &*reference.elem {
            syn::Type::Path(path) => path
                .path
                .segments
                .last()
                .map(|segment| segment.ident.to_string())
                .filter(|named| models.contains(named))
                .map(|named| (named, reference.mutability.is_some())),
            _ => None,
        },
        syn::Type::Paren(paren) => borrowed_model(&paren.elem, models),
        syn::Type::Group(group) => borrowed_model(&group.elem, models),
        _ => None,
    }
}

/// What `signature` – a function of `model` – borrows, `&mut` (`true`) or
/// `&` (`false`): its own model by the receiver, other models whole, fields.
/// Capabilities and the run are no model's.
pub(crate) fn borrows_of(
    model: &PascalCaseIdent,
    signature: &CqrsSig,
    models: &[String],
) -> Vec<(Touch, bool)> {
    let own = match signature.receiver {
        Receiver::None => None,
        Receiver::Ref => Some((Touch::whole(model), false)),
        Receiver::RefMut => Some((Touch::whole(model), true)),
    };
    own.into_iter()
        .chain(signature.input.iter().filter_map(|arg| {
            match &arg.source {
                ArgSource::Event => None,
                ArgSource::Field(field) => Some((
                    Touch {
                        model: field.model.to_string(),
                        field: Some(field.field.to_string()),
                    },
                    field.mutable,
                )),
                ArgSource::ByType => borrowed_model(&arg.tipe, models)
                    .filter(|(named, _)| *named != model.to_string())
                    .map(|(named, mutable)| (Touch::whole(&named), mutable)),
            }
        }))
        .collect()
}

/// What a command marked `#[watch]` is fired by: its model, its name, and
/// the borrows it reads – in its parameters' order.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Watching {
    pub(crate) model: PascalCaseIdent,
    pub(crate) command: syn::Ident,
    pub(crate) watches: Vec<Touch>,
}

impl Watching {
    /// `<Model>::<command>`: how the runtime names it.
    pub(crate) fn name(&self) -> String {
        format!("{}::{}", self.model, self.command)
    }
}

/// The attribute `mark` of `function`, by its last path segment.
pub(crate) fn attribute<'a>(
    function: &'a syn::ImplItemFn,
    mark: &str,
) -> Option<&'a syn::Attribute> {
    function.attrs.iter().find(|attr| {
        attr.path()
            .segments
            .last()
            .is_some_and(|segment| segment.ident == mark)
    })
}

/// The functions of a model's file, in its file's order.
pub(crate) fn functions(domain: &ParsedDomain) -> impl Iterator<Item = &syn::ImplItemFn> {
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
}

/// Whether `signature` takes the run of a job's step (`run: &JobRun`).
fn takes_run(signature: &CqrsSig) -> bool {
    signature.input.iter().any(|arg| match &arg.tipe {
        syn::Type::Reference(reference) => matches!(&*reference.elem, syn::Type::Path(path)
            if path.path.segments.last().is_some_and(|segment| segment.ident
                == crate::generating::generate_cqrs_api::JOB_RUN)),
        _ => false,
    })
}

/// Every command marked `#[watch]`, the models by name and a model's in
/// its file's order, with what it watches.
///
/// # Errors
/// A watcher that is no command, takes an event argument or the run of a
/// job's step, carries a mark that a watcher cannot (`#[internal]` – it is
/// internal by itself –, `#[job_run]`, `#[job_check]`, `#[platform_event]`,
/// `#[ordered]`), names anything in its mark, or watches nothing.
pub(crate) fn watchers(
    parsed_domains: &[ParsedDomain],
    parsed_models: &[ParsedModel],
) -> syn::Result<Vec<Watching>> {
    let models: Vec<String> = parsed_models
        .iter()
        .map(|model| model.ident.to_string())
        .collect();
    parsed_domains
        .iter()
        .flat_map(|domain| {
            let model = parsed_models
                .iter()
                .find(|model| model.ident == domain.domain_model_ident);
            functions(domain)
                .filter_map(|function| attribute(function, WATCH).map(|mark| (function, mark)))
                .map(move |(function, mark)| (domain, model, function, mark))
        })
        .map(|(domain, model, function, mark)| {
            let name = &function.sig.ident;
            let named = format!("{}::{name}", domain.domain_model_ident);
            let refused = |why: &str| -> syn::Result<Watching> {
                Err(syn::Error::new_spanned(name, format!("`{named}`: {why}")))
            };
            if !matches!(mark.meta, syn::Meta::Path(_)) {
                return refused(
                    "`#[watch]` takes nothing – what the command borrows `&` is what it watches",
                );
            }
            let refusals = [
                (
                    "internal",
                    "a watcher is internal by itself – only the runtime fires it: delete `#[internal]`",
                ),
                (
                    "job_run",
                    "a watcher is no job's run: the runtime fires it when what it watches changed, a job's run when its thing is due",
                ),
                (
                    "job_check",
                    "a watcher is a command, a `#[job_check]` a question: one function cannot be both",
                ),
                (
                    "platform_event",
                    "a watcher takes no platform events: it is fired by a change, a `#[platform_event]` command by what a platform observed",
                ),
                (
                    "ordered",
                    "a watcher cannot be `#[ordered]`: only the runtime fires it, there is no shell order to keep",
                ),
            ];
            if let Some((_, why)) = refusals
                .iter()
                .find(|(other, _)| attribute(function, other).is_some())
            {
                return refused(why);
            }
            let Some(signature) = model
                .into_iter()
                .flat_map(|model| &model.cqrs_commands)
                .map(Cqrs::signature)
                .find(|signature| *name == signature.fn_ident.to_string())
            else {
                return refused(
                    "a watcher is a command – it returns `Result<EventOutcome, _>`, which the runtime fires",
                );
            };
            if signature.input.iter().any(|arg| arg.is_event_arg()) {
                return refused(
                    "a watcher takes no event argument – the runtime fires it with none: what it needs it borrows (`&self`, `&OtherModel`, `#[field]`)",
                );
            }
            if takes_run(signature) {
                return refused(
                    "a watcher takes no `&JobRun`: a firing is no job's run – a write is a job's (`#[job_run]`)",
                );
            }
            let watches: Vec<Touch> = borrows_of(&domain.domain_model_ident, signature, &models)
                .into_iter()
                .filter(|(_, mutable)| !mutable)
                .map(|(touch, _)| touch)
                .collect();
            if watches.is_empty() {
                return refused(
                    "a watcher watches what it borrows `&` – `&self`, `&OtherModel`, a `#[field]` parameter –, and this one borrows nothing so",
                );
            }
            Ok(Watching {
                model: domain.domain_model_ident.clone(),
                command: name.clone(),
                watches,
            })
        })
        .collect()
}

/// The body of `CoreEvent::watchers_of`: each watcher whose watched flags
/// one of `changed` covers, in the order of `watchers`.
pub(crate) fn generate_watchers_of(watchers: &[Watching]) -> TokenStream {
    let count = watchers.len();
    let rows = watchers.iter().map(|watching| {
        let name = watching.name();
        let flags = watching.watches.iter().map(Touch::flag);
        let commands = format_ident!("{}Command", watching.model.to_string());
        let variant: syn::Ident = PascalCaseIdent::from(watching.command.to_string()).into();
        quote!((#name, &[#(UpdatedModelsFlag::#flags),*], || Events::from(#commands::#variant)))
    });
    quote! {
        let watchers: [(&'static str, &[UpdatedModelsFlag], fn() -> Events); #count] = [#(#rows),*];
        watchers
            .into_iter()
            .filter(|(_, watches, _)| {
                watches
                    .iter()
                    .any(|watched| changed.iter().any(|flag| watched.covers(flag)))
            })
            .map(|(name, _, event)| amboss_core::Watcher { name, event: event() })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use parse_rust_file_macro::parsing::extract_type::PascalCaseIdent;
    use parse_rust_file_macro::parsing::read_rust_files::{ParsedFile, SourceCodeString};
    use pretty_assertions::assert_eq;
    use quote::quote;
    use syn::parse_quote;

    use super::*;
    use crate::parsing::basic_parsing::{parse_domains, parse_models};

    const SHELF: &str = r#"
        #[derive(Default, amboss_generator::Model)]
        pub struct ShelfModel {
            #[persist]
            pub books: Vec<String>,
            #[ephemeral]
            pub lent: u32,
        }
        pub enum ShelfModelProcessingError { Refused }
        #[amboss_generator::model]
        impl ShelfModel {
            pub fn shelve(&mut self) -> Result<EventOutcome, ShelfModelProcessingError> { todo!() }
        }
    "#;

    /// A tally model whose `impl` holds `functions`, beside the shelf.
    fn tally_with(functions: &str) -> String {
        format!(
            r#"
            #[derive(Default, amboss_generator::Model)]
            pub struct TallyModel {{
                #[persist]
                pub tallies: Vec<u32>,
                #[ephemeral]
                pub total: u32,
            }}
            pub enum TallyModelProcessingError {{ Refused }}
            #[amboss_generator::model]
            impl TallyModel {{
                {functions}
            }}
            "#
        )
    }

    fn watchers_in(functions: &str) -> syn::Result<Vec<Watching>> {
        let files = [
            ("shelf_model", SHELF.to_string()),
            ("tally_model", tally_with(functions)),
        ]
        .map(|(module, source)| ParsedFile {
            base_path: syn::parse_str(&format!("crate::{module}")).expect("a path"),
            source_code: SourceCodeString(source),
        });
        let domains = parse_domains(&files);
        let models = parse_models(&domains)?;
        watchers(&domains, &models)
    }

    fn refusal(functions: &str) -> String {
        watchers_in(functions)
            .err()
            .map(|error| error.to_string())
            .unwrap_or_default()
    }

    fn touch(model: &str, field: Option<&str>) -> Touch {
        Touch {
            model: model.to_string(),
            field: field.map(str::to_string),
        }
    }

    // Scenario: a watcher of the tallies' total borrows its own model's
    // `tallies` `&` and its `total` `&mut`, and the shelf whole `&`: it
    // watches the tallies and the shelf – what it changes, the total, it
    // does not: a field is borrowed once, so its own change never fires
    // it.
    #[test]
    fn a_watcher_watches_what_it_borrows_to_read() {
        let watchers = watchers_in(
            "#[amboss_generator::watch]
             pub fn note_total(#[field] tallies: &Vec<u32>, #[field] total: &mut u32, shelf: &ShelfModel) -> Result<EventOutcome, TallyModelProcessingError> { todo!() }",
        )
        .expect("a watcher");
        assert_eq!(
            watchers,
            vec![Watching {
                model: PascalCaseIdent::from("TallyModel"),
                command: parse_quote!(note_total),
                watches: vec![
                    touch("TallyModel", Some("tallies")),
                    touch("ShelfModel", None)
                ],
            }]
        );
    }

    // Scenario: `&self` is the own model whole; the shelf's `books` field
    // is that field only.
    #[test]
    fn self_is_the_whole_model() {
        let watchers = watchers_in(
            "#[amboss_generator::watch]
             pub fn recount(&self, #[field(ShelfModel.books)] books: &Vec<String>) -> Result<EventOutcome, TallyModelProcessingError> { todo!() }",
        )
        .expect("a watcher");
        assert_eq!(
            watchers[0].watches,
            vec![
                touch("TallyModel", None),
                touch("ShelfModel", Some("books"))
            ]
        );
    }

    // Scenario: what a watcher may not be – each refused, naming the
    // command and why.
    #[test]
    fn a_watcher_that_cannot_be_fired_as_one_is_refused() {
        let cases = [
            (
                "#[amboss_generator::watch] pub fn note(&self, key: u32) -> Result<EventOutcome, TallyModelProcessingError> { todo!() }",
                "takes no event argument",
            ),
            (
                "#[amboss_generator::watch] pub fn note(&self, run: &amboss_core::JobRun) -> Result<EventOutcome, TallyModelProcessingError> { todo!() }",
                "takes no `&JobRun`",
            ),
            (
                "#[amboss_generator::watch] #[amboss_generator::internal] pub fn note(&self) -> Result<EventOutcome, TallyModelProcessingError> { todo!() }",
                "internal by itself",
            ),
            (
                "#[amboss_generator::watch] #[amboss_generator::ordered] pub fn note(&self) -> Result<EventOutcome, TallyModelProcessingError> { todo!() }",
                "cannot be `#[ordered]`",
            ),
            (
                "#[amboss_generator::watch] pub fn note(&self) -> Result<u32, TallyModelProcessingError> { todo!() }",
                "a watcher is a command",
            ),
            (
                "#[amboss_generator::watch] pub fn note(#[field] total: &mut u32) -> Result<EventOutcome, TallyModelProcessingError> { todo!() }",
                "borrows nothing so",
            ),
            (
                "#[amboss_generator::watch(tallies)] pub fn note(&self) -> Result<EventOutcome, TallyModelProcessingError> { todo!() }",
                "takes nothing",
            ),
        ];
        for (function, why) in cases {
            let refused = refusal(function);
            assert!(
                refused.starts_with("`TallyModel::note`: ") && refused.contains(why),
                "{function}: {refused}"
            );
        }
    }

    // Scenario: the runtime's question – which watchers a step's flags
    // fire – is one row per watcher: its name, its flags, its event.
    #[test]
    fn watchers_of_lists_each_watcher_with_its_flags() {
        let watchers = watchers_in(
            "#[amboss_generator::watch]
             pub fn note_total(#[field] tallies: &Vec<u32>, #[field] total: &mut u32) -> Result<EventOutcome, TallyModelProcessingError> { todo!() }",
        )
        .expect("a watcher");
        let body = generate_watchers_of(&watchers).to_string();
        let row = quote!((
            "TallyModel::note_total",
            &[UpdatedModelsFlag::TallyModelTallies],
            || Events::from(TallyModelCommand::NoteTotal)
        ))
        .to_string();
        assert!(body.contains(&row), "{body}");
        let none = generate_watchers_of(&[]).to_string();
        assert!(none.contains("0usize] = [] ;"), "{none}");
    }
}
