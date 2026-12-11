//! The app's constants: what every shell needs of the core before it pulls
//! anything – a palette, a margin, the name of a format –, the value of one
//! pure function marked `#[amboss::shell_start]`, handed with the open's
//! answer.
//!
//! # The design
//!
//! - **The mark** stands on one `pub fn` of a model-free sub-crate of the
//!   core, as a shell function's does (`crate::shell_fn`), that takes
//!   nothing and returns the constants: `#[amboss::shell_start] pub fn
//!   constants() -> AppConstants`. `generate_core_api` finds it when it
//!   scans the crate.
//! - **The schema**: its value is a struct or an enum of the crate – typed,
//!   not keys and values –, `OpenAnswer.constants`, beside the open's
//!   outcome: `OpenAnswer { constants, outcome: OpenOutcome }`. An app
//!   without the mark has an `OpenAnswer` without the field; its shells
//!   read the outcome alone.
//! - **The answer**: the generated `open_answer_to_flat` calls the function
//!   each time it writes an answer – a failed open's too: it needs no
//!   database and no runtime.
//!
//! # What is refused
//!
//! The form of a shell function's mark refuses (`pub`, neither `async` nor
//! `unsafe`, no generic parameters, a value, nothing impure named in its
//! body – a guard, not a proof), and more:
//!
//! - a parameter: the constants are computed from nothing, before any
//!   runtime exists;
//! - a `Result`: the constants are there at every open, a failed one too;
//! - a value that is no struct or enum named by a path (`Vec<Color>`, a
//!   tuple): wrap it in one, its fields named;
//! - the mark outside a model-free sub-crate, and a second marked function.

use parse_rust_file_macro::parsing::scan_crate::{ScannedFile, is_marked};
use proc_macro2::{Span, TokenStream};
use quote::ToTokens;
use syn::{Error, Ident, Item, ItemFn, Result, ReturnType, Type};

use crate::shell_fn::{PureMark, not_in_a_model_free_sub_crate, pure_function, result_ok};

/// The mark, by its last segment.
const MARK: &str = "shell_start";

/// The form the mark asks, in a shell function's words.
const START: PureMark = PureMark {
    what: "start function",
    caller: "the generated open answer",
};

/// The function marked `#[amboss::shell_start]` of the scanned crate.
#[derive(Debug, Clone)]
pub(crate) struct ShellStart {
    pub(crate) name: Ident,
    /// The module the generated code names it by (`palette::colors`).
    pub(crate) module: syn::Path,
    /// The constants' type, by its name.
    pub(crate) returns: Type,
}

/// The mark itself: on a `pub fn` that takes nothing, returns a struct or
/// an enum named by a path – no `Result` – and is otherwise a pure
/// function's form. It changes nothing: `generate_core_api` finds the
/// function by it when it scans the crate.
pub fn shell_start(args: TokenStream, item: TokenStream) -> TokenStream {
    let checked = if args.is_empty() {
        syn::parse2::<Item>(item.clone()).and_then(|item| match item {
            Item::Fn(function) => marked_start(&function).map(|_| ()),
            other => Err(Error::new_spanned(
                other,
                "`#[amboss::shell_start]` marks a function: the pure function returning the \
                 app's constants",
            )),
        })
    } else {
        Err(Error::new_spanned(&args, "`shell_start` takes nothing"))
    };
    match checked {
        Ok(()) => item,
        Err(error) => {
            let error = error.into_compile_error();
            quote::quote!(#item #error)
        }
    }
}

/// What the mark sees of the function: its form, and the name of the type
/// it returns.
fn marked_start(function: &ItemFn) -> Result<Ident> {
    pure_function(function, &START)?;
    let name = &function.sig.ident;
    if let Some(input) = function.sig.inputs.first() {
        return Err(Error::new_spanned(
            input,
            format!(
                "the start function `{name}` takes parameters: the app's constants are computed \
                 from nothing, before any runtime exists – also when the open fails"
            ),
        ));
    }
    let ReturnType::Type(_, output) = &function.sig.output else {
        return Err(Error::new_spanned(
            &function.sig,
            format!("the start function `{name}` returns nothing: it returns the constants"),
        ));
    };
    if result_ok(output).is_some() {
        return Err(Error::new_spanned(
            output,
            format!(
                "the start function `{name}` returns a `Result`: the constants are there at \
                 every open, a failed one too – return them"
            ),
        ));
    }
    constants_ident(output).cloned().ok_or_else(|| {
        Error::new_spanned(
            output,
            format!(
                "the start function `{name}` returns `{}`: the constants are a struct or an \
                 enum of the crate, named by a path – wrap the value in one, its fields named",
                output.to_token_stream()
            ),
        )
    })
}

/// The name of a type named by a path without generic arguments.
fn constants_ident(tipe: &Type) -> Option<&Ident> {
    match tipe {
        Type::Path(path) if path.qself.is_none() => {
            let last = path.path.segments.last()?;
            last.arguments.is_none().then_some(&last.ident)
        }
        Type::Paren(paren) => constants_ident(&paren.elem),
        Type::Group(group) => constants_ident(&group.elem),
        _ => None,
    }
}

/// The functions of the file marked `#[shell_start]` (by the mark's last
/// segment: `#[amboss::shell_start]`).
fn marked_in(file: &ScannedFile) -> impl Iterator<Item = &ItemFn> {
    file.ast.items.iter().filter_map(|item| match item {
        Item::Fn(function) if is_marked(&function.attrs, MARK) => Some(function),
        _ => None,
    })
}

/// The start function of the scanned crate, none when no function is
/// marked. Refused: the mark outside a model-free sub-crate, a function
/// the mark refuses (a file the build did not compile), and two marked
/// functions – naming both files.
pub(crate) fn start_of(files: &[ScannedFile]) -> Result<Option<ShellStart>> {
    let mut refused: Option<Error> = None;
    let mut refuse = |error: Error| match &mut refused {
        Some(refused) => refused.combine(error),
        None => refused = Some(error),
    };
    let mut found: Vec<(ShellStart, &str)> = Vec::new();
    for file in files {
        for function in marked_in(file) {
            let name = &function.sig.ident;
            if let Some(why) = not_in_a_model_free_sub_crate(file, files, MARK) {
                refuse(Error::new(
                    Span::call_site(),
                    format!("the start function `{name}` in `{}`: {why}", file.file),
                ));
                continue;
            }
            match marked_start(function) {
                Ok(returns) => found.push((
                    ShellStart {
                        name: name.clone(),
                        module: file.base_path.clone(),
                        returns: syn::parse_quote!(#returns),
                    },
                    file.file.as_str(),
                )),
                Err(error) => refuse(Error::new(
                    Span::call_site(),
                    format!("in `{}`: {error}", file.file),
                )),
            }
        }
    }
    if let [_, _, ..] = found.as_slice() {
        refuse(Error::new(
            Span::call_site(),
            format!(
                "`#[amboss::shell_start]` marks one function, the app's constants; it marks {}",
                found
                    .iter()
                    .map(|(start, file)| format!("`{}` in `{file}`", start.name))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        ));
    }
    match refused {
        Some(refused) => Err(refused),
        None => Ok(found.pop().map(|(start, _)| start)),
    }
}

/// The type of the app's constants, for the codegen step – which reads the
/// crate and refuses nothing: the crate's build does. The first marked
/// function's, by its name.
pub(crate) fn constants_root_of(files: &[ScannedFile]) -> Option<Type> {
    files
        .iter()
        .flat_map(marked_in)
        .find_map(|function| match &function.sig.output {
            ReturnType::Type(_, output) => constants_ident(output).map(|ident| {
                let ident = ident.clone();
                syn::parse_quote!(#ident)
            }),
            ReturnType::Default => None,
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scanned(file: &str, module: &str, source: &str) -> ScannedFile {
        ScannedFile {
            file: file.to_string(),
            path: std::path::PathBuf::new(),
            base_path: syn::parse_str(module).expect("the module path parses"),
            source: source.to_string(),
            ast: syn::parse_file(source).expect("the source parses"),
        }
    }

    fn refusal(source: &str) -> String {
        let item: TokenStream = source.parse().expect("the source parses");
        let out = shell_start(TokenStream::new(), item).to_string();
        match out.find("compile_error") {
            Some(at) => out[at..].to_string(),
            None => String::new(),
        }
    }

    // Scenario: the one function marked in a model-free sub-crate is the
    // app's start function, its value's type named; a crate without one
    // has none, and the codegen step reads the same type.
    #[test]
    fn the_marked_function_of_a_sub_crate_is_the_start() {
        let files = [
            scanned(
                "palette/src/colors.rs",
                "palette::colors",
                "#[amboss::shell_start] pub fn constants() -> palette::Constants { todo() }
                 pub fn plain() -> u8 { 0 }",
            ),
            scanned(
                "src/domain/shelf_model.rs",
                "crate::domain::shelf_model",
                "#[derive(amboss::Model)] pub struct ShelfModel { #[persist] books: Vec<String> }",
            ),
        ];
        let start = start_of(&files)
            .expect("one start function")
            .expect("it is found");
        assert_eq!(start.name, "constants");
        assert_eq!(
            start.module.to_token_stream().to_string(),
            "palette :: colors"
        );
        assert_eq!(start.returns, syn::parse_quote!(Constants));
        assert_eq!(
            constants_root_of(&files),
            Some(syn::parse_quote!(Constants))
        );

        assert!(start_of(&files[1..]).expect("no mark").is_none());
        assert_eq!(constants_root_of(&files[1..]), None);
    }

    // Scenario: the mark in the core crate's own module, the mark in a
    // sub-crate that holds a model, and two marked functions are refused,
    // each naming where.
    #[test]
    fn the_mark_stands_once_in_a_model_free_sub_crate() {
        let in_core = [scanned(
            "src/domain/start.rs",
            "crate::domain::start",
            "#[amboss::shell_start] pub fn constants() -> Constants { todo() }",
        )];
        assert_eq!(
            start_of(&in_core).expect_err("in the core").to_string(),
            "the start function `constants` in `src/domain/start.rs`: `#[amboss::shell_start]` \
             marks a function of a model-free sub-crate of the core \
             (`<core>/<sub_crate>/src/…`), not one of the core crate's own modules – what holds \
             no model cannot read one"
        );

        let with_model = [
            scanned(
                "pages/src/start.rs",
                "pages::start",
                "#[amboss::shell_start] pub fn constants() -> Constants { todo() }",
            ),
            scanned(
                "pages/src/model.rs",
                "pages::model",
                "#[derive(Model)] pub struct PagesModel { #[persist] count: u8 }",
            ),
        ];
        assert_eq!(
            start_of(&with_model)
                .expect_err("beside a model")
                .to_string(),
            "the start function `constants` in `pages/src/start.rs`: the sub-crate `pages` holds \
             the model `PagesModel` (`pages/src/model.rs`); `#[amboss::shell_start]` marks a \
             function of a model-free sub-crate"
        );

        let twice = [
            scanned(
                "palette/src/lib.rs",
                "palette",
                "#[shell_start] pub fn constants() -> Constants { todo() }",
            ),
            scanned(
                "palette/src/more.rs",
                "palette::more",
                "#[shell_start] pub fn more() -> More { todo() }",
            ),
        ];
        assert_eq!(
            start_of(&twice).expect_err("two marks").to_string(),
            "`#[amboss::shell_start]` marks one function, the app's constants; it marks \
             `constants` in `palette/src/lib.rs`, `more` in `palette/src/more.rs`"
        );
    }

    // Scenario: the mark stands on a `pub fn` that takes nothing and returns
    // a named type – no `Result` –, in a pure function's form; anything else
    // is refused where it stands.
    #[test]
    fn the_mark_refuses_what_is_no_pure_function_of_nothing() {
        assert_eq!(
            refusal("pub fn constants() -> Constants { Constants { margin: 8 } }"),
            ""
        );
        assert_eq!(
            refusal("pub fn constants() -> crate::palette::Constants { todo() }"),
            ""
        );
        let refused = |source: &str, why: &str| {
            let refusal = refusal(source);
            assert!(refusal.contains(why), "`{source}`: {refusal}");
        };
        refused(
            "pub struct Constants { pub margin: u8 }",
            "marks a function",
        );
        refused(
            "pub fn constants(margin: u8) -> Constants { todo() }",
            "the start function `constants` takes parameters",
        );
        refused(
            "pub fn constants() -> Result<Constants, Refused> { todo() }",
            "returns a `Result`",
        );
        refused(
            "pub fn constants() -> Vec<Color> { todo() }",
            "the constants are a struct or an enum of the crate, named by a path",
        );
        refused(
            "pub fn constants() -> (u8, u8) { todo() }",
            "the constants are a struct or an enum of the crate, named by a path",
        );
        refused("fn constants() -> Constants { todo() }", "is not `pub`");
        refused(
            "pub async fn constants() -> Constants { todo() }",
            "is `async`",
        );
        refused(
            "pub fn constants<T>() -> Constants { todo() }",
            "takes generic parameters",
        );
        refused("pub fn constants() { }", "returns nothing");
        refused(
            "pub fn constants() -> Constants { static AT: u8 = 0; todo() }",
            "the start function `constants` names `static`",
        );
        refused(
            "pub fn constants() -> Constants { let _ = std::time::SystemTime::now(); todo() }",
            "names `SystemTime`",
        );
        let item: TokenStream = "pub fn constants() -> Constants { todo() }"
            .parse()
            .expect("parses");
        assert!(
            shell_start(quote::quote!(again), item)
                .to_string()
                .contains("`shell_start` takes nothing")
        );
    }
}
