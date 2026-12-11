use proc_macro2::Span;
use syn::{
    Ident, LitStr, Path, Result, Token,
    parse::{Parse, ParseStream},
};

pub(crate) struct GenerateFrbApiArgs {
    pub(crate) types: Vec<TypeArg>,
    pub(crate) cqrs_module: Option<Path>,
    pub(crate) processing_error: Option<Path>,
    /// The view files of `generate_core_api`'s `views: [...]`: each view
    /// function gets a bridge method.
    pub(crate) views: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum TypeSource {
    FilePath(String),
    ModulePath(Path),
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TypeArg {
    pub(crate) source: TypeSource,
    pub(crate) override_base_path: Option<Path>,
}

impl Parse for GenerateFrbApiArgs {
    fn parse(input: ParseStream) -> Result<Self> {
        let mut types: Option<Vec<TypeArg>> = None;
        let mut cqrs_module: Option<Path> = None;
        let mut processing_error: Option<Path> = None;
        let mut views: Option<Vec<String>> = None;

        while !input.is_empty() {
            let section_ident: Ident = input.parse()?;
            let section_name = section_ident.to_string();

            if !input.peek(Token![:]) {
                return Err(syn::Error::new(
                    section_ident.span(),
                    format!("Expected ':' after section name '{section_name}'"),
                ));
            }
            input.parse::<Token![:]>()?;

            match section_name.as_str() {
                "types" => {
                    let content;
                    syn::bracketed!(content in input);
                    assign_once(
                        &mut types,
                        parse_type_list(&content)?,
                        &section_ident,
                        "types",
                    )?;
                }
                "cqrs_module" => {
                    let module_path = if input.peek(LitStr) {
                        let module_path: LitStr = input.parse()?;
                        syn::parse_str::<Path>(&module_path.value())
                            .map_err(|err| syn::Error::new(module_path.span(), err))
                    } else {
                        Path::parse_mod_style(input)
                    }?;
                    assign_once(&mut cqrs_module, module_path, &section_ident, "cqrs_module")?;
                }
                "processing_error" => {
                    let module_path = if input.peek(LitStr) {
                        let module_path: LitStr = input.parse()?;
                        syn::parse_str::<Path>(&module_path.value())
                            .map_err(|err| syn::Error::new(module_path.span(), err))
                    } else {
                        Path::parse_mod_style(input)
                    }?;
                    assign_once(
                        &mut processing_error,
                        module_path,
                        &section_ident,
                        "processing_error",
                    )?;
                }
                "views" => {
                    let content;
                    syn::bracketed!(content in input);
                    let files: syn::punctuated::Punctuated<LitStr, Token![,]> =
                        syn::punctuated::Punctuated::parse_terminated(&content)?;
                    assign_once(
                        &mut views,
                        files.into_iter().map(|file| file.value()).collect(),
                        &section_ident,
                        "views",
                    )?;
                }
                other => {
                    return Err(syn::Error::new(
                        section_ident.span(),
                        format!("Unsupported section '{other}' in generate_frb_api attribute"),
                    ));
                }
            }

            if input.peek(Token![,]) {
                input.parse::<Token![,]>()?;
            }
        }

        let types = types.ok_or_else(|| {
            syn::Error::new(
                Span::call_site(),
                "generate_frb_api attribute requires types: [...]",
            )
        })?;

        Ok(Self {
            types,
            cqrs_module,
            processing_error,
            views: views.unwrap_or_default(),
        })
    }
}

fn parse_type_list(content: ParseStream) -> Result<Vec<TypeArg>> {
    let mut items = Vec::new();
    // TODO rewrite to parse till ','. Afterwards parse again for ':'
    while !content.is_empty() {
        items.push(content.parse::<TypeArg>()?);
        if content.peek(Token![,]) {
            content.parse::<Token![,]>()?;
        } else {
            break;
        }
    }
    Ok(items)
}

fn assign_once<T>(
    target: &mut Option<T>,
    new_values: T,
    section_ident: &Ident,
    section_name: &str,
) -> Result<()> {
    if target.is_some() {
        return Err(syn::Error::new(
            section_ident.span(),
            format!("Duplicate {section_name} section in generate_frb_api attribute"),
        ));
    }

    *target = Some(new_values);
    Ok(())
}

impl Parse for TypeArg {
    fn parse(input: ParseStream) -> Result<Self> {
        // Either "path.rs" (with optional `: module::path`) or bare module path to derive file.
        if input.peek(LitStr) {
            let file: LitStr = input.parse()?;
            let override_base_path = if input.peek(Token![:]) {
                input.parse::<Token![:]>()?;
                if input.peek(LitStr) {
                    let override_path: LitStr = input.parse()?;
                    Some(
                        syn::parse_str::<Path>(&override_path.value())
                            .map_err(|err| syn::Error::new(override_path.span(), err))?,
                    )
                } else {
                    Some(Path::parse_mod_style(input)?)
                }
            } else {
                None
            };

            Ok(Self {
                source: TypeSource::FilePath(file.value()),
                override_base_path,
            })
        } else {
            let module_path: Path = input.parse()?;
            Ok(Self {
                source: TypeSource::ModulePath(module_path),
                override_base_path: None,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use quote::quote;
    use syn::parse_quote;

    use super::{TypeArg, TypeSource};
    use crate::parsing::parse_macro_args::GenerateFrbApiArgs;

    #[test]
    fn parse_wrong_identifier() {
        let input = quote! {domain_models: ["tests/good_source_file/mod.rs"]};
        let err = syn::parse2::<GenerateFrbApiArgs>(input)
            .err()
            .expect("expected unsupported section error");

        assert_eq!(
            err.to_string(),
            "Unsupported section 'domain_models' in generate_frb_api attribute".to_string()
        );
    }
    #[test]
    fn parse_one_type() {
        let input = quote! {types: ["tests/good_source_file/mod.rs"]};
        let macro_args = syn::parse2::<GenerateFrbApiArgs>(input).unwrap();

        assert_eq!(
            macro_args.types,
            vec![TypeArg {
                source: TypeSource::FilePath("tests/good_source_file/mod.rs".into()),
                override_base_path: None,
            }],
        );
    }

    #[test]
    fn parse_multiple_type_file_paths() {
        let input =
            quote! {types: ["tests/good_source_file/mod.rs", "tests/second_model_file/mod.rs"]};
        let macro_args = syn::parse2::<GenerateFrbApiArgs>(input).unwrap();

        assert_eq!(
            macro_args.types,
            vec![
                TypeArg {
                    source: TypeSource::FilePath("tests/good_source_file/mod.rs".into()),
                    override_base_path: None,
                },
                TypeArg {
                    source: TypeSource::FilePath("tests/second_model_file/mod.rs".into()),
                    override_base_path: None,
                }
            ],
        );
    }

    #[test]
    fn parse_domain_models_and_effects() {
        let input = quote! {
            types: ["tests/good_source_file/mod.rs"],
        };

        let macro_args = syn::parse2::<GenerateFrbApiArgs>(input).unwrap();

        assert_eq!(
            macro_args.types,
            vec![TypeArg {
                source: TypeSource::FilePath("tests/good_source_file/mod.rs".into()),
                override_base_path: None,
            }],
        );
    }

    #[test]
    fn parse_types_with_override_base_path() {
        let input = quote! {types: ["tests/good_source_file/mod.rs": crate::api::domain]};
        let macro_args = syn::parse2::<GenerateFrbApiArgs>(input).unwrap();

        assert_eq!(
            macro_args.types,
            vec![TypeArg {
                source: TypeSource::FilePath("tests/good_source_file/mod.rs".into()),
                override_base_path: Some(parse_quote!(crate::api::domain)),
            }]
        );
    }

    #[test]
    fn parse_types_with_override_base_path_string_still_supported() {
        let input = quote! {types: ["tests/good_source_file/mod.rs": "crate::api::domain"]};
        let macro_args = syn::parse2::<GenerateFrbApiArgs>(input).unwrap();

        assert_eq!(
            macro_args.types,
            vec![TypeArg {
                source: TypeSource::FilePath("tests/good_source_file/mod.rs".into()),
                override_base_path: Some(parse_quote!(crate::api::domain)),
            }]
        );
    }

    #[test]
    fn parse_types_from_module_path() {
        let input = quote! {types: [app_core::domain::contacts_model]};
        let macro_args = syn::parse2::<GenerateFrbApiArgs>(input).unwrap();

        assert_eq!(
            macro_args.types,
            vec![TypeArg {
                source: TypeSource::ModulePath(parse_quote!(app_core::domain::contacts_model)),
                override_base_path: None,
            }]
        );
    }

    #[test]
    fn parse_cqrs_module() {
        let input = quote! {
            cqrs_module: app_wiring::api::cqrs,
            types: ["tests/good_source_file/mod.rs"]
        };
        let macro_args = syn::parse2::<GenerateFrbApiArgs>(input).unwrap();

        assert_eq!(
            macro_args.cqrs_module,
            Some(parse_quote!(app_wiring::api::cqrs))
        );
    }

    #[test]
    fn parse_cqrs_module_as_string_still_supported() {
        let input = quote! {
            cqrs_module: "app_wiring::api::cqrs",
            types: ["tests/good_source_file/mod.rs"]
        };
        let macro_args = syn::parse2::<GenerateFrbApiArgs>(input).unwrap();

        assert_eq!(
            macro_args.cqrs_module,
            Some(parse_quote!(app_wiring::api::cqrs))
        );
    }

    #[test]
    fn duplicate_section_is_rejected() {
        let input = quote! {
            types: ["tests/good_source_file/mod.rs"],
            types: ["tests/second_model_file/mod.rs"]
        };

        let err = syn::parse2::<GenerateFrbApiArgs>(input)
            .err()
            .expect("expected duplicate types section error");
        assert_eq!(
            err.to_string(),
            "Duplicate types section in generate_frb_api attribute".to_string()
        );
    }

    #[test]
    fn unknown_section_raises_error() {
        let input = quote! {
            types: ["tests/good_source_file/mod.rs"],
            unexpected: ["tests/unknown.rs"]
        };

        let err = syn::parse2::<GenerateFrbApiArgs>(input)
            .err()
            .expect("expected unsupported section error");
        assert_eq!(
            err.to_string(),
            "Unsupported section 'unexpected' in generate_frb_api attribute".to_string()
        );
    }
}
