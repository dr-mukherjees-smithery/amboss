//! What a shell opens the app with: the app's type marked
//! `#[amboss::shell_open]` – the database's path, and whatever else the
//! app's start needs from the platform (a folder the user picked, a title
//! worded in the user's language). It is rooted in the schema's
//! `OpenMessage { open }`, which every typed layer writes (`ShellOpen`),
//! and the generated `open_from_flat` reads a shell's bytes back into it –
//! for the app's bridge, before any runtime exists.

use parse_rust_file_macro::parsing::scan_crate::{ScannedFile, is_marked};
use proc_macro2::{Span, TokenStream};
use syn::{Error, Generics, Ident, Item, Result};

/// The mark, by its last segment.
const MARK: &str = "shell_open";

/// The mark itself: on a struct or an enum without generic parameters,
/// taking nothing. It changes nothing: `generate_core_api` finds the type
/// by it when it scans the crate.
pub fn shell_open(args: TokenStream, item: TokenStream) -> TokenStream {
    let checked = if args.is_empty() {
        marked_type(item.clone()).map(|_| ())
    } else {
        Err(Error::new_spanned(&args, "`shell_open` takes nothing"))
    };
    match checked {
        Ok(()) => item,
        Err(error) => {
            let error = error.into_compile_error();
            quote::quote!(#item #error)
        }
    }
}

/// The marked item's name; an item that is no struct or enum, or one with
/// generic parameters, is refused – a shell writes one type.
fn marked_type(item: TokenStream) -> Result<Ident> {
    match syn::parse2::<Item>(item)? {
        Item::Struct(item) => without_generics(item.ident, &item.generics),
        Item::Enum(item) => without_generics(item.ident, &item.generics),
        other => Err(Error::new_spanned(
            other,
            "`#[amboss::shell_open]` marks a struct or an enum: what a shell opens the app with",
        )),
    }
}

fn without_generics(ident: Ident, generics: &Generics) -> Result<Ident> {
    if generics.params.is_empty() {
        Ok(ident)
    } else {
        Err(Error::new_spanned(
            generics,
            format!(
                "`{ident}` is marked `#[amboss::shell_open]`: what a shell opens the app with \
                 takes no generic parameters"
            ),
        ))
    }
}

/// The open message of the scanned crate: the one struct or enum marked
/// `#[amboss::shell_open]`, none when no type is. Two marked types are
/// refused, naming both files.
pub(crate) fn open_message_of(files: &[ScannedFile]) -> Result<Option<syn::Type>> {
    let marked: Vec<(Ident, &str)> = files
        .iter()
        .flat_map(|file| {
            file.ast.items.iter().filter_map(move |item| {
                let (ident, attrs) = match item {
                    Item::Struct(item) => (&item.ident, &item.attrs),
                    Item::Enum(item) => (&item.ident, &item.attrs),
                    _ => return None,
                };
                is_marked(attrs, MARK).then(|| (ident.clone(), file.file.as_str()))
            })
        })
        .collect();
    match marked.as_slice() {
        [] => Ok(None),
        [(ident, _)] => Ok(Some(syn::parse_quote!(#ident))),
        more => Err(Error::new(
            Span::call_site(),
            format!(
                "`#[amboss::shell_open]` marks one type, what a shell opens the app with; it \
                 marks {}",
                more.iter()
                    .map(|(ident, file)| format!("`{ident}` in `{file}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scanned(file: &str, source: &str) -> ScannedFile {
        ScannedFile {
            file: file.to_string(),
            path: std::path::PathBuf::new(),
            base_path: syn::parse_quote!(crate::opening),
            source: source.to_string(),
            ast: syn::parse_file(source).expect("the source parses"),
        }
    }

    // Scenario: the one type marked `#[amboss::shell_open]` is the open
    // message, whatever file holds it; a crate without one has none; two
    // marked types are refused, naming both files.
    #[test]
    fn the_marked_type_is_the_open_message() {
        let marked = scanned(
            "src/opening.rs",
            "#[amboss::shell_open] pub struct Opening { pub path: String }",
        );
        let plain = scanned("src/plain.rs", "pub struct Plain { pub path: String }");
        let found = open_message_of(&[plain, marked]).expect("one marked type");
        assert_eq!(found, Some(syn::parse_quote!(Opening)));
        let none = scanned("src/plain.rs", "pub enum Plain { A }");
        assert_eq!(open_message_of(&[none]).expect("no marked type"), None);

        let twice = [
            scanned(
                "src/a.rs",
                "#[amboss::shell_open] pub struct A { pub path: String }",
            ),
            scanned("src/b.rs", "#[shell_open] pub enum B { Here(String) }"),
        ];
        let refused = open_message_of(&twice).expect_err("two marked types");
        assert_eq!(
            refused.to_string(),
            "`#[amboss::shell_open]` marks one type, what a shell opens the app with; it marks \
             `A` in `src/a.rs`, `B` in `src/b.rs`"
        );
    }

    // Scenario: the mark stands on a struct or an enum and takes nothing;
    // on a function, on a generic type or with arguments it is refused.
    #[test]
    fn the_mark_is_refused_where_it_does_not_belong() {
        let struct_item = quote::quote!(
            pub struct Opening {
                pub path: String,
            }
        );
        assert_eq!(
            shell_open(TokenStream::new(), struct_item.clone()).to_string(),
            struct_item.to_string()
        );
        for (args, item, refusal) in [
            (
                TokenStream::new(),
                quote::quote!(
                    pub fn open() {}
                ),
                "marks a struct or an enum",
            ),
            (
                TokenStream::new(),
                quote::quote!(
                    pub struct Opening<T> {
                        pub path: T,
                    }
                ),
                "takes no generic parameters",
            ),
            (quote::quote!(path), struct_item, "takes nothing"),
        ] {
            let expanded = shell_open(args, item).to_string();
            assert!(
                expanded.contains("compile_error") && expanded.contains(refusal),
                "{expanded}"
            );
        }
    }
}
