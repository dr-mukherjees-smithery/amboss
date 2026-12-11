use parse_rust_file_macro::parsing::extract_type::PascalCaseIdent;
use syn::{ItemImpl, ItemUse, Path, parse_quote};

use crate::generating::generate_wrapping_enum::{WrappingEnum, generate_converters};

pub(crate) fn generate_wrapping_error_enum(
    enum_idents_with_path: Vec<(PascalCaseIdent, &Path)>,
) -> WrappingEnum {
    let wrapping_error_enum_ident = "ProcessingError".into();
    let (use_statements, converters): (Vec<ItemUse>, Vec<ItemImpl>) =
        generate_converters(&wrapping_error_enum_ident, &enum_idents_with_path)
            .into_iter()
            .unzip();
    let (inner_errors_ident, _): (Vec<PascalCaseIdent>, Vec<&Path>) =
        enum_idents_with_path.into_iter().unzip();

    WrappingEnum {
        use_statements,
        wrapper: parse_quote! {
            #[derive(thiserror::Error, Debug)]
            pub enum #wrapping_error_enum_ident {
                #(  #[error("Error during processing: {0}")]
                    #inner_errors_ident ( #inner_errors_ident ),)*
                #[error("Processing was fine, but state could not be persisted in url '{url}': {error}")]
                NotPersisted { error: String, url: String },
                #[error("This type does not implement the trait '{trait_name}'!")]
                TraitNotImplemented { trait_name: String },
                #[error("Could not shut down clean: '{reason}'!")]
                ShutdownError { reason: String },
                #[error("The model '{model}' is being restored after a step panicked")]
                ModelRecovering { model: String },
                #[error("A step panicked: {message}")]
                StepPanicked { message: String },
                #[error("A step of a job run was fired outside a run")]
                OutsideJobRun,
                #[error("The runtime ended '{job}': a run of the job still named a step after {steps} askings, or the watcher was fired {steps} times in a chain")]
                RunWithoutEnd { job: String, steps: u32 },
                #[error("A shell's bytes are no message of the schema: {reason}")]
                Malformed { reason: String },
                #[error("`{field}` was refused: {reason}")]
                RefusedArgument {
                    field: String,
                    reason: String,
                    refusal: ::amboss_core::flat::ArgumentRefusal,
                },
                #[error("The shell function `{function}` failed: {reason}")]
                ShellFnFailed { function: String, reason: String },
                #[error("The app did not open ({reason}): {error}")]
                NotOpened { reason: String, error: String },
            }
        },
        converters,
    }
}

#[cfg(test)]
mod tests {
    use parse_rust_file_macro::parsing::extract_type::PascalCaseIdent;
    use pretty_assertions::assert_eq;
    use quote::{ToTokens, quote};
    use syn::parse_quote;

    use crate::{
        generating::generate_errors_enum::generate_wrapping_error_enum,
        parsing::basic_parsing::{ModelField, ParsedModel},
    };

    #[test]
    fn generate_error_enum_test_one_model() {
        let domain_error = parse_quote!(
            #[derive(thiserror::Error, Debug)]
            pub enum MyGoodProcessingError {
                #[error("Error during processing: {0}")]
                Error(String),
            }
        );

        let actual_parsed_models = [ParsedModel {
            ident: "MyGood".into(),
            fields: vec![
                ModelField::new("my_field", true),
                ModelField::new("my_second_field", false),
            ],
            domain_error,
            cqrs_commands: vec![],
            cqrs_queries: vec![],
            base_path: parse_quote!(crate::domain::model),
        }];

        let error_path = parse_quote!(crate::domain::model);
        let error_enums_with_path = actual_parsed_models
            .iter()
            .map(|model| {
                (
                    PascalCaseIdent::from(model.domain_error.ident.clone()),
                    &error_path,
                )
            })
            .collect();

        let result = generate_wrapping_error_enum(error_enums_with_path);
        let expected_code = quote! {
            use crate::domain::model::MyGoodProcessingError;
            #[derive(thiserror::Error, Debug)]
            pub enum ProcessingError {
                #[error("Error during processing: {0}")]
                MyGoodProcessingError(MyGoodProcessingError),
                #[error("Processing was fine, but state could not be persisted in url '{url}': {error}")]
                NotPersisted { error: String, url: String },
                #[error("This type does not implement the trait '{trait_name}'!")]
                TraitNotImplemented { trait_name: String },
                # [error ("Could not shut down clean: '{reason}'!")]
                ShutdownError { reason: String },
                #[error("The model '{model}' is being restored after a step panicked")]
                ModelRecovering { model: String },
                #[error("A step panicked: {message}")]
                StepPanicked { message: String },
                #[error("A step of a job run was fired outside a run")]
                OutsideJobRun,
                #[error("The runtime ended '{job}': a run of the job still named a step after {steps} askings, or the watcher was fired {steps} times in a chain")]
                RunWithoutEnd { job: String, steps: u32 },
                #[error("A shell's bytes are no message of the schema: {reason}")]
                Malformed { reason: String },
                #[error("`{field}` was refused: {reason}")]
                RefusedArgument {
                    field: String,
                    reason: String,
                    refusal: ::amboss_core::flat::ArgumentRefusal,
                },
                #[error("The shell function `{function}` failed: {reason}")]
                ShellFnFailed { function: String, reason: String },
                #[error("The app did not open ({reason}): {error}")]
                NotOpened { reason: String, error: String },
            }
            impl From <MyGoodProcessingError> for ProcessingError{
                fn from (inner: MyGoodProcessingError) -> Self {
                    ProcessingError::MyGoodProcessingError (inner)
                }
            }
        };
        assert_eq!(
            expected_code.to_string(),
            result.to_token_stream().to_string()
        );
    }
    #[test]
    fn generate_error_enum_test_two_models() {
        let domain_error = parse_quote!(
            #[derive(thiserror::Error, Debug)]
            pub enum MyGoodProcessingError {
                #[error("Error during processing: {0}")]
                Error(String),
            }
        );
        let domain_error2 = parse_quote!(
            #[derive(thiserror::Error, Debug)]
            pub enum MySecondProcessingError {
                #[error("Second Error during processing: {0}")]
                InnerError(String),
            }
        );

        let actual_parsed_models = [
            ParsedModel {
                ident: "MyGood".into(),
                fields: vec![
                    ModelField::new("my_field", true),
                    ModelField::new("my_second_field", false),
                ],
                domain_error,
                cqrs_commands: vec![],
                cqrs_queries: vec![],
                base_path: parse_quote!(crate::domain::model),
            },
            ParsedModel {
                ident: "MySecond".into(),
                fields: vec![
                    ModelField::new("my_field", true),
                    ModelField::new("my_second_field", false),
                ],
                domain_error: domain_error2,
                cqrs_commands: vec![],
                cqrs_queries: vec![],
                base_path: parse_quote!(crate::domain::second_model),
            },
        ];
        let paths = vec![
            parse_quote!(crate::domain::model),
            parse_quote!(crate::domain::second_model),
        ];

        let error_enums_with_path = actual_parsed_models
            .iter()
            .zip(&paths)
            .map(|(model, path)| (model.domain_error.ident.clone().into(), path))
            .collect();

        let result = generate_wrapping_error_enum(error_enums_with_path);

        let expected_code = quote! {
            use crate::domain::model::MyGoodProcessingError ;
            use crate::domain::second_model::MySecondProcessingError ;
            #[derive(thiserror::Error, Debug)]
            pub enum ProcessingError {
                #[error("Error during processing: {0}")]
                MyGoodProcessingError(MyGoodProcessingError),
                #[error("Error during processing: {0}")]
                MySecondProcessingError(MySecondProcessingError),
                #[error("Processing was fine, but state could not be persisted in url '{url}': {error}")]
                NotPersisted { error: String, url: String },
                #[error("This type does not implement the trait '{trait_name}'!")]
                TraitNotImplemented { trait_name: String },
                # [error ("Could not shut down clean: '{reason}'!")]
                ShutdownError { reason: String },
                #[error("The model '{model}' is being restored after a step panicked")]
                ModelRecovering { model: String },
                #[error("A step panicked: {message}")]
                StepPanicked { message: String },
                #[error("A step of a job run was fired outside a run")]
                OutsideJobRun,
                #[error("The runtime ended '{job}': a run of the job still named a step after {steps} askings, or the watcher was fired {steps} times in a chain")]
                RunWithoutEnd { job: String, steps: u32 },
                #[error("A shell's bytes are no message of the schema: {reason}")]
                Malformed { reason: String },
                #[error("`{field}` was refused: {reason}")]
                RefusedArgument {
                    field: String,
                    reason: String,
                    refusal: ::amboss_core::flat::ArgumentRefusal,
                },
                #[error("The shell function `{function}` failed: {reason}")]
                ShellFnFailed { function: String, reason: String },
                #[error("The app did not open ({reason}): {error}")]
                NotOpened { reason: String, error: String },
            }
            impl From <MyGoodProcessingError> for ProcessingError{
                fn from (inner: MyGoodProcessingError) -> Self {
                    ProcessingError::MyGoodProcessingError (inner)
                }
            }
            impl From <MySecondProcessingError> for ProcessingError{
                fn from (inner: MySecondProcessingError) -> Self {
                    ProcessingError::MySecondProcessingError (inner)
                }
            }
        };
        assert_eq!(
            expected_code.to_string(),
            result.to_token_stream().to_string()
        );
    }
}
