use crate::generating::cqrs_data::{Cqrs, CqrsSig};
use crate::generating::generate_amboss_core_impls::generate_amboss_core_impls;
use crate::generating::generate_app_state::generate_app_state;
use crate::generating::generate_cqrs_api::{
    CalledFrom, CapabilityArgumentDependency, CapabilityKinds, CommandLockSource, CqrsApi, JOB_RUN,
    LockAccess, capability_argument_refusal, collect_command_lock_targets,
    detect_capability_dependency_type, generate_cqrs_api_for_all_models,
};
use crate::generating::generate_effects_enum::generate_effects_enum;
use crate::generating::generate_errors_enum::generate_wrapping_error_enum;
use crate::generating::generate_event_outcome::{
    generate_event_outcome_items, generate_model_kind, generate_updated_models_flag,
    generate_updated_models_flag_impl,
};
use crate::generating::generate_use_statement::generate_use_statement_for_idents;
use crate::generating::generate_views::{
    ViewCapabilities, generate_no_view_kind, generate_views_api,
};
use crate::generating::generate_wrapping_enum::{
    WrappingEnum, generate_boxing_enum_trait_impl, generate_wrapping_enum,
    generate_wrapping_enum_trait_impl,
};
use crate::generating::traits::cqrs_traits::{
    get_domain_model_trait, get_event_trait, get_field_key, get_query_trait,
};
use crate::generating::traits::generate_app_capabilities_trait::generate_app_capabilities_trait_impls;
use crate::parsing::app_id::{WorkspaceAppId, read_app_id};
use crate::parsing::basic_parsing::{ParsedDomain, ParsedModel, parse_domain, parse_models};
use crate::parsing::bundled_contracts::read_effect_files;
use crate::parsing::check_if_enum_derives::check_if_enum_derives_attributes;
use crate::parsing::parse_effects::{ParsedEffect, parse_effects};
use crate::parsing::parse_macro_args::GenerateCoreApiArgs;
use crate::parsing::parse_views::{ParsedViews, parse_views_of};
use generate_sql_schema_macro::{
    TypeRegistry, generate_sql_schema_impls, has_persisted_field, holds_files,
};
use parse_rust_file_macro::parsing::extract_type::{PascalCaseIdent, SnakeCaseIdent};
use parse_rust_file_macro::parsing::get_struct_by_trait::get_struct_by_trait;
use parse_rust_file_macro::parsing::get_use_statements::get_use_statements;
use parse_rust_file_macro::parsing::read_rust_files::ParsedFile;
use parse_rust_file_macro::parsing::scan_crate::{
    ScannedFile, model_struct, read_crate, read_entries,
};
use proc_macro2::{Span, TokenStream};
use quote::{ToTokens, format_ident, quote};
use std::collections::{BTreeMap, BTreeSet};
use syn::punctuated::Punctuated;
use syn::{
    Error, GenericArgument, Ident, ItemEnum, ItemTrait, ItemUse, Path, PathArguments, Type,
    TypeParamBound, UseTree, Visibility, parse_quote,
};
use syn::{Result, parse2};

pub fn generate_core_api_impl(item: TokenStream, args: TokenStream) -> Result<TokenStream> {
    log::info!("-------- Generating API --------");

    // check if it is an enum containing the word "Api"
    // not parsing with syn::parse, to save time. Returning the unchanged input anyways, would need to clone() otherwise
    if !(item.to_string().contains("enum") && item.to_string().contains("Api")) {
        panic!("generate_core_api is declared on an `enum …Api`");
    }
    let mut umbrella_enum = parse2::<ItemEnum>(item)?;
    check_if_enum_derives_attributes(&umbrella_enum, &["Debug", "Serialize", "Deserialize"])?;

    let macro_args = syn::parse2::<GenerateCoreApiArgs>(args)?;

    let crate_dir = std::env::var("CARGO_MANIFEST_DIR").map_err(|_| {
        syn::Error::new(
            Span::call_site(),
            "generate_core_api: CARGO_MANIFEST_DIR is not set",
        )
    })?;
    let app_id_items = read_app_id(std::path::Path::new(&crate_dir))
        .map(|app_id| generate_app_id(&app_id))
        .map_err(|message| syn::Error::new(Span::call_site(), message))?;

    let GenerateCoreApiArgs {
        scan,
        effect_file_locations,
        order_groups,
        jobs,
    } = macro_args;

    let ScannedApp {
        files: scanned_files,
        domains: parsed_domains,
        contracts: contract_files,
    } = scan_app(std::path::Path::new(&crate_dir), scan)?;
    let parsed_models: Vec<ParsedModel> = parse_models(&parsed_domains)?;
    let follows = crate::generating::generate_follows::follows(&parsed_domains, &parsed_models)?;
    let follow_up_types = crate::generating::generate_follows::generate_follow_up_types(&follows);
    let mut parsed_domain_idents: Vec<&PascalCaseIdent> =
        parsed_models.iter().map(|model| &model.ident).collect();

    let (generated_effect_enum, effect_use_statements, parsed_effects): (
        ItemEnum,
        Vec<ItemUse>,
        Vec<ParsedEffect>,
    ) = if effect_file_locations.is_empty() {
        let empty: Vec<ParsedEffect> = Vec::new();
        (generate_effects_enum(empty.as_slice()), Vec::new(), empty)
    } else {
        let parsed_effect_files = read_effect_files(effect_file_locations)?;
        let effect_use_statements = parsed_effect_files
            .iter()
            .map(|parsed_file| {
                let base_path = &parsed_file.base_path;
                parse_quote!(use #base_path::*;)
            })
            .collect::<Vec<ItemUse>>();
        let parsed_effects = parse_effects(&parsed_effect_files)?;
        (
            generate_effects_enum(&parsed_effects),
            effect_use_statements,
            parsed_effects,
        )
    };
    validate_owned_parameter_types(&parsed_models, &parsed_effects)?;

    let model_idents: Vec<PascalCaseIdent> = parsed_models
        .iter()
        .map(|model| model.ident.clone())
        .collect();
    let two_phase = parsed_domains
        .iter()
        .map(|domain| {
            crate::two_phase::two_phase_commands(
                &domain.domain_model_ident,
                &domain.ast,
                &model_idents,
            )
        })
        .collect::<syn::Result<Vec<_>>>()?
        .concat();
    let mut generated_cqrs_api =
        generate_cqrs_api_for_all_models(&parsed_models, &parsed_effects, &two_phase);

    let query_outcome_helper_impl = generate_query_outcome_expect_impl(&parsed_models);
    let query_outcome_helper_impl_tokens = query_outcome_helper_impl
        .as_ref()
        .map(|impl_block| quote!(#impl_block))
        .unwrap_or_default();
    let all_capability_traits: Vec<PascalCaseIdent> = parsed_effects
        .iter()
        .map(|effect| effect.trait_ident.clone())
        .collect();
    let capability_traits_where = |holds: fn(&ParsedEffect) -> bool| -> Vec<PascalCaseIdent> {
        parsed_effects
            .iter()
            .filter(|effect| holds(effect))
            .map(|effect| effect.trait_ident.clone())
            .collect()
    };
    let inline_capability_traits = capability_traits_where(|effect| effect.inline);
    let only_inline_capability_traits = capability_traits_where(|effect| effect.only_inline);
    let read_capability_traits = capability_traits_where(|effect| effect.read);
    let only_inline_or_read_capability_traits =
        capability_traits_where(|effect| effect.only_inline_or_read);
    let mut query_helper_impls = generate_query_helper_impls(&parsed_models);

    // The view functions become one more set of queries (`ViewsQuery`),
    // plus `ViewKind` and `dirty_views`.
    let ParsedViews {
        views: parsed_views,
        use_statements: view_use_statements,
    } = parse_views_of(
        scanned_files
            .iter()
            .map(|file| (&file.base_path, &file.ast)),
        std::env::var("CARGO_PKG_NAME").ok().as_deref(),
    )?;
    crate::parsing::field_params::check_field_params(&parsed_models, &parsed_views)?;
    let all_model_idents: Vec<PascalCaseIdent> = parsed_models
        .iter()
        .map(|model| model.ident.clone())
        .collect();
    let (views_items, views_runtime_re_export) = match generate_views_api(
        &parsed_views,
        &all_model_idents,
        &ViewCapabilities {
            all: &all_capability_traits,
            inline: &inline_capability_traits,
            only_inline: &only_inline_capability_traits,
            read: &read_capability_traits,
            only_inline_or_read: &only_inline_or_read_capability_traits,
        },
    )? {
        Some(views_api) => {
            generated_cqrs_api.push(views_api.cqrs_api);
            query_helper_impls.push(views_api.query_helper_impl);
            (
                views_api.items,
                quote!(
                    pub use super::{ViewKind, dirty_views};
                ),
            )
        }
        None => (
            generate_no_view_kind(&all_model_idents),
            quote!(
                pub use super::{ViewKind, dirty_views};
            ),
        ),
    };

    let generated_wrapping_error = processing_error(&parsed_models);

    // A view borrows the saving's standing (`saving: &SaveStanding`) or its
    // spell (`spell: &UnsoundSpell`): the flag the standing's change is
    // told by.
    let save_standing_viewed = parsed_views.iter().any(|view| {
        view.input
            .iter()
            .any(|arg| crate::generating::generate_views::saving_fact(&arg.tipe).is_some())
    });
    let generated_updated_models_flag =
        generate_updated_models_flag(&parsed_models, save_standing_viewed);
    let generated_model_kind = generate_model_kind(&parsed_models);
    let generated_updated_models_flag_impl =
        generate_updated_models_flag_impl(&parsed_models, save_standing_viewed);

    let generated_queries_outcomes_with_path: Vec<(PascalCaseIdent, &syn::Path)> =
        generated_cqrs_api
            .iter()
            .filter_map(|cqrs_api| {
                cqrs_api.queries_api.as_ref().map(|query_api| {
                    (
                        PascalCaseIdent::from(query_api.queries_enum_outcome.ident.clone()),
                        &cqrs_api.base_path,
                    )
                })
            })
            .collect();
    let WrappingEnum {
        use_statements: _,
        wrapper: queries_outcomes_umbrella_enum,
        converters: queries_outcomes_converters,
    } = generate_wrapping_enum(
        &PascalCaseIdent::from("QueryOutcome"),
        generated_queries_outcomes_with_path,
    );

    let umbrella_enum_ident: PascalCaseIdent = umbrella_enum.ident.clone().into();

    let events_umbrella_ident = PascalCaseIdent::from("Events");
    let queries_umbrella_ident = PascalCaseIdent::from("Queries");

    let domain_model_trait = get_domain_model_trait();
    let field_key = get_field_key();

    let event_trait = get_event_trait();
    let query_trait = get_query_trait();

    let WrappingEnum {
        use_statements: _,
        wrapper: mut events_enum,
        converters: events_enum_converters,
    } = generate_boxing_enum_trait_impl(
        &events_umbrella_ident,
        generated_cqrs_api
            .iter()
            .filter_map(|cqrs_api| {
                cqrs_api.commands_api.as_ref().map(|command| {
                    (
                        command.commands_enum.ident.clone().into(),
                        &cqrs_api.base_path,
                    )
                })
            })
            .collect(),
        &event_trait,
    );
    // An event is a value: a test processes one twice, a shell keeps one to emit.
    events_enum.attrs.insert(0, parse_quote!(#[derive(Clone)]));
    let WrappingEnum {
        use_statements: _,
        wrapper: queries_enum,
        converters: queries_enum_converters,
    } = generate_wrapping_enum_trait_impl(
        &queries_umbrella_ident,
        generated_cqrs_api
            .iter()
            .filter_map(|cqrs_api| {
                cqrs_api
                    .queries_api
                    .as_ref()
                    .map(|query| (query.queries_enum.ident.clone().into(), &cqrs_api.base_path))
            })
            .collect(),
        &query_trait,
    );

    // generating enum entries and converter & trait impl for event and query in the umbrella enum
    let WrappingEnum {
        use_statements: _,
        wrapper: event_wrapping_enum,
        converters: event_wrapping_enum_converters,
    } = generate_wrapping_enum_trait_impl(
        &umbrella_enum_ident,
        vec![(events_umbrella_ident, &parse_quote!(crate))],
        &event_trait,
    );
    let WrappingEnum {
        use_statements: _,
        wrapper: query_wrapping_enum,
        converters: query_wrapping_enum_converters,
    } = generate_wrapping_enum_trait_impl(
        &umbrella_enum_ident,
        vec![(queries_umbrella_ident, &parse_quote!(crate))],
        &query_trait,
    );

    umbrella_enum.variants.extend(event_wrapping_enum.variants);
    umbrella_enum.variants.extend(query_wrapping_enum.variants);

    let mut crate_root_use_statements: Vec<syn::ItemUse> = Vec::new();
    let mut use_statements: Vec<syn::ItemUse> = parsed_domains
        .iter()
        .flat_map(|domain| get_use_statements(&domain.ast))
        .filter(|use_item| {
            if starts_with_crate(use_item) {
                crate_root_use_statements.push((**use_item).clone());
            }
            !imports_from_crate_root(use_item)
        })
        .filter(|use_item| !starts_with_super_or_self(use_item))
        .cloned()
        .collect();

    // add imports used by the generated code
    use_statements.push(parse_quote!(
        use std::sync::Arc;
    ));
    use_statements.extend(effect_use_statements.iter().cloned());
    use_statements.extend(view_use_statements);
    let domain_module_imports: Vec<syn::ItemUse> = parsed_domains
        .iter()
        .filter_map(|domain| {
            let idents: Vec<Ident> = domain
                .exported_idents
                .iter()
                .filter(|&ident| should_import_domain_ident(ident))
                .cloned()
                .collect();
            generate_use_statement_for_idents(&domain.base_path, &idents)
        })
        .collect();
    use_statements.extend(domain_module_imports);

    let mut generated_symbol_names = collect_generated_symbol_names(
        &umbrella_enum_ident,
        &events_enum,
        &queries_enum,
        &generated_effect_enum,
        &queries_outcomes_umbrella_enum,
        &generated_updated_models_flag,
        &domain_model_trait,
        &event_trait,
        &query_trait,
        &generated_wrapping_error.wrapper,
        &generated_cqrs_api,
    );
    generated_symbol_names.extend(
        follows
            .iter()
            .map(|follows| follows.type_ident().to_string()),
    );

    let domain_module_paths: BTreeSet<Vec<String>> = parsed_domains
        .iter()
        .map(|domain| path_to_segments(&domain.base_path))
        .collect();
    let use_statements = deduplicate_use_statements(use_statements, &generated_symbol_names);
    let mut additional_domain_modules = BTreeSet::new();
    collect_crate_use_re_exports(
        &use_statements,
        &crate_root_use_statements,
        &domain_module_paths,
        &mut additional_domain_modules,
    );
    let additional_domain_module_idents: Vec<SnakeCaseIdent> = additional_domain_modules
        .iter()
        .cloned()
        .map(SnakeCaseIdent::from)
        .collect();

    let mut all_domain_module_idents: Vec<SnakeCaseIdent> = parsed_domain_idents
        .iter()
        .map(|ident| (**ident).clone().into())
        .collect();
    all_domain_module_idents.extend_from_slice(&additional_domain_module_idents);
    all_domain_module_idents.sort_by_key(|a| a.to_string());
    all_domain_module_idents.dedup_by(|a, b| a.to_string() == b.to_string());

    let shell_api_re_exports = generate_shell_api_re_exports(
        &generated_cqrs_api,
        &parsed_domain_idents,
        &additional_domain_module_idents,
        &query_helper_impls,
    );

    let app_capabilities_traits = generate_app_capabilities_trait_impls(&parsed_effects);
    let watchers = crate::generating::generate_watching::watchers(&parsed_domains, &parsed_models)?;
    crate::generating::command_graph::check(&parsed_domains, &parsed_models, &watchers, &follows)?;
    let amboss_core_impls = generate_amboss_core_impls(
        &parsed_effects,
        &parsed_domains,
        order_groups.as_deref(),
        &jobs,
        &watchers,
        save_standing_viewed,
    )?;

    // Build a type registry from the crate's scan and the contracts it
    // names, then emit `impl <Model> { pub const SQL_SCHEMA: &'static str
    // = "…"; }` for every model with a `#[persist]` field. Such a model
    // MUST match a persistence shape: a model the classifier cannot handle
    // is a hard error, so breaking a shape with a refactor fails the build
    // instead of silently skipping SQL for that model. A model whose
    // fields are all `#[ephemeral]` has no SQL: `Default` at every load.
    // Every model derives `Model`, which asks a marker of every field.
    let model_names: Vec<String> = parsed_models
        .iter()
        .map(|model| model.ident.to_string())
        .collect();
    let type_registry = TypeRegistry::scanned(&scanned_files, &contract_files, &model_names)?;
    let sql_schema_results =
        generate_sql_schema_impls(parsed_models.iter().map(|m| &m.ident), &type_registry);
    if let Some(ambiguity) = type_registry.ambiguity() {
        return Err(ambiguity);
    }
    // What crosses to the shells as FlatBuffers, reached from the views,
    // the shell's commands and queries and the error: its writers and
    // readers, from the schema's mapping.
    let mut flat = flat_input(
        &type_registry,
        &parsed_domains,
        &parsed_models,
        &parsed_views,
        &generated_wrapping_error.wrapper,
        &model_names,
    );
    flat.roots.open = crate::shell_open::open_message_of(&scanned_files)?;
    let open_re_export = if flat.roots.open.is_some() {
        quote!(
            pub use super::open_from_flat;
        )
    } else {
        TokenStream::new()
    };
    // The shell functions: pure functions of the model-free sub-crates a
    // shell calls synchronously, by their kind.
    flat.shell_fns = crate::shell_fn::shell_fns_of(
        &scanned_files,
        &all_model_idents,
        &ViewCapabilities {
            all: &all_capability_traits,
            inline: &inline_capability_traits,
            only_inline: &only_inline_capability_traits,
            read: &read_capability_traits,
            only_inline_or_read: &only_inline_or_read_capability_traits,
        },
    )?;
    flat.roots.shell_fns = crate::shell_fn::roots_of(&flat.shell_fns);
    // The app's constants: the open's answer holds them.
    flat.start = crate::shell_start::start_of(&scanned_files)?;
    flat.roots.answer = Some(amboss_schema::AnswerRoot {
        constants: flat.start.as_ref().map(|start| start.returns.clone()),
    });
    let shell_fns_re_export = quote!(
        pub use super::{ShellFnKind, call_shell_fn, call_shell_fn_with};
    );
    let crate::generating::generate_flat::FlatItems {
        items: flat_items,
        phrases,
    } = crate::generating::generate_flat::generate_flat(&flat)?;
    let generated_event_outcome_items = generate_event_outcome_items(&parsed_effects, phrases);
    let phrasing_re_export = if phrases {
        quote!(
            pub use super::Phrasing;
        )
    } else {
        TokenStream::new()
    };
    let models_with_sql: Vec<&PascalCaseIdent> =
        sql_schema_results.iter().map(|(ident, _)| *ident).collect();
    for model in &parsed_models {
        if has_persisted_field(&model.ident.to_string(), &type_registry)
            && !models_with_sql.iter().any(|m| m == &&model.ident)
        {
            return Err(syn::Error::new(
                proc_macro2::Span::call_site(),
                format!(
                    "domain model `{}` matches no SQL persistence shape \
                     (composite / singleton / hashmap-of-enum / hashmap-of-struct); \
                     every domain model must be persistable — adjust its shape or \
                     extend generate_sql_schema_macro",
                    model.ident
                ),
            ));
        }
    }
    // A model is a `DomainModel` by the generated code alone: the trait is
    // this module's.
    let domain_model_impls: Vec<TokenStream> = parsed_models
        .iter()
        .map(|model| {
            let base_path = &model.base_path;
            let ident = Ident::new(&model.ident.to_string(), Span::call_site());
            quote!(impl DomainModel for #base_path::#ident {})
        })
        .collect();
    let sql_schema_impls: Vec<&TokenStream> = sql_schema_results.iter().map(|(_, ts)| ts).collect();

    // Generated AppState carries per-model snapshot/setter accessors and
    // (when at least one model has a SQL_SCHEMA) the `declared_schema()`
    // function consumed by the schema-drift test and `xtask draft-migration`.
    let ephemeral_models: Vec<&PascalCaseIdent> = parsed_models
        .iter()
        .map(|m| &m.ident)
        .filter(|ident| !models_with_sql.contains(ident))
        .collect();
    // The models holding a value kept in a file: the save writes its file,
    // the start reads it. A refusal is the model's impl's compile error.
    let models_with_files: Vec<&PascalCaseIdent> = models_with_sql
        .iter()
        .copied()
        .filter(|ident| holds_files(&ident.to_string(), &type_registry).unwrap_or(false))
        .collect();
    let app_state = generate_app_state(
        &mut parsed_domain_idents,
        &models_with_sql,
        &models_with_files,
        &ephemeral_models,
    );
    let declared_schema_re_export = if models_with_sql.is_empty() {
        TokenStream::new()
    } else {
        quote!(
            pub use runtime_api::declared_schema;
        )
    };

    let output = quote! {
        #(#use_statements)*

        #app_id_items

        pub mod runtime_api {
            use super::*;
            #app_capabilities_traits
            #app_state
            pub use super::{
                AppCore, Event, EventOutcome, Events, FollowUp, ModelKind, ProcessingError,
                Queries, Query, QueryOutcome, UpdatedModelsFlag,
            };
            #views_runtime_re_export
            #open_re_export
            #shell_fns_re_export
            #phrasing_re_export

            pub trait ProcessQueryRuntime {
                /// The capabilities a query may take (`&impl ClockEffects`): an
                /// `#[effect(inline)]` lookup, read under the query's locks.
                type Capabilities: AppCapabilities;

                fn app_state(&self) -> &AppState;

                fn capabilities(&self) -> &Self::Capabilities;

                fn process_query_runtime(
                    &self,
                    query: Queries,
                ) -> Result<QueryOutcome, ProcessingError> {
                    query.process(self.app_state(), self.capabilities())
                }
            }
        }
        pub use runtime_api::AppState;
        #declared_schema_re_export

        #shell_api_re_exports

        #umbrella_enum
        #(#event_wrapping_enum_converters)*
        #(#query_wrapping_enum_converters)*
        #events_enum
        #queries_enum
        #generated_effect_enum
        #(#events_enum_converters)*
        #(#queries_enum_converters)*
        #queries_outcomes_umbrella_enum
        #(#queries_outcomes_converters)*
        #query_outcome_helper_impl_tokens
        #generated_updated_models_flag
        #generated_model_kind
        #generated_updated_models_flag_impl
        #views_items
        #generated_event_outcome_items
        #amboss_core_impls

        #domain_model_trait
        #(#domain_model_impls)*
        #field_key
        #event_trait
        #query_trait

        #generated_wrapping_error

        #(#generated_cqrs_api)*
        #follow_up_types

        #(#sql_schema_impls)*

        #flat_items
    };
    Ok(output)
}

/// What the macro and the app's codegen step read of an app's crate: its
/// files, its models' files – in the models' alphabetic order, the order
/// their locks are taken in, so no two steps deadlock – and the Amboss
/// contracts it names.
pub(crate) struct ScannedApp {
    pub(crate) files: Vec<ScannedFile>,
    pub(crate) domains: Vec<ParsedDomain>,
    pub(crate) contracts: Vec<ParsedFile>,
}

/// The crate in `crate_dir`, scanned: every `.rs` below it (its sub-crates
/// too); a model is a struct deriving `Model`, a view a `#[view]`
/// function, a type any struct or enum. Amboss's fixtures name what they
/// read (`scan`): files and directories, and contracts by module path.
pub(crate) fn scan_app(
    crate_dir: &std::path::Path,
    scan: Option<Vec<String>>,
) -> Result<ScannedApp> {
    let (files, named_contracts) = match scan {
        Some(entries) => {
            let (contracts, paths): (Vec<String>, Vec<String>) =
                entries.into_iter().partition(|entry| !entry.contains('/'));
            (read_entries(&paths)?, contracts)
        }
        None => (read_crate(crate_dir)?, Vec::new()),
    };
    refuse_hand_written_domain_models(&files)?;
    let mut domains: Vec<ParsedDomain> = Vec::new();
    for file in &files {
        if model_struct(file)?.is_some() {
            domains.extend(parse_domain(&file.base_path, file.ast.clone()));
        }
    }
    if domains.is_empty() {
        return Err(syn::Error::new(
            Span::call_site(),
            format!(
                "generate_core_api found no domain model below `{}`: a model is a struct with \
                 `#[derive(amboss::Model)]`",
                crate_dir.display()
            ),
        ));
    }
    refuse_doubled_models(&domains, &files)?;
    // The Amboss contracts the crate names (`use amboss_capabilities::
    // secure_hardware::PublicKey`): their types are the registry's too.
    let contracts = read_effect_files(
        named_contracts
            .into_iter()
            .chain(contracts_named_in(&files))
            .collect::<BTreeSet<String>>()
            .into_iter()
            .collect(),
    )?;
    domains.sort_by(|a, b| a.domain_model_ident.cmp(&b.domain_model_ident));
    Ok(ScannedApp {
        files,
        domains,
        contracts,
    })
}

/// The generated `ProcessingError` as it crosses to the shells: without the
/// validating function's error a refused argument keeps for the app's
/// wording (`RefusedArgument.refusal`, an `ArgumentRefusal`) – its text
/// crosses as the reason.
fn crossing_error(processing_error: &ItemEnum) -> ItemEnum {
    let mut crossing = processing_error.clone();
    for variant in &mut crossing.variants {
        if let syn::Fields::Named(fields) = &mut variant.fields {
            fields.named = std::mem::take(&mut fields.named)
                .into_pairs()
                .filter(|pair| {
                    pair.value().ident.as_ref().is_none_or(|ident| {
                        variant.ident != "RefusedArgument" || ident != "refusal"
                    })
                })
                .collect();
        }
    }
    crossing
}

/// The generated `ProcessingError`: a variant per model's domain error.
pub(crate) fn processing_error(models: &[ParsedModel]) -> WrappingEnum {
    generate_wrapping_error_enum(
        models
            .iter()
            .map(|model| {
                (
                    PascalCaseIdent::from(model.domain_error.ident.clone()),
                    &model.base_path,
                )
            })
            .collect(),
    )
}

/// The roots of what crosses to the shells: the views (what each returns,
/// the arguments a shell pulls it with); per model the
/// commands a shell emits events for (not `#[internal]`) and the queries it asks (not
/// a job's check, not one returning a whole model – the snapshots, which
/// cross no shell as bytes); the error; `ViewKind`; the open's answer
/// (without the app's constants, which the caller adds) and the views a
/// shell names at its open.
pub(crate) fn flat_input<'a>(
    registry: &'a TypeRegistry,
    domains: &[ParsedDomain],
    models: &[ParsedModel],
    views: &[CqrsSig],
    processing_error: &ItemEnum,
    model_names: &[String],
) -> crate::generating::generate_flat::FlatInput<'a> {
    let call_root = |sig: &CqrsSig, returns: Option<Type>| amboss_schema::CallRoot {
        name: sig.fn_ident.clone().into(),
        params: sig
            .input
            .iter()
            .filter(|arg| arg.is_event_arg())
            .map(|arg| (arg.ident.clone().into(), arg.tipe.clone()))
            .collect(),
        returns,
    };
    let returns_a_model = |tipe: &Type| match tipe {
        Type::Path(path) => path
            .path
            .get_ident()
            .is_some_and(|ident| model_names.contains(&ident.to_string())),
        _ => false,
    };
    let mut model_roots = Vec::new();
    let mut all_queries = Vec::new();
    for model in models {
        let ast = domains
            .iter()
            .find(|domain| domain.domain_model_ident == model.ident)
            .map(|domain| &domain.ast);
        let internals = ast
            .map(crate::shell_surface::internal_functions)
            .unwrap_or_default();
        let checks = ast
            .map(|ast| crate::shell_surface::marked_functions(ast, "job_check"))
            .unwrap_or_default();
        let commands = model
            .cqrs_commands
            .iter()
            .map(Cqrs::signature)
            .filter(|sig| !internals.contains(&sig.fn_ident.to_string()))
            .map(|sig| call_root(sig, None))
            .collect();
        let queries = model
            .cqrs_queries
            .iter()
            .map(Cqrs::signature)
            .filter(|sig| {
                !checks.contains(&sig.fn_ident.to_string()) && !returns_a_model(&sig.output)
            })
            .map(|sig| call_root(sig, Some(sig.output.clone())))
            .collect();
        let model_ident: Ident = model.ident.clone().into();
        if !model.cqrs_queries.is_empty() {
            all_queries.push((
                model_ident.clone(),
                model
                    .cqrs_queries
                    .iter()
                    .map(|query| query.signature().fn_ident.clone().into())
                    .collect(),
            ));
        }
        model_roots.push(amboss_schema::ModelRoots {
            model: model_ident,
            commands,
            queries,
        });
    }
    let view_variants: Vec<Ident> = views
        .iter()
        .map(|view| PascalCaseIdent::from(view.fn_ident.clone()).into())
        .collect();
    // As the generated `ViewKind`: it crosses as `u16` – a pull names it,
    // the stale notices send it.
    let view_kind: ItemEnum = if view_variants.is_empty() {
        parse_quote! {
            #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
            pub enum ViewKind {}
        }
    } else {
        parse_quote! {
            #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
            #[repr(u16)]
            pub enum ViewKind { #(#view_variants,)* }
        }
    };
    let mut generated = vec![
        syn::Item::Enum(crossing_error(processing_error)),
        syn::Item::Enum(view_kind),
    ];
    generated.extend(amboss_schema::open_items());
    crate::generating::generate_flat::FlatInput {
        registry,
        generated,
        roots: amboss_schema::Roots {
            views: views
                .iter()
                .map(|view| amboss_schema::ViewRoot {
                    name: view.fn_ident.clone().into(),
                    params: view
                        .input
                        .iter()
                        .filter(|arg| arg.is_event_arg())
                        .map(|arg| (arg.ident.clone().into(), arg.tipe.clone()))
                        .collect(),
                    returns: Some(view.output.clone()),
                })
                .collect(),
            models: model_roots,
            error: Some(parse_quote!(ProcessingError)),
            open: None,
            shell_fns: Vec::new(),
            answer: Some(amboss_schema::AnswerRoot::default()),
            open_views: true,
            types: vec![parse_quote!(ViewKind)],
        },
        all_queries,
        shell_fns: Vec::new(),
        start: None,
    }
}

/// A hand-written `impl DomainModel for M {}` is refused: the generated
/// `api` module writes it for every model.
fn refuse_hand_written_domain_models(files: &[ScannedFile]) -> Result<()> {
    let refused: Vec<String> = files
        .iter()
        .filter_map(|file| {
            get_struct_by_trait(&file.ast, &PascalCaseIdent::from("DomainModel"))
                .map(|model| format!("`impl DomainModel for {model} {{}}` in `{}`", file.file))
        })
        .collect();
    match refused.as_slice() {
        [] => Ok(()),
        _ => Err(Error::new(
            Span::call_site(),
            format!(
                "{}: the generated `api` module implements `DomainModel` for every model \
                 (a struct with `#[derive(amboss::Model)]`) – remove the hand-written impl",
                refused.join(", ")
            ),
        )),
    }
}

/// Two models of one name are refused, naming both files.
fn refuse_doubled_models(domains: &[ParsedDomain], files: &[ScannedFile]) -> Result<()> {
    let file_of = |domain: &ParsedDomain| {
        files
            .iter()
            .find(|file| file.base_path == domain.base_path)
            .map(|file| file.file.clone())
            .unwrap_or_default()
    };
    let mut seen: BTreeMap<String, String> = BTreeMap::new();
    for domain in domains {
        let name = domain.domain_model_ident.to_string();
        let file = file_of(domain);
        if let Some(first) = seen.insert(name.clone(), file.clone()) {
            return Err(Error::new(
                Span::call_site(),
                format!("two domain models are named `{name}`: in `{first}` and in `{file}`"),
            ));
        }
    }
    Ok(())
}

/// The Amboss contracts the crate's files name by their module path
/// (`use amboss_capabilities::{clock::ClockEffects, crypto::PublicKey}`,
/// `amboss_capabilities::hotspot::HotspotQueue` in a type) – those the
/// generator carries.
fn contracts_named_in(files: &[ScannedFile]) -> BTreeSet<String> {
    const PREFIX: &str = "amboss_capabilities";
    let mut named = BTreeSet::new();
    for file in files {
        for item in &file.ast.items {
            if let syn::Item::Use(item_use) = item
                && let UseTree::Path(path) = &item_use.tree
                && path.ident == PREFIX
            {
                for module in use_tree_heads(&path.tree) {
                    named.insert(format!("{PREFIX}::{module}"));
                }
            }
        }
        let mut rest = file.source.as_str();
        while let Some(at) = rest.find("amboss_capabilities::") {
            rest = &rest[at + PREFIX.len() + 2..];
            let module: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            if !module.is_empty() {
                named.insert(format!("{PREFIX}::{module}"));
            }
        }
    }
    named.retain(|module| crate::parsing::bundled_contracts::is_bundled(module));
    named
}

/// The first segments of a `use` tree (`{clock::X, crypto::{Y, Z}}`:
/// `clock`, `crypto`).
fn use_tree_heads(tree: &UseTree) -> Vec<String> {
    match tree {
        UseTree::Path(path) => vec![path.ident.to_string()],
        UseTree::Name(name) => vec![name.ident.to_string()],
        UseTree::Rename(rename) => vec![rename.ident.to_string()],
        UseTree::Group(group) => group.items.iter().flat_map(use_tree_heads).collect(),
        UseTree::Glob(_) => Vec::new(),
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_generated_symbol_names(
    umbrella_enum_ident: &PascalCaseIdent,
    events_enum: &ItemEnum,
    queries_enum: &ItemEnum,
    generated_effect_enum: &ItemEnum,
    queries_outcomes_umbrella_enum: &ItemEnum,
    generated_updated_models_flag: &ItemEnum,
    domain_model_trait: &ItemTrait,
    event_trait: &ItemTrait,
    query_trait: &ItemTrait,
    generated_wrapping_error: &ItemEnum,
    generated_cqrs_api: &[CqrsApi],
) -> BTreeSet<String> {
    let mut names: BTreeSet<String> = BTreeSet::new();

    names.insert(umbrella_enum_ident.to_string());
    names.insert(events_enum.ident.to_string());
    names.insert(queries_enum.ident.to_string());
    names.insert(generated_effect_enum.ident.to_string());
    names.insert(queries_outcomes_umbrella_enum.ident.to_string());
    names.insert(generated_updated_models_flag.ident.to_string());
    names.insert(domain_model_trait.ident.to_string());
    names.insert("FieldKey".to_string());
    names.insert(event_trait.ident.to_string());
    names.insert(query_trait.ident.to_string());
    names.insert(generated_wrapping_error.ident.to_string());

    for cqrs_api in generated_cqrs_api {
        if let Some(commands_api) = &cqrs_api.commands_api {
            names.insert(commands_api.commands_enum.ident.to_string());
        }
        if let Some(queries_api) = &cqrs_api.queries_api {
            names.insert(queries_api.queries_enum.ident.to_string());
            names.insert(queries_api.queries_enum_outcome.ident.to_string());
        }
    }

    names.extend(
        [
            "EventOutcome",
            "OutcomeBuilder",
            "OutcomePlan",
            "EffectHandle",
            "EffectResults",
            "IntoFollowUps",
            "HandleSuccessTuple",
            "HandleFailureTuple",
            "AppCapabilities",
            "FailurePending",
            "FailureHandled",
            "HandleBuilder",
            "UpdatedModelsFlag",
            "ModelKind",
            "ProcessingError",
            "AppState",
        ]
        .into_iter()
        .map(String::from),
    );

    names
}

fn generate_query_outcome_expect_impl(parsed_models: &[ParsedModel]) -> Option<syn::ItemImpl> {
    use crate::generating::cqrs_data::Cqrs;
    let mut helper_methods: Vec<TokenStream> = Vec::new();

    for model in parsed_models {
        if model.cqrs_queries.is_empty() {
            continue;
        }
        let domain_ident = &model.ident;
        let outcome_ident = PascalCaseIdent::from(format!("{domain_ident}QueryOutcome"));
        let domain_snake: SnakeCaseIdent = domain_ident.clone().into();

        for query in &model.cqrs_queries {
            if let Cqrs::CqrsQuery(sig) = query {
                let helper_ident = format_ident!("expect_{}_{}", domain_snake, sig.fn_ident);
                let variant_ident = PascalCaseIdent::from(sig.fn_ident.clone());
                let expected_path = quote! {
                    concat!(
                        "QueryOutcome::",
                        stringify!(#outcome_ident),
                        "::",
                        stringify!(#variant_ident)
                    )
                };
                let output = sig.output.clone();
                helper_methods.push(quote! {
                    pub fn #helper_ident(self) -> Result<#output, ProcessingError> {
                        match self {
                            QueryOutcome::#outcome_ident(#outcome_ident::#variant_ident(result)) => Ok(result),
                            _ => Err(ProcessingError::TraitNotImplemented {
                                trait_name: #expected_path.to_string(),
                            }),
                        }
                    }
                });
            }
        }
    }

    if helper_methods.is_empty() {
        None
    } else {
        Some(parse_quote! {
            impl QueryOutcome {
                #(#helper_methods)*
            }
        })
    }
}

fn generate_query_helper_impls(parsed_models: &[ParsedModel]) -> Vec<TokenStream> {
    use crate::generating::cqrs_data::Cqrs;

    let mut impls: Vec<TokenStream> = Vec::new();

    // What the query's `process` match arm hands in itself – other models,
    // fields, capabilities – is no argument of the helper nor of the
    // variant it constructs: only what the query carries.

    for model in parsed_models {
        if model.cqrs_queries.is_empty() {
            continue;
        }

        let query_enum_ident = Ident::new(&format!("{}Query", model.ident), Span::call_site());
        let domain_snake: SnakeCaseIdent = model.ident.clone().into();
        let mut methods: Vec<TokenStream> = Vec::new();

        for query in &model.cqrs_queries {
            if let Cqrs::CqrsQuery(sig) = query {
                let helper_ident = format_ident!("expect_{}_{}", domain_snake, sig.fn_ident);
                let fn_ident: Ident = sig.fn_ident.clone().into();
                let variant_ident = PascalCaseIdent::from(sig.fn_ident.clone());
                let serializable_args = sig.input.iter().filter(|arg| arg.is_event_arg());
                let args: Vec<TokenStream> = serializable_args
                    .clone()
                    .map(|arg| {
                        let ident: Ident = arg.ident.clone().into();
                        let tipe = &arg.tipe;
                        quote!(#ident: #tipe)
                    })
                    .collect();
                let arg_idents: Vec<Ident> = serializable_args
                    .map(|arg| arg.ident.clone().into())
                    .collect();
                let query_variant = if arg_idents.is_empty() {
                    quote!(#query_enum_ident::#variant_ident)
                } else {
                    quote!(#query_enum_ident::#variant_ident(#(#arg_idents),*))
                };
                let output = sig.output.clone();
                methods.push(quote! {
                    pub fn #fn_ident(
                        runtime: &impl super::super::runtime_api::ProcessQueryRuntime,
                        #(#args),*
                    ) -> Result<#output, ProcessingError> {
                        runtime
                            .process_query_runtime(Queries::#query_enum_ident(#query_variant))?
                            .#helper_ident()
                    }
                });
            }
        }

        if !methods.is_empty() {
            impls.push(quote! {
                impl #query_enum_ident {
                    #(#methods)*
                }
            });
        }
    }

    impls
}

fn starts_with_crate(use_item: &ItemUse) -> bool {
    matches!(&use_item.tree, UseTree::Path(path) if path.ident == "crate")
}

fn imports_from_crate_root(use_item: &ItemUse) -> bool {
    match &use_item.tree {
        UseTree::Path(path) if path.ident == "crate" => matches!(
            &*path.tree,
            UseTree::Name(_) | UseTree::Rename(_) | UseTree::Glob(_)
        ),
        _ => false,
    }
}

fn generate_shell_api_re_exports(
    cqrs_apis: &[CqrsApi],
    domain_model_idents: &Vec<&PascalCaseIdent>,
    additional_domain_modules: &[SnakeCaseIdent],
    query_helper_impls: &[TokenStream],
) -> TokenStream {
    let cqrs_idents: Vec<Ident> = cqrs_apis
        .iter()
        .flat_map(|cqrs_api| {
            let commands = cqrs_api
                .commands_api
                .iter()
                .map(|commands| commands.commands_enum.ident.clone());

            let queries = cqrs_api
                .queries_api
                .iter()
                .map(|queries| queries.queries_enum.ident.clone());

            let outcomes = cqrs_api
                .queries_api
                .iter()
                .map(|queries| queries.queries_enum_outcome.ident.clone());

            commands.chain(queries).chain(outcomes)
        })
        .collect();
    let mut domain_module_idents: Vec<SnakeCaseIdent> = domain_model_idents
        .iter()
        .map(|ident| (**ident).clone().into())
        .collect();
    domain_module_idents.extend_from_slice(additional_domain_modules);
    domain_module_idents.sort_by_key(|a| a.to_string());
    domain_module_idents.dedup_by(|a, b| a.to_string() == b.to_string());
    let domain_module_re_exports: Vec<TokenStream> = domain_module_idents
        .iter()
        .map(|module_ident| {
            quote!(
                pub mod #module_ident {
                    pub use crate::domain::#module_ident::*;
                }
            )
        })
        .collect();
    let domain_module_use_statements: Vec<TokenStream> = domain_model_idents
        .iter()
        .map(|ident| {
            let module_ident: SnakeCaseIdent = (**ident).clone().into();
            quote!(use super::domain::#module_ident::*;)
        })
        .collect();

    quote!(
        pub mod shell_api {
            pub mod cqrs {
                pub use super::super::{
                    #(#cqrs_idents,)*
                    ProcessingError, Queries, QueryOutcome,
                };
                use super::super::*;
                #(#domain_module_use_statements)*
                #(#query_helper_impls)*
            }
            pub mod domain {
                #(#domain_module_re_exports)*
            }
            pub mod capabilities {
                use super::super::runtime_api::AppState;
                pub use super::super::AppCapabilitiesImpl;
            }
        }
    )
}

fn validate_owned_parameter_types(
    parsed_models: &[ParsedModel],
    parsed_effects: &[ParsedEffect],
) -> Result<()> {
    let all_domain_models: Vec<PascalCaseIdent> = parsed_models
        .iter()
        .map(|model| model.ident.clone())
        .collect();
    let all_capability_traits: Vec<PascalCaseIdent> = parsed_effects
        .iter()
        .map(|effect| effect.trait_ident.clone())
        .collect();
    let mut error: Option<Error> = None;

    for model in parsed_models {
        let model_ident = &model.ident;
        for cqrs in model.cqrs_commands.iter().chain(model.cqrs_queries.iter()) {
            let kind = cqrs.kind_to_string();
            let signature = cqrs.signature();
            for arg in &signature.input {
                // A field is borrowed out of its model's guard
                // (`check_field_params`).
                if arg.field().is_some() {
                    continue;
                }
                // Another model is borrowed, never taken by value: the
                // event would carry it.
                if !type_contains_reference(&arg.tipe)
                    && is_model_type(&arg.tipe, &all_domain_models, model_ident)
                {
                    combine_error(
                        &mut error,
                        Error::new_spanned(
                            &arg.tipe,
                            format!(
                                "{kind} `{model_ident}::{function}`, argument `{arg}`: takes the model `{ty}` by value – borrow it, `&{ty}` to read it, `&mut {ty}` to change it",
                                function = signature.fn_ident,
                                arg = arg.ident,
                                ty = arg.tipe.to_token_stream()
                            ),
                        ),
                    );
                    continue;
                }
                if !type_contains_reference(&arg.tipe) {
                    continue;
                }
                if is_allowed_model_reference(&arg.tipe, &all_domain_models, model_ident) {
                    continue;
                }
                // A capability, or the run a job's step runs in – a
                // command's only: a query is no step of a run.
                if detect_capability_dependency_type(&arg.tipe, &all_capability_traits).is_some_and(
                    |dependency| {
                        dependency.trait_ident.to_string() != JOB_RUN
                            || matches!(cqrs, crate::generating::cqrs_data::Cqrs::CqrsCommand(_))
                    },
                ) || is_allowed_capability_reference(&arg.tipe, &all_capability_traits)
                {
                    continue;
                }
                let message = format!(
                    "Borrowed parameter type detected in {kind} `{model}::{function}`: `{arg}: {ty}`. \
Event/query parameters must be owned types (no `&` references). \
Borrowed references are only allowed for domain model dependencies (e.g. `&OtherModel` or `&mut OtherModel`) \
or capability dependencies (e.g. `&mut impl CryptoEffects`), and for the run of a job's step (`run: &JobRun`, a command's).",
                    model = model_ident,
                    function = signature.fn_ident,
                    arg = arg.ident,
                    ty = arg.tipe.to_token_stream()
                );
                let new_error = Error::new_spanned(&arg.tipe, message);
                combine_error(&mut error, new_error);
            }
        }
    }

    // A capability a command or a query takes as an argument is called
    // inside the domain call. Under the model locks only its
    // `#[effect(inline)]` methods (a fast lookup, the clock) may be – so it
    // is a trait with inline methods only, or the inline view of one with
    // others too (`&impl InlineCryptoEffects`); the calls of every other
    // kind are triggered and run off the locks. A command always runs
    // there. A query that borrows no model – no `self`, no model, no
    // model's field – holds no model lock: it may take the capability by its
    // read view too, `&mut` where the methods need it. One that borrows a
    // model also only reads: `&impl Trait`.
    let kinds_of = |capability: &CapabilityArgumentDependency| {
        parsed_effects
            .iter()
            .find(|effect| effect.trait_ident == capability.trait_ident)
            .map(|effect| CapabilityKinds {
                inline: effect.inline,
                read: effect.read,
                only_inline: effect.only_inline,
                only_inline_or_read: effect.only_inline_or_read,
            })
            .unwrap_or_default()
    };
    for model in parsed_models {
        for command in &model.cqrs_commands {
            let signature = command.signature();
            for arg in &signature.input {
                let Some(capability) =
                    detect_capability_dependency_type(&arg.tipe, &all_capability_traits)
                else {
                    continue;
                };
                if capability.trait_ident.to_string() == JOB_RUN {
                    continue;
                }
                if let Some(problem) = capability_argument_refusal(
                    &capability,
                    kinds_of(&capability),
                    CalledFrom::ModelLocks,
                ) {
                    combine_error(
                        &mut error,
                        Error::new_spanned(
                            &arg.tipe,
                            format!(
                                "Command `{}::{}`, argument `{}`: {problem}",
                                model.ident, signature.fn_ident, arg.ident
                            ),
                        ),
                    );
                }
            }
        }
    }
    for model in parsed_models {
        for query in &model.cqrs_queries {
            let signature = query.signature();
            let borrowed_model = collect_command_lock_targets(
                &model.ident,
                std::slice::from_ref(query),
                &all_domain_models,
                &all_capability_traits,
                None,
            )
            .into_iter()
            .find_map(|target| match target.source {
                CommandLockSource::Model { pascal_ident, .. } => Some(pascal_ident),
                CommandLockSource::Capability { .. } => None,
            });
            for arg in &signature.input {
                let Some(capability) =
                    detect_capability_dependency_type(&arg.tipe, &all_capability_traits)
                else {
                    continue;
                };
                let problem = match &borrowed_model {
                    Some(borrowed) if capability.access == LockAccess::Write => Some(format!(
                        "a query only reads: take a capability as `&impl Trait`, not `&mut` – a \
                         query that borrows no model may take its read view `&mut`; this one \
                         borrows `{borrowed}`"
                    )),
                    Some(borrowed) => capability_argument_refusal(
                        &capability,
                        kinds_of(&capability),
                        CalledFrom::ModelLocks,
                    )
                    .map(|refusal| format!("it borrows `{borrowed}`: {refusal}")),
                    None => capability_argument_refusal(
                        &capability,
                        kinds_of(&capability),
                        CalledFrom::NoModelLock,
                    )
                    .map(|refusal| format!("a query that borrows no model: {refusal}")),
                };
                if let Some(problem) = problem {
                    combine_error(
                        &mut error,
                        Error::new_spanned(
                            &arg.tipe,
                            format!(
                                "Query `{}::{}`, argument `{}`: {problem}",
                                model.ident, signature.fn_ident, arg.ident
                            ),
                        ),
                    );
                }
            }
        }
    }

    for effect in parsed_effects {
        // Only the triggered methods are here: an inline or a runtime
        // method is called directly and may borrow.
        for method in &effect.methods {
            for input in &method.inputs {
                if !type_contains_reference(input) {
                    continue;
                }
                let message = format!(
                    "Borrowed parameter type detected in the triggered effect `{trait_ident}::{method}`: `{ty}`. \
A triggered effect's parameters must be owned types (no `&` references).",
                    trait_ident = effect.trait_ident,
                    method = method.fn_ident,
                    ty = input.to_token_stream()
                );
                let new_error = Error::new_spanned(input, message);
                combine_error(&mut error, new_error);
            }
        }
    }

    error.map_or(Ok(()), Err)
}

fn combine_error(target: &mut Option<Error>, new_error: Error) {
    if let Some(existing) = target {
        existing.combine(new_error);
    } else {
        *target = Some(new_error);
    }
}

fn is_allowed_model_reference(
    ty: &Type,
    all_domain_models: &[PascalCaseIdent],
    current_domain_ident: &PascalCaseIdent,
) -> bool {
    match ty {
        Type::Reference(type_ref) => {
            is_model_type(&type_ref.elem, all_domain_models, current_domain_ident)
        }
        Type::Paren(paren) => {
            is_allowed_model_reference(&paren.elem, all_domain_models, current_domain_ident)
        }
        Type::Group(group) => {
            is_allowed_model_reference(&group.elem, all_domain_models, current_domain_ident)
        }
        _ => false,
    }
}

fn is_allowed_capability_reference(ty: &Type, all_capability_traits: &[PascalCaseIdent]) -> bool {
    match ty {
        Type::Reference(type_ref) => is_capability_type(&type_ref.elem, all_capability_traits),
        Type::Paren(paren) => is_allowed_capability_reference(&paren.elem, all_capability_traits),
        Type::Group(group) => is_allowed_capability_reference(&group.elem, all_capability_traits),
        _ => false,
    }
}

fn is_model_type(
    ty: &Type,
    all_domain_models: &[PascalCaseIdent],
    current_domain_ident: &PascalCaseIdent,
) -> bool {
    match ty {
        Type::Path(type_path) => type_path
            .path
            .segments
            .last()
            .map(|segment| {
                let name = segment.ident.to_string();
                all_domain_models
                    .iter()
                    .any(|ident| ident.to_string() == name && ident != current_domain_ident)
            })
            .unwrap_or(false),
        Type::Reference(type_ref) => {
            is_model_type(&type_ref.elem, all_domain_models, current_domain_ident)
        }
        Type::Paren(paren) => is_model_type(&paren.elem, all_domain_models, current_domain_ident),
        Type::Group(group) => is_model_type(&group.elem, all_domain_models, current_domain_ident),
        _ => false,
    }
}

fn is_capability_type(ty: &Type, all_capability_traits: &[PascalCaseIdent]) -> bool {
    match ty {
        Type::Path(type_path) => type_path
            .path
            .segments
            .last()
            .map(|segment| {
                let name = segment.ident.to_string();
                all_capability_traits
                    .iter()
                    .any(|ident| ident.to_string() == name)
            })
            .unwrap_or(false),
        Type::TraitObject(trait_object) => trait_object.bounds.iter().any(|bound| {
            if let TypeParamBound::Trait(trait_bound) = bound
                && let Some(last_segment) = trait_bound.path.segments.last()
            {
                let name = last_segment.ident.to_string();
                return all_capability_traits
                    .iter()
                    .any(|ident| ident.to_string() == name);
            }
            false
        }),
        Type::ImplTrait(impl_trait) => impl_trait.bounds.iter().any(|bound| {
            if let TypeParamBound::Trait(trait_bound) = bound
                && let Some(last_segment) = trait_bound.path.segments.last()
            {
                let name = last_segment.ident.to_string();
                return all_capability_traits
                    .iter()
                    .any(|ident| ident.to_string() == name);
            }
            false
        }),
        Type::Reference(type_ref) => is_capability_type(&type_ref.elem, all_capability_traits),
        Type::Paren(paren) => is_capability_type(&paren.elem, all_capability_traits),
        Type::Group(group) => is_capability_type(&group.elem, all_capability_traits),
        _ => false,
    }
}

fn type_contains_reference(ty: &Type) -> bool {
    match ty {
        Type::Reference(_) => true,
        Type::Array(array) => type_contains_reference(&array.elem),
        Type::Slice(slice) => type_contains_reference(&slice.elem),
        Type::Ptr(ptr) => type_contains_reference(&ptr.elem),
        Type::Paren(paren) => type_contains_reference(&paren.elem),
        Type::Group(group) => type_contains_reference(&group.elem),
        Type::Tuple(tuple) => tuple.elems.iter().any(type_contains_reference),
        Type::BareFn(bare_fn) => {
            bare_fn
                .inputs
                .iter()
                .any(|arg| type_contains_reference(&arg.ty))
                || match &bare_fn.output {
                    syn::ReturnType::Type(_, output) => type_contains_reference(output),
                    _ => false,
                }
        }
        Type::Path(type_path) => {
            type_path
                .path
                .segments
                .iter()
                .any(|segment| match &segment.arguments {
                    PathArguments::AngleBracketed(args) => args.args.iter().any(|arg| match arg {
                        GenericArgument::Type(inner) => type_contains_reference(inner),
                        GenericArgument::AssocType(assoc) => type_contains_reference(&assoc.ty),
                        _ => false,
                    }),
                    PathArguments::Parenthesized(args) => {
                        args.inputs.iter().any(type_contains_reference)
                            || match &args.output {
                                syn::ReturnType::Type(_, output) => type_contains_reference(output),
                                _ => false,
                            }
                    }
                    _ => false,
                })
        }
        _ => false,
    }
}

fn starts_with_super_or_self(use_item: &ItemUse) -> bool {
    matches!(&use_item.tree, UseTree::Path(path) if path.ident == "super" || path.ident == "self")
}
fn deduplicate_use_statements(
    use_statements: Vec<syn::ItemUse>,
    generated_symbols: &BTreeSet<String>,
) -> Vec<syn::ItemUse> {
    let mut collector = UseCollector::new(generated_symbols);
    let mut preserved: Vec<syn::ItemUse> = Vec::new();

    for use_item in use_statements {
        // A model's `pub use` re-export is imported by the model's path (it
        // is one of the model's exported names); the re-exported path
        // itself would import the same name twice.
        if matches!(use_item.vis, Visibility::Public(_)) && !starts_with_crate(&use_item) {
            continue;
        }
        if !use_item.attrs.is_empty() {
            preserved.push(use_item);
            continue;
        }
        if !collector.try_add(&use_item) {
            preserved.push(use_item);
        }
    }

    let mut result = collector.into_items();
    result.extend(preserved);

    result.sort_by(|a, b| {
        let a_key = a.to_token_stream().to_string();
        let b_key = b.to_token_stream().to_string();
        a_key.cmp(&b_key)
    });

    result.dedup_by(|lhs, rhs| {
        lhs.to_token_stream().to_string() == rhs.to_token_stream().to_string()
    });

    result
}

fn collect_crate_use_re_exports(
    use_statements: &[syn::ItemUse],
    crate_root_use_statements: &[syn::ItemUse],
    domain_module_paths: &BTreeSet<Vec<String>>,
    additional_domain_modules: &mut BTreeSet<String>,
) -> Vec<syn::ItemUse> {
    let mut seen = BTreeSet::new();
    let re_exports: Vec<syn::ItemUse> = use_statements
        .iter()
        .chain(crate_root_use_statements.iter())
        .filter(|use_item| starts_with_crate(use_item))
        .flat_map(split_crate_use_item)
        .filter_map(|tree| {
            filter_crate_use_tree(tree, domain_module_paths, additional_domain_modules)
        })
        .filter_map(|tree| {
            let tokens = quote!(pub use crate::#tree;);
            let key = format!("crate::{}", canonical_use_tree_key(&tree));
            if seen.insert(key) {
                Some(syn::parse2(tokens).expect("failed to parse generated use statement"))
            } else {
                None
            }
        })
        .collect();

    re_exports
}

fn split_crate_use_item(use_item: &ItemUse) -> Vec<UseTree> {
    match &use_item.tree {
        UseTree::Path(path) if path.ident == "crate" => split_use_tree(&path.tree),
        _ => Vec::new(),
    }
}

fn split_use_tree(tree: &UseTree) -> Vec<UseTree> {
    match tree {
        UseTree::Group(group) => group.items.iter().cloned().collect(),
        _ => vec![tree.clone()],
    }
}

fn canonical_use_tree_key(tree: &UseTree) -> String {
    let mut entries = Vec::new();
    collect_use_entries(tree, &mut Vec::new(), &mut entries);
    entries.sort();
    entries.join("|")
}

fn collect_use_entries(tree: &UseTree, prefix: &mut Vec<String>, entries: &mut Vec<String>) {
    match tree {
        UseTree::Path(path) => {
            prefix.push(path.ident.to_string());
            collect_use_entries(&path.tree, prefix, entries);
            prefix.pop();
        }
        UseTree::Group(group) => {
            for item in group.items.iter() {
                collect_use_entries(item, prefix, entries);
            }
        }
        UseTree::Name(name) => {
            entries.push(join_prefix_with_ident(prefix, &name.ident.to_string()));
        }
        UseTree::Rename(rename) => {
            entries.push(join_prefix_with_ident(
                prefix,
                &format!("{} as {}", rename.ident, rename.rename),
            ));
        }
        UseTree::Glob(_) => {
            entries.push(join_prefix_with_ident(prefix, "*"));
        }
    }
}

fn join_prefix_with_ident(prefix: &[String], ident: &str) -> String {
    if prefix.is_empty() {
        ident.to_string()
    } else {
        let mut result = prefix.join("::");
        result.push_str("::");
        result.push_str(ident);
        result
    }
}

fn filter_crate_use_tree(
    tree: UseTree,
    domain_module_paths: &BTreeSet<Vec<String>>,
    additional_domain_modules: &mut BTreeSet<String>,
) -> Option<UseTree> {
    filter_crate_use_tree_inner(
        tree,
        &mut Vec::new(),
        domain_module_paths,
        additional_domain_modules,
    )
}

fn filter_crate_use_tree_inner(
    tree: UseTree,
    prefix: &mut Vec<String>,
    domain_module_paths: &BTreeSet<Vec<String>>,
    additional_domain_modules: &mut BTreeSet<String>,
) -> Option<UseTree> {
    match tree {
        UseTree::Path(mut path) => {
            let inner = *path.tree;
            prefix.push(path.ident.to_string());
            if prefix.len() == 2 && prefix[0] == "domain" && !domain_module_paths.contains(prefix) {
                additional_domain_modules.insert(prefix[1].clone());
                prefix.pop();
                return None;
            }
            if should_skip_path(prefix, domain_module_paths) {
                prefix.pop();
                return None;
            }
            match filter_crate_use_tree_inner(
                inner,
                prefix,
                domain_module_paths,
                additional_domain_modules,
            ) {
                Some(filtered) => {
                    path.tree = Box::new(filtered);
                    prefix.pop();
                    Some(UseTree::Path(path))
                }
                None => {
                    prefix.pop();
                    None
                }
            }
        }
        UseTree::Group(mut group) => {
            let mut punctuated: Punctuated<UseTree, syn::token::Comma> = Punctuated::new();
            for item in group.items.into_iter() {
                if let Some(filtered) = filter_crate_use_tree_inner(
                    item,
                    prefix,
                    domain_module_paths,
                    additional_domain_modules,
                ) {
                    punctuated.push(filtered);
                }
            }
            if punctuated.is_empty() {
                None
            } else {
                group.items = punctuated;
                Some(UseTree::Group(group))
            }
        }
        UseTree::Name(name) => {
            prefix.push(name.ident.to_string());
            let skip =
                should_skip_ident(&name.ident) || should_skip_path(prefix, domain_module_paths);
            prefix.pop();
            if skip {
                None
            } else {
                Some(UseTree::Name(name))
            }
        }
        UseTree::Rename(rename) => {
            prefix.push(rename.ident.to_string());
            let skip =
                should_skip_ident(&rename.ident) || should_skip_path(prefix, domain_module_paths);
            prefix.pop();
            if skip {
                None
            } else {
                Some(UseTree::Rename(rename))
            }
        }
        UseTree::Glob(glob) => {
            if should_skip_path(prefix, domain_module_paths) {
                None
            } else {
                Some(UseTree::Glob(glob))
            }
        }
    }
}

fn should_skip_ident(ident: &Ident) -> bool {
    ident == "DomainModel"
}

fn should_skip_path(prefix: &[String], domain_module_paths: &BTreeSet<Vec<String>>) -> bool {
    domain_module_paths.iter().any(|path| prefix == path)
}

fn path_to_segments(path: &Path) -> Vec<String> {
    path.segments
        .iter()
        .skip_while(|segment| segment.ident == "crate")
        .map(|segment| segment.ident.to_string())
        .collect()
}

struct UseCollector<'a> {
    leaves: BTreeMap<Vec<String>, BTreeSet<Leaf>>,
    globs: BTreeSet<Vec<String>>,
    generated_symbols: &'a BTreeSet<String>,
}

impl<'a> UseCollector<'a> {
    fn new(generated_symbols: &'a BTreeSet<String>) -> Self {
        Self {
            leaves: BTreeMap::new(),
            globs: BTreeSet::new(),
            generated_symbols,
        }
    }

    fn try_add(&mut self, use_item: &ItemUse) -> bool {
        let mut local = UseCollector::new(self.generated_symbols);
        if !Self::collect_tree(
            &use_item.tree,
            &mut Vec::new(),
            &mut local.leaves,
            &mut local.globs,
            self.generated_symbols,
        ) {
            return false;
        }
        self.merge(local)
    }

    fn collect_tree(
        tree: &UseTree,
        prefix: &mut Vec<String>,
        leaves: &mut BTreeMap<Vec<String>, BTreeSet<Leaf>>,
        globs: &mut BTreeSet<Vec<String>>,
        generated_symbols: &BTreeSet<String>,
    ) -> bool {
        match tree {
            UseTree::Path(path) => {
                prefix.push(path.ident.to_string());
                let result =
                    Self::collect_tree(&path.tree, prefix, leaves, globs, generated_symbols);
                prefix.pop();
                result
            }
            UseTree::Group(group) => group
                .items
                .iter()
                .all(|item| Self::collect_tree(item, prefix, leaves, globs, generated_symbols)),
            UseTree::Name(name) => {
                if should_skip_generated_api_symbol(prefix, &name.ident, generated_symbols) {
                    return true;
                }
                let leaf = Leaf {
                    ident: name.ident.to_string(),
                    alias: None,
                };
                Self::insert_leaf(prefix, leaf, leaves)
            }
            UseTree::Rename(rename) => {
                if should_skip_generated_api_symbol(prefix, &rename.ident, generated_symbols) {
                    return true;
                }
                let leaf = Leaf {
                    ident: rename.ident.to_string(),
                    alias: Some(rename.rename.to_string()),
                };
                Self::insert_leaf(prefix, leaf, leaves)
            }
            UseTree::Glob(_) => {
                if is_direct_api_prefix(prefix) {
                    return true;
                }
                globs.insert(prefix.clone());
                true
            }
        }
    }

    fn insert_leaf(
        prefix: &[String],
        leaf: Leaf,
        leaves: &mut BTreeMap<Vec<String>, BTreeSet<Leaf>>,
    ) -> bool {
        leaves.entry(prefix.to_vec()).or_default().insert(leaf);
        true
    }

    fn merge(&mut self, other: UseCollector<'a>) -> bool {
        for (prefix, new_leaves) in &other.leaves {
            let existing = self.leaves.entry(prefix.clone()).or_default();
            for leaf in new_leaves {
                if let Some(conflict) = existing
                    .iter()
                    .find(|entry| entry.ident == leaf.ident && entry.alias != leaf.alias)
                    && conflict.alias != leaf.alias
                {
                    return false;
                }
            }
        }

        for (prefix, new_leaves) in other.leaves {
            self.leaves.entry(prefix).or_default().extend(new_leaves);
        }
        self.globs.extend(other.globs);
        true
    }

    fn into_items(self) -> Vec<syn::ItemUse> {
        let mut items: Vec<syn::ItemUse> = Vec::new();

        // One import per name: a name reachable by several paths (a model's
        // re-export beside the type's own module) is imported once, by the
        // crate-local path when there is one — a second import of the same
        // name would not compile, whichever item it names.
        let mut owner: BTreeMap<(String, Option<String>), Vec<String>> = BTreeMap::new();
        for (prefix, leaves) in &self.leaves {
            for leaf in leaves {
                let key = (leaf.ident.clone(), leaf.alias.clone());
                match owner.get(&key) {
                    Some(kept) if kept.first().map(String::as_str) == Some("crate") => {}
                    Some(_) if prefix.first().map(String::as_str) != Some("crate") => {}
                    _ => {
                        owner.insert(key, prefix.clone());
                    }
                }
            }
        }
        let leaves: BTreeMap<Vec<String>, BTreeSet<Leaf>> = self
            .leaves
            .into_iter()
            .map(|(prefix, leaves)| {
                let kept = leaves
                    .into_iter()
                    .filter(|leaf| {
                        owner.get(&(leaf.ident.clone(), leaf.alias.clone())) == Some(&prefix)
                    })
                    .collect();
                (prefix, kept)
            })
            .collect();

        for (prefix, leaves) in leaves {
            if leaves.is_empty() {
                continue;
            }
            let base = join_path(&prefix);
            if leaves.len() == 1 {
                let leaf = leaves.iter().next().unwrap();
                let path = build_path(&base, &leaf.ident);
                let statement = if let Some(alias) = &leaf.alias {
                    format!("use {} as {};", path, alias)
                } else {
                    format!("use {};", path)
                };
                items.push(syn::parse_str::<ItemUse>(&statement).expect("valid use statement"));
            } else {
                let joined = leaves
                    .iter()
                    .map(|leaf| match &leaf.alias {
                        Some(alias) => format!("{} as {}", leaf.ident, alias),
                        None => leaf.ident.clone(),
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                let statement = if base.is_empty() {
                    format!("use {{{}}};", joined)
                } else {
                    format!("use {}::{{{}}};", base, joined)
                };
                items.push(syn::parse_str::<ItemUse>(&statement).expect("valid use statement"));
            }
        }

        for prefix in self.globs {
            let base = join_path(&prefix);
            if base.is_empty() {
                continue;
            }
            let statement = format!("use {}::*;", base);
            items.push(syn::parse_str::<ItemUse>(&statement).expect("valid glob use statement"));
        }

        items
    }
}

#[derive(Clone, Eq, PartialEq, Ord, PartialOrd)]
struct Leaf {
    ident: String,
    alias: Option<String>,
}

fn build_path(base: &str, ident: &str) -> String {
    if base.is_empty() {
        ident.to_string()
    } else {
        format!("{}::{}", base, ident)
    }
}

fn join_path(prefix: &[String]) -> String {
    prefix.join("::")
}

fn should_skip_generated_api_symbol(
    prefix: &[String],
    ident: &Ident,
    generated_symbols: &BTreeSet<String>,
) -> bool {
    if !is_direct_api_prefix(prefix) && !is_crate_root(prefix) {
        return false;
    }
    generated_symbols.contains(&ident.to_string())
}

fn is_direct_api_prefix(prefix: &[String]) -> bool {
    prefix.len() == 2 && prefix[0] == "crate" && prefix[1] == "api"
}

/// `APP_ID`, checked by the contract's own rule while the app compiles, and
/// the root `Cargo.toml` included as bytes, so editing it rebuilds the API.
fn generate_app_id(app_id: &WorkspaceAppId) -> TokenStream {
    let id = &app_id.app_id;
    let manifest = format!("/{}", app_id.manifest_from_crate);
    quote! {
        #[doc = "The id the app is published under, from `[workspace.metadata.amboss]` of the workspace's root `Cargo.toml`."]
        pub const APP_ID: ::amboss_capabilities::AppId =
            match ::amboss_capabilities::AppId::try_new(#id) {
                Ok(id) => id,
                Err(_) => panic!("generate_core_api checked this app id"),
            };
        const _: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), #manifest));
    }
}

fn is_crate_root(prefix: &[String]) -> bool {
    prefix.len() == 1 && prefix[0] == "crate"
}

fn should_import_domain_ident(ident: &Ident) -> bool {
    if ident.to_string().ends_with("ProcessingError") {
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;
    use quote::quote;
    use syn::{ItemEnum, parse_quote};

    use super::generate_core_api_impl;

    /// `prettyplease::unparse` is not idempotent for some long method-chain
    /// wraps (`unparse(parse(unparse(x)))` can re-wrap differently). The
    /// snapshot files are read back through parse→unparse, so normalize the
    /// freshly generated side through one extra round-trip to compare (and
    /// store) the same fixed point.
    fn unparse_fixed_point(file: &syn::File) -> String {
        let once = prettyplease::unparse(file);
        let reparsed = syn::parse_file(&once).expect("prettyplease output should reparse");
        prettyplease::unparse(&reparsed)
    }

    // Guardrail: a domain model whose shape no SQL classifier handles must
    // fail generation loudly instead of silently getting no persistence.
    #[test]
    fn errors_on_model_without_persistence_shape() {
        let umbrella = quote! {
            #[derive(Debug, Serialize, Deserialize)]
            pub enum TestApi {
                ExistingVariant,
            }
        };
        let err = generate_core_api_impl(
            umbrella,
            quote!(scan: ["../tests/unpersistable_model_file"],),
        )
        .expect_err("unclassifiable model must fail generation");
        assert!(
            err.to_string().contains("matches no SQL persistence shape"),
            "unexpected error: {err}"
        );
    }

    // Scenario: a model implements `DomainModel` by hand – the generated
    // `api` module writes that impl for every model. The error names the
    // impl and its file.
    #[test]
    fn refuses_a_hand_written_domain_model() {
        let umbrella = quote! {
            #[derive(Debug, Serialize, Deserialize)]
            pub enum TestApi {
                ExistingVariant,
            }
        };
        let err =
            generate_core_api_impl(umbrella, quote!(scan: ["../tests/hand_written_model_file"]))
                .expect_err("a hand-written impl must fail generation");
        assert!(
            err.to_string().contains(
                "`impl DomainModel for HandWrittenModel {}` in `../tests/hand_written_model_file/mod.rs`"
            ),
            "unexpected error: {err}"
        );
    }

    // Scenario: a query that borrows nothing of a model – no `self`, no
    // model, no field – holds no model lock: it takes the gallery by its read
    // view, `&mut`, and reads a photo; the query arm takes the gallery's
    // write lock and locks no model.
    #[test]
    fn a_query_that_borrows_no_model_takes_a_read_view() {
        let umbrella = quote! {
            #[derive(Debug, Serialize, Deserialize)]
            pub enum TestApi {}
        };
        let generated = generate_core_api_impl(
            umbrella,
            quote!(
                scan: ["../tests/read_query_free_file"],
                effects: ["../tests/effect_gallery_file/mod.rs"],
            ),
        )
        .expect("a model-free query takes a read view")
        .to_string();
        let lock = quote!(let mut _cap_gallery_effects = app_capabilities.gallery_effects.write();)
            .to_string();
        assert!(generated.contains(&lock), "{generated}");
        let call = quote!(AlbumModel::photo_bytes(&mut *_cap_gallery_effects, id)).to_string();
        assert!(generated.contains(&call), "{generated}");
    }

    // Scenario: if a query takes a model lock, only quick capabilities can
    // be called. A query that borrows its model (`&self`) and takes the
    // gallery by its read view is refused; the message says why and names
    // the inline view.
    #[test]
    fn a_query_that_borrows_a_model_takes_no_read_view() {
        let umbrella = quote! {
            #[derive(Debug, Serialize, Deserialize)]
            pub enum TestApi {}
        };
        let err = generate_core_api_impl(
            umbrella,
            quote!(
                scan: ["../tests/read_query_locked_file"],
                effects: ["../tests/effect_gallery_file/mod.rs"],
            ),
        )
        .expect_err("a read view under a model lock is refused")
        .to_string();
        for named in [
            "Query `AlbumModel::titled_photo`, argument `gallery`: it borrows `AlbumModel`",
            "if a query takes a model lock, only quick capabilities can be called",
            "take its inline view, `&impl InlineGalleryEffects`",
        ] {
            assert!(err.contains(named), "{named}: {err}");
        }
    }

    // Scenario: two models of one name in two files – refused, naming both.
    #[test]
    fn refuses_two_models_of_one_name() {
        let umbrella = quote! {
            #[derive(Debug, Serialize, Deserialize)]
            pub enum TestApi {}
        };
        let err = generate_core_api_impl(
            umbrella,
            quote!(scan: ["../tests/good_source_file", "../tests/good_source_file/mod.rs"]),
        )
        .expect_err("a doubled model must fail generation");
        assert!(
            err.to_string()
                .contains("two domain models are named `MyGoodDomainModel`"),
            "unexpected error: {err}"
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
    // Scenario: an app's model holds a type of an Amboss contract
    // (`PublicKey`); the scan names the contract by its module path, as
    // `effects:` does, and the generator reads the bundled source.
    #[test]
    fn a_referenced_type_is_found_in_an_amboss_contract() {
        let result = generate_core_api_impl(
            quote! {
                #[derive(Debug, Serialize, Deserialize)]
                pub enum TestApi {}
            },
            quote!(
                scan: ["../tests/good_source_file", "amboss_capabilities::secure_hardware"],

            ),
        );
        assert!(result.is_ok(), "{:?}", result.err());
    }

    // Scenario: an app names the crypto contract as an effect by its module
    // path; the generator reads the bundled trait (34 methods, the key
    // types, `Option<KeyPassword>`) and generates the API.
    #[test]
    fn the_crypto_contract_is_an_effect() {
        let result = generate_core_api_impl(
            quote! {
                #[derive(Debug, Serialize, Deserialize)]
                pub enum TestApi {}
            },
            quote!(
                scan: ["../tests/good_source_file"],
                effects: ["amboss_capabilities::crypto"],
            ),
        );
        let generated = result.map(|tokens| tokens.to_string());
        assert!(
            generated
                .as_ref()
                .is_ok_and(|code| code.contains("CryptoEffects")),
            "{:?}",
            generated.err()
        );
    }

    #[test]
    fn generate_all_from_one_good_file_test() {
        let expected_file = syn::parse_file(include_str!("../../tests/expected_core/one_file.rs"))
            .expect("expected one-file snapshot should parse");
        let expected = prettyplease::unparse(&expected_file);

        let actual_umbrella_enum = quote! {
            #[derive(Debug, Serialize, Deserialize)]
            pub enum TestApi {
                ExistingVariant,
                ExistingTupleVariant(u8),
                ExistingStructVariant { name: String },
            }
        };

        let result = generate_core_api_impl(
            actual_umbrella_enum,
            quote!(scan: ["../tests/good_source_file"],),
        )
        .expect("a rust file at the specified location");
        let actual_file: syn::File =
            syn::parse2(result).expect("generated one-file API should parse");
        let actual = unparse_fixed_point(&actual_file);
        let snapshot_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("tests")
            .join("expected_core")
            .join("one_file.rs");
        std::fs::write(&snapshot_path, &actual).expect("write updated one-file snapshot");
        assert_eq!(expected, actual);
    }

    #[test]
    fn generate_all_from_two_files_test() {
        let expected_file = syn::parse_file(include_str!("../../tests/expected_core/two_files.rs"))
            .expect("expected two-files snapshot should parse");
        let expected = prettyplease::unparse(&expected_file);

        let actual_umbrella_enum = quote! {
            #[derive(Debug, Serialize, Deserialize)]
            pub enum TestApi {
                ExistingVariant,
                ExistingTupleVariant(u8),
                ExistingStructVariant { name: String },
            }
        };

        let result = generate_core_api_impl(
            actual_umbrella_enum,
            quote!(scan: ["../tests/good_source_file", "../tests/second_model_file"],),
        )
        .expect("no rust files at the specified locations");
        let actual_file: syn::File =
            syn::parse2(result).expect("generated two-files API should parse");
        let actual = unparse_fixed_point(&actual_file);
        let snapshot_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("tests")
            .join("expected_core")
            .join("two_files.rs");
        std::fs::write(&snapshot_path, &actual).expect("write updated two-files snapshot");
        assert_eq!(expected, actual);
    }

    #[test]
    fn generate_all_from_three_files_test() {
        let expected_file =
            syn::parse_file(include_str!("../../tests/expected_core/three_files.rs"))
                .expect("expected three-files snapshot should parse");
        let expected = prettyplease::unparse(&expected_file);
        let actual_umbrella_enum = parse_quote!(
            #[derive(Debug, Serialize, Deserialize)]
            pub enum TestApi {
                ExistingVariant,
                ExistingTupleVariant(u8),
                ExistingStructVariant { name: String },
            }
        );
        let result = generate_core_api_impl(
            actual_umbrella_enum,
            quote!(scan: ["../tests/good_source_file", "../tests/second_model_file", "../tests/third_model_file"],)
        )
        .expect("no rust files at the specified locations");
        let actual_file: syn::File =
            syn::parse2(result).expect("generated three-files API should parse");
        let actual = unparse_fixed_point(&actual_file);
        let snapshot_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("tests")
            .join("expected_core")
            .join("three_files.rs");
        std::fs::write(&snapshot_path, &actual).expect("write updated three-files snapshot");
        assert_eq!(expected, actual);
    }

    // Scenario: the scanned crate holds no struct deriving `Model` – the
    // macro's own crate. Refused, saying what a model is.
    #[test]
    fn test_generate_core_api_impl_no_model_struct() {
        let umbrella_event_enum = quote! {
            #[derive(Debug, Serialize, Deserialize)]
            enum UmbrellaApi{}
        };
        let err = generate_core_api_impl(umbrella_event_enum, quote! {})
            .expect_err("a crate without a model must fail generation");
        assert!(
            err.to_string().contains("found no domain model below"),
            "unexpected error: {err}"
        );
    }
    #[test]
    #[should_panic(expected = "generate_core_api is declared on an `enum …Api`")]
    fn test_generate_core_api_impl_wrong_umbrella_event_enum() {
        let umbrella_enum_no_event_name = quote! {
            enum Umbrella {}
        };
        let _ = generate_core_api_impl(umbrella_enum_no_event_name, quote! {});
    }
    #[test]
    fn generate_all_from_three_files_with_effects_test() {
        let expected_file = syn::parse_file(include_str!(
            "../../tests/expected_core/three_files_with_effects.rs"
        ))
        .expect("expected three-files-with-effects snapshot should parse");
        let expected = prettyplease::unparse(&expected_file);
        let actual_umbrella_enum = parse_quote!(
            #[derive(Debug, Serialize, Deserialize)]
            pub enum TestApi {
                ExistingVariant,
                ExistingTupleVariant(u8),
                ExistingStructVariant { name: String },
            }
        );
        let result = generate_core_api_impl(
            actual_umbrella_enum,
            quote!(scan: ["../tests/good_source_file", "../tests/second_model_file", "../tests/third_model_file"], effects: [
                "../tests/effect_crypto_file/mod.rs",
                "../tests/effect_of_something_file/mod.rs",
            ]),
        )
        .expect("no rust files at the specified locations");
        let actual_file: syn::File =
            syn::parse2(result).expect("generated three-files-with-effects API should parse");
        let actual = unparse_fixed_point(&actual_file);
        let snapshot_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("tests")
            .join("expected_core")
            .join("three_files_with_effects.rs");
        std::fs::write(&snapshot_path, &actual)
            .expect("write updated three-files-with-effects snapshot");
        assert_eq!(expected, actual);
    }
}
