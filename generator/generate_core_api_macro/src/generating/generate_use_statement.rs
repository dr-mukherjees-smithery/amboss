use parse_rust_file_macro::parsing::extract_type::PascalCaseIdent;
use syn::{Ident, ItemUse, Path, parse_quote};

pub(crate) fn generate_use_statement(base_path: &Path, type_ident: &PascalCaseIdent) -> ItemUse {
    parse_quote! {
        use #base_path::#type_ident;
    }
}

pub(crate) fn generate_use_statement_for_idents(
    base_path: &Path,
    idents: &[Ident],
) -> Option<ItemUse> {
    if idents.is_empty() {
        return None;
    }
    if idents.len() == 1 {
        let ident = &idents[0];
        Some(parse_quote! {
            use #base_path::#ident;
        })
    } else {
        Some(parse_quote! {
            use #base_path::{#(#idents),*};
        })
    }
}

#[cfg(test)]
mod tests {
    use syn::{ItemUse, parse_quote};

    use crate::generating::generate_use_statement::{
        generate_use_statement, generate_use_statement_for_idents,
    };

    #[test]
    fn generate_use_statement_test_zero_level() {
        let expected: ItemUse = parse_quote!(
            use crate::MyStruct;
        );
        let result = generate_use_statement(&parse_quote!(crate), &"MyStruct".into());

        assert_eq!(expected, result)
    }
    #[test]
    fn generate_use_statement_test_one_level() {
        let expected: ItemUse = parse_quote! {
            use crate::module::MyStruct;
        };
        let result = generate_use_statement(&parse_quote!(crate::module), &"MyStruct".into());

        assert_eq!(expected, result)
    }
    #[test]
    fn generate_use_statement_test_two_level() {
        let expected: ItemUse = parse_quote! {
            use crate::module::domain::MyStruct;
        };
        let result =
            generate_use_statement(&parse_quote!(crate::module::domain), &"MyStruct".into());

        assert_eq!(expected, result)
    }
    #[test]
    fn generate_use_statement_test_three_level() {
        let expected: ItemUse = parse_quote! {
            use crate::module::domain::my::MyStruct;
        };
        let result =
            generate_use_statement(&parse_quote!(crate::module::domain::my), &"MyStruct".into());

        assert_eq!(expected, result)
    }
    #[test]
    fn generate_use_statement_for_idents_single() {
        let expected: ItemUse = parse_quote! {
            use crate::module::MyStruct;
        };
        let result = generate_use_statement_for_idents(
            &parse_quote!(crate::module),
            &[parse_quote!(MyStruct)],
        )
        .expect("expected a use statement");

        assert_eq!(expected, result);
    }

    #[test]
    fn generate_use_statement_for_idents_multiple() {
        let expected: ItemUse = parse_quote! {
            use crate::module::{MyStruct, MyOtherStruct};
        };
        let result = generate_use_statement_for_idents(
            &parse_quote!(crate::module),
            &[parse_quote!(MyStruct), parse_quote!(MyOtherStruct)],
        )
        .expect("expected a use statement");

        assert_eq!(expected, result);
    }

    #[test]
    fn generate_use_statement_for_idents_empty() {
        assert!(generate_use_statement_for_idents(&parse_quote!(crate::module), &[]).is_none());
    }
}
