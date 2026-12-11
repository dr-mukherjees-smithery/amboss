use syn::{
    Ident, LitInt, LitStr, Result, Token,
    parse::{Parse, ParseStream},
    punctuated::Punctuated,
};

pub(crate) struct GenerateCoreApiArgs {
    /// `scan: ["tests/shelf_file", "amboss_capabilities::clock"]`: what is
    /// read instead of the crate – files, directories and Amboss contracts
    /// – for Amboss's own fixtures, which share one test crate; None for an
    /// app, whose crate is scanned.
    pub(crate) scan: Option<Vec<String>>,
    pub(crate) effect_file_locations: Vec<String>,
    /// `order_groups: [edits = 9, lists = 3]`: each named order group and
    /// how many commands are in it (`#[ordered(edits)]`); None when the
    /// section is left out.
    pub(crate) order_groups: Option<Vec<OrderGroupCount>>,
    /// `jobs: [list_file, backup]`: the jobs the app's models answer
    /// for (`#[job_check(list_file)]`, `#[job_run(list_file)]`).
    pub(crate) jobs: Vec<Ident>,
}

/// A named order group and how many commands it has, as declared.
#[derive(Debug, Clone)]
pub(crate) struct OrderGroupCount {
    pub(crate) name: Ident,
    pub(crate) count: usize,
}

impl Parse for OrderGroupCount {
    fn parse(input: ParseStream) -> Result<Self> {
        let name: Ident = input.parse()?;
        input.parse::<Token![=]>().map_err(|_| {
            syn::Error::new(
                name.span(),
                format!("`order_groups:` takes each group with its count: `{name} = 3`"),
            )
        })?;
        let count: LitInt = input.parse()?;
        Ok(Self {
            name,
            count: count.base10_parse()?,
        })
    }
}

impl Parse for GenerateCoreApiArgs {
    fn parse(input: ParseStream) -> Result<Self> {
        let mut scan: Option<Vec<String>> = None;
        let mut effect_file_locations: Option<Vec<String>> = None;
        let mut order_groups: Option<Vec<OrderGroupCount>> = None;
        let mut jobs: Option<Vec<Ident>> = None;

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

            let content;
            syn::bracketed!(content in input);

            match section_name.as_str() {
                "scan" => {
                    assign_once(
                        &mut scan,
                        parse_string_list(&content)?,
                        &section_ident,
                        "scan",
                    )?;
                }
                "effects" => {
                    assign_once(
                        &mut effect_file_locations,
                        parse_string_list(&content)?,
                        &section_ident,
                        "effects",
                    )?;
                }
                "domain_models" | "referenced_types" | "views" => {
                    return Err(syn::Error::new(
                        section_ident.span(),
                        format!(
                            "`{section_name}:` is read from the crate now: a model is a struct \
                             with `#[derive(amboss::Model)]`, a view a function with \
                             `#[amboss::view]`, a type any struct or enum below the crate – \
                             remove the list"
                        ),
                    ));
                }
                "order_groups" => {
                    if order_groups.is_some() {
                        return Err(syn::Error::new(
                            section_ident.span(),
                            "Duplicate order_groups section in the generate_core_api attribute",
                        ));
                    }
                    let groups: Punctuated<OrderGroupCount, Token![,]> =
                        Punctuated::parse_terminated(&content)?;
                    order_groups = Some(groups.into_iter().collect());
                }
                "jobs" => {
                    if jobs.is_some() {
                        return Err(syn::Error::new(
                            section_ident.span(),
                            "Duplicate jobs section in the generate_core_api attribute",
                        ));
                    }
                    let names: Punctuated<Ident, Token![,]> =
                        Punctuated::parse_terminated(&content)?;
                    jobs = Some(names.into_iter().collect());
                }
                other => {
                    return Err(syn::Error::new(
                        section_ident.span(),
                        format!("Unsupported section '{other}' in the generate_core_api attribute"),
                    ));
                }
            }

            if input.peek(Token![,]) {
                input.parse::<Token![,]>()?;
            }
        }

        Ok(Self {
            scan,
            effect_file_locations: effect_file_locations.unwrap_or_default(),
            order_groups,
            jobs: jobs.unwrap_or_default(),
        })
    }
}

fn parse_string_list(content: ParseStream) -> Result<Vec<String>> {
    let items: Punctuated<LitStr, Token![,]> = Punctuated::parse_terminated(content)?;
    Ok(items.into_iter().map(|lit| lit.value()).collect())
}

fn assign_once(
    target: &mut Option<Vec<String>>,
    new_values: Vec<String>,
    section_ident: &Ident,
    section_name: &str,
) -> Result<()> {
    if target.is_some() {
        return Err(syn::Error::new(
            section_ident.span(),
            format!("Duplicate {section_name} section in the generate_core_api attribute"),
        ));
    }

    *target = Some(new_values);
    Ok(())
}

#[cfg(test)]
mod tests {
    use quote::quote;

    use crate::parsing::parse_macro_args::GenerateCoreApiArgs;

    // Scenario: an app names nothing of its crate – no scan list.
    #[test]
    fn an_app_names_no_scan() {
        let macro_args = syn::parse2::<GenerateCoreApiArgs>(quote! {}).unwrap();

        assert!(macro_args.scan.is_none());
        assert!(macro_args.effect_file_locations.is_empty());
    }

    #[test]
    fn parse_scan_and_effects() {
        let input = quote! {
            scan: ["tests/good_source_file", "tests/second_model_file/mod.rs"],
            effects: ["tests/effects/mod.rs", "tests/extra_effect.rs"]
        };

        let macro_args = syn::parse2::<GenerateCoreApiArgs>(input).unwrap();

        assert_eq!(
            Some(vec![
                "tests/good_source_file".to_string(),
                "tests/second_model_file/mod.rs".to_string()
            ]),
            macro_args.scan
        );
        assert_eq!(
            vec!["tests/effects/mod.rs", "tests/extra_effect.rs"],
            macro_args.effect_file_locations
        );
    }

    #[test]
    fn duplicate_effect_section_is_rejected() {
        let input = quote! {
            effects: ["tests/effects/mod.rs"],
            effects: ["tests/second_effect.rs"]
        };

        let macro_args = syn::parse2::<GenerateCoreApiArgs>(input);
        assert!(macro_args.is_err());
    }

    // Scenario: an app still naming its models, views or types in lists –
    // refused, the error saying what the crate's scan reads instead.
    #[test]
    fn the_old_lists_are_refused() {
        for list in ["domain_models", "referenced_types", "views"] {
            let section = syn::Ident::new(list, proc_macro2::Span::call_site());
            let input = quote! { #section: ["src/domain/model.rs"] };

            let error = syn::parse2::<GenerateCoreApiArgs>(input)
                .err()
                .expect("the old list is an error");

            assert!(
                error.to_string().contains("is read from the crate now"),
                "{error}"
            );
        }
    }

    #[test]
    fn parse_order_groups() {
        let input = quote! {
            order_groups: [edits = 9, lists = 2]
        };
        let groups = syn::parse2::<GenerateCoreApiArgs>(input)
            .unwrap()
            .order_groups
            .expect("declared");
        assert_eq!(
            groups
                .iter()
                .map(|group| (group.name.to_string(), group.count))
                .collect::<Vec<_>>(),
            [("edits".to_string(), 9), ("lists".to_string(), 2)]
        );
        let without = quote! {effects: []};
        assert!(
            syn::parse2::<GenerateCoreApiArgs>(without)
                .unwrap()
                .order_groups
                .is_none()
        );
        let no_count = quote! {
            order_groups: [edits]
        };
        assert!(syn::parse2::<GenerateCoreApiArgs>(no_count).is_err());
    }

    #[test]
    fn unknown_section_raises_error() {
        let input = quote! {
            unexpected: ["tests/unknown.rs"]
        };

        let err = syn::parse2::<GenerateCoreApiArgs>(input)
            .err()
            .expect("expected unsupported section error");
        assert!(err.to_string().contains("Unsupported section"));
    }
}
