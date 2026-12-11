//! `#[generate_uniffi_api]`: the UniFFI bridge of an Amboss app, generated
//! from its domain — the commands a shell may fire as `Event`, the views
//! and queries as async exported functions, `ViewSeed` (every view a shell
//! shows first), `ViewKind` for the stale notices.

mod generate;
mod parse_macro_args;

use parse_rust_file_macro::parsing::read_rust_files::read_rust_file_content;
use proc_macro2::TokenStream;
use syn::{ItemMod, Result};

use crate::parse_macro_args::GenerateUniffiApiArgs;

pub fn generate_uniffi_api_impl(args: TokenStream, item: TokenStream) -> Result<TokenStream> {
    let args = syn::parse2::<GenerateUniffiApiArgs>(args)?;
    let module = syn::parse2::<ItemMod>(item)?;
    let model_files = read_rust_file_content(args.models.clone())?;
    let view_files = read_rust_file_content(args.views.clone())?;
    generate::generate(&args, &model_files, &view_files, module)
}

#[cfg(test)]
mod tests {
    use parse_rust_file_macro::parsing::read_rust_files::{ParsedFile, SourceCodeString};
    use pretty_assertions::assert_eq;
    use quote::quote;
    use syn::parse_quote;

    use crate::generate::generate;
    use crate::parse_macro_args::GenerateUniffiApiArgs;

    const MODEL: &str = r#"
        #[derive(amboss_generator::Model)]
        pub struct ShelfModel { pub books: Vec<String> }
        pub enum ShelfModelProcessingError { Missing }
        impl ShelfModel {
            /// Names a book.
            pub fn set_title(
                &mut self,
                path: BookPath,
                title: Option<String>,
                now_ms: i64,
                other: &OtherModel,
                clock: &impl ClockEffects,
            ) -> Result<EventOutcome, ShelfModelProcessingError> { todo!() }
            pub fn clear(&mut self) -> Result<EventOutcome, ShelfModelProcessingError> { todo!() }
            #[internal]
            pub fn settled(&mut self, result: Option<Result<u8, String>>) -> Result<EventOutcome, ShelfModelProcessingError> { todo!() }
            pub fn seeded(&mut self, seed: Seed) -> Result<EventOutcome, ShelfModelProcessingError> { todo!() }
            /// The books called so.
            pub fn search(&self, query: String, other: &OtherModel) -> Result<Vec<Book>, ShelfModelProcessingError> { todo!() }
            pub fn styled(&self, text: String) -> Result<Vec<Run>, ShelfModelProcessingError> { todo!() }
            pub fn snapshot(&self) -> Result<ShelfModel, ShelfModelProcessingError> { todo!() }
        }
    "#;

    const VIEWS: &str = r#"
        /// The shelf's books.
        #[amboss_generator::view] pub fn shelf(shelf: &ShelfModel) -> Vec<Book> { todo!() }
        #[amboss_generator::view] pub fn page(shelf: &ShelfModel, path: BookPath, page: u32) -> Option<Page> { todo!() }
        #[amboss_generator::view] pub fn clock(shelf: &ShelfModel, now_ms: i64) -> i64 { todo!() }
    "#;

    fn file(code: &str) -> ParsedFile {
        ParsedFile {
            base_path: parse_quote!(crate::fixture),
            source_code: SourceCodeString(code.to_string()),
        }
    }

    fn generated(args: proc_macro2::TokenStream) -> syn::Result<String> {
        let args = syn::parse2::<GenerateUniffiApiArgs>(args)?;
        let tokens = generate(
            &args,
            &[file(MODEL)],
            &[file(VIEWS)],
            parse_quote!(
                pub mod shell {
                    use super::*;
                }
            ),
        )?;
        Ok(prettyplease::unparse(&syn::parse2(tokens)?))
    }

    fn all() -> proc_macro2::TokenStream {
        quote! {
            bridge: Bridge,
            cqrs_module: app::api::shell_api::cqrs,
            error: crate::BridgeError,
            models: ["shelf_model.rs"],
            skip: { ShelfModel: [seeded, styled] },
            views: ["views.rs"],
            supplied: { now_ms: crate::now_ms() },
        }
    }

    // Scenario: a view and a query take the clock capability beside their
    // model. The capability is bound from the runtime, so the shell passes
    // nothing for it: the exported view and query functions and the seed ask
    // for no argument.
    #[test]
    fn a_capability_of_a_view_or_query_is_no_argument_of_the_shell() {
        const CAPABILITY_MODEL: &str = r#"
            #[derive(amboss_generator::Model)]
            pub struct ShelfModel { pub books: Vec<String> }
            pub enum ShelfModelProcessingError { Missing }
            impl ShelfModel {
                pub fn clear(&mut self) -> Result<EventOutcome, ShelfModelProcessingError> { todo!() }
                pub fn due(&self, clock: &impl ClockEffects) -> Result<i64, ShelfModelProcessingError> { todo!() }
            }
        "#;
        const CAPABILITY_VIEWS: &str = r#"
            #[amboss_generator::view] pub fn today(shelf: &ShelfModel, clock: &impl ClockEffects) -> i64 { todo!() }
        "#;
        let args = syn::parse2::<GenerateUniffiApiArgs>(quote! {
            bridge: Bridge,
            cqrs_module: app::api::shell_api::cqrs,
            error: crate::BridgeError,
            models: ["shelf_model.rs"],
            views: ["views.rs"],
        })
        .expect("args");
        let tokens = generate(
            &args,
            &[file(CAPABILITY_MODEL)],
            &[file(CAPABILITY_VIEWS)],
            parse_quote!(
                pub mod shell {
                    use super::*;
                }
            ),
        )
        .expect("generates");
        let code = prettyplease::unparse(&syn::parse2(tokens).expect("parses"));
        let compact: String = code.split_whitespace().collect();
        assert!(compact.contains("pubasyncfnviews_today(&self,)"), "{code}");
        assert!(compact.contains("pubasyncfnshelf_due(&self,)"), "{code}");
        assert!(compact.contains("pubtoday:<i64asToShell>::Shell"), "{code}");
        assert!(compact.contains("ViewsQuery::today(runtime)"), "{code}");
        assert!(!code.contains("clock"), "{code}");
    }

    // Scenario: a command, a query and a view are named as Rust's keywords,
    // and so are parameters of them; another query is spelled raw that need
    // not be. The exported functions hold the names without the `r#`; a
    // parameter, a field and the core's own functions are named raw, as Rust
    // wants it – UniFFI takes the `r#` off.
    #[test]
    fn a_call_named_as_a_keyword_is_the_shell_s() {
        const RAW_MODEL: &str = r##"
            #[derive(amboss_generator::Model)]
            pub struct ShelfModel { pub books: Vec<String> }
            pub enum ShelfModelProcessingError { Missing }
            impl ShelfModel {
                /// Puts a book elsewhere.
                pub fn r#move(&mut self, r#type: i32, to: i32) -> Result<EventOutcome, ShelfModelProcessingError> { todo!() }
                /// Whether a book is there.
                pub fn r#match(&self, r#in: i32) -> Result<bool, ShelfModelProcessingError> { todo!() }
                pub fn r#count(&self, r#from: i32) -> Result<u32, ShelfModelProcessingError> { todo!() }
            }
        "##;
        const RAW_VIEWS: &str = r##"
            #[amboss_generator::view] pub fn r#while(shelf: &ShelfModel) -> u32 { todo!() }
            #[amboss_generator::view] pub fn r#loop(shelf: &ShelfModel, r#in: i32) -> u32 { todo!() }
        "##;
        let args = syn::parse2::<GenerateUniffiApiArgs>(quote! {
            bridge: Bridge,
            cqrs_module: app::api::shell_api::cqrs,
            error: crate::BridgeError,
            models: ["shelf_model.rs"],
            views: ["views.rs"],
        })
        .expect("args");
        let tokens = generate(
            &args,
            &[file(RAW_MODEL)],
            &[file(RAW_VIEWS)],
            parse_quote!(
                pub mod shell {
                    use super::*;
                }
            ),
        )
        .expect("generates");
        let code = prettyplease::unparse(&syn::parse2(tokens).expect("parses"));
        let compact: String = code.split_whitespace().collect();
        for line in [
            "///Putsabookelsewhere.Move{r#type:",
            "ShelfModelCommand::Move(r#type,to)",
            "pubasyncfnshelf_match(&self,r#in:",
            "ShelfModelQuery::r#match(runtime,r#in.clone(),)",
            "pubasyncfnshelf_count(&self,from:",
            "pubasyncfnviews_while(&self,)",
            "pubasyncfnviews_loop(&self,r#in:",
            "pubr#while:<u32asToShell>::Shell",
            "ViewsQuery::r#while(runtime)",
        ] {
            assert!(compact.contains(line), "no `{line}` in:\n{code}");
        }
    }

    // Scenario: a command and a query borrow fields – their own model's
    // and another's – instead of the model. The shell hands in the key
    // only: the shell's event and the exported query carry it alone, and
    // the core's command is built from it.
    #[test]
    fn a_field_parameter_is_no_argument_of_the_shell() {
        const FIELD_MODEL: &str = r#"
            #[derive(amboss_generator::Model)]
            pub struct ShelfModel { pub books: Vec<String>, pub lent: u32 }
            pub enum ShelfModelProcessingError { Missing }
            #[amboss_generator::model]
            impl ShelfModel {
                pub fn shelve(
                    #[field] books: &mut Vec<String>,
                    #[field(OtherModel.count)] count: &u32,
                    title: String,
                ) -> Result<EventOutcome, ShelfModelProcessingError> { todo!() }
                pub fn lent(#[field] lent: &u32, extra: u32) -> Result<u32, ShelfModelProcessingError> { todo!() }
            }
        "#;
        let args = syn::parse2::<GenerateUniffiApiArgs>(quote! {
            bridge: Bridge,
            cqrs_module: app::api::shell_api::cqrs,
            error: crate::BridgeError,
            models: ["shelf_model.rs"],
        })
        .expect("args");
        let tokens = generate(
            &args,
            &[file(FIELD_MODEL)],
            &[],
            parse_quote!(
                pub mod shell {
                    use super::*;
                }
            ),
        )
        .expect("generates");
        let code = prettyplease::unparse(&syn::parse2(tokens).expect("parses"));
        assert_eq!(
            item(&code, "pub enum ShelfCommand"),
            "pub enum ShelfCommand {
        Shelve { title: <String as FromShell>::Shell },
    }"
        );
        let compact: String = code.split_whitespace().collect();
        assert!(
            compact.contains("ShelfModelCommand::Shelve(title)"),
            "{code}"
        );
        assert!(
            compact.contains("pubasyncfnshelf_lent(&self,extra:<u32asFromShell>::Shell,)"),
            "{code}"
        );
        assert!(!code.contains("books"), "{code}");
        assert!(!code.contains("count"), "{code}");
    }

    // Scenario: an app whose shell passes nothing to one view only seeds
    // that view: its ask is a one-tuple, so the seed is no `Ok(ask?)` –
    // which clippy's `needless_question_mark` refuses in the app.
    #[test]
    fn the_view_seed_of_one_view_is_a_one_tuple() {
        const ONE_VIEW: &str = r#"
            #[amboss_generator::view] pub fn shelf(shelf: &ShelfModel) -> Vec<Book> { todo!() }
        "#;
        let args = syn::parse2::<GenerateUniffiApiArgs>(quote! {
            bridge: Bridge,
            cqrs_module: app::api::shell_api::cqrs,
            error: crate::BridgeError,
            models: ["shelf_model.rs"],
            skip: { ShelfModel: [seeded, styled] },
            views: ["views.rs"],
        })
        .expect("args");
        let tokens = generate(
            &args,
            &[file(MODEL)],
            &[file(ONE_VIEW)],
            parse_quote!(
                pub mod shell {
                    use super::*;
                }
            ),
        )
        .expect("generates");
        let code = prettyplease::unparse(&syn::parse2(tokens).expect("parses"));
        assert_eq!(
            item(&code, "pub async fn view_seed"),
            "pub async fn view_seed(
            &self,
        ) -> ::core::result::Result<ViewSeed, crate::BridgeError> {
            let (shelf,) = <Self as QueryBridge>::process_query(
                    self,
                    move |runtime| {
                        Ok((app::api::shell_api::cqrs::ViewsQuery::shelf(runtime)?,))
                    },
                )
                .await?;
            Ok(ViewSeed {
                shelf: ToShell::to_shell(shelf),
            })
        }"
        );
    }

    /// The part of `code` from `start` to the first line that is `}` at
    /// `start`'s indent.
    fn item<'a>(code: &'a str, start: &str) -> &'a str {
        let from = code
            .find(start)
            .unwrap_or_else(|| panic!("`{start}` not in:\n{code}"));
        let line_start = code[..from].rfind('\n').map_or(0, |at| at + 1);
        let indent = &code[line_start..from];
        let end = format!("\n{indent}}}");
        let to = code[from..]
            .find(&end)
            .unwrap_or_else(|| panic!("`{start}` does not end"));
        &code[from..from + to + end.len()]
    }

    // Scenario: every command of the model is the shell's, read from its
    // signature – named fields, the borrowed arguments (a model, a
    // capability) and the supplied one (the clock) left out, the doc
    // comment kept. A command with a capability's answer among its
    // arguments (a `Result`, which UniFFI does not carry) is the domain's
    // own settle command, and a skipped one is no variant either.
    #[test]
    fn the_model_s_commands_are_the_shell_s_events() {
        let code = generated(all()).expect("generates");
        assert_eq!(
            item(&code, "pub enum ShelfCommand"),
            "pub enum ShelfCommand {
        Clear,
        /// Names a book.
        SetTitle {
            path: <BookPath as FromShell>::Shell,
            title: <Option<String> as FromShell>::Shell,
        },
    }"
        );
        assert!(!code.contains("Settled"));
        assert!(!code.contains("Seeded"));
        assert_eq!(
            item(&code, "pub enum Event"),
            "pub enum Event {
        Shelf(ShelfCommand),
    }"
        );
    }

    // Scenario: a shell event becomes the core's command — every shell
    // argument converted, the supplied one evaluated, in the command's order.
    #[test]
    fn a_shell_event_becomes_the_core_s_command() {
        let code = generated(all()).expect("generates");
        assert_eq!(
            item(&code, "ShelfCommand::SetTitle { path, title } =>"),
            "ShelfCommand::SetTitle { path, title } => {
                        let path = <BookPath as FromShell>::from_shell(path)?;
                        let title = <Option<String> as FromShell>::from_shell(title)?;
                        app::api::shell_api::cqrs::ShelfModelCommand::SetTitle(
                            path,
                            title,
                            crate::now_ms(),
                        )
                    }"
        );
        assert!(code.contains(
            "Event::Shelf(command) => {
                        app::api::shell_api::cqrs::ShelfModelCommand::try_from(command)?
                            .into()
                    }"
        ));
        assert!(code.contains("impl TryFrom<Event> for app::api::runtime_api::Events"));
    }

    // Scenario: a view and every query are async exported functions of
    // the bridge — shell types in, the shell's view out, asked through the
    // generated helper off the caller's thread, the injected model left
    // out. A query answering the model itself (the snapshot) and a skipped
    // one are not exported.
    #[test]
    fn views_and_queries_are_async_exported_functions() {
        let code = generated(all()).expect("generates");
        assert_eq!(
            item(&code, "pub async fn views_page"),
            "pub async fn views_page(
            &self,
            path: <BookPath as FromShell>::Shell,
            page: <u32 as FromShell>::Shell,
        ) -> ::core::result::Result<
            <Option<Page> as ToShell>::Shell,
            crate::BridgeError,
        > {
            let path = <BookPath as FromShell>::from_shell(path)?;
            let page = <u32 as FromShell>::from_shell(page)?;
            <Self as QueryBridge>::process_query(
                    self,
                    move |runtime| {
                        app::api::shell_api::cqrs::ViewsQuery::page(
                            runtime,
                            path.clone(),
                            page.clone(),
                        )
                    },
                )
                .await
                .map(ToShell::to_shell)
        }"
        );
        assert!(code.contains("/// The books called so.\n        pub async fn shelf_search("));
        assert!(code.contains("/// The shelf's books.\n        pub async fn views_shelf("));
        assert!(!code.contains("snapshot"));
        assert!(!code.contains("shelf_styled"));
        assert!(code.contains("#[uniffi::export]\n    impl Bridge {"));
    }

    // Scenario: the view seed holds every view the shell passes nothing to
    // (a supplied argument is no shell argument), read in one ask – what a
    // shell shows first.
    #[test]
    fn the_view_seed_holds_every_view_without_shell_arguments() {
        let code = generated(all()).expect("generates");
        assert_eq!(
            item(&code, "pub struct ViewSeed"),
            "pub struct ViewSeed {
        pub clock: <i64 as ToShell>::Shell,
        pub shelf: <Vec<Book> as ToShell>::Shell,
    }"
        );
        assert_eq!(
            item(&code, "pub async fn view_seed"),
            "pub async fn view_seed(
            &self,
        ) -> ::core::result::Result<ViewSeed, crate::BridgeError> {
            let (clock, shelf) = <Self as QueryBridge>::process_query(
                    self,
                    move |runtime| {
                        Ok((
                            app::api::shell_api::cqrs::ViewsQuery::clock(
                                runtime,
                                crate::now_ms(),
                            )?,
                            app::api::shell_api::cqrs::ViewsQuery::shelf(runtime)?,
                        ))
                    },
                )
                .await?;
            Ok(ViewSeed {
                clock: ToShell::to_shell(clock),
                shelf: ToShell::to_shell(shelf),
            })
        }"
        );
    }

    // Scenario: the view kinds are the core's by name, and a step's flags
    // become the shell's kinds – its stale notice.
    #[test]
    fn view_kinds_mirror_the_core_s() {
        let code = generated(all()).expect("generates");
        assert_eq!(
            item(&code, "pub enum ViewKind"),
            "pub enum ViewKind {
        Clock,
        Page,
        Shelf,
    }"
        );
        assert!(code.contains("app::api::runtime_api::ViewKind::Page => ViewKind::Page"));
        assert!(code.contains(
            "pub fn dirty_views(
        flags: &[app::api::runtime_api::UpdatedModelsFlag],
    ) -> Vec<ViewKind> {"
        ));
    }

    // Scenario: skipping a function the model does not have is refused by
    // name.
    #[test]
    fn skipping_an_unknown_function_is_refused() {
        let error = generated(quote! {
            bridge: Bridge,
            cqrs_module: app::api::shell_api::cqrs,
            error: crate::BridgeError,
            models: ["shelf_model.rs"],
            skip: { ShelfModel: [burn] },
        })
        .expect_err("an unknown function is an error");
        assert_eq!(
            error.to_string(),
            "`ShelfModel` has no command or query `burn`"
        );
    }

    // Scenario: without shell commands and views – an app's start, its
    // model not yet given a command or a view – the event and the view
    // kinds are there, empty, so the bridge's runtime and the shells'
    // clients build; no seed, no export.
    #[test]
    fn nothing_given_generates_the_traits_and_empty_kinds() {
        let args = syn::parse2::<GenerateUniffiApiArgs>(quote! {
            bridge: Bridge,
            cqrs_module: app::api::shell_api::cqrs,
            error: crate::BridgeError,
        })
        .expect("parses");
        let tokens = generate(
            &args,
            &[],
            &[],
            parse_quote!(
                mod shell {}
            ),
        )
        .expect("generates");
        let code = prettyplease::unparse(&syn::parse2(tokens).expect("is a file"));
        assert!(code.contains("pub trait ToShell"));
        assert!(code.contains("pub trait QueryBridge"));
        let compact: String = code.split_whitespace().collect();
        assert!(compact.contains("pubenumEvent{}"), "{code}");
        assert!(
            compact.contains("match event {}".replace(' ', "").as_str()),
            "{code}"
        );
        assert!(compact.contains("pubenumViewKind{}"), "{code}");
        assert!(compact.contains("pubfndirty_views("), "{code}");
        assert!(!code.contains("ViewSeed"));
        assert!(!code.contains("uniffi::export"));
    }

    // Scenario: a model with a job – a shell command, the job's check,
    // the run's command and the command recording a call's result. The
    // shell is offered the command only: the check is the runtime's
    // question, no exported query; the run's command – by its mark alone –
    // and the recording one are internal, no variant of the shell's
    // `Event`.
    #[test]
    fn a_job_is_nothing_the_shell_is_offered() {
        const JOB_MODEL: &str = r#"
            #[derive(amboss_generator::Model)]
            pub struct ShelfModel { pub books: Vec<String> }
            pub enum ShelfModelProcessingError { Missing }
            impl ShelfModel {
                pub fn clear(&mut self) -> Result<EventOutcome, ShelfModelProcessingError> { todo!() }
                #[amboss_generator::job_check(shelf)]
                pub fn shelves_due(&self) -> Result<Vec<JobDue<()>>, ShelfModelProcessingError> { todo!() }
                #[job_run(shelf)]
                pub fn run_shelf(&mut self, run: &JobRun) -> Result<EventOutcome, ShelfModelProcessingError> { todo!() }
                #[amboss_generator::internal]
                pub fn shelf_written(&mut self, written: Result<(), String>) -> Result<EventOutcome, ShelfModelProcessingError> { todo!() }
            }
        "#;
        let args = syn::parse2::<GenerateUniffiApiArgs>(quote! {
            bridge: Bridge,
            cqrs_module: app::api::shell_api::cqrs,
            error: crate::BridgeError,
            models: ["shelf_model.rs"],
            views: ["views.rs"],
        })
        .expect("args");
        let tokens = generate(
            &args,
            &[file(JOB_MODEL)],
            &[file(VIEWS)],
            parse_quote!(
                pub mod shell {
                    use super::*;
                }
            ),
        )
        .expect("generates");
        let code = prettyplease::unparse(&syn::parse2(tokens).expect("parses"));
        assert!(code.contains("Clear"), "{code}");
        for left_out in ["shelves_due", "RunShelf", "ShelfWritten"] {
            assert!(!code.contains(left_out), "{left_out} is offered: {code}");
        }
    }
}
