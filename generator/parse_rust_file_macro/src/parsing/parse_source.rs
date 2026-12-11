//! How the generator parses a Rust file.

use proc_macro2::{Group, TokenStream, TokenTree};
use quote::ToTokens as _;
use syn::ext::IdentExt as _;
use syn::{File, Ident, Result};

/// The file of the source, a raw name that need not be raw without its `r#`
/// (`r#Held` is `Held`, `r#lend` is `lend`): rustc takes the two for one, and
/// what is generated of a file – the shells' schema, the SQL – takes a name as
/// it is spelled. A keyword stays raw.
///
/// # Errors
/// What [`syn::parse_file`] does not parse.
pub fn parse_source(source: &str) -> Result<File> {
    let file = syn::parse_file(source)?;
    if !source.contains("r#") {
        return Ok(file);
    }
    syn::parse2(plain(file.into_token_stream()))
}

fn plain(tokens: TokenStream) -> TokenStream {
    tokens
        .into_iter()
        .map(|token| match token {
            TokenTree::Ident(ident) => TokenTree::Ident(plain_ident(ident)),
            TokenTree::Group(group) => {
                let mut plained = Group::new(group.delimiter(), plain(group.stream()));
                plained.set_span(group.span());
                TokenTree::Group(plained)
            }
            TokenTree::Punct(_) | TokenTree::Literal(_) => token,
        })
        .collect()
}

/// The identifier without its `r#` where it is no keyword.
fn plain_ident(ident: Ident) -> Ident {
    let plain = ident.unraw();
    match is_keyword(&plain.to_string()) {
        true => ident,
        false => plain,
    }
}

/// Whether the name is one of Rust's keywords: one syn takes for no
/// identifier, or the edition 2024's own.
pub(crate) fn is_keyword(name: &str) -> bool {
    name == "gen" || syn::parse_str::<Ident>(name).is_err()
}

#[cfg(test)]
mod tests {
    use super::*;

    // Scenario: a file that spells types, a variant, a constant, fields,
    // functions and a parameter raw – where they are defined, named in a field,
    // a generic argument, a macro's call, a path –; strings and a comment that
    // hold such a name. A name that need not be raw loses its `r#`; one that
    // is a keyword – of the edition 2024 too, `gen` – keeps it, and nothing
    // else changes.
    #[test]
    fn a_name_that_need_not_be_raw_is_parsed_without_its_prefix() {
        let parsed = parse_source(
            r##"
            /// Of `r#Held`.
            pub struct r#Held { pub r#type: Vec<r#Kind>, pub r#title: r#_Title }
            pub enum r#Kind { r#Open(crate::r#Held) }
            pub struct r#loan;
            const r#MOST: &str = r#"r#Held"#;
            pub fn r#lend(r#of: u8) -> r#Held { held![r#Held, "r#Held"] }
            pub fn r#move(r#gen: u8, r#union: u8) {}
            "##,
        )
        .expect("the source parses");
        let plain: File = syn::parse_str(
            r##"
            /// Of `r#Held`.
            pub struct Held { pub r#type: Vec<Kind>, pub title: _Title }
            pub enum Kind { Open(crate::Held) }
            pub struct loan;
            const MOST: &str = r#"r#Held"#;
            pub fn lend(of: u8) -> Held { held![Held, "r#Held"] }
            pub fn r#move(r#gen: u8, union: u8) {}
            "##,
        )
        .expect("the source parses");
        assert_eq!(parsed, plain);
    }
}
