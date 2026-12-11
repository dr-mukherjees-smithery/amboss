use crate::generating::dart_name::dart_name;
use crate::generating::try_new::rust_type_to_dart;
use generate_core_api_macro::generating::cqrs_data::Cqrs;
use parse_rust_file_macro::parsing::extract_type::{PascalCaseIdent, SnakeCaseIdent};
use quote::format_ident;

pub(crate) fn generate_query_dart_helpers(
    parsed_queries: &[(PascalCaseIdent, Vec<Cqrs>, syn::Path)],
    bridge_path: &syn::Path,
) -> Option<String> {
    let mut wrappers = Vec::new();

    // Only what the query carries – keep this Dart wrapper in lock-step
    // with the runtime bridge method (see `query_bridge.rs`).
    for (model_ident, queries, _base_path) in parsed_queries.iter() {
        let model_snake: SnakeCaseIdent = model_ident.clone().into();
        let model_snake_ident: syn::Ident = model_snake.clone().into();

        for query in queries.iter() {
            let Cqrs::CqrsQuery(sig) = query else {
                continue;
            };

            let fn_snake_ident: syn::Ident = sig.fn_ident.clone().into();
            let function_ident = format_ident!("{}__{}", model_snake_ident, fn_snake_ident);
            let dart_fn_name = stringcase::camel_case(&function_ident.to_string());
            let dart_wrapper_name = format!("{dart_fn_name}Result");

            let serializable_args = || sig.input.iter().filter(|arg| arg.is_event_arg());
            let dart_params: Vec<String> = serializable_args()
                .map(|arg| {
                    let ident = dart_name(&arg.ident.to_string());
                    let tipe = rust_type_to_dart(&arg.tipe);
                    format!("required {tipe} {ident}")
                })
                .collect();
            let dart_param_list = if dart_params.is_empty() {
                "".to_string()
            } else {
                format!("{{{}}}", dart_params.join(", "))
            };
            let dart_call_args = serializable_args()
                .map(|arg| {
                    let ident = dart_name(&arg.ident.to_string());
                    format!("{ident}: {ident}")
                })
                .collect::<Vec<_>>()
                .join(", ");
            let dart_call_args = if dart_call_args.is_empty() {
                "".to_string()
            } else {
                dart_call_args
            };

            let ok_ty = rust_type_to_dart(&sig.output);

            wrappers.push(format!(
                r#"  Future<FrbResult<{ok}, ProcessingError>> {wrapper_name}({params}) async {{
    try {{
      return FrbResult.ok(await {dart_fn}({dart_args}));
    }} on ProcessingError catch (err) {{
      return FrbResult.err(err);
    }}
  }}"#,
                ok = ok_ty,
                wrapper_name = dart_wrapper_name,
                params = dart_param_list,
                dart_fn = dart_fn_name,
                dart_args = dart_call_args
            ));
        }
    }

    if wrappers.is_empty() {
        None
    } else {
        wrappers.sort();
        let bridge_ident = bridge_path
            .segments
            .last()
            .expect("runtime bridge path should have at least one segment")
            .ident
            .to_string();
        Some(format!(
            r#"
extension {bridge}FrbResult on {bridge} {{
{methods}
}}
"#,
            bridge = bridge_ident,
            methods = wrappers.join("\n\n")
        ))
    }
}
