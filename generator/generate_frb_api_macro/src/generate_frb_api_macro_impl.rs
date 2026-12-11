use crate::generating::{
    events::generate_events_mirror,
    external_fn_markers::generate_external_fn_markers,
    frb_result::{FRB_RESULT_DART_CODE_PREFIX, FRB_RESULT_DART_CODE_SUFFIX},
    generate_mirrors::generate_mirrors,
    processing_error_mirror::generate_processing_error_mirror,
    query_bridge::{generate_query_bridge_impl, generate_query_bridge_trait},
    query_helpers::generate_query_dart_helpers,
    try_new::generate_try_new_dart_helpers,
    view_seed::generate_view_seed,
};
use crate::parsing::parse_macro_args::{GenerateFrbApiArgs, TypeSource};
use crate::parsing::parse_types::parse_types;
use generate_core_api_macro::generating::cqrs_data::Cqrs;
use generate_core_api_macro::generating::generate_cqrs_api::{
    CqrsApi, generate_cqrs_api, module_path_to_file_location,
};
use generate_core_api_macro::parsing::basic_parsing::ParsedModel;
use generate_core_api_macro::parsing::bundled_contracts::{is_bundled, read_effect_files};
use generate_core_api_macro::parsing::parse_cqrs_impl::get_cqrs_functions;
use generate_core_api_macro::shell_surface::{
    check_internals_of, internal_functions, marked_functions,
};
use parse_rust_file_macro::parsing::extract_type::PascalCaseIdent;
use parse_rust_file_macro::parsing::get_enum::get_enum_by_ident_keyword;
use parse_rust_file_macro::parsing::read_rust_files::{ParsedFile, read_rust_file_content};
use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use std::collections::{BTreeSet, HashMap};
use syn::{Result, Type, TypeParamBound, parse_quote};

// Mirrors-only entry point. Generates only FRB mirror types for the provided domains/CQRS enums.
pub fn generate_frb_api_impl(input: TokenStream, bridge_path: syn::Path) -> Result<TokenStream> {
    // Generate the regular API first so all CQRS/runtime types exist.
    // let api_tokens = generate_core_api_impl(item.clone(), args.clone())?;

    let macro_args = syn::parse2::<GenerateFrbApiArgs>(input)?;
    if macro_args.types.is_empty() {
        panic!(
            "At least one file holding a pub struct whose fields are all pub has to be provided\
\nlike #[generate_frb_api(types: [\"domain/MyModel.rs\"])]\
\nProvide multiple model implementations with #[generate_frb_api(types: [\"domain/MyModel.rs\", \"other_domain/MySecondModel.rs\"])]"
        );
    }

    let GenerateFrbApiArgs {
        types,
        cqrs_module,
        processing_error,
        views: view_files,
    } = macro_args;

    let resolved_types: Vec<(String, Option<syn::Path>)> = types
        .iter()
        .map(|entry| match &entry.source {
            TypeSource::FilePath(path) => (path.clone(), entry.override_base_path.clone()),
            // An Amboss contract has no file in the app: the generator
            // carries its source.
            TypeSource::ModulePath(module_path)
                if is_bundled(&quote::ToTokens::to_token_stream(module_path).to_string()) =>
            {
                (
                    quote::ToTokens::to_token_stream(module_path)
                        .to_string()
                        .replace(' ', ""),
                    Some(module_path.clone()),
                )
            }
            TypeSource::ModulePath(module_path) => (
                module_path_to_file_location(module_path),
                Some(module_path.clone()),
            ),
        })
        .collect();

    let mut parsed_files: Vec<ParsedFile> = read_effect_files(
        resolved_types
            .iter()
            .map(|(file_path, _)| file_path.clone())
            .collect(),
    )?;
    for (parsed_file, (_file_path, override_base_path)) in
        parsed_files.iter_mut().zip(resolved_types.iter())
    {
        if let Some(override_path) = override_base_path {
            parsed_file.base_path = override_path.clone();
        }
    }

    let all_parsed_types = parse_types(&parsed_files);

    /*
           let use_statements: Vec<ItemUse> = get_use_statements(&parsed.ast)
               .into_iter()
               .filter(
                   |use_item| !matches!(&use_item.tree, UseTree::Path(path) if path.ident == "crate"),
               )
               .cloned()
               .collect();
    */

    let mut try_new_wrappers = HashMap::new();
    let mut try_new_infos = Vec::new();
    let external_fn_markers = all_parsed_types
        .iter()
        .map(|parsed| {
            let (markers, infos) = generate_external_fn_markers(parsed);
            try_new_infos.extend(infos);
            markers
        })
        .collect::<Vec<_>>();
    let (try_new_helpers, extra_wrappers, mut frb_result_dart_code) =
        generate_try_new_dart_helpers(&try_new_infos);
    try_new_wrappers.extend(extra_wrappers);
    let runtime_api_path: syn::Path = cqrs_module
        .as_ref()
        .map(|module| {
            let mut path = module.clone();
            path.segments.pop();
            path.segments.pop();
            path.segments.push(parse_quote!(runtime_api));
            path
        })
        .unwrap_or_else(|| parse_quote!(crate::runtime_api));

    let processing_error_type_path = processing_error.unwrap_or_else(|| {
        let mut path = runtime_api_path.clone();
        path.segments.push(parse_quote!(ProcessingError));
        path
    });

    let mut queries_for_bridge = Vec::new();
    let mut processing_error_sources: Vec<(PascalCaseIdent, syn::Path)> = Vec::new();
    let mut parsed_models = Vec::new();
    for parsed in all_parsed_types
        .iter()
        .filter(|parsed| parsed.domain_model_ident.is_some())
    {
        let domain_ident = parsed
            .domain_model_ident
            .clone()
            .expect("Domain Model exists");
        let domain_processing_error = get_enum_by_ident_keyword(&parsed.ast, "Error");
        let (commands, queries) = get_cqrs_functions(
            &domain_ident,
            &PascalCaseIdent::from(domain_processing_error.ident.clone()),
            &parsed.ast,
        )?;
        // What Dart is not offered, as `generate_uniffi_api` leaves it out of
        // the shell's `Event`: an internal command – only the core fires it:
        // `#[internal]`, `#[platform_event(…)]`, `#[job_run(…)]` – and a job's
        // check (`#[job_check]`), the runtime's question.
        let internals = internal_functions(&parsed.ast);
        check_internals_of(
            &domain_ident,
            commands.iter().map(Cqrs::signature),
            &internals,
        )?;
        let runtime_asks = marked_functions(&parsed.ast, "job_check");
        let offered = |functions: Vec<Cqrs>, left_out: &[String]| -> Vec<Cqrs> {
            functions
                .into_iter()
                .filter(|function| !left_out.contains(&function.signature().fn_ident.to_string()))
                .collect()
        };
        let commands = offered(commands, &internals);
        let queries = offered(queries, &runtime_asks);
        let model_base_path = cqrs_module
            .clone()
            .unwrap_or_else(|| parsed.base_path.clone());
        processing_error_sources.push((
            PascalCaseIdent::from(domain_processing_error.ident.clone()),
            model_base_path.clone(),
        ));
        queries_for_bridge.push((
            domain_ident.clone(),
            queries.clone(),
            model_base_path.clone(),
        ));
        parsed_models.push(ParsedModel {
            ident: domain_ident,
            fields: Vec::new(), // fields are not needed here
            cqrs_commands: commands.clone(),
            cqrs_queries: queries.clone(),
            domain_error: domain_processing_error.clone(),
            base_path: model_base_path.clone(),
        });
    }
    // The view functions: one bridge method each, calling the generated
    // `ViewsQuery` helper. Their view types are mirrored like any other type
    // — list the view files under `types:` too.
    let views_cqrs_module: syn::Path = cqrs_module
        .clone()
        .unwrap_or_else(|| parse_quote!(crate::shell_api::cqrs));
    let mut view_seed = TokenStream::new();
    if !view_files.is_empty() {
        let parsed_views = generate_core_api_macro::parsing::parse_views::parse_views(
            &read_rust_file_content(view_files)?,
            None,
        )?;
        view_seed = generate_view_seed(
            &parsed_views.views,
            &bridge_path,
            &views_cqrs_module,
            &runtime_api_path,
        )?;
        queries_for_bridge.push((
            PascalCaseIdent::from("Views"),
            parsed_views
                .views
                .into_iter()
                .map(generate_core_api_macro::generating::cqrs_data::Cqrs::CqrsQuery)
                .collect(),
            views_cqrs_module,
        ));
    }
    let capability_dependency_traits = collect_capability_dependency_traits(&parsed_models);
    let all_cqrs: Vec<CqrsApi> = parsed_models
        .iter()
        .map(|model| generate_cqrs_api(model, &parsed_models, &capability_dependency_traits, &[]))
        .collect();
    let mut needs_frb_result_sink = frb_result_dart_code.is_some();
    let processing_error_mirror = if !processing_error_sources.is_empty() {
        generate_processing_error_mirror(&processing_error_sources, &processing_error_type_path)
    } else {
        TokenStream::new()
    };

    let gen_code_per_file = all_parsed_types
        .iter()
        .map(|parsed| generate_mirrors(parsed, &try_new_wrappers))
        .collect::<Vec<_>>();

    // The shell's commands: the bridge's own enum under the core's name,
    // the offered commands only, converted into the core's. No mirror: FRB
    // checks a mirror against the real enum exhaustively, and the core's
    // holds the internal commands too.
    let generated_shell_commands: Vec<TokenStream> = all_cqrs
        .iter()
        .filter_map(|cqrs_api| {
            cqrs_api
                .commands_api
                .as_ref()
                .map(|command_api| (command_api, &cqrs_api.base_path))
        })
        .map(|(command_api, base_path)| {
            let mut command_enum = command_api.commands_enum.clone();
            command_enum.attrs.push(parse_quote!(#[frb_api(unignore)]));
            let enum_ident = &command_enum.ident;
            let arms = command_enum
                .variants
                .iter()
                .map(|variant| shell_command_arm(enum_ident, variant));
            quote! {
                #command_enum
                impl From<#enum_ident> for #base_path::#enum_ident {
                    fn from(command: #enum_ident) -> Self {
                        match command {
                            #(#arms),*
                        }
                    }
                }
            }
        })
        .collect();
    let generated_queries_mirrors: Vec<TokenStream> = all_cqrs
        .iter()
        .filter_map(|cqrs_api| {
            cqrs_api
                .queries_api
                .as_ref()
                .map(|query_api| (query_api, &cqrs_api.base_path))
        })
        .map(|(query_api, base_path)| {
            let mut query_enum = query_api.queries_enum.clone();
            let enum_ident = query_enum.ident;
            query_enum
                .attrs
                .push(parse_quote!(#[frb_api(mirror(#base_path::#enum_ident), unignore)]));
            query_enum.ident = format_ident!("{}Mirror", enum_ident);
            quote! {
                pub use #base_path::#enum_ident;
                #query_enum
            }
        })
        .collect();

    let query_bridge_trait = generate_query_bridge_trait(&runtime_api_path);

    let events_mirror = generate_events_mirror(
        all_cqrs
            .iter()
            .filter_map(|cqrs_api| {
                cqrs_api.commands_api.as_ref().map(|command_api| {
                    (
                        PascalCaseIdent::from(command_api.commands_enum.ident.clone()),
                        cqrs_api.base_path.clone(),
                        command_api.commands_enum.clone(),
                    )
                })
            })
            .collect(),
        &runtime_api_path,
    );

    let bridge_path_for_helpers = bridge_path.clone();
    let default_query_bridge = TokenStream::new();
    let generated_query_bridge_impl =
        generate_query_bridge_impl(&bridge_path, &queries_for_bridge, &runtime_api_path);

    if let Some(query_helpers) =
        generate_query_dart_helpers(&queries_for_bridge, &bridge_path_for_helpers)
    {
        let base = frb_result_dart_code
            .take()
            .unwrap_or_else(|| FRB_RESULT_DART_CODE_PREFIX.to_string());
        frb_result_dart_code = Some(format!("{base}\n{query_helpers}"));
        needs_frb_result_sink = true;
    }

    if needs_frb_result_sink {
        frb_result_dart_code
            .get_or_insert_with(|| FRB_RESULT_DART_CODE_PREFIX.to_string())
            .push_str(FRB_RESULT_DART_CODE_SUFFIX);
    }

    let frb_result_helpers = frb_result_dart_code.as_ref().map(|code| {
        quote! {
            #[frb_api(unignore, dart_code = #code)]
            pub struct FrbResultShim(pub i32);
        }
    });

    Ok(quote! {
        use flutter_rust_bridge::frb as frb_api;
        #(#gen_code_per_file)*
        #(#external_fn_markers)*
        #try_new_helpers
        #events_mirror
        #(#generated_shell_commands)*
        #(#generated_queries_mirrors)*
        #query_bridge_trait
        #default_query_bridge
        #generated_query_bridge_impl
        #view_seed
        #frb_result_helpers
        #processing_error_mirror
    })
}

/// The arm converting a shell command's `variant` into the core's.
fn shell_command_arm(enum_ident: &syn::Ident, variant: &syn::Variant) -> TokenStream {
    let variant_ident = &variant.ident;
    match &variant.fields {
        syn::Fields::Unit => quote!(#enum_ident::#variant_ident => Self::#variant_ident),
        syn::Fields::Unnamed(fields) => {
            let idents: Vec<syn::Ident> = (0..fields.unnamed.len())
                .map(|index| format_ident!("field{index}"))
                .collect();
            quote!(#enum_ident::#variant_ident(#(#idents),*) => Self::#variant_ident(#(#idents),*))
        }
        syn::Fields::Named(fields) => {
            let idents: Vec<&syn::Ident> = fields
                .named
                .iter()
                .filter_map(|field| field.ident.as_ref())
                .collect();
            quote!(#enum_ident::#variant_ident { #(#idents),* } => Self::#variant_ident { #(#idents),* })
        }
    }
}

fn collect_capability_dependency_traits(parsed_models: &[ParsedModel]) -> Vec<PascalCaseIdent> {
    let mut trait_names: BTreeSet<String> = BTreeSet::new();
    for model in parsed_models {
        for cqrs in model.cqrs_commands.iter().chain(&model.cqrs_queries) {
            for arg in &cqrs.signature().input {
                collect_capability_traits_from_type(&arg.tipe, &mut trait_names);
            }
        }
    }
    trait_names.into_iter().map(PascalCaseIdent::from).collect()
}

fn collect_capability_traits_from_type(ty: &Type, trait_names: &mut BTreeSet<String>) {
    match ty {
        Type::Reference(reference) => {
            collect_capability_traits_from_ref_element(reference.elem.as_ref(), trait_names)
        }
        Type::Paren(paren) => collect_capability_traits_from_type(&paren.elem, trait_names),
        Type::Group(group) => collect_capability_traits_from_type(&group.elem, trait_names),
        _ => {}
    }
}

fn collect_capability_traits_from_ref_element(ty: &Type, trait_names: &mut BTreeSet<String>) {
    match ty {
        Type::ImplTrait(impl_trait) => {
            for bound in &impl_trait.bounds {
                collect_trait_bound_ident(bound, trait_names);
            }
        }
        Type::TraitObject(trait_object) => {
            for bound in &trait_object.bounds {
                collect_trait_bound_ident(bound, trait_names);
            }
        }
        Type::Paren(paren) => collect_capability_traits_from_ref_element(&paren.elem, trait_names),
        Type::Group(group) => collect_capability_traits_from_ref_element(&group.elem, trait_names),
        _ => {}
    }
}

fn collect_trait_bound_ident(bound: &TypeParamBound, trait_names: &mut BTreeSet<String>) {
    if let TypeParamBound::Trait(trait_bound) = bound
        && let Some(last_segment) = trait_bound.path.segments.last()
    {
        trait_names.insert(last_segment.ident.to_string());
    }
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;
    use quote::quote;
    use syn::{ItemEnum, parse_quote};

    use super::*;

    fn snapshot_path(file_name: &str) -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("tests")
            .join("expected_frb")
            .join(file_name)
    }

    fn write_snapshot(path: &std::path::Path, content: &str) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create snapshot directory");
        }
        std::fs::write(path, content).expect("write snapshot file");
    }

    fn compare_or_record_snapshot(path: &std::path::Path, actual: &str) {
        if path.exists() {
            let expected_file =
                syn::parse_file(&std::fs::read_to_string(path).expect("read snapshot"))
                    .expect("expected snapshot should parse");
            let expected = prettyplease::unparse(&expected_file);
            if expected != actual {
                write_snapshot(path, actual);
                assert_eq!(expected, actual);
            }
        } else {
            write_snapshot(path, actual);
        }
    }

    fn run_generate_frb_api(input: proc_macro2::TokenStream) -> proc_macro2::TokenStream {
        generate_frb_api_impl(input, parse_quote!(GeneratedQueryBridge))
            .expect("generate_frb_api failed")
    }

    // Scenario: a command, a query and a view are named as Rust's keywords,
    // and so are parameters of the query and the view; a query and a parameter
    // are spelled raw that need not be. The bridge's functions hold the names
    // without the `r#`, its Rust the raw ones; Dart names a parameter as FRB
    // does – `in` is its keyword too, `type` is none, `from` was none of
    // Rust's.
    #[test]
    fn a_call_named_as_a_keyword_is_dart_s() {
        let generated = run_generate_frb_api(quote!(
            types: ["../tests/raw_shelf_file/mod.rs"],
            views: ["../tests/raw_shelf_file/mod.rs"],
        ));
        let generated =
            prettyplease::unparse(&syn::parse2(generated).expect("the generated API parses"));
        let compact: String = generated.split_whitespace().collect();
        for line in [
            "pubfnshelf_model_move(field0:i32,field1:i32)->Events",
            "pubasyncfnshelf_model__match(&self,r#in:i32,)",
            "ShelfModelQuery::r#match(executor,r#in)",
            "pubasyncfnshelf_model__count(&self,from:i32,)",
            "pubasyncfnviews__while(&self,r#where:i32,)",
            "pubr#while:Vec<Loan>",
            "shelfModelMatchResult({requiredintin_})",
            "shelfModelMatch(in_:in_)",
            "shelfModelCountResult({requiredintfrom})",
            "shelfModelCount(from:from)",
            "viewsWhileResult({requiredintwhere})",
            "viewsWhile(where:where)",
        ] {
            assert!(compact.contains(line), "no `{line}` in:\n{generated}");
        }
        assert!(!compact.contains("Yield"), "{generated}");
    }

    // Scenario: a model with a job – a shell command, the job's check,
    // the run's command and one recording a call's result. Dart is
    // offered the shell command and the plain query only: the internal
    // commands are neither variants of the mirrored command enum nor
    // helpers of `Events`, the check is no query; the error mirror
    // knows a step fired outside its run, and a run without end.
    #[test]
    fn dart_is_not_offered_internal_commands_nor_a_jobs_check() {
        let generated =
            run_generate_frb_api(quote!(types: ["../tests/job_model_file/mod.rs"])).to_string();
        assert!(generated.contains("job_model_set_title"), "{generated}");
        assert!(generated.contains("TitleLength"), "{generated}");
        for left_out in [
            "RunTitle",
            "TitleWritten",
            "job_model_run_title",
            "job_model_title_written",
            "TitleDue",
            "title_due",
        ] {
            assert!(!generated.contains(left_out), "{left_out} is offered");
        }
        for variant in [
            "ProcessingError :: OutsideJobRun",
            "ProcessingError :: RunWithoutEnd { job , steps }",
        ] {
            assert!(generated.contains(variant), "{variant}: {generated}");
        }
    }

    // Scenario: a model's command takes a capability's answer – a `Result`
    // among its arguments – and is not marked `#[internal]`. Dart would be
    // offered it, and has no answer to give: the generator refuses, in the
    // words `generate_uniffi_api` refuses it with. The same model with the
    // mark is generated, the command not offered.
    #[test]
    fn a_command_taking_a_capabilitys_answer_must_be_internal() {
        let refused = generate_frb_api_impl(
            quote!(types: ["../tests/unmarked_settle_model_file/mod.rs"]),
            parse_quote!(GeneratedQueryBridge),
        )
        .expect_err("the unmarked settle command is refused")
        .to_string();
        assert_eq!(
            refused,
            "`SettleModel::title_written` takes a capability's answer (a `Result`): mark it `#[internal]`, only the core fires it"
        );
        let marked =
            run_generate_frb_api(quote!(types: ["../tests/job_model_file/mod.rs"])).to_string();
        assert!(!marked.contains("TitleWritten"), "{marked}");
    }

    // Scenario: a model with internal commands. FRB checks a mirror against
    // the real enum exhaustively, so the shell's command enum is no mirror
    // of the core's (which holds the internal commands too) but the bridge's
    // own, under the core's name – Dart sees the same type –, with the
    // offered commands only, each converted into the core's. `Events` holds
    // it and converts through it; the core's enum is not re-exported.
    #[test]
    fn the_shells_command_enum_is_the_bridges_own_with_the_offered_commands() {
        let generated = without_trailing_commas(
            &run_generate_frb_api(quote!(types: ["../tests/job_model_file/mod.rs"])).to_string(),
        );
        for expected in [
            quote!(
                #[frb_api(unignore)]
                pub enum JobModelCommand {
                    SetTitle(String),
                }
            ),
            quote!(
                impl From<JobModelCommand> for crate::job_model_file::JobModelCommand {
                    fn from(command: JobModelCommand) -> Self {
                        match command {
                            JobModelCommand::SetTitle(field0) => Self::SetTitle(field0),
                        }
                    }
                }
            ),
            quote!(
                Events::JobModelCommand(inner) =>
                    crate::job_model_file::JobModelCommand::from(inner).into()
            ),
        ] {
            let expected = without_trailing_commas(&expected.to_string());
            assert!(
                generated.contains(&expected),
                "{expected}\n\ngenerated: {generated}"
            );
        }
        for left_out in [
            quote!(
                pub use crate::job_model_file::JobModelCommand;
            ),
            quote!(JobModelCommandMirror),
            quote!(mirror(crate::runtime_api::Events)),
        ] {
            let left_out = left_out.to_string();
            assert!(
                !generated.contains(&left_out),
                "{left_out}\n\ngenerated: {generated}"
            );
        }
    }

    // Scenario: an app names an Amboss contract in `types:` by its module
    // path. There is no file of it in the app; the generator carries the
    // source and mirrors its types for Dart, at their Amboss paths – the
    // error, and what a staged read hands a settle command.
    #[test]
    fn an_amboss_contract_is_mirrored_from_its_module_path() {
        let generated = run_generate_frb_api(quote!(
            types: ["../tests/good_source_file/mod.rs", amboss_capabilities::download_staging]
        ))
        .to_string();
        assert!(
            generated.contains("DownloadStagingError"),
            "generated: {generated}"
        );
        for mirrored in [
            quote!(amboss_capabilities::download_staging::DownloadStagingError),
            quote!(amboss_capabilities::download_staging::StagedBytes),
            quote!(amboss_capabilities::download_staging::UnwrittenBlock),
            quote!(pub sha256: [u8; 32]),
        ] {
            let mirrored = mirrored.to_string();
            assert!(
                generated.contains(&mirrored),
                "{mirrored}\n\ngenerated: {generated}"
            );
        }
    }

    // Scenario: a view file is listed under `views:` (and under `types:`
    // for its view struct). The view over two models and a clock gets a
    // bridge method that takes the clock only — the models are injected —
    // and a Dart helper of the same name.
    #[test]
    fn a_view_gets_a_bridge_method_and_a_dart_helper() {
        let generated = run_generate_frb_api(quote!(
            types: [
                "../tests/good_source_file/mod.rs",
                "../tests/second_model_file/mod.rs",
                "../tests/views_file/mod.rs",
            ],
            views: ["../tests/views_file/mod.rs"],
        ))
        .to_string();
        let bridge_method = quote!(pub async fn views__item_counts(&self, now_ms: i64)).to_string();
        assert!(generated.contains(&bridge_method), "generated: {generated}");
        let helper_call = quote!(ViewsQuery::item_counts(executor, now_ms)).to_string();
        assert!(generated.contains(&helper_call), "generated: {generated}");
        assert!(
            generated.contains("viewsItemCountsResult"),
            "generated: {generated}"
        );
        assert!(generated.contains("ItemCounts"), "generated: {generated}");
    }

    /// A token string without the commas before a closing `}` or `)`: how a
    /// written-out expectation and the generated code compare, whether
    /// rustfmt put a trailing comma into the test or the generator left it
    /// out.
    fn without_trailing_commas(tokens: &str) -> String {
        tokens
            .replace(" , }", " }")
            .replace(" ,)", ")")
            .replace(" , )", " )")
    }

    // Scenario: two views are listed under `views:`; one takes the shell's
    // clock, one only reads a model. The shell shows both first: the seed
    // holds a field for each, `view_seed` asks for the clock once and hands
    // it to the view that takes it, reads through the bridge's
    // `process_query`, and `ViewKind` is mirrored for the stale notices. It
    // is Rust-only: the runtime's init hands the seed to Dart.
    #[test]
    fn the_views_are_seeded_by_one_reading_that_asks_for_their_arguments_once() {
        let generated = run_generate_frb_api(quote!(
            types: [
                "../tests/good_source_file/mod.rs",
                "../tests/second_model_file/mod.rs",
                "../tests/views_file/mod.rs",
            ],
            views: ["../tests/views_file/mod.rs"],
        ))
        .to_string();
        let generated = without_trailing_commas(&generated);
        for expected in [
            quote!(
                pub struct ViewSeed {
                    pub item_counts: ItemCounts,
                    pub second_texts: Vec<String>,
                }
            ),
            quote!(# [frb_api (ignore)] # [allow (clippy :: clone_on_copy)] pub fn view_seed (& self , now_ms : i64) -> Result < ViewSeed , crate :: runtime_api :: ProcessingError >),
            quote!(ViewsQuery::item_counts(executor, now_ms.clone())),
            quote!(ViewsQuery::second_texts(executor)),
            quote!(model : "Views" , query : "view_seed"),
            quote!(pub use crate :: runtime_api :: ViewKind),
            quote!(
                #[frb_api(mirror(ViewKind), unignore)]
                pub enum ViewKindMirror {
                    ItemCounts,
                    SecondTexts,
                }
            ),
        ] {
            let expected = without_trailing_commas(&expected.to_string());
            assert!(
                generated.contains(&expected),
                "{expected}\n\ngenerated: {generated}"
            );
        }
    }

    // Scenario: a view takes the clock capability beside a model and a value
    // of the shell's. The capability is bound from the runtime: the bridge
    // method, the Dart helper, the seed and the query helper call take the
    // shell's value only.
    #[test]
    fn a_views_capability_is_no_argument_of_the_shell() {
        let generated = run_generate_frb_api(quote!(
            types: ["../tests/good_source_file/mod.rs"],
            views: ["../tests/views_capability_file/mod.rs"],
        ))
        .to_string();
        let generated = without_trailing_commas(&generated);
        for expected in [
            quote!(pub async fn views__day_label(&self, scope: u8)),
            quote!(ViewsQuery::day_label(executor, scope)),
            quote!(pub fn view_seed(&self, scope: u8)),
            quote!(day_label: crate::shell_api::cqrs::ViewsQuery::day_label(executor, scope.clone())?),
        ] {
            let expected = without_trailing_commas(&expected.to_string());
            assert!(
                generated.contains(&expected),
                "{expected}\n\ngenerated: {generated}"
            );
        }
        assert!(!generated.contains("clock"), "generated: {generated}");
    }

    // Scenario: a model's commands and query borrow the fields they need,
    // its own and another model's, and so do two views. Dart is offered
    // what the shell hands in only – the key, the label –, never a field:
    // the mirrored command's variant, the query's and the views' helpers
    // take those alone.
    #[test]
    fn a_field_parameter_is_no_argument_of_the_shell() {
        let generated = run_generate_frb_api(quote!(
            types: [
                "../tests/field_shelf_file/mod.rs",
                "../tests/field_tally_file/mod.rs",
                "../tests/field_views_file/mod.rs",
            ],
            views: ["../tests/field_views_file/mod.rs"],
        ));
        let actual = prettyplease::unparse(
            &syn::parse2::<syn::File>(generated.clone()).expect("generated code parses"),
        );
        compare_or_record_snapshot(&snapshot_path("field_params.rs"), &actual);
        let compact: String = generated.to_string().split_whitespace().collect();
        for expected in [
            "pubenumTallyModelCommand{Count(i32),Forget(i32),Ping(i32),Prime,Reset,Shelve(i32)}",
            "pubfntally_model_prime()->Events",
            "pubasyncfntally_model__counted(&self,key:i32)",
            "pubenumTallyModelQueryMirror{Counted(i32)}",
            "pubasyncfnviews__tallied(&self,)",
            "pubasyncfnviews__primed(&self,label:String)",
        ] {
            assert!(
                compact.contains(expected),
                "{expected}\n\ngenerated: {compact}"
            );
        }
    }

    // Scenario: no `views:` — no seed and no `ViewKind` mirror.
    #[test]
    fn without_views_there_is_no_seed() {
        let generated =
            run_generate_frb_api(quote!(types: ["../tests/good_source_file/mod.rs"])).to_string();
        assert!(!generated.contains("ViewSeed"), "generated: {generated}");
        assert!(
            !generated.contains("ViewKindMirror"),
            "generated: {generated}"
        );
    }

    #[test]
    fn parse_umbrella_event_enum_ident() {
        let umbrella_event_enum: ItemEnum = parse_quote! {
            pub enum AppEvent{
                SomeOtherVariant,
            }
        };

        assert_eq!(
            "AppEvent".to_string(),
            umbrella_event_enum.ident.to_string()
        );
    }
    #[test]
    fn generate_all_from_one_good_file_test() {
        let expected_file =
            syn::parse_file(include_str!("../../tests/expected_frb/frb_one_file.rs"))
                .expect("expected one-file snapshot should parse");
        let expected = prettyplease::unparse(&expected_file);

        let result = run_generate_frb_api(quote!(types: ["../tests/good_source_file/mod.rs"]));
        let actual_file: syn::File =
            syn::parse2(result).expect("generated one-file API should parse");
        let actual = prettyplease::unparse(&actual_file);
        let snapshot_path = snapshot_path("one_file.rs");
        write_snapshot(&snapshot_path, &actual);
        assert_eq!(expected, actual);
    }

    #[test]
    fn generate_all_from_two_files_test() {
        let expected_file =
            syn::parse_file(include_str!("../../tests/expected_frb/frb_two_files.rs"))
                .expect("expected two-files snapshot should parse");
        let expected = prettyplease::unparse(&expected_file);

        let result = run_generate_frb_api(
            quote!(types: ["../tests/good_source_file/mod.rs", "../tests/second_model_file/mod.rs"]),
        );
        let actual_file: syn::File =
            syn::parse2(result).expect("generated two-files API should parse");
        let actual = prettyplease::unparse(&actual_file);
        let snapshot_path = snapshot_path("two_files.rs");
        write_snapshot(&snapshot_path, &actual);
        assert_eq!(expected, actual);
    }

    #[test]
    fn generate_all_from_three_files_test() {
        let expected_file =
            syn::parse_file(include_str!("../../tests/expected_frb/three_files.rs"))
                .expect("expected three-files snapshot should parse");
        let expected = prettyplease::unparse(&expected_file);

        let result = run_generate_frb_api(quote!(types: [
            "../tests/good_source_file/mod.rs",
            "../tests/second_model_file/mod.rs",
            "../tests/third_model_file/mod.rs"
        ]));
        let actual_file: syn::File =
            syn::parse2(result).expect("generated three-files API should parse");
        let actual = prettyplease::unparse(&actual_file);
        let snapshot_path = snapshot_path("three_files.rs");
        write_snapshot(&snapshot_path, &actual);
        assert_eq!(expected, actual);
    }

    #[test]
    fn generate_frb_api_parses() {
        let result = run_generate_frb_api(quote!(
            types: [
                "../tests/good_source_file/mod.rs",
                "../tests/second_model_file/mod.rs",
                "../tests/third_model_file/mod.rs"
            ]
        ));

        let result_clone = result.clone();
        syn::parse2::<syn::File>(result).unwrap_or_else(|err| {
            println!("{}", result_clone);
            panic!("generated frb api should parse: {err}");
        });
    }

    #[test]
    fn generate_frb_api_with_cqrs_override_path() {
        let result = run_generate_frb_api(quote!(
            cqrs_module: "app_wiring::api::cqrs",
            types: ["../tests/good_source_file/mod.rs": crate::domain::my_good_domain_model],
        ));

        let actual = prettyplease::unparse(
            &syn::parse2::<syn::File>(result).expect("generated API should parse"),
        );
        assert!(
            actual.contains(
                "impl From<MyGoodDomainModelCommand> for app_wiring::api::cqrs::MyGoodDomainModelCommand {"
            ),
            "expected the shell's commands to convert into the custom cqrs module's:\n{actual}"
        );
        assert!(
            actual.contains(
                "#[frb_api(mirror(app_wiring::api::cqrs::MyGoodDomainModelQuery), unignore)]"
            ),
            "expected query mirror to reference custom cqrs module:\n{actual}"
        );
    }

    #[test]
    fn generate_frb_api_with_domain_override_path() {
        let result = run_generate_frb_api(quote!(
            types: ["../tests/good_source_file/mod.rs": crate::alt_domain],
        ));

        let actual = prettyplease::unparse(
            &syn::parse2::<syn::File>(result).expect("generated API should parse"),
        );
        assert!(
            actual.contains("pub use crate::alt_domain::DomainItem;"),
            "expected domain mirror re-export to use override base path:\n{actual}"
        );
    }

    #[test]
    fn module_path_to_file_location_for_external_crate() {
        let path: syn::Path = parse_quote!(app_core::domain::todo_model);
        assert_eq!(
            module_path_to_file_location(&path),
            "app_core/src/domain/todo_model.rs"
        );
    }

    #[test]
    fn module_path_to_file_location_for_crate_root() {
        let path: syn::Path = parse_quote!(crate::domain::todo_model);
        assert_eq!(
            module_path_to_file_location(&path),
            "src/domain/todo_model.rs"
        );
    }

    #[test]
    fn generate_frb_all_from_one_good_file_test() {
        let result = run_generate_frb_api(quote!(types: ["../tests/good_source_file/mod.rs"]));
        let actual_file: syn::File =
            syn::parse2(result).expect("generated FRB one-file API should parse");
        let actual = prettyplease::unparse(&actual_file);
        compare_or_record_snapshot(&snapshot_path("frb_one_file.rs"), &actual);
    }

    #[test]
    fn generate_frb_all_from_two_files_test() {
        let result = run_generate_frb_api(
            quote!(types: ["../tests/good_source_file/mod.rs", "../tests/second_model_file/mod.rs"]),
        );
        let actual_file: syn::File =
            syn::parse2(result).expect("generated FRB two-files API should parse");
        let actual = prettyplease::unparse(&actual_file);
        compare_or_record_snapshot(&snapshot_path("frb_two_files.rs"), &actual);
    }

    #[test]
    fn generate_frb_all_from_three_files_with_effects_test() {
        let result = run_generate_frb_api(quote!(
            types: [
                "../tests/good_source_file/mod.rs",
                "../tests/second_model_file/mod.rs",
                "../tests/third_model_file/mod.rs"
            ],
        ));
        let actual_file: syn::File =
            syn::parse2(result).expect("generated FRB three-files-with-effects API should parse");
        let actual = prettyplease::unparse(&actual_file);
        compare_or_record_snapshot(&snapshot_path("frb_three_files_with_effects.rs"), &actual);
    }
    /*
        #[test]
        fn re_exports_additional_types() {
            let parsed_models = vec![ParsedStructs {
                ident: PascalCaseIdent::from("TodoModel"),
                fields: Vec::new(),
                cqrs_commands: Vec::new(),
                cqrs_queries: Vec::new(),
                domain_error: parse_quote!(
                    pub enum TodoModelProcessingError {}
                ),
                base_path: parse_quote!(app_core::domain::todo_model),
            }];
            let domain_root_path = domain_root_from_path(&parsed_models[0].base_path);

            let tokens = generate_shell_api_re_exports(
                &[],
                &parsed_models,
                &[SnakeCaseIdent::from("media_item")],
                &[],
                &domain_root_path,
            );

            let file: syn::File =
                syn::parse2(tokens).expect("generated shell_api re-exports should parse");
            let output = prettyplease::unparse(&file);

            assert!(
                output.contains("pub use app_core::domain::media_item::*;"),
                "generated output missing app_core domain re-export:\n{output}"
            );
            assert!(
                output.contains("pub use app_core::domain::todo_model::*;"),
                "generated output missing primary domain re-export with app_core root:\n{output}"
            );
        }
    */
    #[test]
    #[should_panic(expected = "generate_frb_api attribute requires types: [...]")]
    fn test_generate_frb_api_impl_no_model_struct() {
        let _ = generate_frb_api_impl(quote! {}, parse_quote!(GeneratedQueryBridge)).unwrap();
    }
    #[test]
    fn generate_all_from_three_files_with_effects_test() {
        let expected_file = syn::parse_file(include_str!(
            "../../tests/expected_frb/frb_three_files_with_effects.rs"
        ))
        .expect("expected three-files-with-effects snapshot should parse");
        let expected = prettyplease::unparse(&expected_file);
        let result = run_generate_frb_api(quote!(types: [
            "../tests/good_source_file/mod.rs",
            "../tests/second_model_file/mod.rs",
            "../tests/third_model_file/mod.rs"
        ]));
        let actual_file: syn::File =
            syn::parse2(result).expect("generated three-files-with-effects API should parse");
        let actual = prettyplease::unparse(&actual_file);
        let snapshot_path = snapshot_path("three_files_with_effects.rs");
        write_snapshot(&snapshot_path, &actual);
        assert_eq!(expected, actual);
    }

    /// The words flutter_rust_bridge's code generator reads in an `#[frb(…)]`
    /// attribute: `mod frb_keyword` of `flutter_rust_bridge_codegen` 2.13.0
    /// (`src/library/codegen/parser/mir/parser/attribute.rs`) – the version
    /// `generator/Cargo.toml` pins. The generator panics on any other word,
    /// and only there: `#[frb]` itself hands its arguments on unread, so a
    /// wrong word compiles and the snapshots record it.
    const FRB_KEYWORDS: [&str; 36] = [
        "dart_collection_deep_equality",
        "mirror",
        "non_final",
        "sync",
        "dart_async",
        "stream_dart_await",
        "getter",
        "setter",
        "init",
        "ignore",
        "ignore_all",
        "init_dart_code",
        "unignore",
        "opaque",
        "non_opaque",
        "non_hash",
        "non_eq",
        "positional",
        "proxy",
        "json_serializable",
        "external",
        "type_64bit_int",
        "generate_implementor_enum",
        "rust_opaque_codec_moi",
        "serialize",
        "semi_serialize",
        "dart_metadata",
        "import",
        "default",
        "dart_code",
        "name",
        "rust2dart",
        "dart2rust",
        "dart_type",
        "ui_state",
        "ui_mutation",
    ];

    /// The first word of each argument of every `#[frb(…)]`,
    /// `#[frb_api(…)]` and `#[flutter_rust_bridge::frb(…)]` in `tokens`,
    /// at any depth.
    fn frb_attribute_words(tokens: proc_macro2::TokenStream) -> Vec<String> {
        use proc_macro2::{Delimiter, TokenTree};
        let trees: Vec<TokenTree> = tokens.into_iter().collect();
        let mut words = Vec::new();
        for (at, tree) in trees.iter().enumerate() {
            let TokenTree::Group(group) = tree else {
                continue;
            };
            let is_attribute = group.delimiter() == Delimiter::Bracket
                && at.checked_sub(1).and_then(|before| trees.get(before)).is_some_and(
                    |before| matches!(before, TokenTree::Punct(punct) if punct.as_char() == '#'),
                );
            let inner: Vec<TokenTree> = group.stream().into_iter().collect();
            let arguments = inner.split_last().and_then(|(last, path)| match last {
                TokenTree::Group(arguments)
                    if is_attribute
                        && arguments.delimiter() == Delimiter::Parenthesis
                        && path.last().is_some_and(|name| {
                            matches!(name, TokenTree::Ident(ident) if ident == "frb" || ident == "frb_api")
                        }) =>
                {
                    Some(arguments.stream())
                }
                _ => None,
            });
            match arguments {
                Some(arguments) => {
                    let mut starts_an_argument = true;
                    for argument in arguments {
                        match argument {
                            TokenTree::Ident(word) if starts_an_argument => {
                                words.push(word.to_string());
                                starts_an_argument = false;
                            }
                            TokenTree::Punct(punct) if punct.as_char() == ',' => {
                                starts_an_argument = true;
                            }
                            _ => starts_an_argument = false,
                        }
                    }
                }
                None => words.extend(frb_attribute_words(group.stream())),
            }
        }
        words
    }

    // Scenario: the FRB API of every fixture – models with commands,
    // queries, constructors, effects and a job. Every word in an
    // `#[frb(…)]` attribute it holds is one flutter_rust_bridge's code
    // generator knows, and the synchronous helpers are marked with FRB's
    // own `sync` – a rename of Amboss's words must not reach FRB's.
    #[test]
    fn every_frb_attribute_word_is_one_flutter_rust_bridge_knows() {
        let generated = [
            run_generate_frb_api(quote!(types: ["../tests/good_source_file/mod.rs"])),
            run_generate_frb_api(quote!(
                types: [
                    "../tests/good_source_file/mod.rs",
                    "../tests/second_model_file/mod.rs",
                    "../tests/third_model_file/mod.rs"
                ],
            )),
            run_generate_frb_api(quote!(types: ["../tests/job_model_file/mod.rs"])),
        ];
        let words: Vec<String> = generated
            .into_iter()
            .flat_map(frb_attribute_words)
            .collect();
        let unknown: Vec<&String> = words
            .iter()
            .filter(|word| !FRB_KEYWORDS.contains(&word.as_str()))
            .collect();
        assert!(
            unknown.is_empty(),
            "flutter_rust_bridge_codegen knows no {unknown:?}"
        );
        for expected in ["sync", "external", "mirror", "unignore"] {
            assert!(
                words.iter().any(|word| word == expected),
                "the fixtures' API holds `{expected}`: {words:?}"
            );
        }
    }

    // Scenario: the reader of the test above, on attributes as the
    // generator writes them – a path, nested items, an argument with a
    // value – and on one that is not FRB's.
    #[test]
    fn the_frb_attribute_words_are_read_at_any_depth() {
        let words = frb_attribute_words(quote! {
            #[frb_api(mirror(Shelf), unignore)]
            pub struct ShelfMirror;
            impl Shelf {
                #[flutter_rust_bridge::frb(external, sync)]
                pub fn try_new() {}
                #[frb(dart_code = "x")]
                #[derive(Clone)]
                #[serde(sync)]
                pub fn other() {}
            }
        });
        assert_eq!(
            words,
            ["mirror", "unignore", "external", "sync", "dart_code"]
        );
    }
}
