use parse_rust_file_macro::parsing::{extract_type::PascalCaseIdent, scan_crate::models_in};
use syn::{ItemEnum, Path, Visibility};

use parse_rust_file_macro::parsing::parse_source::parse_source;
use parse_rust_file_macro::parsing::read_rust_files::ParsedFile;

pub(crate) struct ParsedTypes {
    pub(crate) base_path: Path,
    pub(crate) ast: syn::File,
    pub(crate) domain_model_ident: Option<PascalCaseIdent>,
    pub(crate) pub_structs: Vec<syn::ItemStruct>,
    pub(crate) private_structs: Vec<syn::ItemStruct>,
    pub(crate) not_all_fields_pub_structs: Vec<syn::ItemStruct>,
    pub(crate) pub_enums: Vec<ItemEnum>,
    pub(crate) private_enums: Vec<ItemEnum>,
}

pub(crate) fn parse_types(parsed_files: &[ParsedFile]) -> Vec<ParsedTypes> {
    parsed_files
        .iter()
        .map(|parsed_file| {
            let ast = parse_source(&parsed_file.source_code.0).unwrap_or_else(|_| {
                panic!("cannot parse the code file {:#?}", parsed_file.base_path)
            });

            let mut parsed_types = collect_types(ast, parsed_file.base_path.clone());
            parsed_types
                .pub_structs
                .sort_by_key(|pub_struct| pub_struct.ident.to_string());
            parsed_types.pub_structs.dedup_by(|lhs, rhs| lhs == rhs);
            parsed_types
                .pub_enums
                .sort_by_key(|pub_enum| pub_enum.ident.to_string());
            parsed_types.pub_enums.dedup_by(|lhs, rhs| lhs == rhs);
            parsed_types
        })
        .collect()
}
fn collect_types(ast: syn::File, base_path: Path) -> ParsedTypes {
    // assuming one domain model per file only!!
    let domain_model_ident = models_in(&ast)
        .first()
        .map(|model| PascalCaseIdent::from(model.ident.clone()));

    let mut found_domain_model = None;
    let mut pub_structs = Vec::new();
    let mut private_structs = Vec::new();
    let mut all_pub_structs = Vec::new();
    let mut pub_enums = Vec::new();
    let mut private_enums = Vec::new();

    for item in ast.items.iter() {
        match item {
            syn::Item::Struct(item_struct) => {
                let is_domain_model =
                    domain_model_ident
                        .as_ref()
                        .is_some_and(|domain_model_ident| {
                            item_struct.ident == domain_model_ident.to_string()
                        });
                match &item_struct.vis {
                    Visibility::Public(_) => {
                        if item_struct
                            .fields
                            .iter()
                            .all(|f| matches!(f.vis, Visibility::Public(_)))
                        {
                            if is_domain_model {
                                found_domain_model =
                                    Some(PascalCaseIdent::from(item_struct.ident.clone()))
                            }
                            all_pub_structs.push(item_struct.clone());
                        } else {
                            if is_domain_model {
                                panic!(
                                    "All fields of Domain Model {} need to be 'pub'",
                                    item_struct.ident
                                )
                            } else {
                                pub_structs.push(item_struct.clone());
                            }
                        }
                    }
                    Visibility::Inherited | Visibility::Restricted(_) => {
                        if is_domain_model {
                            panic!(
                                "Domain Model {} and all of its fields need to be 'pub'",
                                item_struct.ident
                            )
                        } else {
                            private_structs.push(item_struct.clone());
                        }
                    }
                }
            }
            // No variant, no value: nothing can cross to Dart, and Dart has
            // no enum without constants (`KeyPassword` until passwords exist).
            syn::Item::Enum(item_enum) if item_enum.variants.is_empty() => {}
            syn::Item::Enum(item_enum) => match item_enum.vis {
                Visibility::Public(_) => pub_enums.push(item_enum.clone()),
                Visibility::Inherited | Visibility::Restricted(_) => {
                    private_enums.push(item_enum.clone())
                }
            },
            _ => {}
        }
    }

    ParsedTypes {
        base_path,
        ast,
        domain_model_ident: found_domain_model,
        pub_structs: all_pub_structs,
        private_structs,
        not_all_fields_pub_structs: pub_structs,
        pub_enums,
        private_enums,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use parse_rust_file_macro::parsing::{
        extract_type::PascalCaseIdent,
        read_rust_files::{ParsedFile, SourceCodeString, read_rust_file_content},
    };
    use pretty_assertions::assert_eq;
    use syn::{Path, parse_quote};

    #[test]
    fn parse_types_extracts_visibility_buckets_from_fixture() {
        let parsed_files =
            read_rust_file_content(vec!["../tests/good_source_file/mod.rs".to_string()])
                .expect("Could not read test oracle file: ");

        let parsed_types = parse_types(&parsed_files);
        assert_eq!(1, parsed_types.len());
        let parsed = &parsed_types[0];

        let expected_base_path: Path = parse_quote!(crate::good_source_file);
        assert_eq!(expected_base_path, parsed.base_path);
        assert_eq!(
            Some(PascalCaseIdent::from("MyGoodDomainModel")),
            parsed.domain_model_ident
        );
        assert_eq!(
            vec!["DomainItem", "MyGoodDomainModel"],
            parsed
                .pub_structs
                .iter()
                .map(|s| s.ident.to_string())
                .collect::<Vec<_>>()
        );
        assert_eq!(
            vec!["MyGoodProcessingError"],
            parsed
                .pub_enums
                .iter()
                .map(|e| e.ident.to_string())
                .collect::<Vec<_>>()
        );

        let mut private_structs: Vec<_> = parsed
            .private_structs
            .iter()
            .map(|s| s.ident.to_string())
            .collect();
        private_structs.sort();
        assert_eq!(
            vec![
                "SomePrivateStructToBeIgnored".to_string(),
                "SomePrivateStructWithPubField".to_string()
            ],
            private_structs
        );

        assert!(parsed.not_all_fields_pub_structs.is_empty());
        assert!(parsed.private_enums.is_empty());
    }

    // Scenario: a contract holds an enum without variants (a type no value
    // of which exists yet). It is no mirror: Dart has no empty enum, and no
    // value of it could ever cross.
    #[test]
    fn an_enum_without_variants_is_not_mirrored() {
        let parsed_files = vec![ParsedFile {
            base_path: parse_quote!(crate::inline_types),
            source_code: SourceCodeString(
                r#"
pub enum NoValueYet {}

pub enum Kind {
    One,
}
"#
                .to_string(),
            ),
        }];
        let parsed = parse_types(&parsed_files);
        let enums: Vec<String> = parsed[0]
            .pub_enums
            .iter()
            .map(|item| item.ident.to_string())
            .collect();
        assert_eq!(enums, vec!["Kind".to_string()]);
    }

    #[test]
    fn parse_types_tracks_non_pub_fields_and_enums() {
        let parsed_files = vec![ParsedFile {
            base_path: parse_quote!(crate::inline_types),
            source_code: SourceCodeString(
                r#"
pub struct AllPub {
    pub exposed: u8,
}

pub struct PartiallyPub {
    pub exposed: u8,
    hidden: u8,
}

struct HiddenStruct {
    hidden: bool,
}

pub enum PublicEnum {
    A,
    B,
}

enum InternalEnum {
    C,
}
"#
                .into(),
            ),
        }];

        let parsed_types = parse_types(&parsed_files);
        assert_eq!(1, parsed_types.len());
        let parsed = &parsed_types[0];

        let expected_base_path: Path = parse_quote!(crate::inline_types);
        assert_eq!(expected_base_path, parsed.base_path);
        assert!(parsed.domain_model_ident.is_none());

        assert_eq!(
            vec!["AllPub"],
            parsed
                .pub_structs
                .iter()
                .map(|s| s.ident.to_string())
                .collect::<Vec<_>>()
        );
        assert_eq!(
            vec!["PartiallyPub"],
            parsed
                .not_all_fields_pub_structs
                .iter()
                .map(|s| s.ident.to_string())
                .collect::<Vec<_>>()
        );
        assert_eq!(
            vec!["HiddenStruct"],
            parsed
                .private_structs
                .iter()
                .map(|s| s.ident.to_string())
                .collect::<Vec<_>>()
        );
        assert_eq!(
            vec!["PublicEnum"],
            parsed
                .pub_enums
                .iter()
                .map(|e| e.ident.to_string())
                .collect::<Vec<_>>()
        );
        assert_eq!(
            vec!["InternalEnum"],
            parsed
                .private_enums
                .iter()
                .map(|e| e.ident.to_string())
                .collect::<Vec<_>>()
        );
    }
}
