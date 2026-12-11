//! A core type that crosses to the shells as its phrase: a struct or an
//! enum marked `#[amboss::worded]` – a notice, a reason – is written into a
//! view as the union `TextPhrase` of the app's phrases' part, worded by
//! the app's own function (`phrase_of`) that the bridge hands with the
//! capabilities (the generated `Phrasing`). The core knows no text: what
//! it holds is a typed value; the words are the app's catalog's.

use amboss_schema::WITHHELD;
use parse_rust_file_macro::parsing::scan_crate::is_marked;
use proc_macro2::TokenStream;
use syn::{Attribute, Error, Generics, Ident, Item, Result};

/// The mark itself: on a struct or an enum without generic parameters,
/// taking nothing. It changes nothing: `generate_core_api` finds the type
/// by it when it maps what crosses (`amboss_schema`'s `Mapped::Worded`).
pub fn worded(args: TokenStream, item: TokenStream) -> TokenStream {
    let checked = if args.is_empty() {
        marked_type(item.clone()).map(|_| ())
    } else {
        Err(Error::new_spanned(&args, "`worded` takes nothing"))
    };
    match checked {
        Ok(()) => item,
        Err(error) => {
            let error = error.into_compile_error();
            quote::quote!(#item #error)
        }
    }
}

/// The marked item's name; an item that is no struct or enum, one with
/// generic parameters – the app words one type with one function –, or one
/// whose values are withheld, which its phrase would hold, is refused.
fn marked_type(item: TokenStream) -> Result<Ident> {
    match syn::parse2::<Item>(item)? {
        Item::Struct(item) => worded_type(item.ident, &item.generics, &item.attrs),
        Item::Enum(item) => worded_type(item.ident, &item.generics, &item.attrs),
        other => Err(Error::new_spanned(
            other,
            "`#[amboss::worded]` marks a struct or an enum: a value the shells are handed as \
             its phrase",
        )),
    }
}

fn worded_type(ident: Ident, generics: &Generics, attrs: &[Attribute]) -> Result<Ident> {
    if !generics.params.is_empty() {
        return Err(Error::new_spanned(
            generics,
            format!(
                "`{ident}` is marked `#[amboss::worded]`: a worded type takes no generic \
                 parameters"
            ),
        ));
    }
    if is_marked(attrs, WITHHELD) {
        return Err(Error::new_spanned(
            &ident,
            format!(
                "`{ident}` is marked `#[amboss::worded]`: it is also marked \
                 `#[amboss::withheld]`, but crosses as its phrase, its values in it – keep one \
                 of the two"
            ),
        ));
    }
    Ok(ident)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Scenario: the mark stands on a struct or an enum and takes nothing,
    // changing nothing; on a function, on a generic type, beside `withheld`
    // or with arguments it is refused.
    #[test]
    fn the_mark_is_refused_where_it_does_not_belong() {
        let enum_item = quote::quote!(
            pub enum Notice {
                Saved { count: u32 },
                Lost,
            }
        );
        assert_eq!(
            worded(TokenStream::new(), enum_item.clone()).to_string(),
            enum_item.to_string()
        );
        for (args, item, refusal) in [
            (
                TokenStream::new(),
                quote::quote!(
                    pub fn notice() {}
                ),
                "marks a struct or an enum",
            ),
            (
                TokenStream::new(),
                quote::quote!(
                    pub enum Notice<T> {
                        Saved(T),
                    }
                ),
                "takes no generic parameters",
            ),
            (
                TokenStream::new(),
                quote::quote!(
                    #[amboss::withheld]
                    pub enum Notice {
                        Lost,
                    }
                ),
                "marked `#[amboss::withheld]`",
            ),
            (quote::quote!(phrase_of), enum_item, "takes nothing"),
        ] {
            let expanded = worded(args, item).to_string();
            assert!(
                expanded.contains("compile_error") && expanded.contains(refusal),
                "{expanded}"
            );
        }
    }
}
