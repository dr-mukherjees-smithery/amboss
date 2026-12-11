use parse_rust_file_macro::parsing::extract_type::PascalCaseIdent;
use proc_macro2::TokenStream;
use quote::quote;
use syn::Path;

pub(crate) fn generate_processing_error_mirror(
    domain_errors: &[(PascalCaseIdent, Path)],
    processing_error_path: &Path,
) -> TokenStream {
    if domain_errors.is_empty() {
        return TokenStream::new();
    }

    let variant_defs: Vec<TokenStream> = domain_errors
        .iter()
        .map(|(domain_error_ident, _)| {
            quote! {
                #domain_error_ident(#domain_error_ident),
            }
        })
        .collect();
    let to_local_match: Vec<TokenStream> = domain_errors
        .iter()
        .map(|(domain_error_ident, _)| {
            quote! {
                #processing_error_path::#domain_error_ident(inner) => {
                    ProcessingError::#domain_error_ident(inner)
                }
            }
        })
        .collect();
    let to_core_match: Vec<TokenStream> = domain_errors
        .iter()
        .map(|(domain_error_ident, _)| {
            quote! {
                ProcessingError::#domain_error_ident(inner) => {
                    #processing_error_path::#domain_error_ident(inner)
                }
            }
        })
        .collect();

    quote! {
        #[derive(Debug, Serialize, Deserialize)]
        #[frb_api(mirror(#processing_error_path), unignore)]
        pub enum ProcessingError {
            #(#variant_defs)*
            NotPersisted { error: String, url: String },
            TraitNotImplemented { trait_name: String },
            ShutdownError { reason: String },
            ModelRecovering { model: String },
            StepPanicked { message: String },
            OutsideJobRun,
            RunWithoutEnd { job: String, steps: u32 },
            Malformed { reason: String },
            RefusedArgument { field: String, reason: String },
            ShellFnFailed { function: String, reason: String },
            NotOpened { reason: String, error: String },
        }

        impl From<#processing_error_path> for ProcessingError {
            fn from(error: #processing_error_path) -> Self {
                match error {
                    #(#to_local_match)*
                    #processing_error_path::NotPersisted { error, url } => {
                        ProcessingError::NotPersisted { error, url }
                    }
                    #processing_error_path::TraitNotImplemented { trait_name } => {
                        ProcessingError::TraitNotImplemented { trait_name }
                    }
                    #processing_error_path::ShutdownError { reason } => {
                        ProcessingError::ShutdownError { reason }
                    }
                    #processing_error_path::ModelRecovering { model } => {
                        ProcessingError::ModelRecovering { model }
                    }
                    #processing_error_path::StepPanicked { message } => {
                        ProcessingError::StepPanicked { message }
                    }
                    #processing_error_path::OutsideJobRun => ProcessingError::OutsideJobRun,
                    #processing_error_path::RunWithoutEnd { job, steps } => {
                        ProcessingError::RunWithoutEnd { job, steps }
                    }
                    #processing_error_path::Malformed { reason } => {
                        ProcessingError::Malformed { reason }
                    }
                    #processing_error_path::RefusedArgument { field, reason, .. } => {
                        ProcessingError::RefusedArgument { field, reason }
                    }
                    #processing_error_path::ShellFnFailed { function, reason } => {
                        ProcessingError::ShellFnFailed { function, reason }
                    }
                    #processing_error_path::NotOpened { reason, error } => {
                        ProcessingError::NotOpened { reason, error }
                    }
                }
            }
        }

        impl From<ProcessingError> for #processing_error_path {
            fn from(error: ProcessingError) -> Self {
                match error {
                    #(#to_core_match)*
                    ProcessingError::NotPersisted { error, url } => {
                        #processing_error_path::NotPersisted { error, url }
                    }
                    ProcessingError::TraitNotImplemented { trait_name } => {
                        #processing_error_path::TraitNotImplemented { trait_name }
                    }
                    ProcessingError::ShutdownError { reason } => {
                        #processing_error_path::ShutdownError { reason }
                    }
                    ProcessingError::ModelRecovering { model } => {
                        #processing_error_path::ModelRecovering { model }
                    }
                    ProcessingError::StepPanicked { message } => {
                        #processing_error_path::StepPanicked { message }
                    }
                    ProcessingError::OutsideJobRun => #processing_error_path::OutsideJobRun,
                    ProcessingError::RunWithoutEnd { job, steps } => {
                        #processing_error_path::RunWithoutEnd { job, steps }
                    }
                    ProcessingError::Malformed { reason } => {
                        #processing_error_path::Malformed { reason }
                    }
                    // The mirror keeps no validating function's error: back
                    // from it, the refusal holds its text.
                    ProcessingError::RefusedArgument { field, reason } => {
                        #processing_error_path::RefusedArgument {
                            refusal: ::amboss_core::flat::ArgumentRefusal::new(reason.clone()),
                            field,
                            reason,
                        }
                    }
                    ProcessingError::ShellFnFailed { function, reason } => {
                        #processing_error_path::ShellFnFailed { function, reason }
                    }
                    ProcessingError::NotOpened { reason, error } => {
                        #processing_error_path::NotOpened { reason, error }
                    }
                }
            }
        }
    }
}
