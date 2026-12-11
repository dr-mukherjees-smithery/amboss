use std::fmt::Display;

use proc_macro2::Span;

use quote::{ToTokens, format_ident};
use syn::{Ident, Path, PathArguments, Result, Type};

use stringcase::{Options, pascal_case, snake_case_with_options};

use crate::parsing::parse_source::is_keyword;

/// extracts the path from a type
pub fn get_path(tipe: &Type) -> Result<Path> {
    match tipe {
        syn::Type::Path(type_path) => Ok(type_path.path.to_owned()),
        _ => Err(syn::Error::new(Span::call_site(), "Not a struct type.")),
    }
}

const UNDERSCORE_SEPARATOR: Options = Options {
    separate_before_non_alphabets: false,
    separate_after_non_alphabets: true,
    separators: "_",
    keep: "",
};

/// A name in snake case. Of a raw identifier it is raw where it has to be
/// (`r#move`); as a part of another name it is without the `r#`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct SnakeCaseIdent(Ident);
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct PascalCaseIdent(Ident);

impl Display for SnakeCaseIdent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}
impl quote::IdentFragment for SnakeCaseIdent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        quote::IdentFragment::fmt(&self.0, f)
    }
}
impl From<&str> for SnakeCaseIdent {
    fn from(value: &str) -> Self {
        let (raw, value) = split_raw(value);
        let snake = snake_case_with_options(&clean_string(value), &UNDERSCORE_SEPARATOR);
        SnakeCaseIdent(match raw && is_keyword(&snake) {
            true => format_ident!("r#{}", snake),
            false => format_ident!("{}", snake),
        })
    }
}
impl From<String> for SnakeCaseIdent {
    fn from(value: String) -> Self {
        SnakeCaseIdent::from(clean_string(&value).as_str())
    }
}
impl From<Ident> for SnakeCaseIdent {
    fn from(ident: Ident) -> Self {
        SnakeCaseIdent::from(ident.to_string())
    }
}
impl From<SnakeCaseIdent> for Ident {
    fn from(value: SnakeCaseIdent) -> Self {
        value.0
    }
}

impl Display for PascalCaseIdent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}
impl From<&str> for PascalCaseIdent {
    fn from(value: &str) -> Self {
        let (_, value) = split_raw(value);
        PascalCaseIdent(format_ident!("{}", pascal_case(&clean_string(value))))
    }
}
impl From<String> for PascalCaseIdent {
    fn from(value: String) -> Self {
        PascalCaseIdent::from(clean_string(&value).as_str())
    }
}
impl From<Ident> for PascalCaseIdent {
    fn from(ident: Ident) -> Self {
        PascalCaseIdent::from(ident.to_string())
    }
}
impl From<PascalCaseIdent> for Ident {
    fn from(value: PascalCaseIdent) -> Self {
        value.0
    }
}
impl From<PascalCaseIdent> for SnakeCaseIdent {
    fn from(value: PascalCaseIdent) -> Self {
        SnakeCaseIdent::from(value.0)
    }
}
impl From<SnakeCaseIdent> for PascalCaseIdent {
    fn from(value: SnakeCaseIdent) -> Self {
        PascalCaseIdent::from(value.0)
    }
}
impl ToTokens for SnakeCaseIdent {
    fn to_tokens(&self, tokens: &mut proc_macro2::TokenStream) {
        self.0.to_tokens(tokens);
    }
}
impl ToTokens for PascalCaseIdent {
    fn to_tokens(&self, tokens: &mut proc_macro2::TokenStream) {
        self.0.to_tokens(tokens);
    }
}

/// converts a type to an ident, pascal-casing it
/// e.g. "Foo" -> Foo
/// e.g. "Foo<Bar>" -> FooBar
/// e.g. "Vec<(Foo, Bar)>" -> VecFooBar
/// this is needed, as "Foo<Bar>" would be an invalid ident"
impl TryFrom<&Type> for PascalCaseIdent {
    type Error = syn::Error;

    fn try_from(ty: &Type) -> syn::Result<Self> {
        let type_string = get_type_as_string(ty)?;
        let replaced = clean_string(&type_string);
        Ok(PascalCaseIdent::from(replaced))
    }
}
impl TryFrom<&Box<Type>> for PascalCaseIdent {
    type Error = syn::Error;

    fn try_from(ty: &Box<Type>) -> syn::Result<Self> {
        Self::try_from(ty.as_ref())
    }
}

/// converts a type to an ident, snake-casing it
/// e.g. Foo -> foo
/// e.g. Foo<Bar> -> foo_bar
/// e.g. Vec<(Foo, Bar)> -> vec_foo_bar
/// this is needed, as "Foo<Bar>" would be an invalid ident"
/// PascalCaseIdent::from(tipe: &Type)
impl TryFrom<&Type> for SnakeCaseIdent {
    type Error = syn::Error;

    fn try_from(ty: &Type) -> syn::Result<Self> {
        let type_string = get_type_as_string(ty)?;
        let replaced = clean_string(&type_string);
        Ok(SnakeCaseIdent::from(replaced))
    }
}
impl TryFrom<&Box<Type>> for SnakeCaseIdent {
    type Error = syn::Error;

    fn try_from(ty: &Box<Type>) -> syn::Result<Self> {
        Self::try_from(ty.as_ref())
    }
}

/// Whether the name is a raw identifier's, and the name without its `r#`.
fn split_raw(name: &str) -> (bool, &str) {
    match name.strip_prefix("r#") {
        Some(plain) => (true, plain),
        None => (false, name),
    }
}

/// removes al illegal characters
fn clean_string(string: &str) -> String {
    string.replace(['<', '(', ',', '>', ')', '[', ']', ' '], "")
}

/// converts a type into a string, e.g.
/// Foo<Bar> -> "Foo<Bar>"
fn get_type_as_string(tipe: &Type) -> Result<String> {
    match tipe {
        Type::Array(type_array) => Ok(format!("[{}]", get_type_as_string(&type_array.elem)?)),
        Type::Slice(type_slice) => Ok(format!("[{}]", get_type_as_string(&type_slice.elem)?)),
        Type::Group(type_group) => get_type_as_string(&type_group.elem),
        Type::Paren(type_paren) => Ok(format!("({})", get_type_as_string(&type_paren.elem)?)),
        Type::Ptr(type_ptr) => get_type_as_string(&type_ptr.elem),
        Type::Reference(_type_reference) => Err(syn::Error::new(
            Span::call_site(),
            "A reference is not supported here: name an owned type.",
        )),
        Type::Tuple(type_tuple) => {
            let elements: Result<Vec<String>> =
                type_tuple.elems.iter().map(get_type_as_string).collect();
            Ok(format!("({})", elements?.join(", ")))
        }
        Type::Path(type_path) => {
            let last_segment = type_path
                .path
                .segments
                .last()
                .expect("should be a type, but there was no last path segment!");

            match &last_segment.arguments {
                PathArguments::None => Ok(last_segment.ident.to_string()),
                PathArguments::AngleBracketed(angled_args) => {
                    let args: Result<Vec<String>> = angled_args
                        .args
                        .iter()
                        .map(|e| match e {
                            syn::GenericArgument::Type(t) => get_type_as_string(t),
                            _ => Err(syn::Error::new(
                                Span::call_site(),
                                "Not a supported type in this angle_bracketed_argument.",
                            )),
                        })
                        .collect();
                    Ok(format!("{}<{}>", last_segment.ident, args?.join(", ")))
                }
                PathArguments::Parenthesized(_) => Err(syn::Error::new(
                    Span::call_site(),
                    "Parenthesized types are not supported.",
                )),
            }
        }
        _ => Err(syn::Error::new(Span::call_site(), "Not a supported type.")),
    }
}

#[cfg(test)]
mod tests {
    use syn::{Result, Type};

    use super::*;

    struct TypeTestBuilder {
        input: Type,
    }
    fn given(input: &str) -> TypeTestBuilder {
        TypeTestBuilder {
            input: syn::parse_str::<Type>(input).expect("test input should be parsable"),
        }
    }
    impl TypeTestBuilder {
        fn when_i_call<T, F>(self, f: F) -> TypeTestAssertion<T>
        where
            F: for<'a> Fn(&'a Type) -> Result<T>,
        {
            let result = f(&self.input).expect("function call should succeed");
            TypeTestAssertion { result }
        }
    }
    struct TypeTestAssertion<T> {
        result: T,
    }
    impl TypeTestAssertion<String> {
        fn then(self, expected: &str) {
            assert_eq!(self.result, expected);
        }
    }
    impl TypeTestAssertion<PascalCaseIdent> {
        fn then(self, expected: &str) {
            assert_eq!(self.result.to_string(), expected);
        }
    }
    impl TypeTestAssertion<SnakeCaseIdent> {
        fn then(self, expected: &str) {
            assert_eq!(self.result.to_string(), expected);
        }
    }

    // Scenario: a command, or a parameter of one, is named as one of Rust's
    // keywords. Its name in snake case is the keyword, raw; a part of another
    // name and the name in Pascal case are without the `r#`.
    #[test]
    fn a_raw_name_stays_raw_where_it_stands_alone() {
        let raw: Ident = syn::parse_quote!(r#move);
        let snake = SnakeCaseIdent::from(raw.clone());
        assert_eq!(Ident::from(snake.clone()), raw);
        assert_eq!(format_ident!("expect_{}", snake), "expect_move");
        assert_eq!(PascalCaseIdent::from(snake).to_string(), "Move");
        assert_eq!(PascalCaseIdent::from(raw).to_string(), "Move");
        assert_eq!(SnakeCaseIdent::from("r#lend").to_string(), "lend");
        assert_eq!(SnakeCaseIdent::from("r#MoveTo").to_string(), "move_to");
    }

    #[test]
    fn test_type_as_string_type() {
        given("Foo").when_i_call(get_type_as_string).then("Foo");
    }
    #[test]
    fn test_type_as_capital_ident_type() {
        given("Foo")
            .when_i_call(|ty| PascalCaseIdent::try_from(ty))
            .then("Foo");
    }
    #[test]
    fn test_type_as_snake_case_ident_type() {
        given("Foo")
            .when_i_call(|ty| SnakeCaseIdent::try_from(ty))
            .then("foo");
    }

    #[test]
    fn test_type_as_string_type_with_parameter() {
        given("Foo<Bar>")
            .when_i_call(get_type_as_string)
            .then("Foo<Bar>");
    }
    #[test]
    fn test_type_as_capital_ident_type_with_parameter() {
        given("Foo<Bar>")
            .when_i_call(|ty| PascalCaseIdent::try_from(ty))
            .then("FooBar");
    }
    #[test]
    fn test_type_as_snake_case_ident_type_with_parameter() {
        given("Foo<Bar>")
            .when_i_call(|ty| SnakeCaseIdent::try_from(ty))
            .then("foo_bar");
    }

    #[test]
    fn test_type_as_string_type_vec_type_with_type_with_parameter() {
        given("Vec<Foo<Bar>>")
            .when_i_call(get_type_as_string)
            .then("Vec<Foo<Bar>>");
    }
    #[test]
    fn test_type_as_capital_ident_type_vec_type_with_type_with_parameter() {
        given("Vec<Foo<Bar>>")
            .when_i_call(|ty| PascalCaseIdent::try_from(ty))
            .then("VecFooBar");
    }
    #[test]
    fn test_type_as_snake_case_ident_type_vec_type_with_type_with_parameter() {
        given("Vec<Foo<Bar>>")
            .when_i_call(|ty| SnakeCaseIdent::try_from(ty))
            .then("vec_foo_bar");
    }

    #[test]
    fn test_type_as_string_two_tuple_type() {
        given("(Foo, Bar)")
            .when_i_call(get_type_as_string)
            .then("(Foo, Bar)");
    }
    #[test]
    fn test_type_as_capital_ident_two_tuple_type() {
        given("(Foo, Bar)")
            .when_i_call(|ty| PascalCaseIdent::try_from(ty))
            .then("FooBar");
    }
    #[test]
    fn test_type_as_snake_case_ident_two_tuple_type() {
        given("(Foo, Bar)")
            .when_i_call(|ty| SnakeCaseIdent::try_from(ty))
            .then("foo_bar");
    }

    #[test]
    fn test_type_as_string_slice_type() {
        given("[Foo]").when_i_call(get_type_as_string).then("[Foo]");
    }
    #[test]
    fn test_type_as_capital_ident_slice_type() {
        given("[Foo]")
            .when_i_call(|ty| PascalCaseIdent::try_from(ty))
            .then("Foo");
    }
    #[test]
    fn test_type_as_snake_case_ident_slice_type() {
        given("[Foo]")
            .when_i_call(|ty| SnakeCaseIdent::try_from(ty))
            .then("foo");
    }

    #[test]
    fn test_type_as_string_two_tuple_vec_type() {
        given("(Vec<Foo>, Bar)")
            .when_i_call(get_type_as_string)
            .then("(Vec<Foo>, Bar)");
    }
    #[test]
    fn test_type_as_capital_ident_two_tuple_vec_type() {
        given("(Vec<Foo>, Bar)")
            .when_i_call(|ty| PascalCaseIdent::try_from(ty))
            .then("VecFooBar");
    }
    #[test]
    fn test_type_as_snake_case_ident_two_tuple_vec_type() {
        given("(Vec<Foo>, Bar)")
            .when_i_call(|ty| SnakeCaseIdent::try_from(ty))
            .then("vec_foo_bar");
    }

    #[test]
    fn test_type_as_string_two_tuple_two_vec_type() {
        given("(Vec<Foo>, Vec<Bar>)")
            .when_i_call(get_type_as_string)
            .then("(Vec<Foo>, Vec<Bar>)");
    }
    #[test]
    fn test_type_as_capital_ident_two_tuple_two_vec_type() {
        given("(Vec<Foo>, Vec<Bar>)")
            .when_i_call(|ty| PascalCaseIdent::try_from(ty))
            .then("VecFooVecBar");
    }
    #[test]
    fn test_type_as_snake_case_ident_two_tuple_two_vec_type() {
        given("(Vec<Foo>, Vec<Bar>)")
            .when_i_call(|ty| SnakeCaseIdent::try_from(ty))
            .then("vec_foo_vec_bar");
    }

    #[test]
    fn test_type_as_string_tuple_in_vec_type() {
        given("Vec<(Foo, Bar)>")
            .when_i_call(get_type_as_string)
            .then("Vec<(Foo, Bar)>");
    }
    #[test]
    fn test_type_as_capital_ident_tuple_in_vec_type() {
        given("Vec<(Foo, Bar)>")
            .when_i_call(|ty| PascalCaseIdent::try_from(ty))
            .then("VecFooBar");
    }
    #[test]
    fn test_type_as_snake_case_ident_tuple_in_vec_type() {
        given("Vec<(Foo, Bar)>")
            .when_i_call(|ty| SnakeCaseIdent::try_from(ty))
            .then("vec_foo_bar");
    }

    #[test]
    fn test_type_as_string_two_tuple_vec_type_with_type() {
        given("(Vec<Foo<Bar>>, Vec<Bar>)")
            .when_i_call(get_type_as_string)
            .then("(Vec<Foo<Bar>>, Vec<Bar>)");
    }
    #[test]
    fn test_type_as_capital_ident_two_tuple_vec_type_with_type() {
        given("(Vec<Foo<Bar>>, Vec<Bar>)")
            .when_i_call(|ty| PascalCaseIdent::try_from(ty))
            .then("VecFooBarVecBar");
    }
    #[test]
    fn test_type_as_snake_case_ident_two_tuple_vec_type_with_type() {
        given("(Vec<Foo<Bar>>, Vec<Bar>)")
            .when_i_call(|ty| SnakeCaseIdent::try_from(ty))
            .then("vec_foo_bar_vec_bar");
    }
}
