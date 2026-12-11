use crate::generating::dart_name::dart_name;
use crate::generating::frb_result::FRB_RESULT_DART_CODE_PREFIX;
use crate::parsing::parse_types::ParsedTypes;
use parse_rust_file_macro::parsing::extract_type::{PascalCaseIdent, SnakeCaseIdent};
use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use std::collections::HashMap;

#[derive(Clone)]
pub(crate) struct TryNewInfo {
    pub(crate) base_path: syn::Path,
    pub(crate) ident: String,
    pub(crate) signature: syn::Signature,
}

pub(crate) fn collect_try_new_signatures(
    parsed_types: &ParsedTypes,
) -> HashMap<String, (syn::Visibility, syn::Signature)> {
    let mut signatures = HashMap::new();

    for item in parsed_types.ast.items.iter() {
        let syn::Item::Impl(item_impl) = item else {
            continue;
        };

        // Only inherent impls
        if item_impl.trait_.is_some() {
            continue;
        }

        let syn::Type::Path(type_path) = &*item_impl.self_ty else {
            continue;
        };
        let Some(ident) = type_path.path.segments.last() else {
            continue;
        };

        for impl_item in item_impl.items.iter() {
            if let syn::ImplItem::Fn(func) = impl_item
                && func.sig.ident == "try_new"
            {
                signatures.insert(
                    ident.ident.to_string(),
                    (func.vis.clone(), func.sig.clone()),
                );
            }
        }
    }

    signatures
}

pub(crate) fn generate_try_new_dart_helpers(
    try_new_infos: &[TryNewInfo],
) -> (TokenStream, HashMap<String, String>, Option<String>) {
    if try_new_infos.is_empty() {
        return (TokenStream::new(), HashMap::new(), None);
    }

    let mut sorted: Vec<_> = try_new_infos.to_vec();
    sorted.sort_by_key(|info| info.ident.clone());

    let mut helper_functions = Vec::new();
    let mut try_new_wrappers = HashMap::new();
    let mut frb_result_dart_code: Option<String> = None;

    for info in sorted.iter() {
        let ident_string = &info.ident;
        let signature = &info.signature;
        let ident_pascal = PascalCaseIdent::from(ident_string.clone());
        let ident_snake: SnakeCaseIdent = ident_pascal.clone().into();
        let ident_snake_ident: syn::Ident = ident_snake.clone().into();
        let base_path = &info.base_path;
        let type_path: syn::Type = syn::parse_quote!(#base_path::#ident_pascal);
        let err_ty =
            extract_error_type_type(signature).expect("try_new should return a Result with error");

        let arg_defs: Vec<syn::FnArg> = signature
            .inputs
            .iter()
            .filter_map(|arg| match arg {
                syn::FnArg::Typed(pat_type) => Some(syn::FnArg::Typed(pat_type.clone())),
                _ => None,
            })
            .collect();
        let call_args: Vec<syn::Ident> = signature
            .inputs
            .iter()
            .filter_map(|arg| match arg {
                syn::FnArg::Typed(pat_type) => match &*pat_type.pat {
                    syn::Pat::Ident(pat_ident) => Some(pat_ident.ident.clone()),
                    _ => None,
                },
                _ => None,
            })
            .collect();

        let wrapper_fn_ident = format_ident!("{}_try_new", ident_snake_ident);
        let allowing =
            generate_core_api_macro::shell_surface::allowing_its_arguments(arg_defs.len());
        helper_functions.push(quote! {
            #[flutter_rust_bridge::frb(sync)]
            #allowing
            pub fn #wrapper_fn_ident(#(#arg_defs),*) -> Result<#type_path, #err_ty> {
                #type_path::try_new(#(#call_args),*)
            }
        });

        let dart_wrapper_fn_name = stringcase::camel_case(&wrapper_fn_ident.to_string());
        let dart_params: Vec<String> = signature
            .inputs
            .iter()
            .filter_map(|arg| match arg {
                syn::FnArg::Typed(pat_type) => match &*pat_type.pat {
                    syn::Pat::Ident(pat_ident) => Some(format!(
                        "required {} {}",
                        rust_type_to_dart(&pat_type.ty),
                        dart_name(&pat_ident.ident.to_string())
                    )),
                    _ => None,
                },
                _ => None,
            })
            .collect();
        let dart_param_list = if dart_params.is_empty() {
            "".to_string()
        } else {
            format!("{{{}}}", dart_params.join(", "))
        };
        let dart_call_args = call_args
            .iter()
            .map(|ident| dart_name(&ident.to_string()))
            .map(|name| format!("{name}: {name}"))
            .collect::<Vec<_>>()
            .join(", ");

        let extra_frb_result = frb_result_dart_code.is_none();
        let dart_wrapper = format!(
            r#"
  static FrbResult<{ty}, {err}> tryNew({params}) {{
    try {{
      return FrbResult.ok({dart_fn}({dart_call_args}));
    }} on {err} catch (err) {{
      return FrbResult.err(err);
    }}
  }}
"#,
            ty = ident_pascal,
            err = rust_type_to_dart(&err_ty),
            params = dart_param_list,
            dart_fn = dart_wrapper_fn_name,
            dart_call_args = dart_call_args
        );
        try_new_wrappers.insert(type_key(&info.base_path, ident_string), dart_wrapper);

        if extra_frb_result {
            frb_result_dart_code.get_or_insert_with(|| FRB_RESULT_DART_CODE_PREFIX.to_string());
        }
    }

    (
        quote! { #(#helper_functions)* },
        try_new_wrappers,
        frb_result_dart_code,
    )
}

fn extract_error_type_type(signature: &syn::Signature) -> Option<syn::Type> {
    let ret_ty = match &signature.output {
        syn::ReturnType::Type(_, ty) => ty,
        _ => return None,
    };

    let syn::Type::Path(type_path) = &**ret_ty else {
        return None;
    };
    let last = type_path.path.segments.last()?;
    if last.ident != "Result" {
        return None;
    }
    let syn::PathArguments::AngleBracketed(args) = &last.arguments else {
        return None;
    };
    let mut args_iter = args.args.iter();
    let _ok = args_iter.next()?;
    let err = args_iter.next()?;
    let syn::GenericArgument::Type(err_ty) = err else {
        return None;
    };
    Some((*err_ty).clone())
}

pub(crate) fn rust_type_to_dart(ty: &syn::Type) -> String {
    match ty {
        syn::Type::Path(type_path) => {
            let Some(last) = type_path.path.segments.last() else {
                return "Object?".to_string();
            };
            let ident = last.ident.to_string();
            if ident == "Option"
                && let syn::PathArguments::AngleBracketed(args) = &last.arguments
            {
                let inner = args.args.iter().find_map(|arg| {
                    if let syn::GenericArgument::Type(inner_ty) = arg {
                        Some(rust_type_to_dart(inner_ty))
                    } else {
                        None
                    }
                });
                if let Some(inner) = inner {
                    return format!("{inner}?");
                }
            }
            if ident == "Vec" {
                if let syn::PathArguments::AngleBracketed(args) = &last.arguments {
                    let inner = args.args.iter().find_map(|arg| {
                        if let syn::GenericArgument::Type(inner_ty) = arg {
                            Some(rust_type_to_dart(inner_ty))
                        } else {
                            None
                        }
                    });
                    if let Some(inner) = inner {
                        return format!("List<{inner}>");
                    }
                }
                return "List<dynamic>".to_string();
            }
            if ident == "HashMap" || ident == "BTreeMap" {
                if let syn::PathArguments::AngleBracketed(args) = &last.arguments {
                    let mut inner_types = args.args.iter().filter_map(|arg| match arg {
                        syn::GenericArgument::Type(inner_ty) => Some(rust_type_to_dart(inner_ty)),
                        _ => None,
                    });
                    let key = inner_types.next().unwrap_or_else(|| "Object?".to_string());
                    let value = inner_types.next().unwrap_or_else(|| "Object?".to_string());
                    return format!("Map<{key}, {value}>");
                }
                return "Map<Object?, Object?>".to_string();
            }
            if ident == "HashSet" || ident == "BTreeSet" {
                if let syn::PathArguments::AngleBracketed(args) = &last.arguments {
                    let inner = args.args.iter().find_map(|arg| {
                        if let syn::GenericArgument::Type(inner_ty) = arg {
                            Some(rust_type_to_dart(inner_ty))
                        } else {
                            None
                        }
                    });
                    if let Some(inner) = inner {
                        return format!("Set<{inner}>");
                    }
                }
                return "Set<dynamic>".to_string();
            }
            match ident.as_str() {
                "String" => "String".to_string(),
                "bool" => "bool".to_string(),
                "u8" | "i8" | "u16" | "i16" | "u32" | "i32" => "int".to_string(),
                "u64" | "i64" | "usize" | "isize" => "PlatformInt64".to_string(),
                "f32" | "f64" => "double".to_string(),
                _ => ident,
            }
        }
        _ => "Object?".to_string(),
    }
}

fn type_key(base_path: &syn::Path, ident: &str) -> String {
    let base = quote!(#base_path).to_string().replace(' ', "");
    format!("{base}::{ident}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use syn::parse_quote;

    // Scenario: a type's `try_new` takes a parameter named as a keyword and one
    // of two words. Dart hands each to FRB's function by the name FRB gave it.
    #[test]
    fn a_parameter_of_try_new_is_named_as_frb_names_it() {
        let info = TryNewInfo {
            base_path: parse_quote!(crate::shelf_model),
            ident: "Title".to_string(),
            signature: parse_quote!(
                fn try_new(r#in: String, max_len: u32) -> Result<Title, TitleError>
            ),
        };
        let (_, wrappers, _) = generate_try_new_dart_helpers(&[info]);
        let wrapper = wrappers.values().cloned().collect::<String>();
        for line in [
            "tryNew({required String in_, required int maxLen})",
            "titleTryNew(in_: in_, maxLen: maxLen)",
        ] {
            assert!(wrapper.contains(line), "no `{line}` in:\n{wrapper}");
        }
    }
}
