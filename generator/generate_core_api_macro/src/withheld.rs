//! A type whose values are never printed: a struct or an enum marked
//! `#[amboss::withheld]` – a key, a recovery phrase – prints its name and
//! "withheld" wherever its values would be printed: in the core, by the
//! `Debug` the mark writes, which every type holding it prints it through;
//! in a typed layer, by what `amboss_schema` finds the mark for
//! (`Schema::withheld`).

pub use amboss_schema::WITHHELD;
use amboss_schema::WORDED;
use parse_rust_file_macro::parsing::scan_crate::{derives, is_marked};
use proc_macro2::{Span, TokenStream};
use syn::ext::IdentExt;
use syn::{Attribute, Error, Generics, Ident, Item, LitStr, Result};

/// The mark itself: on a struct or an enum that has values to withhold,
/// without generic parameters, taking nothing. The item stays as it is;
/// the mark writes its `Debug`, so a second one – derived above the mark or
/// below it, or written by hand – does not compile (E0119).
pub fn withheld(args: TokenStream, item: TokenStream) -> TokenStream {
    let marked = if args.is_empty() {
        marked_type(item.clone())
    } else {
        Err(Error::new_spanned(&args, "`withheld` takes nothing"))
    };
    let written = marked.map_or_else(Error::into_compile_error, |ident| debug_of(&ident));
    quote::quote!(#item #written)
}

/// The type's `Debug`: its name and "withheld".
fn debug_of(ident: &Ident) -> TokenStream {
    let printed = LitStr::new(&format!("{}(withheld)", ident.unraw()), Span::call_site());
    quote::quote!(
        impl ::core::fmt::Debug for #ident {
            fn fmt(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                formatter.write_str(#printed)
            }
        }
    )
}

/// The marked item's name; an item whose values cannot be withheld, or
/// that has none, is refused.
fn marked_type(item: TokenStream) -> Result<Ident> {
    match syn::parse2::<Item>(item)? {
        Item::Struct(item) => withheld_type(
            item.ident,
            &item.generics,
            &item.attrs,
            item.fields.is_empty(),
        ),
        Item::Enum(item) => withheld_type(
            item.ident,
            &item.generics,
            &item.attrs,
            item.variants.is_empty(),
        ),
        other => Err(Error::new_spanned(
            other,
            "`#[amboss::withheld]` marks a struct or an enum: a type whose values are never \
             printed",
        )),
    }
}

fn withheld_type(
    ident: Ident,
    generics: &Generics,
    attrs: &[Attribute],
    empty: bool,
) -> Result<Ident> {
    let name = ident.unraw();
    if !generics.params.is_empty() {
        return Err(Error::new_spanned(
            generics,
            format!(
                "`{name}` is marked `#[amboss::withheld]`: a withheld type takes no generic \
                 parameters"
            ),
        ));
    }
    let refusal = if empty {
        "it holds nothing to withhold"
    } else if is_marked(attrs, WORDED) {
        "it is also marked `#[amboss::worded]`, which crosses as its phrase, its values in it – \
         keep one of the two"
    } else if derives(attrs, "Debug") {
        "it derives `Debug`, which the mark writes – leave it out of the derive"
    } else {
        return Ok(ident);
    };
    Err(Error::new_spanned(
        &ident,
        format!("`{name}` is marked `#[amboss::withheld]`: {refusal}"),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expanded(item: TokenStream) -> String {
        withheld(TokenStream::new(), item).to_string()
    }

    // Scenario: the mark on a struct, a newtype, an enum, a type whose name
    // is raw: the item stays as it is, and a `Debug` is written beside it
    // that prints the type's name and "withheld", none of its fields.
    #[test]
    fn the_mark_writes_a_debug_that_names_the_type_only() {
        for (item, ident, printed) in [
            (
                quote::quote!(
                    pub struct SealedRoot(pub Vec<u8>);
                ),
                quote::quote!(SealedRoot),
                "SealedRoot(withheld)",
            ),
            (
                quote::quote!(
                    #[derive(Clone, PartialEq)]
                    pub struct Loan {
                        pub reader: String,
                    }
                ),
                quote::quote!(Loan),
                "Loan(withheld)",
            ),
            (
                quote::quote!(
                    pub enum Access {
                        Open,
                        Word { word: String },
                    }
                ),
                quote::quote!(Access),
                "Access(withheld)",
            ),
            (
                quote::quote!(
                    struct r#Type(u32);
                ),
                quote::quote!(r#Type),
                "Type(withheld)",
            ),
        ] {
            let debug = quote::quote!(
                impl ::core::fmt::Debug for #ident {
                    fn fmt(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                        formatter.write_str(#printed)
                    }
                }
            );
            assert_eq!(
                expanded(item.clone()),
                quote::quote!(#item #debug).to_string()
            );
        }
    }

    // Scenario: the mark where it does not belong – on a function, an impl
    // block, a union, a type alias, a generic type, a type of a lifetime, a
    // type with no values to withhold, with arguments, beside `worded`, and
    // above a `derive(Debug)`, named however – is refused with its reason,
    // and the item stays beside the error.
    #[test]
    fn the_mark_is_refused_where_it_does_not_belong() {
        for (item, refusal) in [
            (
                quote::quote!(
                    pub fn secret() {}
                ),
                "marks a struct or an enum",
            ),
            (
                quote::quote!(
                    impl Secret {
                        fn new() {}
                    }
                ),
                "marks a struct or an enum",
            ),
            (
                quote::quote!(
                    union Secret {
                        a: u32,
                        b: f32,
                    }
                ),
                "marks a struct or an enum",
            ),
            (
                quote::quote!(
                    type Secret = Vec<u8>;
                ),
                "marks a struct or an enum",
            ),
            (
                quote::quote!(
                    struct Secret<T>(T);
                ),
                "takes no generic parameters",
            ),
            (
                quote::quote!(
                    enum Secret<'a> {
                        Word(&'a str),
                    }
                ),
                "takes no generic parameters",
            ),
            (
                quote::quote!(
                    struct Secret;
                ),
                "holds nothing to withhold",
            ),
            (
                quote::quote!(
                    struct Secret {}
                ),
                "holds nothing to withhold",
            ),
            (
                quote::quote!(
                    enum Secret {}
                ),
                "holds nothing to withhold",
            ),
            (
                quote::quote!(
                    #[amboss::worded]
                    struct Secret(Vec<u8>);
                ),
                "marked `#[amboss::worded]`",
            ),
            (
                quote::quote!(
                    #[derive(Clone, Debug)]
                    struct Secret(Vec<u8>);
                ),
                "derives `Debug`",
            ),
            (
                quote::quote!(
                    #[derive(Clone, std::fmt::Debug)]
                    enum Secret {
                        Word(String),
                    }
                ),
                "derives `Debug`",
            ),
        ] {
            let refused = expanded(item.clone());
            assert!(
                refused.contains("compile_error") && refused.contains(refusal),
                "{refused}"
            );
            assert!(refused.contains(&item.to_string()), "{refused}");
        }
        let with_arguments = withheld(
            quote::quote!(bytes),
            quote::quote!(
                struct Secret(Vec<u8>);
            ),
        )
        .to_string();
        assert!(
            with_arguments.contains("compile_error") && with_arguments.contains("takes nothing"),
            "{with_arguments}"
        );
    }
}
