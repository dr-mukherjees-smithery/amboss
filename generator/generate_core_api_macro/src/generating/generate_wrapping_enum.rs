use crate::generating::generate_use_statement::generate_use_statement;
use parse_rust_file_macro::parsing::extract_type::PascalCaseIdent;
use proc_macro2::TokenStream;
use quote::quote;
use syn::{FnArg, Ident, ItemEnum, ItemImpl, ItemTrait, ItemUse, Path, TraitItem, parse_quote};

pub struct WrappingEnum {
    pub use_statements: Vec<ItemUse>,
    pub wrapper: ItemEnum,
    pub converters: Vec<ItemImpl>,
}

impl quote::ToTokens for WrappingEnum {
    fn to_tokens(&self, tokens: &mut TokenStream) {
        self.use_statements
            .iter()
            .for_each(|use_statement| use_statement.to_tokens(tokens));
        self.wrapper.to_tokens(tokens);
        self.converters
            .iter()
            .for_each(|converter| converter.to_tokens(tokens));
    }
}

pub(crate) fn generate_wrapping_enum_trait_impl(
    wrapping_enum_ident: &PascalCaseIdent,
    enum_idents_with_path: Vec<(PascalCaseIdent, &Path)>,
    trait_to_impl: &ItemTrait,
) -> WrappingEnum {
    let variants_ident: Vec<PascalCaseIdent> = enum_idents_with_path
        .iter()
        .map(|(ident, _)| ident.clone())
        .collect();
    let mut wrapping_enum = generate_wrapping_enum(wrapping_enum_ident, enum_idents_with_path);
    let trait_impl: ItemImpl =
        generate_trait_impl(wrapping_enum_ident, &variants_ident, trait_to_impl);

    wrapping_enum.converters.push(trait_impl);
    wrapping_enum
}

/// [`generate_wrapping_enum_trait_impl`], each variant's value boxed: the
/// enum is a pointer wide whatever its commands carry – a command with a
/// page's text costs no more to move, queue or hand on than one with an
/// id, and no variant is larger than the others (a proc macro cannot
/// measure the types, so it boxes them all).
pub(crate) fn generate_boxing_enum_trait_impl(
    wrapping_enum_ident: &PascalCaseIdent,
    enum_idents_with_path: Vec<(PascalCaseIdent, &Path)>,
    trait_to_impl: &ItemTrait,
) -> WrappingEnum {
    let variants_ident: Vec<PascalCaseIdent> = enum_idents_with_path
        .iter()
        .map(|(ident, _)| ident.clone())
        .collect();
    let (use_statements, mut converters): (Vec<ItemUse>, Vec<ItemImpl>) = enum_idents_with_path
        .iter()
        .map(|(enum_ident, path)| {
            let use_statement = generate_use_statement(path, enum_ident);
            let converter = parse_quote!(
                impl From<#enum_ident> for #wrapping_enum_ident {
                    fn from(inner: #enum_ident) -> Self {
                        #wrapping_enum_ident::#enum_ident(Box::new(inner))
                    }
                }
            );
            (use_statement, converter)
        })
        .unzip();
    converters.push(generate_trait_impl(
        wrapping_enum_ident,
        &variants_ident,
        trait_to_impl,
    ));
    WrappingEnum {
        use_statements,
        wrapper: parse_quote! {
            #[derive(Debug, Serialize, Deserialize)]
            pub enum #wrapping_enum_ident {
                #(#variants_ident ( Box<#variants_ident> ),)*
            }
        },
        converters,
    }
}

/// implements the given trait by forwarding it to given enum variants
/// A ProcessingError::TraitNotImplemented is thrown for all other variants
pub(crate) fn generate_trait_impl(
    wrapping_enum_ident: &PascalCaseIdent,
    variants_impl_trait_name: &[PascalCaseIdent],
    trait_to_impl: &ItemTrait,
) -> ItemImpl {
    let trait_name = trait_to_impl.ident.clone();

    let trait_methods: Vec<TokenStream> = trait_to_impl
        .items
        .iter()
        .filter_map(|item| match item {
            TraitItem::Fn(fn_item) => {
                let sig = &fn_item.sig;
                let fn_ident = sig.ident.clone();

                let call_args: Vec<Ident> = sig
                    .inputs
                    .iter()
                    .filter_map(|arg| match arg {
                        FnArg::Typed(pat_type) => {
                            if let syn::Pat::Ident(pat_ident) = pat_type.pat.as_ref() {
                                Some(pat_ident.ident.clone())
                            } else {
                                None
                            }
                        }
                        FnArg::Receiver(_) => None,
                    })
                    .collect();

                let call_expression = if call_args.is_empty() {
                    quote! (inner.#fn_ident())
                } else {
                    quote!(inner.#fn_ident(#(#call_args),*))
                };
                let match_arms: Vec<TokenStream> = variants_impl_trait_name
                    .iter()
                    .map(|variant_ident| quote!(Self::#variant_ident(inner) => #call_expression))
                    .collect();

                let trait_name = trait_name.to_string();
                Some(quote! {
                    #sig {
                        match self {
                            #(#match_arms,)*
                            _ => Err(ProcessingError::TraitNotImplemented {
                                trait_name: #trait_name.to_string()
                            }),
                        }
                    }
                })
            }
            _ => None,
        })
        .collect();

    parse_quote! {
        impl #trait_name for #wrapping_enum_ident {
            #(#trait_methods)*
        }
    }
}

pub fn generate_wrapping_enum(
    wrapping_enum_ident: &PascalCaseIdent,
    enum_idents_with_path: Vec<(PascalCaseIdent, &Path)>,
) -> WrappingEnum {
    let (use_statements, converters): (Vec<ItemUse>, Vec<ItemImpl>) =
        generate_converters(wrapping_enum_ident, &enum_idents_with_path)
            .into_iter()
            .unzip();
    let (inner_enum_ident, _): (Vec<PascalCaseIdent>, Vec<&Path>) =
        enum_idents_with_path.into_iter().unzip();

    WrappingEnum {
        use_statements,
        wrapper: parse_quote! {
            #[derive(Debug, Serialize, Deserialize)]
            pub enum #wrapping_enum_ident {
                #(#inner_enum_ident ( #inner_enum_ident ),)*
            }
        },
        converters,
    }
}

pub(crate) fn generate_converters(
    wrapper_ident: &PascalCaseIdent,
    enum_idents_with_path: &Vec<(PascalCaseIdent, &Path)>,
) -> Vec<(ItemUse, ItemImpl)> {
    enum_idents_with_path
        .iter()
        .map(|(enum_ident, path)| {
            let use_statement = generate_use_statement(path, enum_ident);

            let converter = parse_quote!(
                impl From<#enum_ident> for #wrapper_ident {
                    fn from(inner: #enum_ident) -> Self {
                        #wrapper_ident::#enum_ident(inner)
                    }
                }
            );
            (use_statement, converter)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use parse_rust_file_macro::parsing::extract_type::PascalCaseIdent;
    use pretty_assertions::assert_eq;
    use quote::{ToTokens, quote};
    use syn::{ItemEnum, ItemImpl, ItemTrait, Path, parse_quote};

    use crate::generating::generate_wrapping_enum::{
        generate_trait_impl, generate_wrapping_enum, generate_wrapping_enum_trait_impl,
    };

    #[test]
    fn generate_wrapping_enum_test() {
        let enums: Vec<ItemEnum> = vec![
            parse_quote!(
                #[derive(Debug)]
                pub enum MyFirstEnum {
                    SomeInner(String),
                }
            ),
            parse_quote!(
                #[derive(Debug)]
                pub enum MySecondEnum {
                    SomeElse(String),
                    WhatEver,
                }
            ),
            parse_quote!(
                #[derive(Debug)]
                pub enum ADifferentEnum {
                    WhatEv,
                    Total(u8),
                }
            ),
        ];
        let base_path: Path = parse_quote!(crate::base::enum_1);
        let mut enum_idents_with_path: Vec<(PascalCaseIdent, &Path)> = enums
            .iter()
            .map(|item| (item.ident.clone().into(), &base_path))
            .collect();
        let enums2: Vec<ItemEnum> = vec![
            parse_quote!(
                #[derive(Debug)]
                pub enum MyOtherEnum {
                    Inner(u16),
                    Outer,
                }
            ),
            parse_quote!(
                #[derive(Debug)]
                pub enum Aloha {
                    SoSo,
                    Sasa { name: String },
                }
            ),
        ];
        let base_path2: Path = parse_quote!(crate::base::enum_2);
        let mut enum_idents_with_path_2: Vec<(PascalCaseIdent, &Path)> = enums2
            .iter()
            .map(|item| (item.ident.clone().into(), &base_path2))
            .collect();

        enum_idents_with_path.append(&mut enum_idents_with_path_2);

        let result = generate_wrapping_enum(&"BothWrapped".into(), enum_idents_with_path);
        let expected_code = quote! {
            use crate::base::enum_1::MyFirstEnum;
            use crate::base::enum_1::MySecondEnum;
            use crate::base::enum_1::ADifferentEnum;
            use crate::base::enum_2::MyOtherEnum;
            use crate::base::enum_2::Aloha;

            # [derive (Debug , Serialize , Deserialize)]
            pub enum BothWrapped {
                MyFirstEnum (MyFirstEnum) ,
                MySecondEnum (MySecondEnum) ,
                ADifferentEnum (ADifferentEnum) ,
                MyOtherEnum (MyOtherEnum) ,
                Aloha (Aloha) ,
            }

            impl From < MyFirstEnum > for BothWrapped {
                fn from (inner : MyFirstEnum) -> Self {
                    BothWrapped::MyFirstEnum (inner)
                }
            }
            impl From < MySecondEnum > for BothWrapped {
                fn from (inner : MySecondEnum) -> Self {
                    BothWrapped::MySecondEnum (inner)
                }
            }
            impl From < ADifferentEnum > for BothWrapped {
                fn from (inner : ADifferentEnum) -> Self {
                    BothWrapped::ADifferentEnum (inner)
                }
            }
            impl From < MyOtherEnum > for BothWrapped {
                fn from (inner : MyOtherEnum) -> Self {
                    BothWrapped::MyOtherEnum (inner)
                }
            }
            impl From < Aloha > for BothWrapped {
                fn from (inner : Aloha) -> Self {
                    BothWrapped::Aloha (inner)
                }
            }
        };
        assert_eq!(
            expected_code.to_string(),
            result.to_token_stream().to_string()
        );
    }

    #[test]
    fn generate_wrapping_enum_trait_impl_test() {
        let input_trait: ItemTrait = parse_quote!(
            pub trait SampleTrait {
                fn args_and_return(name: String) -> u32;
                fn return_only() -> Result<String, MyError>;
                fn args_only(number: u8);
            }
        );
        let input_wrapping_enum: ItemEnum = parse_quote!(
            pub enum SampleEnum {
                Var1(inner1),
                Var2(inner2),
                Var3(inner3),
            }
        );

        let expected_code: ItemImpl = parse_quote! {
            impl SampleTrait for SampleEnum {
                fn args_and_return(name: String) -> u32 {
                    match self {
                        Self::Var1(inner) => inner.args_and_return(name),
                        Self::Var2(inner) => inner.args_and_return(name),
                        Self::Var3(inner) => inner.args_and_return(name),
                        _ => Err (ProcessingError :: TraitNotImplemented { trait_name : "SampleTrait".to_string()}),
                    }
                }
                fn return_only() -> Result<String, MyError> {
                    match self {
                        Self::Var1(inner) => inner.return_only(),
                        Self::Var2(inner) => inner.return_only(),
                        Self::Var3(inner) => inner.return_only(),
                        _ => Err (ProcessingError :: TraitNotImplemented { trait_name : "SampleTrait".to_string()}),
                    }
                }
                fn args_only(number: u8) {
                    match self {
                        Self::Var1(inner) => inner.args_only(number),
                        Self::Var2(inner) => inner.args_only(number),
                        Self::Var3(inner) => inner.args_only(number),
                        _ => Err (ProcessingError :: TraitNotImplemented { trait_name : "SampleTrait".to_string()}),
                    }
                }
            }
        };
        let enum_variants_ident: Vec<PascalCaseIdent> = input_wrapping_enum
            .variants
            .iter()
            .map(|variant| PascalCaseIdent::from(variant.ident.clone()))
            .collect();
        let generated_code = generate_trait_impl(
            &input_wrapping_enum.ident.into(),
            &enum_variants_ident,
            &input_trait,
        );

        assert_eq!(
            expected_code.to_token_stream().to_string(),
            generated_code.to_token_stream().to_string()
        );
    }
    #[test]
    fn generate_wrapping_enum_trait_impl_not_all_variants_test() {
        let input_trait: ItemTrait = parse_quote!(
            pub trait SampleTrait {
                fn args_and_return(name: String) -> u32;
                fn return_only() -> Result<String, MyError>;
                fn args_only(number: u8);
            }
        );
        let input_wrapping_enum: ItemEnum = parse_quote!(
            pub enum SampleEnum {
                Var1(inner1),
                Var2(inner2),
                Var3(inner3),
            }
        );

        let expected_code: ItemImpl = parse_quote! {
            impl SampleTrait for SampleEnum {
                fn args_and_return(name: String) -> u32 {
                    match self {
                        Self::Var1(inner) => inner.args_and_return(name),
                        Self::Var2(inner) => inner.args_and_return(name),
                        _ => Err (ProcessingError :: TraitNotImplemented { trait_name : "SampleTrait".to_string()}),
                    }
                }
                fn return_only() -> Result<String, MyError> {
                    match self {
                        Self::Var1(inner) => inner.return_only(),
                        Self::Var2(inner) => inner.return_only(),
                        _ => Err (ProcessingError :: TraitNotImplemented { trait_name : "SampleTrait".to_string()}),
                    }
                }
                fn args_only(number: u8) {
                    match self {
                        Self::Var1(inner) => inner.args_only(number),
                        Self::Var2(inner) => inner.args_only(number),
                        _ => Err (ProcessingError :: TraitNotImplemented { trait_name : "SampleTrait".to_string()}),
                    }
                }
            }
        };
        let enum_variants_ident: &[PascalCaseIdent] =
            &[PascalCaseIdent::from("Var1"), PascalCaseIdent::from("Var2")];
        let generated_code = generate_trait_impl(
            &input_wrapping_enum.ident.into(),
            enum_variants_ident,
            &input_trait,
        );

        assert_eq!(
            expected_code.to_token_stream().to_string(),
            generated_code.to_token_stream().to_string()
        );
    }
    #[test]
    fn generate_wrapping_enum_with_trait_impl_test() {
        let enums: Vec<ItemEnum> = vec![
            parse_quote!(
                #[derive(Debug)]
                pub enum MyFirstEnum {
                    SomeInner(String),
                }
            ),
            parse_quote!(
                #[derive(Debug)]
                pub enum MySecondEnum {
                    SomeElse(String),
                    WhatEver,
                }
            ),
            parse_quote!(
                #[derive(Debug)]
                pub enum ADifferentEnum {
                    WhatEv,
                    Total(u8),
                }
            ),
        ];
        let base_path: Path = parse_quote!(crate::base::enum_1);
        let mut enum_idents_with_path: Vec<(PascalCaseIdent, &Path)> = enums
            .iter()
            .map(|item| (item.ident.clone().into(), &base_path))
            .collect();
        let enums2: Vec<ItemEnum> = vec![
            parse_quote!(
                #[derive(Debug)]
                pub enum MyOtherEnum {
                    Inner(u16),
                    Outer,
                }
            ),
            parse_quote!(
                #[derive(Debug)]
                pub enum Aloha {
                    SoSo,
                    Sasa { name: String },
                }
            ),
        ];
        let base_path2: Path = parse_quote!(crate::base::enum_2);
        let mut enum_idents_with_path_2: Vec<(PascalCaseIdent, &Path)> = enums2
            .iter()
            .map(|item| (item.ident.clone().into(), &base_path2))
            .collect();

        enum_idents_with_path.append(&mut enum_idents_with_path_2);

        let trait_to_impl: ItemTrait = parse_quote!(
            pub trait TestTrait {
                fn test_this(name: String);
            }
        );

        let result = generate_wrapping_enum_trait_impl(
            &"BothWrapped".into(),
            enum_idents_with_path,
            &trait_to_impl,
        );
        let expected_code = quote! {
            use crate::base::enum_1::MyFirstEnum;
            use crate::base::enum_1::MySecondEnum;
            use crate::base::enum_1::ADifferentEnum;
            use crate::base::enum_2::MyOtherEnum;
            use crate::base::enum_2::Aloha;

            # [derive (Debug , Serialize , Deserialize)]
            pub enum BothWrapped {
                MyFirstEnum (MyFirstEnum) ,
                MySecondEnum (MySecondEnum) ,
                ADifferentEnum (ADifferentEnum) ,
                MyOtherEnum (MyOtherEnum) ,
                Aloha (Aloha) ,
            }

            impl From < MyFirstEnum > for BothWrapped {
                fn from (inner : MyFirstEnum) -> Self {
                    BothWrapped::MyFirstEnum (inner)
                }
            }
            impl From < MySecondEnum > for BothWrapped {
                fn from (inner : MySecondEnum) -> Self {
                    BothWrapped::MySecondEnum (inner)
                }
            }
            impl From < ADifferentEnum > for BothWrapped {
                fn from (inner : ADifferentEnum) -> Self {
                    BothWrapped::ADifferentEnum (inner)
                }
            }
            impl From < MyOtherEnum > for BothWrapped {
                fn from (inner : MyOtherEnum) -> Self {
                    BothWrapped::MyOtherEnum (inner)
                }
            }
            impl From < Aloha > for BothWrapped {
                fn from (inner : Aloha) -> Self {
                    BothWrapped::Aloha (inner)
                }
            }
            impl TestTrait for BothWrapped {
                fn test_this (name : String) {
                    match self {
                        Self::MyFirstEnum(inner) => inner.test_this(name),
                        Self::MySecondEnum(inner) => inner.test_this(name),
                        Self::ADifferentEnum(inner) => inner.test_this(name),
                        Self::MyOtherEnum(inner) => inner.test_this(name),
                        Self::Aloha(inner) => inner.test_this(name),
                        _ => Err (ProcessingError :: TraitNotImplemented { trait_name : "TestTrait".to_string() }),
                    }
                }
            }
        };
        assert_eq!(
            expected_code.to_string(),
            result.to_token_stream().to_string()
        );
    }
}
