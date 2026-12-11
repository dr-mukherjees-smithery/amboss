//! The jobs an app declares (`jobs: [list_file, backup]`): for each, the
//! model's function that says what is due and by when
//! (`#[job_check(list_file)]`) and the command of a run
//! (`#[job_run(list_file)]`), which the runtime asks again until it names
//! no step. Generated from them: `jobs_due`, what the runtime asks after
//! every change.

use parse_rust_file_macro::parsing::extract_type::PascalCaseIdent;
use proc_macro2::TokenStream;
use quote::{format_ident, quote};

use crate::generating::generate_amboss_core_impls::variant_arguments;
use crate::generating::generate_cqrs_api::{JOB_RUN, detect_capability_dependency_type};
use crate::parsing::basic_parsing::ParsedDomain;

/// A function marked for a job: its model and its name.
#[derive(Debug, Clone)]
struct Marked {
    job: syn::Ident,
    model: PascalCaseIdent,
    function: syn::Ident,
    /// The arguments its variant holds.
    arguments: usize,
    /// Where it stands.
    place: Place,
}

/// Where a marked function stands: the model's file, the impl block in it
/// and the item in that block, each by its position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Place {
    domain: usize,
    block: usize,
    item: usize,
}

/// The shape a job's two functions have, as every refusal shows it.
fn shape(job: &syn::Ident) -> String {
    format!(
        "The shape:\n    #[job_check({job})]\n    pub fn {job}_due(&self) -> Result<Vec<amboss_core::JobDue<Id>>, E> {{ … }}\n    #[job_run({job})]\n    pub fn run_{job}(&mut self, id: Id, run: &amboss_core::JobRun) -> Result<EventOutcome, E> {{ … }}"
    )
}

/// The impl blocks of a model's file, each with its items.
fn blocks(domain: &ParsedDomain) -> impl Iterator<Item = &Vec<syn::ImplItem>> {
    domain.ast.items.iter().filter_map(|item| match item {
        syn::Item::Impl(item_impl) => Some(&item_impl.items),
        _ => None,
    })
}

/// The body of `CoreCapabilities::jobs_due`: every declared job's check
/// asked, each answer with the command that starts its run.
pub(crate) fn generate_jobs_due(
    parsed_domains: &[ParsedDomain],
    capabilities: &[PascalCaseIdent],
    declared: &[syn::Ident],
) -> syn::Result<TokenStream> {
    let marked = |mark: &str| -> syn::Result<Vec<Marked>> {
        parsed_domains
            .iter()
            .enumerate()
            .flat_map(|(domain_at, domain)| {
                blocks(domain)
                    .enumerate()
                    .flat_map(move |(block, items)| {
                        items.iter().enumerate().map(move |(item, of)| {
                            (
                                Place {
                                    domain: domain_at,
                                    block,
                                    item,
                                },
                                of,
                            )
                        })
                    })
                    .filter_map(|(place, item)| match item {
                        syn::ImplItem::Fn(function) => Some((place, function)),
                        _ => None,
                    })
                    .filter_map(move |(place, function)| {
                        attribute(function, mark).map(|attr| (domain, place, function, attr))
                    })
            })
            .map(|(domain, place, function, attr)| {
                let job: syn::Ident = attr.parse_args().map_err(|_| {
                    syn::Error::new_spanned(
                        attr,
                        format!("`#[{mark}(…)]` names its job: `#[{mark}(list_file)]`"),
                    )
                })?;
                if !declared.contains(&job) {
                    return Err(syn::Error::new_spanned(
                        &job,
                        format!("`{job}` is no job of this app: declare it, `jobs: [{job}]`"),
                    ));
                }
                Ok(Marked {
                    job,
                    model: domain.domain_model_ident.clone(),
                    function: function.sig.ident.clone(),
                    arguments: variant_arguments(function, &domain.domain_model_ident).count(),
                    place,
                })
                .and_then(|marked| {
                    check(function, mark, marked.arguments, capabilities).map(|()| marked)
                })
            })
            .collect()
    };
    let checks = marked("job_check")?;
    let runs = marked("job_run")?;
    let asks = declared
        .iter()
        .map(|job| {
            let one = |of: &[Marked], mark: &str| -> syn::Result<Option<Marked>> {
                let mut named = of.iter().filter(|marked| marked.job == *job);
                match (named.next(), named.next()) {
                    (Some(first), Some(second)) => Err(syn::Error::new_spanned(
                        &second.function,
                        format!(
                            "the job `{job}` has two `#[{mark}({job})]` functions: `{}::{}` and `{}::{}`",
                            first.model, first.function, second.model, second.function
                        ),
                    )),
                    (only, _) => Ok(only.cloned()),
                }
            };
            let (check, run) = together(
                parsed_domains,
                job,
                one(&checks, "job_check")?,
                one(&runs, "job_run")?,
            )?;
            Ok(ask(job, &check, &run))
        })
        .collect::<syn::Result<Vec<_>>>()?;
    Ok(quote! {
        let mut asks: Vec<amboss_core::JobAsk<Events>> = Vec::new();
        #(#asks)*
        asks
    })
}

/// A job's check and its run, standing together: the check first, the run
/// the next item of the same impl. Anything else is refused, the message
/// naming the job and what was found.
fn together(
    parsed_domains: &[ParsedDomain],
    job: &syn::Ident,
    check: Option<Marked>,
    run: Option<Marked>,
) -> syn::Result<(Marked, Marked)> {
    let shape = shape(job);
    let refused = |at: &syn::Ident, found: String| {
        Err(syn::Error::new_spanned(
            at,
            format!("the job `{job}`: {found}. {shape}"),
        ))
    };
    // What stands at a place: a function by its name, anything else by
    // what it is; `None` past either end of the impl.
    let standing = |place: Place, item: Option<usize>| -> String {
        let found = item.and_then(|item| {
            parsed_domains
                .get(place.domain)
                .and_then(|domain| blocks(domain).nth(place.block))
                .and_then(|items| items.get(item))
        });
        match found {
            Some(syn::ImplItem::Fn(function)) => format!("`{}`", function.sig.ident),
            Some(_) => "an item that is no function".to_string(),
            None => "nothing".to_string(),
        }
    };
    match (check, run) {
        (None, None) => refused(
            job,
            format!(
                "it is declared (`jobs: [{job}]`), but no function is marked `#[job_check({job})]` and no command `#[job_run({job})]`"
            ),
        ),
        (Some(check), None) => {
            let under = standing(check.place, check.place.item.checked_add(1));
            refused(
                &check.function,
                format!(
                    "its check `{}::{}` has no run – under it stands {under}, not a command marked `#[job_run({job})]`",
                    check.model, check.function
                ),
            )
        }
        (None, Some(run)) => {
            let above = standing(run.place, run.place.item.checked_sub(1));
            refused(
                &run.function,
                format!(
                    "its run `{}::{}` has no check – above it stands {above}, not a function marked `#[job_check({job})]`",
                    run.model, run.function
                ),
            )
        }
        (Some(check), Some(run)) => {
            let (above, under) = (check.place, run.place);
            let names = format!(
                "its check `{}::{}` and its run `{}::{}`",
                check.model, check.function, run.model, run.function
            );
            if (above.domain, above.block) != (under.domain, under.block) {
                return refused(
                    &run.function,
                    format!(
                        "{names} stand in different impl blocks – the run stands directly under its check, in one impl"
                    ),
                );
            }
            if above.item.checked_add(1) == Some(under.item) {
                return Ok((check, run));
            }
            let (first, last) = (above.item.min(under.item), above.item.max(under.item));
            let between = (first.saturating_add(1)..last)
                .map(|item| standing(above, Some(item)))
                .collect::<Vec<_>>()
                .join(", ");
            match (under.item < above.item, between.is_empty()) {
                (true, true) => refused(
                    &run.function,
                    format!(
                        "{names} stand in the wrong order, the run above its check – the check comes first, the run directly under it"
                    ),
                ),
                (true, false) => refused(
                    &run.function,
                    format!(
                        "{names} stand in the wrong order, the run above its check, with {between} between them – the check comes first, the run directly under it"
                    ),
                ),
                (false, _) => refused(
                    &run.function,
                    format!(
                        "between {names} stands {between} – the run stands directly under its check"
                    ),
                ),
            }
        }
    }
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

/// What a marked function must be: the check reads state only, as
/// a query – its model (`&self`), other models by `&`, a capability's
/// inline view (the clock) – and takes no value, `values` of them being
/// its arguments beside those; a run's command is internal by its mark
/// alone – no `#[internal]` beside it, no shell order –, takes the run and
/// at most the thing's id.
fn check(
    function: &syn::ImplItemFn,
    mark: &str,
    values: usize,
    capabilities: &[PascalCaseIdent],
) -> syn::Result<()> {
    let name = &function.sig.ident;
    let refused = |why: &str| Err(syn::Error::new_spanned(name, format!("`{name}`: {why}")));
    let takes_run = function.sig.inputs.iter().any(|input| match input {
        syn::FnArg::Typed(typed) => detect_capability_dependency_type(&typed.ty, capabilities)
            .is_some_and(|dependency| dependency.trait_ident.to_string() == JOB_RUN),
        syn::FnArg::Receiver(_) => false,
    });
    // Its model by `&self`, by `&` fields, or not at all – a query's
    // receiver; `&mut` anything is refused as for every query.
    let reads_its_model = matches!(
        crate::parsing::parse_cqrs_impl::receiver_of(&function.sig),
        Some(
            crate::generating::cqrs_data::Receiver::Ref
                | crate::generating::cqrs_data::Receiver::None
        )
    );
    match mark {
        "job_check" if values != 0 || !reads_its_model => refused(
            "a `#[job_check]` function reads state only – `&self` or `&` fields (`#[field]`), other models by `&`, a capability's inline view (the clock) – and takes no value: the runtime has none to hand it. It answers `Result<Vec<amboss_core::JobDue<Id>>, _>`",
        ),
        "job_run" if attribute(function, "internal").is_some() => refused(
            "a `#[job_run]` command is internal by itself – only the runtime starts a run: delete `#[internal]`",
        ),
        "job_run" if attribute(function, "ordered").is_some() => refused(
            "a `#[job_run]` command cannot be `#[ordered]`: only the runtime starts it, there is no shell order to keep",
        ),
        "job_run" if !takes_run => {
            refused("a `#[job_run]` command takes the run it starts: `run: &amboss_core::JobRun`")
        }
        _ => Ok(()),
    }
}

/// One job asked: its check's answers as asks.
fn ask(job: &syn::Ident, due: &Marked, run: &Marked) -> TokenStream {
    let name = job.to_string();
    let query_enum = format_ident!("{}Query", due.model.to_string());
    let query_variant: syn::Ident = PascalCaseIdent::from(due.function.to_string()).into();
    let expect = format_ident!(
        "expect_{}_{}",
        parse_rust_file_macro::parsing::extract_type::SnakeCaseIdent::from(due.model.clone())
            .to_string(),
        due.function
    );
    let command_enum = format_ident!("{}Command", run.model.to_string());
    let command_variant: syn::Ident = PascalCaseIdent::from(run.function.to_string()).into();
    // A job of one thing: its id is `()`, its run takes none.
    let start = if run.arguments == 0 {
        quote!({
            let () = due.id;
            #command_enum::#command_variant
        })
    } else {
        quote!(#command_enum::#command_variant(due.id))
    };
    quote! {
        match Query::process(Queries::from(#query_enum::#query_variant), state, self)
            .and_then(|answer| answer.#expect())
        {
            Ok(due) => asks.extend(due.into_iter().map(|due| amboss_core::JobAsk {
                key: amboss_core::JobKey::by_id(#name, &due.id),
                due_ms: due.due_ms,
                run: Events::from(#start),
            })),
            Err(error) => amboss_core::job_not_asked(#name, &error),
        }
    }
}

#[cfg(test)]
mod tests {
    use parse_rust_file_macro::parsing::extract_type::PascalCaseIdent;
    use quote::quote;
    use syn::parse_quote;

    use super::generate_jobs_due;
    use crate::parsing::basic_parsing::ParsedDomain;

    /// `jobs_due`'s body for the model in `source`, the jobs `title` and
    /// `ledger` declared.
    fn jobs_due_of(source: &str) -> syn::Result<String> {
        let model = PascalCaseIdent::from("JobModel");
        let domain = ParsedDomain {
            base_path: parse_quote!(crate::job_model_file),
            ast: syn::parse_file(source).expect("the model's file parses"),
            domain_model_ident: model.clone(),
            exported_idents: Vec::new(),
        };
        let declared: [syn::Ident; 2] = [parse_quote!(title), parse_quote!(ledger)];
        let capabilities = [PascalCaseIdent::from("ClockEffects")];
        generate_jobs_due(&[domain], &capabilities, &declared).map(|tokens| tokens.to_string())
    }

    const JOB_MODEL: &str = include_str!("../../../tests/job_model_file/mod.rs");

    // Scenario: a model with two jobs, `title` of one thing and `ledger`
    // of a thing per line. Each ask names its run's command – the event
    // the runtime asks again until it names no step –, `ledger`'s with the
    // thing's id.
    #[test]
    fn an_ask_names_its_runs_command() {
        let generated = jobs_due_of(JOB_MODEL).expect("well-formed marks");
        for ask in [
            quote! {
                run: Events::from({
                    let () = due.id;
                    JobModelCommand::RunTitle
                }),
            },
            quote! {
                run: Events::from(JobModelCommand::RunLedger(due.id)),
            },
        ] {
            assert!(
                generated.contains(&ask.to_string()),
                "missing {ask}: {generated}"
            );
        }
    }

    // Scenario: a check whose deadline needs the time and another
    // model reads them as a query does – the clock (a capability's inline
    // view) and the model by `&` –: it is asked as before, its query takes
    // no value. One that takes a value – the time handed in – is refused:
    // the runtime has none to hand it.
    #[test]
    fn a_check_reads_the_clock_and_other_models_but_takes_no_value() {
        let due = "pub fn title_due(&self)";
        assert!(JOB_MODEL.contains(due), "the fixture holds {due}");
        let reading = JOB_MODEL.replace(
            due,
            "pub fn title_due(&self, clock: &impl ClockEffects, shelf: &ShelfModel)",
        );
        let generated = jobs_due_of(&reading).expect("a check may read");
        let asked = quote!(Queries::from(JobModelQuery::TitleDue));
        assert!(
            generated.contains(&asked.to_string()),
            "missing {asked}: {generated}"
        );
        for taking in [
            "pub fn title_due(&self, now_ms: i64)",
            "pub fn title_due(&self, clock: &impl ClockEffects, now_ms: i64)",
            "pub fn title_due(&mut self)",
        ] {
            let refused = jobs_due_of(&JOB_MODEL.replace(due, taking))
                .expect_err("a value is refused")
                .to_string();
            assert!(
                refused.contains("a `#[job_check]` function reads state only"),
                "{taking}: {refused}"
            );
        }
    }

    // Scenario: a mark with a word after its job, with something that is
    // no job, or without its job is refused, the message saying what the
    // mark names: its job, nothing else – the run's and the
    // check's alike.
    #[test]
    fn a_mark_names_its_job_only() {
        let run = "`#[job_run(…)]` names its job: `#[job_run(list_file)]`";
        for (mark, marked, message) in [
            ("#[job_run(title)]", "#[job_run(title, twice)]", run),
            ("#[job_run(title)]", "#[job_run(title = twice)]", run),
            ("#[job_run(title)]", "#[job_run]", run),
            (
                "#[amboss_generator::job_check(title)]",
                "#[amboss_generator::job_check(title, twice)]",
                "`#[job_check(…)]` names its job",
            ),
        ] {
            assert!(JOB_MODEL.contains(mark), "the fixture holds {mark}");
            let refused = jobs_due_of(&JOB_MODEL.replace(mark, marked))
                .expect_err("the mark is refused")
                .to_string();
            assert!(refused.contains(message), "{marked}: {refused}");
        }
    }

    /// The fixture with `from` replaced by `to`, which it must hold.
    fn fixture_with(from: &str, to: &str) -> String {
        assert!(JOB_MODEL.contains(from), "the fixture holds {from}");
        JOB_MODEL.replace(from, to)
    }

    /// What the generator says of `source`, which it refuses; every
    /// refusal of a job's two functions shows the shape they have.
    fn refusal_of(source: &str) -> String {
        let refused = jobs_due_of(source)
            .expect_err("the model is refused")
            .to_string();
        for line in [
            "The shape:",
            "#[job_check(title)]",
            "pub fn title_due(&self) -> Result<Vec<amboss_core::JobDue<Id>>, E>",
            "#[job_run(title)]",
            "pub fn run_title(&mut self, id: Id, run: &amboss_core::JobRun)",
        ] {
            assert!(refused.contains(line), "{line}: {refused}");
        }
        refused
    }

    const TITLE_CHECK: &str = "    #[amboss_generator::job_check(title)]
    pub fn title_due(&self) -> Result<Vec<amboss_core::JobDue<()>>, JobModelProcessingError> {
        todo!()
    }
";
    const TITLE_RUN: &str = "    #[job_run(title)]
    pub fn run_title(
        &mut self,
        run: &amboss_core::JobRun,
    ) -> Result<EventOutcome, JobModelProcessingError> {
        todo!()
    }
";

    // Scenario: the job `title`'s run stands above its check, the two
    // swapped. Refused: the message names the job, both functions and the
    // order found.
    #[test]
    fn a_run_above_its_check_is_refused() {
        let pair = format!("{TITLE_CHECK}\n{TITLE_RUN}");
        let swapped = fixture_with(&pair, &format!("{TITLE_RUN}\n{TITLE_CHECK}"));
        let refused = refusal_of(&swapped);
        assert!(
            refused.contains(
                "the job `title`: its check `JobModel::title_due` and its run `JobModel::run_title` stand in the wrong order, the run above its check – the check comes first, the run directly under it"
            ),
            "{refused}"
        );
    }

    // Scenario: another function stands between the job `title`'s check
    // and its run. Refused: the message names the job and what stands
    // between them.
    #[test]
    fn something_between_a_check_and_its_run_is_refused() {
        let between = fixture_with(
            TITLE_RUN,
            &format!("    pub fn title_words(&self) -> usize {{ todo!() }}\n\n{TITLE_RUN}"),
        );
        let refused = refusal_of(&between);
        assert!(
            refused.contains(
                "the job `title`: between its check `JobModel::title_due` and its run `JobModel::run_title` stands `title_words` – the run stands directly under its check"
            ),
            "{refused}"
        );
    }

    // Scenario: the run stands above its check and a function between
    // them. Refused: the order and what stands between, both named.
    #[test]
    fn a_run_above_its_check_with_something_between_is_refused() {
        let pair = format!("{TITLE_CHECK}\n{TITLE_RUN}");
        let apart = fixture_with(
            &pair,
            &format!(
                "{TITLE_RUN}\n    pub fn title_words(&self) -> usize {{ todo!() }}\n\n{TITLE_CHECK}"
            ),
        );
        let refused = refusal_of(&apart);
        assert!(
            refused.contains(
                "stand in the wrong order, the run above its check, with `title_words` between them"
            ),
            "{refused}"
        );
    }

    // Scenario: the job `title` has its check, but the command under it
    // carries no mark. Refused: the message names the job, its check and
    // what stands under it.
    #[test]
    fn a_check_without_its_run_is_refused() {
        let alone = fixture_with("    #[job_run(title)]\n", "");
        let refused = refusal_of(&alone);
        assert!(
            refused.contains(
                "the job `title`: its check `JobModel::title_due` has no run – under it stands `run_title`, not a command marked `#[job_run(title)]`"
            ),
            "{refused}"
        );
    }

    // Scenario: the job `title` has its run, but the function above it
    // carries no mark. Refused: the message names the job, its run and
    // what stands above it.
    #[test]
    fn a_run_without_its_check_is_refused() {
        let alone = fixture_with("    #[amboss_generator::job_check(title)]\n", "");
        let refused = refusal_of(&alone);
        assert!(
            refused.contains(
                "the job `title`: its run `JobModel::run_title` has no check – above it stands `title_due`, not a function marked `#[job_check(title)]`"
            ),
            "{refused}"
        );
    }

    // Scenario: the job `title` is declared and no function is marked for
    // it. Refused: the message names the job and says that both miss.
    #[test]
    fn a_declared_job_without_its_two_functions_is_refused() {
        let neither = fixture_with("    #[amboss_generator::job_check(title)]\n", "")
            .replace("    #[job_run(title)]\n", "");
        let refused = refusal_of(&neither);
        assert!(
            refused.contains(
                "the job `title`: it is declared (`jobs: [title]`), but no function is marked `#[job_check(title)]` and no command `#[job_run(title)]`"
            ),
            "{refused}"
        );
    }

    // Scenario: the job `title`'s check stands in one impl block, its run
    // in the next. Refused: the two are items of one impl.
    #[test]
    fn a_check_and_its_run_in_two_impl_blocks_are_refused() {
        let pair = format!("{TITLE_CHECK}\n{TITLE_RUN}");
        let apart = fixture_with(
            &pair,
            &format!("{TITLE_CHECK}}}\n\nimpl JobModel {{\n{TITLE_RUN}"),
        );
        let refused = refusal_of(&apart);
        assert!(
            refused.contains(
                "the job `title`: its check `JobModel::title_due` and its run `JobModel::run_title` stand in different impl blocks – the run stands directly under its check, in one impl"
            ),
            "{refused}"
        );
    }

    // Scenario: a run's command still carries `#[internal]` beside its
    // mark – written when the mark did not say it. Refused: the mark makes
    // the command internal, the word is deleted.
    #[test]
    fn internal_beside_a_runs_mark_is_refused() {
        for marked in [
            "    #[internal]\n    #[job_run(title)]\n",
            "    #[job_run(title)]\n    #[amboss_generator::internal]\n",
        ] {
            let refused = jobs_due_of(&fixture_with("    #[job_run(title)]\n", marked))
                .expect_err("the word is refused")
                .to_string();
            assert!(
                refused.contains(
                    "`run_title`: a `#[job_run]` command is internal by itself – only the runtime starts a run: delete `#[internal]`"
                ),
                "{marked}: {refused}"
            );
        }
    }

    // Scenario: a run's command is marked `#[ordered]`, as a command of
    // the shell is. Refused: no shell fires it, there is no order to keep.
    #[test]
    fn a_runs_command_takes_no_shell_order() {
        let ordered = fixture_with(
            "    #[job_run(title)]\n",
            "    #[job_run(title)]\n    #[ordered]\n",
        );
        let refused = jobs_due_of(&ordered)
            .expect_err("the order is refused")
            .to_string();
        assert!(
            refused.contains(
                "`run_title`: a `#[job_run]` command cannot be `#[ordered]`: only the runtime starts it, there is no shell order to keep"
            ),
            "{refused}"
        );
    }
}
