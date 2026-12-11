use parse_rust_file_macro::parsing::extract_type::SnakeCaseIdent;
use parse_rust_file_macro::parsing::parse_source::parse_source;
use parse_rust_file_macro::parsing::read_rust_files::ParsedFile;
use parse_rust_file_macro::parsing::scan_crate::is_marked;
use proc_macro2::Span;
use syn::{Item, ItemUse, Path, Result, ReturnType, Visibility, parse_quote};

use crate::generating::cqrs_data::{CqrsSig, Receiver};
use crate::parsing::parse_cqrs_impl::get_cqrs_fns_inputs;

/// The view functions of the crate, by name, and the imports that bring
/// them and their view types into the generated code.
pub struct ParsedViews {
    pub views: Vec<CqrsSig>,
    pub use_statements: Vec<ItemUse>,
}

/// The view functions of the given files: every `pub fn` marked
/// `#[amboss::view]` – it borrows the models it reads, may borrow a
/// capability for its inline methods (the clock), takes what the shell
/// passes (a scope) by value and returns the view. `invoking_crate` is the
/// crate the macro runs in — a view file of that crate is imported as
/// `crate::…`.
pub fn parse_views(
    parsed_files: &[ParsedFile],
    invoking_crate: Option<&str>,
) -> Result<ParsedViews> {
    let parsed: Vec<(Path, syn::File)> = parsed_files
        .iter()
        .map(|parsed_file| {
            parse_source(&parsed_file.source_code.0).map(|ast| (parsed_file.base_path.clone(), ast))
        })
        .collect::<Result<_>>()?;
    parse_views_of(
        parsed.iter().map(|(base_path, ast)| (base_path, ast)),
        invoking_crate,
    )
}

/// [`parse_views`] of files already parsed – the crate's scan.
pub fn parse_views_of<'a>(
    files: impl IntoIterator<Item = (&'a Path, &'a syn::File)>,
    invoking_crate: Option<&str>,
) -> Result<ParsedViews> {
    let mut views: Vec<CqrsSig> = Vec::new();
    let mut use_statements: Vec<ItemUse> = Vec::new();

    for (base_path, ast) in files {
        let marked: Vec<&syn::ItemFn> = ast
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Fn(item_fn) if is_marked(&item_fn.attrs, "view") => Some(item_fn),
                _ => None,
            })
            .collect();
        if marked.is_empty() {
            continue;
        }
        let module_path = path_in_crate(base_path, invoking_crate);
        use_statements.push(parse_quote!(use #module_path::*;));

        for item_fn in marked {
            if !matches!(item_fn.vis, Visibility::Public(_)) {
                return Err(syn::Error::new_spanned(
                    &item_fn.sig,
                    format!(
                        "view function `{}` is not `pub`: the generated view query calls it \
                         from the `api` module",
                        item_fn.sig.ident
                    ),
                ));
            }
            let output = match &item_fn.sig.output {
                ReturnType::Type(_, tipe) => (**tipe).clone(),
                ReturnType::Default => {
                    return Err(syn::Error::new_spanned(
                        &item_fn.sig,
                        format!(
                            "view function `{}` returns nothing; a view function returns its view",
                            item_fn.sig.ident
                        ),
                    ));
                }
            };
            views.push(CqrsSig {
                fn_ident: SnakeCaseIdent::from(item_fn.sig.ident.clone()),
                receiver: Receiver::None,
                input: get_cqrs_fns_inputs(&item_fn.sig.inputs, None)?,
                output,
            });
        }
    }

    views.sort_by_key(|view| view.fn_ident.to_string());
    if let Some(pair) = views
        .windows(2)
        .find(|pair| pair[0].fn_ident == pair[1].fn_ident)
    {
        return Err(syn::Error::new(
            Span::call_site(),
            format!(
                "two view functions are named `{}`; a view's name is its query and its ViewKind",
                pair[0].fn_ident
            ),
        ));
    }

    Ok(ParsedViews {
        views,
        use_statements,
    })
}

/// `my_crate::views::dashboard` read from inside `my_crate` is
/// `crate::views::dashboard`.
fn path_in_crate(base_path: &Path, invoking_crate: Option<&str>) -> Path {
    let Some(invoking_crate) = invoking_crate else {
        return base_path.clone();
    };
    let invoking_crate = invoking_crate.replace('-', "_");
    let mut segments = base_path.segments.iter();
    match segments.next() {
        Some(first) if first.ident == invoking_crate => {
            let rest: Vec<_> = segments.collect();
            parse_quote!(crate #(:: #rest)*)
        }
        _ => base_path.clone(),
    }
}

#[cfg(test)]
mod tests {
    use parse_rust_file_macro::parsing::read_rust_files::{ParsedFile, SourceCodeString};
    use quote::ToTokens;
    use syn::parse_quote;

    use super::{parse_views, path_in_crate};

    fn file(base_path: syn::Path, code: &str) -> ParsedFile {
        ParsedFile {
            base_path,
            source_code: SourceCodeString(code.to_string()),
        }
    }

    // Scenario: a view file holds two marked view functions, a public
    // function without the mark and a private helper. The marked ones are
    // the views, by name; the others are none.
    #[test]
    fn public_functions_are_the_views() {
        let parsed = parse_views(
            &[file(
                parse_quote!(crate::views_file),
                r#"
                pub struct Summary { pub count: usize }
                #[amboss::view]
                pub fn summary(good: &MyGoodDomainModel, now_ms: i64) -> Summary { helper(good) }
                #[amboss::view]
                pub fn all(good: &MyGoodDomainModel, second: &MySecondDomainModel) -> Vec<String> { vec![] }
                pub fn unmarked(good: &MyGoodDomainModel) -> u32 { 0 }
                fn helper(good: &MyGoodDomainModel) -> Summary { Summary { count: 0 } }
                "#,
            )],
            None,
        )
        .expect("the view file parses");

        let names: Vec<String> = parsed
            .views
            .iter()
            .map(|view| view.fn_ident.to_string())
            .collect();
        assert_eq!(names, ["all", "summary"]);
        assert_eq!(parsed.views[1].input.len(), 2);
        assert_eq!(
            parsed.views[1].output.to_token_stream().to_string(),
            "Summary"
        );
        assert_eq!(
            parsed.use_statements[0].to_token_stream().to_string(),
            "use crate :: views_file :: * ;"
        );
    }

    // Scenario: a view function without a return type is refused.
    #[test]
    fn a_view_returns_its_view() {
        let error = parse_views(
            &[file(
                parse_quote!(crate::views_file),
                "#[amboss::view] pub fn nothing(good: &MyGoodDomainModel) {}",
            )],
            None,
        )
        .err()
        .expect("a view without a return type is an error");
        assert!(error.to_string().contains("returns nothing"));
    }

    // Scenario: the same view name in two files is refused.
    #[test]
    fn view_names_are_unique() {
        let code = "#[amboss::view] pub fn summary(good: &MyGoodDomainModel) -> usize { 0 }";
        let error = parse_views(
            &[
                file(parse_quote!(crate::a), code),
                file(parse_quote!(crate::b), code),
            ],
            None,
        )
        .err()
        .expect("two views of one name are an error");
        assert!(error.to_string().contains("two view functions"));
    }

    // Scenario: a marked function that is not `pub` is refused – the
    // generated query could not call it.
    #[test]
    fn a_view_is_pub() {
        let error = parse_views(
            &[file(
                parse_quote!(crate::views_file),
                "#[amboss::view] fn hidden(good: &MyGoodDomainModel) -> usize { 0 }",
            )],
            None,
        )
        .err()
        .expect("a private view is an error");
        assert!(error.to_string().contains("is not `pub`"), "{error}");
    }

    // Scenario: a view file of the crate that runs the macro is reached
    // through `crate`, one of another crate through its name.
    #[test]
    fn own_crate_paths_start_at_crate() {
        let own = path_in_crate(&parse_quote!(app_core::views::dashboard), Some("app_core"));
        assert_eq!(
            own.to_token_stream().to_string(),
            "crate :: views :: dashboard"
        );
        let other = path_in_crate(&parse_quote!(other::views::dashboard), Some("app-core"));
        assert_eq!(
            other.to_token_stream().to_string(),
            "other :: views :: dashboard"
        );
    }
}
