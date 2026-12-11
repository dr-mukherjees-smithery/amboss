use std::fmt;

use log::debug;
use parse_rust_file_macro::parsing::{
    extract_type::PascalCaseIdent, get_enum::get_enum_by_ident_keyword,
};
use proc_macro2::Span;
use syn::{Fields, Ident, ItemEnum, Path, Visibility};

use crate::generating::cqrs_data::Cqrs;
use crate::parsing::parse_cqrs_impl::get_cqrs_functions;

#[cfg(test)]
use parse_rust_file_macro::parsing::parse_source::parse_source;
#[cfg(test)]
use parse_rust_file_macro::parsing::read_rust_files::ParsedFile;
use parse_rust_file_macro::parsing::scan_crate::models_in;

use quote::ToTokens;

pub(crate) struct ParsedDomain {
    pub(crate) base_path: Path,
    pub(crate) ast: syn::File,
    pub(crate) domain_model_ident: PascalCaseIdent,
    pub(crate) exported_idents: Vec<Ident>,
}
pub struct ParsedModel {
    pub ident: PascalCaseIdent,
    pub fields: Vec<ModelField>,
    pub cqrs_commands: Vec<Cqrs>,
    pub cqrs_queries: Vec<Cqrs>,
    pub domain_error: ItemEnum,
    pub base_path: Path,
}

/// A field of a domain model: its name and whether it is `#[persist]`ed.
#[derive(Debug, PartialEq, Clone)]
pub struct ModelField {
    pub ident: Ident,
    pub persisted: bool,
}

impl ModelField {
    /// A field of that name, kept in the store or in memory only.
    pub fn new(name: &str, persisted: bool) -> Self {
        Self {
            ident: Ident::new(name, Span::call_site()),
            persisted,
        }
    }
}

/// The domain of each model file: a file holding a struct that derives
/// `Model`.
#[cfg(test)]
pub(crate) fn parse_domains(parsed_files: &[ParsedFile]) -> Vec<ParsedDomain> {
    parsed_files
        .iter()
        .map(|parsed_file| {
            let ast = parse_source(&parsed_file.source_code.0).unwrap_or_else(|_| {
                panic!("cannot parse the code file {:#?}", parsed_file.base_path)
            });
            parse_domain(&parsed_file.base_path, ast)
                .expect("a model file holds a struct deriving `Model`")
        })
        .collect()
}

/// The domain of a file of the scan, when it holds a model: the struct
/// that derives `Model`, the names it exports.
pub(crate) fn parse_domain(base_path: &Path, ast: syn::File) -> Option<ParsedDomain> {
    let domain_model_ident: PascalCaseIdent = models_in(&ast).first()?.ident.clone().into();
    debug!("domain model name: {:#?}", domain_model_ident);
    let mut exported_idents = collect_visible_item_idents(&ast);
    exported_idents.sort_by_key(|lhs| lhs.to_string());
    exported_idents.dedup_by(|lhs, rhs| lhs == rhs);
    Some(ParsedDomain {
        base_path: base_path.to_owned(),
        ast,
        domain_model_ident,
        exported_idents,
    })
}

pub(crate) fn parse_models(parsed_domains: &[ParsedDomain]) -> syn::Result<Vec<ParsedModel>> {
    let (models, errors): (Vec<_>, Vec<_>) = parsed_domains
        .iter()
        .map(|parsed_domain| -> syn::Result<ParsedModel> {
            let model_ident = parsed_domain.domain_model_ident.to_owned();
            let domain_error = get_enum_by_ident_keyword(&parsed_domain.ast, "Error");
            let fields = extract_model_fields(&parsed_domain.ast, &model_ident);

            let (cqrs_commands, cqrs_queries) = get_cqrs_functions(
                &model_ident,
                &domain_error.ident.clone().into(),
                &parsed_domain.ast,
            )?;

            Ok(ParsedModel {
                ident: parsed_domain.domain_model_ident.to_owned(),
                fields,
                cqrs_commands,
                cqrs_queries,
                domain_error,
                base_path: parsed_domain.base_path.clone(),
            })
        })
        .partition(Result::is_ok);
    // one error listing every model, not just the first one
    if let Some(error) = errors
        .into_iter()
        .filter_map(Result::err)
        .reduce(|mut combined, error| {
            combined.combine(error);
            combined
        })
    {
        return Err(error);
    }
    Ok(models.into_iter().filter_map(Result::ok).collect())
}

impl fmt::Display for ParsedModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "ParsedModel:\n\tDomain_ident: {}\n\tDomain Error enum: {}\n\tCQRS Commands: {}\n\tCQRS Queries: {}",
            self.ident,
            self.domain_error.to_token_stream(),
            Cqrs::vec_to_string(&self.cqrs_commands),
            Cqrs::vec_to_string(&self.cqrs_queries),
        )
    }
}

fn collect_visible_item_idents(ast: &syn::File) -> Vec<Ident> {
    ast.items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Struct(item_struct) if is_visible(&item_struct.vis) => {
                Some(item_struct.ident.clone())
            }
            syn::Item::Enum(item_enum) if is_visible(&item_enum.vis) => {
                Some(item_enum.ident.clone())
            }
            syn::Item::Type(item_type) if is_visible(&item_type.vis) => {
                Some(item_type.ident.clone())
            }
            _ => None,
        })
        .chain(ast.items.iter().flat_map(|item| match item {
            // A `pub use` re-export is one of the file's names too: the
            // generated module imports it by the model's path, like a type
            // defined there (a model may re-export a type a sub-crate holds).
            syn::Item::Use(item_use)
                if is_visible(&item_use.vis) && !is_crate_local(&item_use.tree) =>
            {
                re_exported_idents(&item_use.tree)
            }
            _ => Vec::new(),
        }))
        .collect()
}

/// A `use` of the crate's own paths: what the generated module re-exports
/// already (`pub use crate::…`).
fn is_crate_local(tree: &syn::UseTree) -> bool {
    matches!(tree, syn::UseTree::Path(path) if path.ident == "crate" || path.ident == "self" || path.ident == "super")
}

/// The names a `use` tree brings into scope (a glob brings none it can name).
fn re_exported_idents(tree: &syn::UseTree) -> Vec<Ident> {
    match tree {
        syn::UseTree::Path(path) => re_exported_idents(&path.tree),
        syn::UseTree::Name(name) => vec![name.ident.clone()],
        syn::UseTree::Rename(rename) => vec![rename.rename.clone()],
        syn::UseTree::Group(group) => group.items.iter().flat_map(re_exported_idents).collect(),
        syn::UseTree::Glob(_) => Vec::new(),
    }
}

fn extract_model_fields(ast: &syn::File, model_ident: &PascalCaseIdent) -> Vec<ModelField> {
    let target_ident = Ident::new(&model_ident.to_string(), Span::call_site());
    let item_struct = ast
        .items
        .iter()
        .find_map(|item| match item {
            syn::Item::Struct(item_struct) if item_struct.ident == target_ident => {
                Some(item_struct)
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("Could not find struct definition for {}", model_ident));

    let model_name = model_ident.to_string();
    ensure_public_visibility(&item_struct.vis, &format!("Domain model `{}`", model_name));

    match &item_struct.fields {
        Fields::Named(fields_named) => fields_named
            .named
            .iter()
            .map(|field| {
                let field_ident = field.ident.clone().expect("named field");
                ModelField {
                    ident: field_ident,
                    persisted: generate_sql_schema_macro::is_persisted_field(field),
                }
            })
            .collect(),
        Fields::Unnamed(fields_unnamed) => fields_unnamed
            .unnamed
            .iter()
            .enumerate()
            .map(|(idx, field)| ModelField {
                ident: Ident::new(&format!("field{idx}"), Span::call_site()),
                persisted: generate_sql_schema_macro::is_persisted_field(field),
            })
            .collect(),
        Fields::Unit => Vec::new(),
    }
}

fn ensure_public_visibility(vis: &Visibility, message: &str) {
    if !matches!(vis, Visibility::Public(_)) {
        panic!(
            "{} must be declared `pub` to use #[generate_core_api]",
            message
        );
    }
}

fn is_visible(vis: &Visibility) -> bool {
    matches!(vis, Visibility::Public(_) | Visibility::Restricted(_))
}

#[cfg(test)]
mod tests {
    use quote::format_ident;
    use syn::Path;

    use crate::{
        generating::cqrs_data::{Arg, ArgSource, Cqrs, CqrsSig, Receiver},
        parsing::basic_parsing::{ModelField, ParsedModel, parse_domains, parse_models},
    };
    use parse_rust_file_macro::parsing::{
        extract_type::PascalCaseIdent,
        read_rust_files::{ParsedFile, SourceCodeString, read_rust_file_content},
    };
    use pretty_assertions::assert_eq;
    use syn::parse_quote;

    #[test]
    fn basic_parse_domain_good_file_test() {
        let parsed_files =
            read_rust_file_content(vec!["../tests/good_source_file/mod.rs".to_string()])
                .expect("Could not read test oracle file: ");

        let actual_parsed_domains = parse_domains(&parsed_files);
        assert_eq!(
            PascalCaseIdent::from("MyGoodDomainModel"),
            actual_parsed_domains.first().unwrap().domain_model_ident
        );
    }

    #[test]
    fn basic_parse_domain_two_files_test() {
        let parsed_files = read_rust_file_content(vec![
            "../tests/good_source_file/mod.rs".to_string(),
            "../tests/second_model_file/mod.rs".to_string(),
        ])
        .expect("Could not read test oracle file: ");

        let actual_parsed_domains = parse_domains(&parsed_files);
        assert_eq!(
            PascalCaseIdent::from("MyGoodDomainModel"),
            actual_parsed_domains.first().unwrap().domain_model_ident
        );
        assert_eq!(
            PascalCaseIdent::from("MySecondDomainModel"),
            actual_parsed_domains.get(1).unwrap().domain_model_ident
        );
    }

    #[test]
    fn basic_parse_model_good_file_test() {
        let parsed_files =
            read_rust_file_content(vec!["../tests/good_source_file/mod.rs".to_string()])
                .expect("Could not read test oracle file: ");

        let actual_parsed_domains = parse_domains(&parsed_files);
        let actual_parsed_models =
            parse_models(&actual_parsed_domains).expect("test oracle has cqrs fns");
        let expected_parsed_models = [ParsedModel {
            ident: PascalCaseIdent::from("MyGoodDomainModel"),
            fields: vec![ModelField::new("items", true)],
            domain_error: parse_quote!(
                #[derive(thiserror :: Error, Debug, PartialEq, Serialize, Deserialize)]
                pub enum MyGoodProcessingError {
                    #[error("The todo at index {0} does not exist!")]
                    ItemDoesNotExist(usize),
                }
            ),
            cqrs_commands: vec![
                Cqrs::CqrsCommand(CqrsSig {
                    fn_ident: "add_item".into(),
                    receiver: Receiver::RefMut,
                    input: vec![Arg {
                        ident: "item".into(),
                        tipe: parse_quote!(String),
                        source: ArgSource::Event,
                    }],
                    output: parse_quote!(EventOutcome),
                }),
                Cqrs::CqrsCommand(CqrsSig {
                    fn_ident: "clean_list".into(),
                    receiver: Receiver::RefMut,
                    input: vec![],
                    output: parse_quote!(EventOutcome),
                }),
                Cqrs::CqrsCommand(CqrsSig {
                    fn_ident: "remove_item".into(),
                    receiver: Receiver::RefMut,
                    input: vec![Arg {
                        ident: "todo_pos".into(),
                        tipe: parse_quote!(usize),
                        source: ArgSource::Event,
                    }],
                    output: parse_quote!(EventOutcome),
                }),
            ],
            cqrs_queries: vec![
                Cqrs::CqrsQuery(CqrsSig {
                    fn_ident: "get_all_items".into(),
                    receiver: Receiver::Ref,
                    input: vec![],
                    output: parse_quote!(MyGoodDomainModel),
                }),
                Cqrs::CqrsQuery(CqrsSig {
                    fn_ident: "get_items_as_string".into(),
                    receiver: Receiver::Ref,
                    input: vec![],
                    output: parse_quote!(Vec<String>),
                }),
            ],
            base_path: parse_quote!(crate::good_source_file),
        }];
        assert_eq!(
            expected_parsed_models.first().unwrap().to_string(),
            actual_parsed_models.first().unwrap().to_string()
        );
    }

    #[test]
    fn basic_parse_model_two_files_test() {
        let parsed_files = read_rust_file_content(vec![
            "../tests/good_source_file/mod.rs".to_string(),
            "../tests/second_model_file/mod.rs".to_string(),
        ])
        .expect("Could not read test oracle file: ");
        let actual_parsed_domains = parse_domains(&parsed_files);
        let actual_parsed_models =
            parse_models(&actual_parsed_domains).expect("test oracle has cqrs fns");
        let expected_parsed_models = [
            ParsedModel {
                ident: PascalCaseIdent::from("MyGoodDomainModel"),
                fields: vec![ModelField::new("items", true)],
                domain_error: parse_quote!(
                    #[derive(thiserror :: Error, Debug, PartialEq, Serialize, Deserialize)]
                    pub enum MyGoodProcessingError {
                        #[error("The todo at index {0} does not exist!")]
                        ItemDoesNotExist(usize),
                    }
                ),
                cqrs_commands: vec![
                    Cqrs::CqrsCommand(CqrsSig {
                        fn_ident: "add_item".into(),
                        receiver: Receiver::RefMut,
                        input: vec![Arg {
                            ident: "item".into(),
                            tipe: parse_quote!(String),
                            source: ArgSource::Event,
                        }],
                        output: parse_quote!(EventOutcome),
                    }),
                    Cqrs::CqrsCommand(CqrsSig {
                        fn_ident: "clean_list".into(),
                        receiver: Receiver::RefMut,
                        input: vec![],
                        output: parse_quote!(EventOutcome),
                    }),
                    Cqrs::CqrsCommand(CqrsSig {
                        fn_ident: "remove_item".into(),
                        receiver: Receiver::RefMut,
                        input: vec![Arg {
                            ident: "todo_pos".into(),
                            tipe: parse_quote!(usize),
                            source: ArgSource::Event,
                        }],
                        output: parse_quote!(EventOutcome),
                    }),
                ],
                cqrs_queries: vec![
                    Cqrs::CqrsQuery(CqrsSig {
                        fn_ident: "get_all_items".into(),
                        receiver: Receiver::Ref,
                        input: vec![],
                        output: parse_quote!(MyGoodDomainModel),
                    }),
                    Cqrs::CqrsQuery(CqrsSig {
                        fn_ident: "get_items_as_string".into(),
                        receiver: Receiver::Ref,
                        input: vec![],
                        output: parse_quote!(Vec<String>),
                    }),
                ],
                base_path: parse_quote!(crate::good_source_file),
            },
            ParsedModel {
                ident: "MySecondDomainModel".into(),
                fields: vec![ModelField::new("items", true)],
                domain_error: parse_quote!(
                    #[derive(thiserror :: Error, Debug, PartialEq, Serialize, Deserialize)]
                    pub enum MySecondDomainProcessingError {
                        #[error("The todo at index {0} does not exist!")]
                        ItemDoesNotExist(u8),
                        #[error("This is a second Error!")]
                        SecondError,
                    }
                ),
                cqrs_commands: vec![
                    Cqrs::CqrsCommand(CqrsSig {
                        fn_ident: "add_second_item".into(),
                        receiver: Receiver::RefMut,
                        input: vec![
                            Arg {
                                ident: "key".into(),
                                tipe: parse_quote!(u8),
                                source: ArgSource::Event,
                            },
                            Arg {
                                ident: "item".into(),
                                tipe: parse_quote!(String),
                                source: ArgSource::Event,
                            },
                        ],
                        output: parse_quote!(EventOutcome),
                    }),
                    Cqrs::CqrsCommand(CqrsSig {
                        fn_ident: "clean_list".into(),
                        receiver: Receiver::RefMut,
                        input: vec![],
                        output: parse_quote!(EventOutcome),
                    }),
                    Cqrs::CqrsCommand(CqrsSig {
                        fn_ident: "replace_item".into(),
                        receiver: Receiver::RefMut,
                        input: vec![
                            Arg {
                                ident: "key".into(),
                                tipe: parse_quote!(u8),
                                source: ArgSource::Event,
                            },
                            Arg {
                                ident: "item".into(),
                                tipe: parse_quote!(String),
                                source: ArgSource::Event,
                            },
                        ],
                        output: parse_quote!(EventOutcome),
                    }),
                ],
                cqrs_queries: vec![],
                base_path: parse_quote!(crate::second_model_file),
            },
        ];
        assert_eq!(
            expected_parsed_models.first().unwrap().to_string(),
            actual_parsed_models.first().unwrap().to_string()
        );
        assert_eq!(
            expected_parsed_models.get(1).unwrap().to_string(),
            actual_parsed_models.get(1).unwrap().to_string()
        );
    }

    #[test]
    fn extract_model_fields_test() {
        let parsed_files = vec![ParsedFile {
            base_path: Path::from(format_ident!("egal")),
            source_code: SourceCodeString(
                "#[derive(amboss_generator::Model)]
            pub struct PubModel{
                pub field: u8,
            }
            impl PubModel{
                pub fn onlyCommand(&mut self) -> Result<EventOutcome, PubError> {}
            }
            enum PubError{}
            "
                .to_string(),
            ),
        }];

        let parsed_domains = parse_domains(&parsed_files);
        let parsed_models = parse_models(&parsed_domains).expect("test oracle has cqrs fns");
        assert_eq!(PascalCaseIdent::from("PubModel"), parsed_models[0].ident)
    }

    // Scenario: a model's fields may be private – the generated code
    // reaches them through what `Model` hands out, behind the key.
    #[test]
    fn extract_model_fields_test_private() {
        let parsed_files = vec![ParsedFile {
            base_path: Path::from(format_ident!("egal")),
            source_code: SourceCodeString(
                "#[derive(amboss_generator::Model)]
            pub struct PubModel{
                    #[persist]
                    field: u8,
                    pub(crate) seen: u8,
            }
            impl PubModel{
                pub fn onlyCommand(&mut self) -> Result<EventOutcome, PubError> {}
            }
            enum PubError{}
            "
                .to_string(),
            ),
        }];

        let parsed_domains = parse_domains(&parsed_files);
        let parsed_models = parse_models(&parsed_domains).expect("test oracle has cqrs fns");
        let fields: Vec<(String, bool)> = parsed_models[0]
            .fields
            .iter()
            .map(|field| (field.ident.to_string(), field.persisted))
            .collect();
        assert_eq!(
            fields,
            vec![("field".to_string(), true), ("seen".to_string(), false)]
        );
    }

    // Scenario: the model itself stays `pub` – the shells name it.
    #[test]
    #[should_panic(
        expected = "Domain model `PrivModel` must be declared `pub` to use #[generate_core_api]"
    )]
    fn extract_model_fields_test_private_model() {
        let parsed_files = vec![ParsedFile {
            base_path: Path::from(format_ident!("egal")),
            source_code: SourceCodeString(
                "#[derive(amboss_generator::Model)]
            struct PrivModel{
                    #[persist]
                    field: u8,
            }
            impl PrivModel{
                pub fn onlyCommand(&mut self) -> Result<EventOutcome, PrivError> {}
            }
            enum PrivError{}
            "
                .to_string(),
            ),
        }];

        let parsed_domains = parse_domains(&parsed_files);
        parse_models(&parsed_domains).expect("test oracle has cqrs fns");
    }
}
