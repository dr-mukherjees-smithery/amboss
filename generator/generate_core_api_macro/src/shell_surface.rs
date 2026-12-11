//! What the shell macros (`generate_uniffi_api`, `generate_frb_api`) decide
//! the same way, whatever their binding technology: which commands and
//! queries a shell reaches, which arguments travel, which the bridge
//! supplies itself, which views a shell shows first and how they are named.
//! A macro adds only how these are rendered (UniFFI records and conversions,
//! FRB mirrors and Dart helpers).

use std::collections::HashMap;

use parse_rust_file_macro::parsing::extract_type::PascalCaseIdent;
use parse_rust_file_macro::parsing::get_enum::get_enum_by_ident_keyword;
use parse_rust_file_macro::parsing::parse_source::parse_source;
use parse_rust_file_macro::parsing::read_rust_files::ParsedFile;
use parse_rust_file_macro::parsing::scan_crate::models_in;
use proc_macro2::{Span, TokenStream};
use quote::quote;
use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;
use syn::{Attribute, Expr, Ident, Result, Token, Type, braced, bracketed};

use crate::generating::cqrs_data::{Arg, Cqrs, CqrsSig};
use crate::parsing::parse_cqrs_impl::get_cqrs_functions;

/// A function's `///` lines, by its name: they cross into the generated
/// bindings as the shell's quick help.
pub type Docs = HashMap<String, Vec<Attribute>>;

/// A domain model's commands and queries, and the doc comments of each.
pub struct Model {
    pub ident: PascalCaseIdent,
    pub commands: Vec<CqrsSig>,
    pub queries: Vec<CqrsSig>,
    pub docs: Docs,
    /// The commands marked `#[internal]`: only the core fires them.
    pub internals: Vec<String>,
}

/// The `///` attributes of a function.
pub fn docs_of(attrs: &[Attribute]) -> Vec<Attribute> {
    attrs
        .iter()
        .filter(|attr| attr.path().is_ident("doc"))
        .cloned()
        .collect()
}

/// The model of a file under `models:`: the struct deriving `Model`, its
/// commands and queries.
pub fn parse_model(file: &ParsedFile) -> Result<Model> {
    let ast = parse_source(&file.source_code.0)?;
    let Some(ident) = models_in(&ast)
        .first()
        .map(|model| PascalCaseIdent::from(model.ident.clone()))
    else {
        return Err(syn::Error::new(
            Span::call_site(),
            "a file under `models:` holds no struct deriving `Model`",
        ));
    };
    let error = get_enum_by_ident_keyword(&ast, "Error");
    let (commands, queries) =
        get_cqrs_functions(&ident, &PascalCaseIdent::from(error.ident.clone()), &ast)?;
    let functions = ast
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
        .collect::<Vec<_>>();
    let docs = functions
        .iter()
        .map(|function| (function.sig.ident.to_string(), docs_of(&function.attrs)))
        .collect();
    let internals = internal_functions(&ast);
    // A job's check (`#[job_check]`) is the runtime's question: no
    // query of the shell.
    let runtime_asks = marked_functions(&ast, "job_check");
    let signatures = |functions: Vec<Cqrs>| {
        functions
            .iter()
            .map(|function| function.signature().clone())
            .filter(|signature| !runtime_asks.contains(&signature.fn_ident.to_string()))
            .collect()
    };
    Ok(Model {
        ident,
        commands: signatures(commands),
        queries: signatures(queries),
        docs,
        internals,
    })
}

/// The names of a file's functions carrying the attribute `mark`
/// (`#[internal]`, `#[job_check(list_file)]`), read by the attribute's last
/// path segment.
pub fn marked_functions(ast: &syn::File, mark: &str) -> Vec<String> {
    ast.items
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
        .filter(|function| {
            function.attrs.iter().any(|attr| {
                attr.path()
                    .segments
                    .last()
                    .is_some_and(|segment| segment.ident == mark)
            })
        })
        .map(|function| function.sig.ident.to_string())
        .collect()
}

/// The names of a file's internal commands – those only the core fires: marked
/// `#[internal]`, `#[platform_event(…)]` (fired with a capability's platform
/// events), `#[job_run(…)]` (started by the runtime when its thing is due)
/// or `#[watch]` (fired by the runtime when what it watches changed).
pub fn internal_functions(ast: &syn::File) -> Vec<String> {
    let mut internals = marked_functions(ast, "internal");
    internals.extend(marked_functions(
        ast,
        crate::generating::generate_platform_events::PLATFORM_EVENT,
    ));
    internals.extend(marked_functions(ast, "job_run"));
    internals.extend(marked_functions(
        ast,
        crate::generating::generate_watching::WATCH,
    ));
    internals
}

/// `TodoModel: [seed_launch, item_texts]`: the functions of one model.
pub struct ModelFunctions {
    pub model: Ident,
    pub functions: Vec<Ident>,
}

impl Parse for ModelFunctions {
    fn parse(input: ParseStream) -> Result<Self> {
        let model: Ident = input.parse()?;
        input.parse::<Token![:]>()?;
        let content;
        bracketed!(content in input);
        let functions: Punctuated<Ident, Token![,]> = Punctuated::parse_terminated(&content)?;
        Ok(Self {
            model,
            functions: functions.into_iter().collect(),
        })
    }
}

impl ModelFunctions {
    /// The braced section of a macro: `{ TodoModel: [a, b], … }`.
    pub fn parse_section(input: ParseStream) -> Result<Vec<Self>> {
        let content;
        braced!(content in input);
        let models: Punctuated<Self, Token![,]> = Punctuated::parse_terminated(&content)?;
        Ok(models.into_iter().collect())
    }
}

/// Every function of `skip:` is one of its model's.
pub fn check_skipped(models: &[Model], skip: &[ModelFunctions]) -> Result<()> {
    skip.iter().try_for_each(|section| {
        let Some(model) = models
            .iter()
            .find(|model| section.model == model.ident.to_string())
        else {
            return Err(syn::Error::new(
                section.model.span(),
                format!(
                    "`{}` is no model of the files under `models:`",
                    section.model
                ),
            ));
        };
        section.functions.iter().try_for_each(|name| {
            let known = model
                .commands
                .iter()
                .chain(&model.queries)
                .any(|function| *name == function.fn_ident.to_string());
            if known {
                Ok(())
            } else {
                Err(syn::Error::new(
                    name.span(),
                    format!("`{}` has no command or query `{name}`", model.ident),
                ))
            }
        })
    })
}

/// The functions of each model a shell reaches: those `crosses` lets
/// through, minus the skipped ones, in the parser's order. A
/// model without any is left out.
pub fn shell_functions<'a>(
    models: &'a [Model],
    skip: &[ModelFunctions],
    of: impl Fn(&'a Model) -> &'a Vec<CqrsSig>,
    crosses: impl Fn(&Model, &CqrsSig) -> bool,
) -> Vec<(&'a Model, Vec<&'a CqrsSig>)> {
    models
        .iter()
        .map(|model| {
            let skipped = skip
                .iter()
                .filter(|section| section.model == model.ident.to_string())
                .flat_map(|section| &section.functions)
                .collect::<Vec<_>>();
            let functions = of(model)
                .iter()
                .filter(|function| crosses(model, function))
                .filter(|function| {
                    !skipped
                        .iter()
                        .any(|name| **name == function.fn_ident.to_string())
                })
                .collect::<Vec<_>>();
            (model, functions)
        })
        .filter(|(_, functions)| !functions.is_empty())
        .collect()
}

/// A `Result` anywhere in the type: a capability's answer, which only a
/// settle command takes.
pub fn mentions_result(tipe: &Type) -> bool {
    fn in_tokens(tokens: TokenStream) -> bool {
        tokens.into_iter().any(|token| match token {
            proc_macro2::TokenTree::Ident(ident) => ident == "Result",
            proc_macro2::TokenTree::Group(group) => in_tokens(group.stream()),
            _ => false,
        })
    }
    in_tokens(quote!(#tipe))
}

/// A command a shell may emit an event for: every one not marked
/// `#[internal]`.
pub fn is_shell_command(model: &Model, command: &CqrsSig) -> bool {
    !is_internal(&model.internals, command)
}

/// Whether `command` is one of `internals`, a model's internal commands
/// ([`internal_functions`]).
fn is_internal(internals: &[String], command: &CqrsSig) -> bool {
    internals
        .iter()
        .any(|name| *name == command.fn_ident.to_string())
}

/// Every command taking a capability's answer (a `Result` among its
/// arguments: a settle command) is marked `#[internal]` – the core fires
/// it with the answer, a shell never does.
pub fn check_internals(models: &[Model]) -> Result<()> {
    models
        .iter()
        .try_for_each(|model| check_internals_of(&model.ident, &model.commands, &model.internals))
}

/// [`check_internals`] for one model: its commands, and those of them that
/// are internal ([`internal_functions`]) – the rule of every macro that
/// makes a shell's surface, in one wording.
pub fn check_internals_of<'command>(
    model: &PascalCaseIdent,
    commands: impl IntoIterator<Item = &'command CqrsSig>,
    internals: &[String],
) -> Result<()> {
    commands
        .into_iter()
        .filter(|command| !is_internal(internals, command))
        .find(|command| owned_args(command).any(|arg| mentions_result(&arg.tipe)))
        .map_or(Ok(()), |command| {
            Err(syn::Error::new(
                Span::call_site(),
                format!(
                    "`{}::{}` takes a capability's answer (a `Result`): mark it \
                     `#[internal]`, only the core fires it",
                    model, command.fn_ident
                ),
            ))
        })
}

/// A query answering a domain model itself (its snapshot): the domain
/// never crosses as it is.
pub fn answers_a_model(query: &CqrsSig, models: &[Model]) -> bool {
    let output = &query.output;
    let output = quote!(#output).to_string();
    models.iter().any(|model| output == model.ident.to_string())
}

/// The arguments that travel: what the event or the query carries. A
/// model, a field or a capability the generated dispatch hands in itself.
pub fn owned_args(sig: &CqrsSig) -> impl Iterator<Item = &Arg> {
    sig.input.iter().filter(|arg| arg.is_event_arg())
}

/// The arguments the bridge supplies itself (a clock): `supplied: { now_ms:
/// expr, … }`. They are left out of what the shell passes and filled with
/// the expression, in every function that takes them.
#[derive(Default)]
pub struct Supplied(Vec<(Ident, Expr)>);

struct SuppliedEntry(Ident, Expr);

impl Parse for SuppliedEntry {
    fn parse(input: ParseStream) -> Result<Self> {
        let argument: Ident = input.parse()?;
        input.parse::<Token![:]>()?;
        Ok(Self(argument, input.parse()?))
    }
}

impl Parse for Supplied {
    /// The braced section of a macro.
    fn parse(input: ParseStream) -> Result<Self> {
        let content;
        braced!(content in input);
        let entries: Punctuated<SuppliedEntry, Token![,]> = Punctuated::parse_terminated(&content)?;
        Ok(Self(
            entries
                .into_iter()
                .map(|SuppliedEntry(argument, value)| (argument, value))
                .collect(),
        ))
    }
}

impl Supplied {
    pub fn new(entries: Vec<(Ident, Expr)>) -> Self {
        Self(entries)
    }

    /// The expression filling this argument, when the bridge supplies it.
    pub fn value_of(&self, arg: &Arg) -> Option<&Expr> {
        self.0
            .iter()
            .find(|(name, _)| *name == arg.ident.to_string())
            .map(|(_, value)| value)
    }

    /// The arguments the shell passes: the owned ones the bridge does not
    /// supply itself.
    pub fn shell_args<'a>(&'a self, sig: &'a CqrsSig) -> impl Iterator<Item = &'a Arg> {
        owned_args(sig).filter(|arg| self.value_of(arg).is_none())
    }

    /// Every owned argument as the core takes it: a shell argument by its
    /// name (cloned when the generated function only borrows it), a supplied
    /// one evaluated.
    pub fn core_values(&self, sig: &CqrsSig, cloned: bool) -> Vec<TokenStream> {
        owned_args(sig)
            .map(|arg| match self.value_of(arg) {
                Some(value) => quote!(#value),
                None => {
                    let ident: Ident = arg.ident.clone().into();
                    if cloned {
                        quote!(#ident.clone())
                    } else {
                        quote!(#ident)
                    }
                }
            })
            .collect()
    }
}

/// The views whose first reading needs nothing from the shell: no argument
/// is left once the supplied ones are filled.
pub fn argument_free_views<'a>(views: &'a [CqrsSig], supplied: &Supplied) -> Vec<&'a CqrsSig> {
    views
        .iter()
        .filter(|view| supplied.shell_args(view).next().is_none())
        .collect()
}

/// The arguments of all views together, one per name, in the views' order:
/// what a reading of every view at once asks of the shell. Two views naming
/// an argument alike must type it alike.
pub fn view_arguments(views: &[CqrsSig]) -> Result<Vec<&Arg>> {
    let mut arguments: Vec<&Arg> = Vec::new();
    for arg in views.iter().flat_map(owned_args) {
        let tipe = &arg.tipe;
        match arguments.iter().find(|known| known.ident == arg.ident) {
            None => arguments.push(arg),
            Some(known) => {
                let known_type = &known.tipe;
                if quote!(#known_type).to_string() != quote!(#tipe).to_string() {
                    return Err(syn::Error::new_spanned(
                        tipe,
                        format!(
                            "the views take `{}` as `{}` and as `{}`: one reading of every \
                             view needs one type",
                            arg.ident,
                            quote!(#known_type),
                            quote!(#tipe)
                        ),
                    ));
                }
            }
        }
    }
    Ok(arguments)
}

/// The variant of each view in the `ViewKind` the core generates: the
/// function's name in Pascal case.
pub fn view_kind_variants(views: &[CqrsSig]) -> Vec<PascalCaseIdent> {
    views
        .iter()
        .map(|view| PascalCaseIdent::from(view.fn_ident.clone()))
        .collect()
}

/// More arguments than this, and clippy's `too_many_arguments` fires – at
/// the app's `#[generate_frb_api(…)]` or `#[generate_uniffi_api(…)]`, for a
/// function nobody wrote.
const CLIPPYS_MOST_ARGUMENTS: usize = 7;

/// The attribute of a generated function that takes `arguments`
/// arguments (its receiver counted): nothing, or – with more than clippy
/// takes – the lint allowed. Such a function hands its arguments on, one
/// each of a command's fields or a domain function's arguments; the shell
/// calls it flat. How many there are is the domain's decision, made and
/// linted at the domain's own function.
pub fn allowing_its_arguments(arguments: usize) -> TokenStream {
    if arguments > CLIPPYS_MOST_ARGUMENTS {
        quote! {
            #[allow(
                clippy::too_many_arguments,
                reason = "generated: one argument per field of the domain's own, handed on"
            )]
        }
    } else {
        TokenStream::new()
    }
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;
    use syn::{FnArg, ItemFn, Pat, ReturnType, parse_quote};

    use super::*;
    use crate::generating::cqrs_data::Receiver;

    /// A signature as the parsers read it from a `pub fn`.
    fn sig(function: ItemFn) -> CqrsSig {
        CqrsSig {
            fn_ident: function.sig.ident.to_string().as_str().into(),
            receiver: Receiver::None,
            input: function
                .sig
                .inputs
                .iter()
                .map(|input| {
                    let FnArg::Typed(typed) = input else {
                        panic!("no receiver in a test signature")
                    };
                    let Pat::Ident(name) = &*typed.pat else {
                        panic!("a plain name")
                    };
                    Arg {
                        ident: name.ident.to_string().as_str().into(),
                        tipe: (*typed.ty).clone(),
                        source: crate::parsing::field_params::arg_source(typed, None)
                            .expect("a well-formed parameter"),
                    }
                })
                .collect(),
            output: match function.sig.output {
                ReturnType::Type(_, tipe) => *tipe,
                ReturnType::Default => parse_quote!(()),
            },
        }
    }

    fn model(name: &str, commands: Vec<CqrsSig>, queries: Vec<CqrsSig>) -> Model {
        Model {
            ident: PascalCaseIdent::from(name),
            commands,
            queries,
            docs: Docs::new(),
            internals: Vec::new(),
        }
    }

    fn names(sigs: &[&CqrsSig]) -> Vec<String> {
        sigs.iter().map(|sig| sig.fn_ident.to_string()).collect()
    }

    // Scenario: a model's file marks one command `#[internal]` and another
    // `#[platform_event(document_folder)]` – fired by the runtime with what the
    // folder's watcher observed. Both are internal: neither is a command a
    // shell may emit an event for; the unmarked one is.
    #[test]
    fn a_command_taking_platform_events_is_internal() {
        let ast: syn::File = syn::parse_str(
            "impl ShelfModel {
                pub fn clear(&mut self) {}
                #[internal]
                pub fn settled(&mut self) {}
                #[amboss_generator::platform_event(document_folder)]
                pub fn folder_changed(&mut self, events: Vec<DocumentFolderEvent>) {}
            }",
        )
        .expect("the file parses");
        assert_eq!(
            super::internal_functions(&ast),
            ["settled", "folder_changed"]
        );
    }

    // Scenario: a model's file marks a job's check and its run. The run's
    // mark alone makes its command internal – no `#[internal]` beside it,
    // no shell fires it; the check is no command at all.
    #[test]
    fn a_jobs_run_is_internal_by_its_mark() {
        let ast: syn::File = syn::parse_str(
            "impl ShelfModel {
                pub fn clear(&mut self) {}
                #[job_check(shelf)]
                pub fn shelf_due(&self) -> Vec<JobDue<()>> {}
                #[amboss_generator::job_run(shelf)]
                pub fn run_shelf(&mut self, run: &JobRun) {}
            }",
        )
        .expect("the file parses");
        assert_eq!(super::internal_functions(&ast), ["run_shelf"]);
    }

    // Scenario: a model's file marks a watcher. Its mark alone makes it
    // internal: the runtime fires it when what it watches changed, no
    // shell does.
    #[test]
    fn a_watcher_is_internal_by_its_mark() {
        let ast: syn::File = syn::parse_str(
            "impl ShelfModel {
                pub fn clear(&mut self) {}
                #[amboss_generator::watch]
                pub fn count_books(&self, #[field] count: &mut u32) {}
            }",
        )
        .expect("the file parses");
        assert_eq!(super::internal_functions(&ast), ["count_books"]);
    }

    // Scenario: a command marked `#[internal]` is the core's own (a settle
    // command, a step of a chain); every other command is the shell's.
    #[test]
    fn an_internal_command_is_no_shell_command() {
        let shelf = Model {
            internals: vec!["settle".to_string()],
            ..model("ShelfModel", vec![], vec![])
        };
        let plain = sig(parse_quote!(
            fn set_title(model: &mut M, title: String) -> Out {}
        ));
        let settle = sig(parse_quote!(
            fn settle(model: &mut M, answer: Result<u8, E>) -> Out {}
        ));
        assert!(is_shell_command(&shelf, &plain));
        assert!(!is_shell_command(&shelf, &settle));
    }

    // Scenario: a command takes a capability's answer (a `Result`, even
    // nested in another type) without the mark: the generator refuses, it
    // would cross to the shell otherwise. A `Result` naming the command's
    // own output is no argument.
    #[test]
    fn a_settle_command_without_the_mark_is_refused() {
        let nested = sig(parse_quote!(
            fn settle_all(model: &mut M, answers: Vec<Result<u8, E>>) -> Out {}
        ));
        let add = sig(parse_quote!(
            fn add(model: &mut M, name: String) -> Result<Out, E> {}
        ));
        let unmarked = [model(
            "ShelfModel",
            vec![nested.clone(), add.clone()],
            vec![],
        )];
        let error = check_internals(&unmarked).unwrap_err().to_string();
        assert!(error.contains("`ShelfModel::settle_all`"), "{error}");
        let marked = [Model {
            internals: vec!["settle_all".to_string()],
            ..model("ShelfModel", vec![nested, add], vec![])
        }];
        assert!(check_internals(&marked).is_ok());
    }

    // Scenario: a query answering a model itself is its snapshot and never
    // crosses; one answering a view or a plain type does.
    #[test]
    fn a_query_answering_a_model_is_not_crossed() {
        let models = [model("ShelfModel", vec![], vec![])];
        let snapshot = sig(parse_quote!(
            fn snapshot(model: &ShelfModel) -> ShelfModel {}
        ));
        let titles = sig(parse_quote!(
            fn titles(model: &ShelfModel) -> Vec<String> {}
        ));
        assert!(answers_a_model(&snapshot, &models));
        assert!(!answers_a_model(&titles, &models));
    }

    // Scenario: only owned arguments travel; a borrowed one is a model or a
    // capability the dispatch injects.
    #[test]
    fn only_owned_arguments_travel() {
        let view = sig(parse_quote!(
            fn day(shelf: &ShelfModel, offset: i32) -> DayView {}
        ));
        let owned: Vec<String> = owned_args(&view).map(|arg| arg.ident.to_string()).collect();
        assert_eq!(owned, ["offset"]);
    }

    // Scenario: the bridge supplies `now_ms`; the shell passes the rest, and
    // the core receives the supplied expression for the first and the
    // shell's value for the second. `cloned` borrows what the shell passed.
    #[test]
    fn a_supplied_argument_is_not_the_shells_and_is_filled_by_the_bridge() {
        let supplied: Supplied = syn::parse2(quote!({ now_ms: clock.now_ms() })).unwrap();
        let command = sig(parse_quote!(
            fn touch(model: &mut M, now_ms: i64, title: String) -> Out {}
        ));
        let shell: Vec<String> = supplied
            .shell_args(&command)
            .map(|arg| arg.ident.to_string())
            .collect();
        assert_eq!(shell, ["title"]);
        let values: Vec<String> = supplied
            .core_values(&command, true)
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(values, ["clock . now_ms ()", "title . clone ()"]);
        let values: Vec<String> = supplied
            .core_values(&command, false)
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(values, ["clock . now_ms ()", "title"]);
    }

    // Scenario: a view whose only argument the bridge supplies is as good as
    // one without: both are read without the shell; a view with a shell
    // argument is not.
    #[test]
    fn a_supplied_argument_does_not_keep_a_view_from_the_first_reading() {
        let supplied = Supplied::new(vec![(parse_quote!(now_ms), parse_quote!(clock.now_ms()))]);
        let views = [
            sig(parse_quote!(
                fn plain(a: &AModel) -> PlainView {}
            )),
            sig(parse_quote!(
                fn timed(a: &AModel, now_ms: i64) -> TimedView {}
            )),
            sig(parse_quote!(
                fn scoped(a: &AModel, scope: u8) -> ScopedView {}
            )),
        ];
        assert_eq!(
            names(&argument_free_views(&views, &supplied)),
            ["plain", "timed"]
        );
    }

    // Scenario: every view is read at once and the shell passes each
    // argument once, however many views take it.
    #[test]
    fn the_arguments_of_all_views_are_one_per_name() {
        let views = [
            sig(parse_quote!(
                fn plain(a: &AModel) -> PlainView {}
            )),
            sig(parse_quote!(
                fn first(a: &AModel, offset: i32) -> FirstView {}
            )),
            sig(parse_quote!(
                fn second(a: &AModel, offset: i32, scope: u8) -> SecondView {}
            )),
        ];
        let arguments: Vec<String> = view_arguments(&views)
            .unwrap()
            .iter()
            .map(|arg| arg.to_string())
            .collect();
        assert_eq!(arguments, ["offset: i32", "scope: u8"]);
    }

    // Scenario: two views name an argument alike but type it differently: no
    // single reading of every view can ask the shell for it.
    #[test]
    fn views_typing_an_argument_differently_are_an_error() {
        let views = [
            sig(parse_quote!(
                fn first(a: &AModel, offset: i32) -> FirstView {}
            )),
            sig(parse_quote!(
                fn second(a: &AModel, offset: i64) -> SecondView {}
            )),
        ];
        let error = view_arguments(&views).unwrap_err().to_string();
        assert!(error.contains("`offset` as `i32` and as `i64`"), "{error}");
    }

    // Scenario: the view kind names each view by its function, in Pascal
    // case, in the files' order.
    #[test]
    fn the_view_kind_names_each_view_by_its_function() {
        let views = [
            sig(parse_quote!(
                fn own_profile(a: &AModel) -> OwnProfileView {}
            )),
            sig(parse_quote!(
                fn contacts(a: &AModel) -> ContactsView {}
            )),
        ];
        let variants: Vec<String> = view_kind_variants(&views)
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(variants, ["OwnProfile", "Contacts"]);
    }

    // Scenario: `skip:` names a model and functions: each must exist, or the
    // macro says which one does not. A skipped function is left out, a model
    // without any function left is left out too.
    #[test]
    fn skip_names_existing_functions_and_leaves_them_out() {
        let models = [
            model(
                "ShelfModel",
                vec![
                    sig(parse_quote!(
                        fn add(m: &mut ShelfModel, name: String) -> Out {}
                    )),
                    sig(parse_quote!(
                        fn seed(m: &mut ShelfModel, seed: String) -> Out {}
                    )),
                ],
                vec![],
            ),
            model(
                "OtherModel",
                vec![sig(parse_quote!(
                    fn only(m: &mut OtherModel) -> Out {}
                ))],
                vec![],
            ),
        ];
        let skip: ModelFunctions = syn::parse2(quote!(ShelfModel: [seed])).unwrap();
        let unknown: ModelFunctions = syn::parse2(quote!(ShelfModel: [absent])).unwrap();
        let stranger: ModelFunctions = syn::parse2(quote!(NoModel: [seed])).unwrap();

        assert!(check_skipped(&models, std::slice::from_ref(&skip)).is_ok());
        let error = check_skipped(&models, &[unknown]).unwrap_err().to_string();
        assert_eq!(error, "`ShelfModel` has no command or query `absent`");
        let error = check_skipped(&models, &[stranger]).unwrap_err().to_string();
        assert_eq!(error, "`NoModel` is no model of the files under `models:`");

        let reached = shell_functions(&models, &[skip], |m| &m.commands, |_, _| true);
        let reached: Vec<(String, Vec<String>)> = reached
            .iter()
            .map(|(model, functions)| (model.ident.to_string(), names(functions)))
            .collect();
        assert_eq!(
            reached,
            [
                ("ShelfModel".to_string(), vec!["add".to_string()]),
                ("OtherModel".to_string(), vec!["only".to_string()]),
            ]
        );

        let all_skipped: ModelFunctions = syn::parse2(quote!(OtherModel: [only])).unwrap();
        let reached = shell_functions(&models, &[all_skipped], |m| &m.commands, |_, _| true);
        assert_eq!(reached.len(), 1, "a model without a function is left out");
    }
}
