use log::debug;
use parse_rust_file_macro::parsing::extract_type::PascalCaseIdent;
use parse_rust_file_macro::parsing::extract_type::SnakeCaseIdent;
use proc_macro2::{Ident, TokenStream};
use quote::{format_ident, quote};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use syn::{ItemEnum, ItemImpl, Path, Type, TypeParamBound, Variant, parse_quote};

use crate::generating::cqrs_data::{ArgSource, Cqrs, CqrsSig, Receiver};
use crate::generating::generate_event_outcome::field_flag_ident;
use crate::parsing::basic_parsing::ParsedModel;
use crate::parsing::parse_effects::ParsedEffect;
use crate::two_phase::{CommitMode, TwoPhaseCommand};

/// CQRS calls of one model
pub struct CqrsApi {
    pub base_path: Path,
    pub commands_api: Option<CqrsCommandsApi>,
    pub queries_api: Option<CqrsQueriesApi>,
}
pub struct CqrsCommandsApi {
    pub commands_enum: ItemEnum,
    pub commands_impl: ItemImpl,
}
pub struct CqrsQueriesApi {
    pub queries_enum: ItemEnum,
    pub queries_enum_outcome: ItemEnum,
    pub queries_impl: ItemImpl,
}

impl quote::ToTokens for CqrsApi {
    fn to_tokens(&self, tokens: &mut TokenStream) {
        if let Some(command_api) = &self.commands_api {
            command_api.commands_enum.to_tokens(tokens);
            command_api.commands_impl.to_tokens(tokens);
        }
        if let Some(query_api) = &self.queries_api {
            query_api.queries_enum.to_tokens(tokens);
            query_api.queries_enum_outcome.to_tokens(tokens);
            query_api.queries_impl.to_tokens(tokens);
        }
    }
}

/// Derive a `.rs` file location from a module path (e.g. `app_core::domain::todo_model` -> `app_core/src/domain/todo_model.rs`).
pub fn module_path_to_file_location(path: &Path) -> String {
    let segments: Vec<String> = path
        .segments
        .iter()
        .map(|seg| seg.ident.to_string())
        .collect();
    if segments.is_empty() {
        panic!("Module path must contain at least one segment");
    }

    let mut iter = segments.into_iter();
    let first = iter.next().expect("segments not empty");

    let mut file_path = PathBuf::new();
    if first != "crate" {
        file_path.push(first);
    }
    file_path.push("src");
    for seg in iter {
        file_path.push(seg);
    }
    file_path.set_extension("rs");
    file_path
        .to_str()
        .unwrap_or_else(|| panic!("Cannot convert path to string: {:?}", file_path))
        .to_string()
}

pub(crate) fn generate_cqrs_api_for_all_models(
    parsed_models: &[ParsedModel],
    parsed_effects: &[ParsedEffect],
    two_phase: &[TwoPhaseCommand],
) -> Vec<CqrsApi> {
    let all_capability_traits: Vec<PascalCaseIdent> = parsed_effects
        .iter()
        .map(|effect| effect.trait_ident.clone())
        .collect();
    parsed_models
        .iter()
        .map(|model| generate_cqrs_api(model, parsed_models, &all_capability_traits, two_phase))
        .collect()
}

pub fn generate_cqrs_api(
    model: &ParsedModel,
    all_models: &[ParsedModel],
    all_capability_traits: &[PascalCaseIdent],
    two_phase: &[TwoPhaseCommand],
) -> CqrsApi {
    let all_domain_idents: Vec<PascalCaseIdent> =
        all_models.iter().map(|model| model.ident.clone()).collect();
    let commands_api = (!model.cqrs_commands.is_empty()).then(|| CqrsCommandsApi {
        commands_enum: generate_cqrs_enum(&model.ident, &model.cqrs_commands),
        commands_impl: generate_cqrs_commands_impl(
            &model.ident,
            &model.cqrs_commands,
            &all_domain_idents,
            all_capability_traits,
            two_phase,
        ),
    });
    let queries_api = (!model.cqrs_queries.is_empty()).then(|| CqrsQueriesApi {
        queries_enum: generate_cqrs_enum(&model.ident, &model.cqrs_queries),
        queries_impl: generate_cqrs_queries_impl(
            &model.ident,
            &model.cqrs_queries,
            &all_domain_idents,
            all_capability_traits,
        ),
        queries_enum_outcome: generate_cqrs_query_outcome_enum(&model.ident, &model.cqrs_queries),
    });

    CqrsApi {
        base_path: model.base_path.clone(),
        commands_api,
        queries_api,
    }
}

pub(crate) fn generate_cqrs_enum(
    domain_model_struct_ident: &PascalCaseIdent,
    cqrs_fns: &[Cqrs],
) -> ItemEnum {
    // all cqrs_fns should be of the same kind
    let cqrs_kind = cqrs_fns
        .first()
        .expect("Cqrs fns not be empty")
        .kind_to_string();
    let enum_ident: PascalCaseIdent = format!("{domain_model_struct_ident}{cqrs_kind}").into();

    let enum_variants: Vec<Variant> = cqrs_fns
        .iter()
        .map(|cqrs_fn| {
            if cqrs_fn.kind_to_string() != cqrs_kind {
                panic!("Cqrs_fn provided need to be all of the same kind!");
            } else {
                generate_cqrs_enum_variants(cqrs_fn.signature())
            }
        })
        .collect();
    // A command is a value, as the event that wraps it.
    let derives = if cqrs_kind == "Command" {
        quote!(Clone, Debug, Serialize, Deserialize)
    } else {
        quote!(Debug, Serialize, Deserialize)
    };
    let code = parse_quote! {
        #[derive(#derives)]
        pub enum #enum_ident {
            #(#enum_variants),*
        }
    };
    debug!("\n\n{:#?}\n\n", code);
    code
}

pub(crate) fn generate_cqrs_query_outcome_enum(
    domain_model_ident: &PascalCaseIdent,
    cqrs_querries: &[Cqrs],
) -> ItemEnum {
    let enum_ident = PascalCaseIdent::from(format!("{domain_model_ident}QueryOutcome"));
    let enum_variants: Vec<TokenStream> = cqrs_querries
        .iter()
        .map(|cqrs_fn| {
            if let Cqrs::CqrsQuery(sig) = cqrs_fn {
                let variant_ident = PascalCaseIdent::from(sig.fn_ident.clone());
                let tipe = &sig.output;
                quote!(#variant_ident(#tipe))
            } else {
                panic!("please provide cqrs queries only!")
            }
        })
        .collect();

    parse_quote!(
        #[derive(Debug, Serialize, Deserialize)]
        pub enum #enum_ident{
            #(#enum_variants),*
        }
    )
}

/// generates impl Event for CqrsEnum
fn generate_cqrs_commands_impl(
    domain_model_struct_ident: &PascalCaseIdent,
    cqrs_commands: &[Cqrs],
    all_domain_models: &[PascalCaseIdent],
    all_capability_traits: &[PascalCaseIdent],
    two_phase: &[TwoPhaseCommand],
) -> ItemImpl {
    if cqrs_commands
        .iter()
        .any(|cqrs_fn| matches!(cqrs_fn, Cqrs::CqrsQuery(_)))
    {
        panic!("cqrs_commands provided contains a cqrs query!");
    }
    let domain_model_var: SnakeCaseIdent = (*domain_model_struct_ident).clone().into();
    let cqrs_match_variants = generate_cqrs_impl_match_variant(
        domain_model_struct_ident,
        &domain_model_var,
        cqrs_commands,
        all_domain_models,
        all_capability_traits,
        two_phase,
    );
    let capabilities_binding = capabilities_binding(
        collect_command_lock_targets(
            domain_model_struct_ident,
            cqrs_commands,
            all_domain_models,
            all_capability_traits,
            None,
        )
        .iter(),
    );
    let enum_ident: PascalCaseIdent = format!("{}Command", domain_model_struct_ident).into();
    parse_quote! {
        impl Event for #enum_ident{
            fn process<Capabilities: runtime_api::AppCapabilities>(
                self,
                app_state: &AppState,
                capabilities: &Capabilities,
            ) -> Result<EventOutcome, ProcessingError> {
                #capabilities_binding
                let result = match self {
                    #(#cqrs_match_variants,)*
                };
                Ok(result)
            }
        }
    }
}

/// generates impl Query for CqrsEnum
fn generate_cqrs_queries_impl(
    domain_model_struct_ident: &PascalCaseIdent,
    cqrs_queries: &[Cqrs],
    all_domain_models: &[PascalCaseIdent],
    all_capability_traits: &[PascalCaseIdent],
) -> ItemImpl {
    if cqrs_queries
        .iter()
        .any(|cqrs_fn| matches!(cqrs_fn, Cqrs::CqrsCommand(_)))
    {
        panic!("cqrs_queries provided contains a cqrs command!");
    }
    let domain_model_var: SnakeCaseIdent = (*domain_model_struct_ident).clone().into();
    let cqrs_match_variants = generate_cqrs_impl_match_variant(
        domain_model_struct_ident,
        &domain_model_var,
        cqrs_queries,
        all_domain_models,
        all_capability_traits,
        &[],
    );
    let capabilities_binding = capabilities_binding(
        collect_command_lock_targets(
            domain_model_struct_ident,
            cqrs_queries,
            all_domain_models,
            all_capability_traits,
            None,
        )
        .iter(),
    );
    let enum_ident = PascalCaseIdent::from(format!("{}Query", domain_model_struct_ident));
    parse_quote! {
        impl Query for #enum_ident {
            fn process<Capabilities: runtime_api::AppCapabilities>(
                self,
                app_state: &AppState,
                capabilities: &Capabilities,
            ) -> Result<QueryOutcome, ProcessingError> {
                #capabilities_binding
                match self {
                    #(#cqrs_match_variants,)*
                }
            }
        }
    }
}

// helper fns

fn generate_cqrs_enum_variants(cqrs_fn_sig: &CqrsSig) -> Variant {
    let enum_variant: PascalCaseIdent = cqrs_fn_sig.fn_ident.clone().into();
    let args_type = cqrs_fn_sig
        .input
        .iter()
        .filter(|arg| arg.is_event_arg())
        .map(|arg| &arg.tipe)
        .collect::<Vec<_>>();

    if args_type.is_empty() {
        parse_quote!(#enum_variant)
    } else {
        let args = args_type.iter();
        parse_quote!(#enum_variant (#(#args),*))
    }
}

/// The locks one command or query takes, and the guards its call reads
/// them through: its own model, the models its signature names and — for a
/// command — its capabilities. Nothing another command or query of the same
/// model needs.
struct ArmLocks {
    statements: Vec<TokenStream>,
    model_guards: HashMap<String, Ident>,
    capability_guards: HashMap<String, Ident>,
    /// The models taken under their write lock, by name.
    write_locked: Vec<String>,
}

fn arm_locks(
    domain_model_struct_ident: &PascalCaseIdent,
    cqrs: &Cqrs,
    all_domain_models: &[PascalCaseIdent],
    all_capability_traits: &[PascalCaseIdent],
) -> ArmLocks {
    let targets = collect_command_lock_targets(
        domain_model_struct_ident,
        std::slice::from_ref(cqrs),
        all_domain_models,
        all_capability_traits,
        None,
    );
    ArmLocks {
        statements: targets
            .iter()
            .map(generate_command_lock_statement)
            .collect(),
        model_guards: guards_of(&targets, true),
        capability_guards: guards_of(&targets, false),
        write_locked: targets
            .iter()
            .filter(|target| target.lock_access == LockAccess::Write)
            .filter_map(|target| match &target.source {
                CommandLockSource::Model { pascal_ident, .. } => Some(pascal_ident.to_string()),
                CommandLockSource::Capability { .. } => None,
            })
            .collect(),
    }
}

/// The guard of each model (`models`) or capability a set of lock targets
/// takes, by name.
fn guards_of(targets: &[CommandLockTarget], models: bool) -> HashMap<String, Ident> {
    targets
        .iter()
        .filter_map(|target| match &target.source {
            CommandLockSource::Model { pascal_ident, .. } if models => {
                Some((pascal_ident.to_string(), target.guard_ident.clone()))
            }
            CommandLockSource::Capability { trait_ident, .. } if !models => {
                Some((trait_ident.to_string(), target.guard_ident.clone()))
            }
            _ => None,
        })
        .collect()
}

/// The statement that reaches the app's capabilities, when a command or
/// query of the set takes one.
pub(crate) fn capabilities_binding<'a>(
    mut targets: impl Iterator<Item = &'a CommandLockTarget>,
) -> TokenStream {
    if targets.any(|target| {
        matches!(&target.source, CommandLockSource::Capability { trait_ident, .. }
            if trait_ident.to_string() != JOB_RUN)
    }) {
        quote!(let app_capabilities = capabilities.as_app_capabilities();)
    } else {
        quote!()
    }
}

/// generates impl Event/Query for CqrsEnum
/// internal helper fn
fn generate_cqrs_impl_match_variant(
    domain_model_struct_ident: &PascalCaseIdent,
    domain_model_var: &SnakeCaseIdent,
    cqrs: &[Cqrs],
    all_domain_models: &[PascalCaseIdent],
    all_capability_traits: &[PascalCaseIdent],
    two_phase: &[TwoPhaseCommand],
) -> Vec<TokenStream> {
    let enum_ident: PascalCaseIdent = format!(
        "{domain_model_struct_ident}{}",
        cqrs.first()
            .expect("there should be at least one cqrs_fn")
            .kind_to_string()
    )
    .into();

    cqrs.iter()
        .map(|cqrs| {
            let fn_ident = &cqrs.signature().fn_ident;
            let enum_variant = PascalCaseIdent::from(fn_ident.clone());
            let ArmLocks {
                statements: lock_statements,
                model_guards: model_guard_map,
                capability_guards: capability_guard_map,
                write_locked,
            } = arm_locks(
                domain_model_struct_ident,
                cqrs,
                all_domain_models,
                all_capability_traits,
            );

            let args_ident: Vec<&SnakeCaseIdent> = cqrs
                .signature()
                .input
                .iter()
                .filter(|arg| arg.is_event_arg())
                .map(|arg| &arg.ident)
                .collect();

            let lhs = if args_ident.is_empty() {
                quote! {
                    #enum_ident::#enum_variant
                }
            } else {
                quote! {
                    #enum_ident::#enum_variant ( #(#args_ident),*)
                }
            };
            let query_outcome_ident =
                PascalCaseIdent::from(format!("{domain_model_struct_ident}QueryOutcome"));
            let own_model = domain_model_struct_ident.to_string();
            let own_written = write_locked.contains(&own_model);
            // The fields a call takes come out of what `Persisted` hands
            // out of their model, behind the key – once per model, so
            // `&mut f.a, &f.b` borrow disjoint fields of one handout. It is
            // taken in the call, where the own model is the step's.
            let mut field_models: std::collections::BTreeMap<String, bool> =
                std::collections::BTreeMap::new();
            for field in cqrs.signature().input.iter().filter_map(|arg| arg.field()) {
                *field_models.entry(field.model.to_string()).or_default() |= field.mutable;
            }
            let field_handouts: Vec<TokenStream> = field_models
                .iter()
                .map(|(model, mutable)| {
                    let guard_ident = model_guard_map
                        .get(model)
                        .expect("Guard map should contain the field's model");
                    let fields_ident = format_ident!("{guard_ident}_fields");
                    if *mutable {
                        quote!(let #fields_ident = #guard_ident.amboss_fields_mut(FieldKey { _sealed: () });)
                    } else {
                        quote!(let #fields_ident = #guard_ident.amboss_fields(FieldKey { _sealed: () });)
                    }
                })
                .collect();
            let call_args: Vec<TokenStream> = cqrs
                .signature()
                .input
                .iter()
                .map(|arg| match &arg.source {
                    ArgSource::Event => {
                        let ident: Ident = arg.ident.clone().into();
                        quote!(#ident)
                    }
                    ArgSource::Field(field) => {
                        let guard_ident = model_guard_map
                            .get(&field.model.to_string())
                            .expect("Guard map should contain the field's model");
                        let holder = format_ident!("{guard_ident}_fields");
                        let name = &field.field;
                        if field.mutable {
                            quote!(&mut *#holder.#name)
                        } else {
                            quote!(&*#holder.#name)
                        }
                    }
                    ArgSource::ByType => {
                        if let Some(dependency) = detect_model_dependency_type(
                            &arg.tipe,
                            all_domain_models,
                            domain_model_struct_ident,
                        ) {
                            let guard_ident = model_guard_map
                                .get(&dependency.domain_ident.to_string())
                                .expect("Guard map should contain dependency");
                            if dependency.access == LockAccess::Write {
                                quote!(&mut *#guard_ident)
                            } else {
                                quote!(&*#guard_ident)
                            }
                        } else {
                            let dependency =
                                detect_capability_dependency_type(&arg.tipe, all_capability_traits)
                                    .expect("a borrowed argument is a model or a capability");
                            let guard_ident = capability_guard_map
                                .get(&dependency.trait_ident.to_string())
                                .expect("Guard map should contain capability dependency");
                            if dependency.access == LockAccess::Write {
                                quote!(&mut *#guard_ident)
                            } else {
                                quote!(&*#guard_ident)
                            }
                        }
                    }
                })
                .collect();
            let changed = changed_models(domain_model_struct_ident, cqrs, all_domain_models);
            let two_phase_mode = two_phase
                .iter()
                .find(|command| {
                    command.model.to_string() == domain_model_struct_ident.to_string()
                        && command.command == fn_ident.to_string()
                })
                .map(|command| command.mode);
            if let (Cqrs::CqrsCommand(_), Some(mode)) = (cqrs, two_phase_mode) {
                return two_phase_arm(TwoPhaseArm {
                    lhs: &lhs,
                    model: domain_model_struct_ident,
                    model_var: domain_model_var,
                    fn_ident,
                    cqrs,
                    call_args: &call_args,
                    shell_args: &args_ident,
                    all_domain_models,
                    all_capability_traits,
                    mode,
                    changed: &changed,
                });
            }
            // A function borrowing its model whole is called on it; one
            // that borrows fields or nothing of it, on the model's type.
            let model_type: Ident = domain_model_struct_ident.clone().into();
            let call = match cqrs.signature().receiver {
                Receiver::Ref | Receiver::RefMut => {
                    quote!(#domain_model_var.#fn_ident( #(#call_args),*))
                }
                Receiver::None => quote!(#model_type::#fn_ident( #(#call_args),*)),
            };
            let call = if field_handouts.is_empty() {
                call
            } else {
                quote!(({ #(#field_handouts)* #call }))
            };
            match cqrs {
                // The domain call goes through `run_step`: in a job run
                // a panic of the step is caught and the model put back as
                // it was – the run fails, nothing the model held is lost.
                // A command that does not write its own model has nothing
                // of it to put back. What it borrowed `&mut` is what it
                // changed, once `Ok`.
                Cqrs::CqrsCommand(_) => {
                    let (step_model, step_param) = if own_written {
                        (quote!(&mut *#domain_model_var), quote!(#domain_model_var))
                    } else {
                        (quote!(&mut ()), quote!(_))
                    };
                    quote! {
                        #lhs => {
                            #(#lock_statements)*
                            amboss_core::run_step(
                                #step_model,
                                |message| ProcessingError::StepPanicked { message },
                                |#step_param| {
                                    #call
                                        .map_err(ProcessingError::from)
                                },
                            )?
                            .changed(#changed)
                        }
                    }
                }
                Cqrs::CqrsQuery(_) => quote! {
                    #lhs => {
                        #(#lock_statements)*
                        let result = #call?;
                        Ok(#query_outcome_ident :: #enum_variant(result).into())
                    }
                },
            }
        })
        .collect()
}

/// The flags of what a command changes once it returns `Ok`: its own
/// model when it borrows it `&mut self`, every other model it borrows
/// `&mut`, and every field it borrows `&mut` – a query nothing.
fn changed_models(
    model: &PascalCaseIdent,
    cqrs: &Cqrs,
    all_domain_models: &[PascalCaseIdent],
) -> TokenStream {
    let Cqrs::CqrsCommand(signature) = cqrs else {
        return quote!([] as [UpdatedModelsFlag; 0]);
    };
    let own: Option<Ident> = (signature.receiver == Receiver::RefMut).then(|| model.clone().into());
    let borrowed_mut = signature.input.iter().filter_map(|arg| match &arg.source {
        ArgSource::Event => None,
        ArgSource::Field(field) => field
            .mutable
            .then(|| field_flag_ident(&field.model, &field.field)),
        ArgSource::ByType => {
            let dependency = detect_model_dependency_type(&arg.tipe, all_domain_models, model)?;
            (dependency.access == LockAccess::Write).then(|| dependency.domain_ident.into())
        }
    });
    let flags: Vec<Ident> = own.into_iter().chain(borrowed_mut).collect();
    quote!([#(UpdatedModelsFlag::#flags),*])
}

/// What the dispatch arm of a `#[two_phase]` command is made of.
struct TwoPhaseArm<'a> {
    lhs: &'a TokenStream,
    model: &'a PascalCaseIdent,
    model_var: &'a SnakeCaseIdent,
    fn_ident: &'a SnakeCaseIdent,
    cqrs: &'a Cqrs,
    call_args: &'a [TokenStream],
    shell_args: &'a [&'a SnakeCaseIdent],
    all_domain_models: &'a [PascalCaseIdent],
    all_capability_traits: &'a [PascalCaseIdent],
    mode: CommitMode,
    /// The models the command changes once it returns `Ok`: its own.
    changed: &'a TokenStream,
}

/// The dispatch of a `#[two_phase]` command (`crate::two_phase`): its
/// capabilities locked for both phases; the computing phase under read
/// locks of every model it names; then the own model's write lock and the
/// writing phase. `commit!()` compares the revisions of the models read
/// before and after – changed, the command runs again, at most
/// `amboss_core::TWO_PHASE_TRIES` times, then once wholly under the write
/// lock (the shell's arguments cloned for each try). `commit!(always)`
/// commits without comparing.
fn two_phase_arm(arm: TwoPhaseArm) -> TokenStream {
    let only_this = std::slice::from_ref(arm.cqrs);
    let targets = |access| {
        collect_command_lock_targets(
            arm.model,
            only_this,
            arm.all_domain_models,
            arm.all_capability_traits,
            Some(access),
        )
    };
    let reading = targets(LockAccess::Read);
    let writing = targets(LockAccess::Write);
    let is_capability =
        |target: &&CommandLockTarget| matches!(target.source, CommandLockSource::Capability { .. });
    let capability_locks = reading
        .iter()
        .filter(is_capability)
        .map(generate_command_lock_statement)
        .collect::<Vec<_>>();
    let read_locks = reading
        .iter()
        .filter(|target| !is_capability(target))
        .map(generate_command_lock_statement)
        .collect::<Vec<_>>();
    let write_locks = writing
        .iter()
        .filter(|target| !is_capability(target))
        .map(generate_command_lock_statement)
        .collect::<Vec<_>>();
    let read_fields = reading
        .iter()
        .filter_map(|target| match &target.source {
            CommandLockSource::Model { field_ident, .. } => Some(field_ident.clone()),
            CommandLockSource::Capability { .. } => None,
        })
        .collect::<Vec<_>>();
    let lhs = arm.lhs;
    let changed = arm.changed;
    let model_var: Ident = arm.model_var.clone().into();
    let fn_ident: Ident = arm.fn_ident.clone().into();
    let model_name = arm.model.to_string();
    let command_name = format!("{}::{}", arm.model, arm.fn_ident);
    let write_own = quote! {
        let mut #model_var = app_state.#model_var.write().map_err(|_| ProcessingError::ModelRecovering { model: #model_name.to_string() })?;
    };
    let raise_own = quote! {
        app_state.revisions.#model_var.fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
    };
    match arm.mode {
        CommitMode::Always => {
            let call_args = arm.call_args;
            quote! {
                #lhs => {
                    #(#capability_locks)*
                    let prepared = {
                        #(#read_locks)*
                        #model_var.#fn_ident( #(#call_args),*)?
                    };
                    #write_own
                    #raise_own
                    prepared.commit(&mut *#model_var)?.changed(#changed)
                }
            }
        }
        CommitMode::Checked => {
            let shell_args = arm
                .shell_args
                .iter()
                .map(|arg| arg.to_string())
                .collect::<Vec<_>>();
            let call_args = arm
                .call_args
                .iter()
                .map(|arg| {
                    if shell_args.contains(&arg.to_string()) {
                        quote!(::std::clone::Clone::clone(&#arg))
                    } else {
                        arg.clone()
                    }
                })
                .collect::<Vec<_>>();
            let revisions = quote! {
                [#(app_state.revisions.#read_fields.load(::std::sync::atomic::Ordering::SeqCst)),*]
            };
            quote! {
                #lhs => {
                    #(#capability_locks)*
                    let mut tries = 0;
                    loop {
                        if tries == amboss_core::TWO_PHASE_TRIES {
                            log::info!("[two-phase] {} found its models changed {} times: runs under the write lock", #command_name, tries);
                            #(#write_locks)*
                            let prepared = #model_var.#fn_ident( #(#call_args),*)?;
                            break prepared.commit(&mut *#model_var)?.changed(#changed);
                        }
                        tries += 1;
                        let (prepared, seen) = {
                            #(#read_locks)*
                            (#model_var.#fn_ident( #(#call_args),*)?, #revisions)
                        };
                        #write_own
                        if #revisions == seen {
                            #raise_own
                            break prepared.commit(&mut *#model_var)?.changed(#changed);
                        }
                        log::debug!("[two-phase] {} found its models changed since its computation: runs again", #command_name);
                    }
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LockAccess {
    Read,
    Write,
}

impl LockAccess {
    fn max(self, other: Self) -> Self {
        match (self, other) {
            (LockAccess::Write, _) | (_, LockAccess::Write) => LockAccess::Write,
            _ => LockAccess::Read,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct CommandLockTarget {
    pub(crate) source: CommandLockSource,
    pub(crate) guard_ident: Ident,
    pub(crate) lock_access: LockAccess,
    sort_key: String,
}

#[derive(Debug, Clone)]
pub(crate) enum CommandLockSource {
    Model {
        pascal_ident: PascalCaseIdent,
        field_ident: Ident,
    },
    Capability {
        trait_ident: PascalCaseIdent,
        field_ident: Ident,
    },
}

#[derive(Debug, Clone)]
struct ModelArgumentDependency {
    domain_ident: PascalCaseIdent,
    access: LockAccess,
}

#[derive(Debug, Clone)]
pub(crate) struct CapabilityArgumentDependency {
    pub(crate) trait_ident: PascalCaseIdent,
    pub(crate) access: LockAccess,
    /// Taken as the trait itself, or as one of the views
    /// `#[amboss_generator::capability]` makes of it.
    pub(crate) taken: Taken,
}

/// How a function takes a capability: what it can call on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Taken {
    /// The trait itself (`&impl ClockEffects`): every method of it.
    Whole,
    /// Its inline view (`&impl InlineCryptoEffects`): its
    /// `#[effect(inline)]` methods only.
    InlineView,
    /// Its read view (`&mut impl ReadMediaLibraryEffects`): its
    /// `#[effect(inline)]` and `#[effect(read)]` methods.
    ReadView,
}

/// The name of a capability trait's inline view – the trait
/// `#[amboss_generator::capability]` puts beside it, holding its
/// `#[effect(inline)]` methods only.
pub(crate) const INLINE_VIEW_PREFIX: &str = "Inline";

/// The name of a capability trait's read view – the trait
/// `#[amboss_generator::capability]` puts beside it, holding its
/// `#[effect(inline)]` and `#[effect(read)]` methods.
pub(crate) const READ_VIEW_PREFIX: &str = "Read";

/// The kinds of methods a capability trait has: what decides how a
/// function may take it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct CapabilityKinds {
    /// It has an `#[effect(inline)]` method (it has an inline view).
    pub(crate) inline: bool,
    /// It has an `#[effect(read)]` method (it has a read view).
    pub(crate) read: bool,
    /// Every method is inline: the trait itself is its inline view.
    pub(crate) only_inline: bool,
    /// Every method is inline or a read: the trait itself is its read view.
    pub(crate) only_inline_or_read: bool,
}

/// Where a function that takes a capability is called – what it may call
/// of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CalledFrom {
    /// Under model locks: a command, a job's check, a query or a view that
    /// borrows a model – quick calls only, the inline methods.
    ModelLocks,
    /// Within a frame, on the shell's thread: a shell function – quick
    /// calls only, the inline methods.
    Frame,
    /// Under no model lock: a view or a query that borrows no model – the
    /// inline methods and the reads.
    NoModelLock,
}

/// Why a function may not take `capability` as written, called from
/// `called_from`. None: it may.
///
/// Under a model lock (and within a frame) only quick capabilities can be
/// called: the trait whose every method is inline, or its inline view.
/// Under no model lock – a view or a query that borrows no model – also the
/// reads: the read view, or the trait whose every method is inline or a
/// read. A write or an action is a method of neither view.
pub(crate) fn capability_argument_refusal(
    capability: &CapabilityArgumentDependency,
    kinds: CapabilityKinds,
    called_from: CalledFrom,
) -> Option<String> {
    let name = &capability.trait_ident;
    let inline_module = crate::inline_view::view_module(&name.clone().into());
    let read_module = crate::inline_view::read_view_module(&name.clone().into());
    let take_inline_view = format!(
        "take its inline view, `&impl {INLINE_VIEW_PREFIX}{name}` \
         (`{inline_module}::{INLINE_VIEW_PREFIX}{name}`, made by \
         `#[amboss_generator::capability]` on the trait) – it has the inline methods only"
    );
    match called_from {
        CalledFrom::ModelLocks | CalledFrom::Frame if capability.taken == Taken::ReadView => {
            let (place, other) = match called_from {
                CalledFrom::Frame => (
                    "a shell function is called within a frame, on the shell's thread",
                    format!(
                        "read in a view that borrows no model (it may take `&impl \
                         {READ_VIEW_PREFIX}{name}`)"
                    ),
                ),
                _ => (
                    "it is called under the model locks: if a query takes a model lock, only \
                     quick capabilities can be called",
                    "read in a view or a query that borrows no model – it may take the read \
                     view –, or trigger the read in a command (`trigger_read__…`)"
                        .to_string(),
                ),
            };
            Some(format!(
                "`{name}` is taken by its read view (`{READ_VIEW_PREFIX}{name}`), whose reads may \
                 take their time, and {place}: {take_inline_view}; or {other}"
            ))
        }
        CalledFrom::ModelLocks | CalledFrom::Frame if !kinds.inline => Some(format!(
            "`{name}` has no `#[effect(inline)]` method, so nothing of it may be called inside \
             the domain call – trigger its reads and actions (`trigger_read__…`, \
             `trigger_action__…`), its writes in a job run"
        )),
        CalledFrom::ModelLocks | CalledFrom::Frame
            if !kinds.only_inline && capability.taken == Taken::Whole =>
        {
            Some(format!(
                "`{name}` has methods that are not `#[effect(inline)]`, and none of those may be \
                 called inside the domain call: {take_inline_view}; trigger the others"
            ))
        }
        CalledFrom::ModelLocks | CalledFrom::Frame => None,
        CalledFrom::NoModelLock if !kinds.inline && !kinds.read => Some(format!(
            "`{name}` has no `#[effect(inline)]` and no `#[effect(read)]` method, so nothing of \
             it may be called in a view or a query – trigger its actions \
             (`trigger_action__…`), its writes in a job run"
        )),
        CalledFrom::NoModelLock if capability.taken == Taken::InlineView && !kinds.inline => {
            Some(format!(
                "`{name}` has no `#[effect(inline)]` method, so it has no inline view: take its \
                 read view, `&impl {READ_VIEW_PREFIX}{name}` (`{read_module}::{READ_VIEW_PREFIX}{name}`)"
            ))
        }
        CalledFrom::NoModelLock if capability.taken == Taken::ReadView && !kinds.read => {
            Some(format!(
                "`{name}` has no `#[effect(read)]` method, so it has no read view: \
                 {take_inline_view}"
            ))
        }
        CalledFrom::NoModelLock
            if capability.taken == Taken::Whole && !kinds.only_inline_or_read && kinds.read =>
        {
            Some(format!(
                "`{name}` has methods that are neither `#[effect(inline)]` nor \
                 `#[effect(read)]` – writes or actions, which no view or query calls: take its \
                 read view, `&impl {READ_VIEW_PREFIX}{name}` \
                 (`{read_module}::{READ_VIEW_PREFIX}{name}`, made by \
                 `#[amboss_generator::capability]` on the trait) – it has the inline and the \
                 read methods only; trigger the others in a command"
            ))
        }
        CalledFrom::NoModelLock
            if capability.taken == Taken::Whole && !kinds.only_inline_or_read =>
        {
            Some(format!(
                "`{name}` has methods that are not `#[effect(inline)]` – writes or actions, which \
                 no view or query calls: {take_inline_view}; trigger the others in a command"
            ))
        }
        CalledFrom::NoModelLock => None,
    }
}

/// The locks a set of commands or queries takes – each model and
/// capability once, at the strongest access any of them needs –, in the
/// order every lock is taken in (models by name, then capabilities). A
/// model is borrowed whole (`&Model`, `&mut Model`, its own by the
/// receiver) or by its fields (`#[field]`); its own model is locked only
/// when it borrows it – `own_access` forces its lock (a two-phase command's
/// phases).
pub(crate) fn collect_command_lock_targets(
    domain_model_ident: &PascalCaseIdent,
    cqrs_items: &[Cqrs],
    all_domain_models: &[PascalCaseIdent],
    all_capability_traits: &[PascalCaseIdent],
    own_access: Option<LockAccess>,
) -> Vec<CommandLockTarget> {
    let mut model_dependency_access: BTreeMap<String, (PascalCaseIdent, LockAccess)> =
        BTreeMap::new();
    let mut capability_dependency_access: BTreeMap<String, (PascalCaseIdent, LockAccess)> =
        BTreeMap::new();
    let mut needs = |model: PascalCaseIdent, access: LockAccess| {
        model_dependency_access
            .entry(model.to_string())
            .and_modify(|(_, existing)| *existing = existing.max(access))
            .or_insert((model, access));
    };

    for cqrs in cqrs_items {
        let signature = cqrs.signature();
        match (own_access, signature.receiver) {
            (Some(_), _) | (None, Receiver::None) => {}
            (None, Receiver::Ref) => needs(domain_model_ident.clone(), LockAccess::Read),
            (None, Receiver::RefMut) => needs(domain_model_ident.clone(), LockAccess::Write),
        }
        for arg in &signature.input {
            match &arg.source {
                ArgSource::Event => {}
                ArgSource::Field(field) => {
                    let access = if field.mutable {
                        LockAccess::Write
                    } else {
                        LockAccess::Read
                    };
                    needs(PascalCaseIdent::from(field.model.clone()), access);
                }
                ArgSource::ByType => {
                    if let Some(dependency) = detect_model_dependency_type(
                        &arg.tipe,
                        all_domain_models,
                        domain_model_ident,
                    ) {
                        needs(dependency.domain_ident, dependency.access);
                    } else if let Some(dependency) =
                        detect_capability_dependency_type(&arg.tipe, all_capability_traits)
                    {
                        capability_dependency_access
                            .entry(dependency.trait_ident.to_string())
                            .and_modify(|(_, existing)| *existing = existing.max(dependency.access))
                            .or_insert((dependency.trait_ident.clone(), dependency.access));
                    }
                }
            }
        }
    }
    if let Some(access) = own_access {
        needs(domain_model_ident.clone(), access);
    }

    let own = domain_model_ident.to_string();
    let mut targets: Vec<CommandLockTarget> = model_dependency_access
        .into_iter()
        .map(|(name, (pascal_ident, access))| {
            let snake_ident = SnakeCaseIdent::from(pascal_ident.clone());
            let field_ident = format_ident!("{}", snake_ident.to_string());
            // The own model's guard has the model's name: the domain call
            // is made on it.
            let guard_ident = if name == own {
                format_ident!("{}", snake_ident.to_string())
            } else {
                format_ident!("_{}", snake_ident.to_string())
            };
            CommandLockTarget {
                source: CommandLockSource::Model {
                    pascal_ident: pascal_ident.clone(),
                    field_ident,
                },
                guard_ident,
                lock_access: access,
                sort_key: format!("M:{}", pascal_ident),
            }
        })
        .collect();

    targets.extend(
        capability_dependency_access
            .into_iter()
            .map(|(_, (trait_ident, access))| {
                let snake_ident = SnakeCaseIdent::from(trait_ident.clone());
                let field_ident = format_ident!("{}", snake_ident.to_string());
                let guard_ident = format_ident!("_cap_{}", snake_ident.to_string());
                CommandLockTarget {
                    source: CommandLockSource::Capability {
                        trait_ident: trait_ident.clone(),
                        field_ident,
                    },
                    guard_ident,
                    lock_access: access,
                    sort_key: format!("C:{}", trait_ident),
                }
            }),
    );
    targets.sort_by(|a, b| a.sort_key.cmp(&b.sort_key));
    targets
}

pub(crate) fn generate_command_lock_statement(target: &CommandLockTarget) -> TokenStream {
    let mut_token = if target.lock_access == LockAccess::Write {
        quote!(mut)
    } else {
        quote!()
    };
    let guard_ident = &target.guard_ident;
    match &target.source {
        CommandLockSource::Model {
            pascal_ident,
            field_ident,
        } => {
            let lock_method = match target.lock_access {
                LockAccess::Read => quote!(read()),
                LockAccess::Write => quote!(write()),
            };
            let model_name = pascal_ident.to_string();
            // Every write lock raises the model's revision: a two-phase
            // `commit!()` that read it before sees the change.
            let raise = (target.lock_access == LockAccess::Write).then(|| {
                quote!(app_state.revisions.#field_ident.fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);)
            });
            quote! {
                let #mut_token #guard_ident = app_state.#field_ident.#lock_method.map_err(|_| ProcessingError::ModelRecovering { model: #model_name.to_string() })?;
                #raise
            }
        }
        // No lock: the run of the step this thread runs. A step taking
        // one that was fired outside a run is refused.
        CommandLockSource::Capability { trait_ident, .. } if trait_ident.to_string() == JOB_RUN => {
            quote! {
                let #guard_ident = &amboss_core::JobRun::current()
                    .ok_or(ProcessingError::OutsideJobRun)?;
            }
        }
        CommandLockSource::Capability {
            trait_ident: _,
            field_ident,
        } => {
            let lock_method = match target.lock_access {
                LockAccess::Read => quote!(read()),
                LockAccess::Write => quote!(write()),
            };
            quote! {
                let #mut_token #guard_ident = app_capabilities.#field_ident.#lock_method;
            }
        }
    }
}

/// True when `ty` is another domain model injected from `AppState` (not a
/// serializable arg carried in the CQRS enum). Used to filter such args out of
/// the generated query-helper signature, mirroring the enum-variant and
/// match-arm filtering — without exposing the private dependency descriptor.
pub fn is_model_dependency_arg(
    ty: &Type,
    all_domain_models: &[PascalCaseIdent],
    current_domain_ident: &PascalCaseIdent,
) -> bool {
    detect_model_dependency_type(ty, all_domain_models, current_domain_ident).is_some()
}

fn detect_model_dependency_type(
    ty: &Type,
    all_domain_models: &[PascalCaseIdent],
    current_domain_ident: &PascalCaseIdent,
) -> Option<ModelArgumentDependency> {
    match ty {
        Type::Reference(type_reference) => {
            if let Some(mut dependency) = detect_model_dependency_type(
                &type_reference.elem,
                all_domain_models,
                current_domain_ident,
            ) {
                let mutable = type_reference.mutability.is_some();
                dependency.access = if mutable {
                    LockAccess::Write
                } else {
                    LockAccess::Read
                };
                Some(dependency)
            } else {
                None
            }
        }
        Type::Path(type_path) => {
            let last_segment = type_path.path.segments.last()?;
            let target = all_domain_models
                .iter()
                .find(|ident| last_segment.ident == ident.to_string())?;
            if target == current_domain_ident {
                return None;
            }
            Some(ModelArgumentDependency {
                domain_ident: target.clone(),
                access: LockAccess::Read,
            })
        }
        Type::Paren(paren) => {
            detect_model_dependency_type(&paren.elem, all_domain_models, current_domain_ident)
        }
        Type::Group(group) => {
            detect_model_dependency_type(&group.elem, all_domain_models, current_domain_ident)
        }
        _ => None,
    }
}

pub(crate) fn detect_capability_dependency_type(
    ty: &Type,
    all_capability_traits: &[PascalCaseIdent],
) -> Option<CapabilityArgumentDependency> {
    match ty {
        // The run a job's step runs in (`run: &JobRun`) is handed in
        // as a capability is: no argument of the command's variant.
        Type::Reference(type_reference) if is_job_run(&type_reference.elem) => {
            Some(CapabilityArgumentDependency {
                trait_ident: PascalCaseIdent::from(JOB_RUN),
                access: LockAccess::Read,
                taken: Taken::Whole,
            })
        }
        Type::Reference(type_reference) => {
            let (trait_ident, taken) = extract_capability_trait_ident(
                type_reference.elem.as_ref(),
                all_capability_traits,
            )?;
            let access = if type_reference.mutability.is_some() {
                LockAccess::Write
            } else {
                LockAccess::Read
            };
            Some(CapabilityArgumentDependency {
                trait_ident,
                access,
                taken,
            })
        }
        Type::Paren(paren) => detect_capability_dependency_type(&paren.elem, all_capability_traits),
        Type::Group(group) => detect_capability_dependency_type(&group.elem, all_capability_traits),
        _ => None,
    }
}

/// The type of the run a job's step is handed.
pub(crate) const JOB_RUN: &str = "JobRun";

/// `JobRun`, by its last path segment (`amboss_core::JobRun` too).
fn is_job_run(ty: &Type) -> bool {
    matches!(ty, Type::Path(type_path) if type_path
        .path
        .segments
        .last()
        .is_some_and(|segment| segment.ident == JOB_RUN))
}

/// The capability trait a borrowed argument names, and whether it names
/// the trait itself or one of its views (`InlineCryptoEffects`,
/// `ReadCryptoEffects` for `CryptoEffects`).
fn extract_capability_trait_ident(
    ty: &Type,
    all_capability_traits: &[PascalCaseIdent],
) -> Option<(PascalCaseIdent, Taken)> {
    match ty {
        Type::Path(type_path) => capability_named(
            &type_path.path.segments.last()?.ident,
            all_capability_traits,
        ),
        Type::TraitObject(trait_object) => trait_object
            .bounds
            .iter()
            .find_map(|bound| capability_ident_from_bound(bound, all_capability_traits)),
        Type::ImplTrait(impl_trait) => impl_trait
            .bounds
            .iter()
            .find_map(|bound| capability_ident_from_bound(bound, all_capability_traits)),
        Type::Paren(paren) => extract_capability_trait_ident(&paren.elem, all_capability_traits),
        Type::Group(group) => extract_capability_trait_ident(&group.elem, all_capability_traits),
        _ => None,
    }
}

fn capability_ident_from_bound(
    bound: &TypeParamBound,
    all_capability_traits: &[PascalCaseIdent],
) -> Option<(PascalCaseIdent, Taken)> {
    match bound {
        TypeParamBound::Trait(trait_bound) => capability_named(
            &trait_bound.path.segments.last()?.ident,
            all_capability_traits,
        ),
        _ => None,
    }
}

/// The capability trait called `name`, or the one whose inline view or
/// read view is.
fn capability_named(
    name: &syn::Ident,
    all_capability_traits: &[PascalCaseIdent],
) -> Option<(PascalCaseIdent, Taken)> {
    let name = name.to_string();
    let of = |name: &str| {
        all_capability_traits
            .iter()
            .find(|ident| ident.to_string() == name)
            .cloned()
    };
    of(&name)
        .map(|ident| (ident, Taken::Whole))
        .or_else(|| {
            name.strip_prefix(INLINE_VIEW_PREFIX)
                .and_then(of)
                .map(|ident| (ident, Taken::InlineView))
        })
        .or_else(|| {
            name.strip_prefix(READ_VIEW_PREFIX)
                .and_then(of)
                .map(|ident| (ident, Taken::ReadView))
        })
}

#[cfg(test)]
mod tests {
    use parse_rust_file_macro::parsing::extract_type::PascalCaseIdent;
    use pretty_assertions::assert_eq;
    use proc_macro2::TokenStream;
    use quote::{ToTokens, quote};
    use syn::parse_quote;

    use crate::{
        generating::{
            cqrs_data::{Arg, ArgSource, Cqrs, CqrsSig, Receiver},
            generate_cqrs_api::{
                generate_cqrs_api_for_all_models, generate_cqrs_commands_impl, generate_cqrs_enum,
                generate_cqrs_queries_impl, generate_cqrs_query_outcome_enum,
            },
        },
        parsing::{
            basic_parsing::{ParsedDomain, parse_models},
            parse_cqrs_impl::get_cqrs_functions,
        },
    };

    const CODE: &str = r#"
            impl NotMyModel {
                pub(crate) fn fake(
                    &self,
                    todo_pos: usize,
                ) -> Result<EventOutcome, MyGoodProcessingError> {
                    let model_lock = Self::get_model_lock(app_state);
                    let items = &mut model_lock.blocking_write().items;
                    if todo_pos > items.len() {
                        Err(MyGoodProcessingError::ItemDoesNotExist(todo_pos))
                    } else {
                        items.remove(todo_pos - 1);
                        Ok(vec![MyGoodDomainModelEffect::RenderItems(
                            model_lock.clone(),
                        )])
                    }
                }
            }
            pub struct MyGoodDomainModel{
                pub todos: Vec<String>,
                pub other_field: String,
            }
            impl MyGoodDomainModel {
                pub(crate) fn wrong_fn_error_type(
                    &self,
                    todo_pos: usize,
                ) -> Result<EventOutcome, MyWrongError> {
                    let model_lock = Self::get_model_lock(app_state);
                    let items = &mut model_lock.blocking_write().items;
                    if todo_pos > items.len() {
                        Err(MyGoodProcessingError::ItemDoesNotExist(todo_pos))
                    } else {
                        items.remove(todo_pos - 1);
                        Ok(vec![MyGoodDomainModelEffect::RenderItems(
                            model_lock.clone(),
                        )])
                    }
                }
                pub fn remove_item(
                    &mut self,
                    item_pos: usize,
                ) -> Result<EventOutcome, MyGoodProcessingError> {
                    let items = &mut self.lock.blocking_write().items;
                    if item_pos > items.len() {
                        Err(MyGoodProcessingError::ItemDoesNotExist(item_pos))
                    } else {
                        items.remove(item_pos - 1);
                        Ok(true, vec![MyGoodDomainModelEffect::RenderItems(model_lock.clone())])
                    }
                }
            }
            enum MyGoodProcessingError{
                SomeError,
                SomeOtherError
            }
            impl MyGoodDomainModel {
                pub fn get_items_as_string(&self) -> Result<Vec<String>, MyGoodProcessingError> {
                    self.items.iter().map(|item| item.text.clone()).collect()
                }

                pub fn add_item_2_model(
                    &mut self,
                    item: String,
                    priority: usize,
                ) -> Result<EventOutcome, MyGoodProcessingError> {
                    self.lock
                    .blocking_write()
                    .items
                    .push(Item { text: item });
                    Ok((true, vec![ItemListEffect::RenderItemList(self.clone())]))
                }
            }

            impl MyGoodDomainModel {
                pub fn add_item(
                    &mut self,
                    item: String,
                    priority: usize,
                ) -> Result<EventOutcome, MyGoodProcessingError> {
                    self.lock
                    .blocking_write()
                    .items
                    .push(DomainItem { text: item });
                    Ok((true, vec![ItemListEffect::RenderItemList(self.clone())]))
                }
                pub fn arguments_have_option_and_collections(
                    &mut self,
                    option: Option<usize>,
                    vec_arg: Vec<String>,
                    hash_set_arg: HashSet<String>,
                    hash_map_arg: HashMap<String>,
                    priority: usize,
                ) -> Result<EventOutcome, MyGoodProcessingError> {
                    self.lock
                    .blocking_write()
                    .items
                    .push(DomainItem { text: item });
                    Ok((true, vec![ItemListEffect::RenderItemList(self.clone())]))
                }

                pub fn command_clean_list(
                    &mut self,
                ) -> Result<EventOutcome, MyGoodProcessingError> {
                    self.lock.blocking_write().items.clear();
                    Ok((true, vec![MyGoodDomainModelEffect::RenderItems(self.clone())]))
                }
                pub fn all_items(
                    &self,
                ) -> Result<Vec<MyGoodModel>, MyGoodProcessingError> {
                    Ok(vec![MyGoodDomainModelEffect::RenderItems(self.clone())])
                }
                pub fn query_get_item(
                    &self,
                    item_pos: usize,
                ) -> Result<MyGoodModel, MyGoodProcessingError> {
                    let items = &self.lock.blocking_read().items;
                    if item_pos > items.len() {
                        Err(ItemListProcessingError::ItemDoesNotExist(item_pos))
                    } else {
                        let item = &items[item_pos - 1];
                        Ok(vec![MyGoodDomainModelEffect::RenderItems(item.clone())])
                   }
                }
            }
        "#;
    const CODE_SECOND_MODEL: &str = r#"
            pub enum MySecondProcessingError{
                OnlyOneError
            }
            pub struct MySecondDomainModel{
                pub todos: Vec<String>,
                pub other_field: String,
            }

            impl MySecondDomainModel {
                pub fn copy_item(
                    &mut self,
                    item_pos: usize,
                ) -> Result<EventOutcome, MySecondProcessingError> {
                    let items = &mut self.lock.blocking_write().items;
                    if item_pos > items.len() {
                        Err(MySecondProcessingError::ItemDoesNotExist(item_pos))
                    } else {
                        items.clone(item_pos - 1);
                        Ok(true, vec![MySecondDomainModelEffect::RenderItems(model_lock.clone())])
                    }
                }
            }
            impl MySecondDomainModel {
                pub fn get_items_as_string(&self) -> Result<Vec<String>, MySecondProcessingError> {
                    self.items.iter().map(|item| item.text.clone()).collect()
                }

                pub fn add_object_2_model(
                    &mut self,
                    object: String,
                    priority: usize,
                ) -> Result<EventOutcome, MySecondProcessingError> {
                    self.lock
                    .blocking_write()
                    .items
                    .push(Item { text: item });
                    Ok((true, vec![ItemListEffect::RenderItemList(self.clone())]))
                }
            }
            impl MySecondDomainModel {
                pub fn get_objects_as_string(&self) -> Result<Vec<String>, MySecondProcessingError> {
                    self.items.iter().map(|item| item.text.clone()).collect()
                }

                pub fn add_object(
                    &mut self,
                    item: String,
                    priority: usize,
                ) -> Result<EventOutcome, MySecondProcessingError> {
                    self.lock
                    .blocking_write()
                    .items
                    .push(DomainItem { text: item });
                    Ok((true, vec![ItemListEffect::RenderItemList(self.clone())]))
                }
                pub fn clean_all_objects(
                    &mut self,
                ) -> Result<EventOutcome, MySecondProcessingError> {
                    self.lock.blocking_write().items.clear();
                    Ok((true, vec![MySecondDomainModelEffect::RenderItems(self.clone())]))
                }
                pub fn all_objects(
                    &self,
                ) -> Result<Vec<String>, MySecondProcessingError> {
                    Ok(vec![MySecondDomainModelEffect::RenderItems(self.clone())])
                }
                pub fn query_get_object(
                    &self,
                    item_pos: usize,
                ) -> Result<AnyType, MySecondProcessingError> {
                    let items = &self.lock.blocking_read().items;
                    if item_pos > items.len() {
                        Err(ItemListProcessingError::ItemDoesNotExist(item_pos))
                    } else {
                        let item = &items[item_pos - 1];
                        Ok(vec![MySecondDomainModelEffect::RenderItems(item.clone())])
                   }
                }
            }
            impl MySecondDomainModel {
                pub fn mutate_second_model_and_first_model(&mut self, model_one: &mut MyGoodDomainModel, index: usize) -> Result<EventOutcome, MySecondProcessingError> {
                    self.todos.remove(number);
                    model_one.todos.remove(number);
                    Ok(EventOutcome::updated_models([UpdatedModelsFlag::MySecondDomainModel, UpdatedModelsFlag::MyGoodDomainModel]).no_further_followups())
                }

                pub fn mutate_second_model_and_first_model_switched_params(&mut self, index: usize, model_one: &mut MyGoodDomainModel) -> Result<EventOutcome, MySecondProcessingError> {
                    model_one.todos.remove(number);
                    self.todos.remove(number);
                    Ok(EventOutcome::updated_models([UpdatedModelsFlag::MySecondDomainModel, UpdatedModelsFlag::MyGoodDomainModel]).no_further_followups())
                }
                pub fn mutate_second_model_and_read_model(&mut self, index: usize, model_one: &MyGoodDomainModel) -> Result<EventOutcome, MySecondProcessingError> {
                    if model_one.todos.contains(number) {
                        self.todos.remove(number);
                        Ok(EventOutcome::updated_models([UpdatedModelsFlag::MySecondDomainModel]).no_further_followups())
                    } else {
                        Ok(EventOutcome::updated_models([]).no_further_followups())
                    }
                }
                pub fn query_same_todo(&self, item: String, first_model: &MyGoodDomainModel) -> Result<bool, MySecondProcessingError> {
                    if self.todos.contains(item) && first_model.todos.contains(item) {
                        Ok(true)
                    } else {
                        Ok(false)
                    }
                }

            }
        "#;

    #[test]
    fn generate_cqrs_enum_test() {
        let ast = syn::parse_file(CODE).expect("test oracle should be parsable");
        let (cqrs_c, cqrs_q) = get_cqrs_functions(
            &"MyGoodDomainModel".into(),
            &"MyGoodProcessingError".into(),
            &ast,
        )
        .expect("test oracle has cqrs fns");
        let cqrs_q_enum = generate_cqrs_enum(&"MyGoodDomainModel".into(), &cqrs_q);
        let cqrs_c_enum = generate_cqrs_enum(&"MyGoodDomainModel".into(), &cqrs_c);
        let result = quote! {
            #cqrs_q_enum
            #cqrs_c_enum
        };
        let expected = quote! {
            #[derive(Debug, Serialize, Deserialize)]
            pub enum MyGoodDomainModelQuery {
                AllItems,
                GetItemsAsString,
                QueryGetItem(usize)
            }
            #[derive(Clone, Debug, Serialize, Deserialize)]
            pub enum MyGoodDomainModelCommand {
                AddItem(String, usize),
                AddItem2Model(String, usize),
                ArgumentsHaveOptionAndCollections(
                    Option<usize>,
                    Vec<String>,
                    HashSet<String>,
                    HashMap<String>,
                    usize
                ),
                CommandCleanList,
                RemoveItem(usize)
            }
        };
        assert_eq!(expected.to_string(), result.to_string());
    }

    #[test]
    fn generate_cqrs_enum_test_two_parsed_models() {
        let ast = syn::parse_file(CODE).expect("test oracle model one should be parsable");
        let ast_2 =
            syn::parse_file(CODE_SECOND_MODEL).expect("test oracle model two should be parsable");
        let (cqrs_c, cqrs_q) = get_cqrs_functions(
            &"MyGoodDomainModel".into(),
            &"MyGoodProcessingError".into(),
            &ast,
        )
        .expect("test oracle has cqrs fns");
        let cqrs_q_enum = generate_cqrs_enum(&"MyGoodDomainModel".into(), &cqrs_q);
        let cqrs_c_enum = generate_cqrs_enum(&"MyGoodDomainModel".into(), &cqrs_c);
        let (cqrs_c_2, cqrs_q_2) = get_cqrs_functions(
            &"MySecondDomainModel".into(),
            &"MySecondProcessingError".into(),
            &ast_2,
        )
        .expect("test oracle has cqrs fns");
        let cqrs_q_enum_2 = generate_cqrs_enum(&"MySecondDomainModel".into(), &cqrs_q_2);
        let cqrs_c_enum_2 = generate_cqrs_enum(&"MySecondDomainModel".into(), &cqrs_c_2);
        let result = quote! {
            #cqrs_q_enum
            #cqrs_c_enum
            #cqrs_q_enum_2
            #cqrs_c_enum_2
        };
        let expected = quote! {
            #[derive(Debug, Serialize, Deserialize)]
            pub enum MyGoodDomainModelQuery {
                AllItems,
                GetItemsAsString,
                QueryGetItem(usize)
            }
            #[derive(Clone, Debug, Serialize, Deserialize)]
            pub enum MyGoodDomainModelCommand  {
                AddItem(String, usize),
                AddItem2Model(String, usize),
                ArgumentsHaveOptionAndCollections (Option<usize>, Vec<String>, HashSet<String>, HashMap<String>, usize),
                CommandCleanList,
                RemoveItem(usize)
            }
            #[derive(Debug, Serialize, Deserialize)]
            pub enum MySecondDomainModelQuery {
                AllObjects,
                GetItemsAsString,
                GetObjectsAsString,
                QueryGetObject(usize),
                QuerySameTodo(String)
            }
            #[derive(Clone, Debug, Serialize, Deserialize)]
            pub enum MySecondDomainModelCommand {
                AddObject(String, usize),
                AddObject2Model(String, usize),
                CleanAllObjects,
                CopyItem(usize),
                MutateSecondModelAndFirstModel(usize),
                MutateSecondModelAndFirstModelSwitchedParams(usize),
                MutateSecondModelAndReadModel(usize)
            }
        };
        assert_eq!(expected.to_string(), result.to_string());
    }

    #[test]
    #[should_panic(expected = "please provide cqrs queries only!")]
    fn test_generate_cqrs_enum_query_with_command() {
        let _ = generate_cqrs_query_outcome_enum(
            &("MyGoodDomainModel".into()),
            &[
                Cqrs::CqrsQuery(CqrsSig {
                    fn_ident: "all_items".into(),
                    receiver: Receiver::Ref,
                    input: vec![Arg {
                        ident: "Ignore_me".into(),
                        tipe: parse_quote!(u8),
                        source: ArgSource::Event,
                    }],
                    output: parse_quote!(Vec<MyGoodModel>),
                }),
                Cqrs::CqrsCommand(CqrsSig {
                    fn_ident: "not_allowed_command".into(),
                    receiver: Receiver::RefMut,
                    input: vec![Arg {
                        ident: "Ignore_me".into(),
                        tipe: parse_quote!(u8),
                        source: ArgSource::Event,
                    }],
                    output: parse_quote!(EventOutcome),
                }),
                Cqrs::CqrsQuery(CqrsSig {
                    fn_ident: "other_query".into(),
                    receiver: Receiver::Ref,
                    input: vec![Arg {
                        ident: "Ignore_me".into(),
                        tipe: parse_quote!(u8),
                        source: ArgSource::Event,
                    }],
                    output: parse_quote!(MyGoodModel),
                }),
            ],
        );
    }
    #[test]
    fn test_generate_cqrs_enum_query_outcome_one_model() {
        let generated_cqrs_outcome_enum = generate_cqrs_query_outcome_enum(
            &"MyGoodDomainModel".into(),
            &[
                Cqrs::CqrsQuery(CqrsSig {
                    fn_ident: "all_items".into(),
                    receiver: Receiver::Ref,
                    input: vec![Arg {
                        ident: "Ignore_me".into(),
                        tipe: parse_quote!(u8),
                        source: ArgSource::Event,
                    }],
                    output: parse_quote!(Vec<MyGoodModel>),
                }),
                Cqrs::CqrsQuery(CqrsSig {
                    fn_ident: "get_items_as_string".into(),
                    receiver: Receiver::Ref,
                    input: vec![Arg {
                        ident: "Ignore_me".into(),
                        tipe: parse_quote!(u8),
                        source: ArgSource::Event,
                    }],
                    output: parse_quote!(Vec<String>),
                }),
                Cqrs::CqrsQuery(CqrsSig {
                    fn_ident: "get_item".into(),
                    receiver: Receiver::Ref,
                    input: vec![Arg {
                        ident: "Ignore_me".into(),
                        tipe: parse_quote!(u8),
                        source: ArgSource::Event,
                    }],
                    output: parse_quote!(MyGoodModel),
                }),
            ],
        );
        let result = quote! {
            #generated_cqrs_outcome_enum
        };

        let expected = quote! {
            #[derive(Debug, Serialize, Deserialize)]
            pub enum MyGoodDomainModelQueryOutcome {
                AllItems(Vec<MyGoodModel>),
                GetItemsAsString(Vec<String>),
                GetItem(MyGoodModel)
            }
        };
        assert_eq!(expected.to_string(), result.to_string());
    }

    #[test]
    fn test_generate_cqrs_enum_query_outcome_two_models() {
        let generated_cqrs_outcome_enum_model_1 = generate_cqrs_query_outcome_enum(
            &"MyGoodDomainModel".into(),
            &[
                Cqrs::CqrsQuery(CqrsSig {
                    fn_ident: "all_items".into(),
                    receiver: Receiver::Ref,
                    input: vec![Arg {
                        ident: "Ignore_me".into(),
                        tipe: parse_quote!(u8),
                        source: ArgSource::Event,
                    }],
                    output: parse_quote!(Vec<MyGoodModel>),
                }),
                Cqrs::CqrsQuery(CqrsSig {
                    fn_ident: "get_items_as_string".into(),
                    receiver: Receiver::Ref,
                    input: vec![Arg {
                        ident: "Ignore_me".into(),
                        tipe: parse_quote!(u8),
                        source: ArgSource::Event,
                    }],
                    output: parse_quote!(Vec<String>),
                }),
                Cqrs::CqrsQuery(CqrsSig {
                    fn_ident: "get_item".into(),
                    receiver: Receiver::Ref,
                    input: vec![Arg {
                        ident: "Ignore_me".into(),
                        tipe: parse_quote!(u8),
                        source: ArgSource::Event,
                    }],
                    output: parse_quote!(MyGoodModel),
                }),
            ],
        );
        let generated_cqrs_outcome_enum_model_2 = generate_cqrs_query_outcome_enum(
            &"MySecondDomainModel".into(),
            &[
                Cqrs::CqrsQuery(CqrsSig {
                    fn_ident: "all_objects".into(),
                    receiver: Receiver::Ref,
                    input: vec![Arg {
                        ident: "Ignore_me".into(),
                        tipe: parse_quote!(u8),
                        source: ArgSource::Event,
                    }],
                    output: parse_quote!(Vec<String>),
                }),
                Cqrs::CqrsQuery(CqrsSig {
                    fn_ident: "get_items_as_string".into(),
                    receiver: Receiver::Ref,
                    input: vec![Arg {
                        ident: "Ignore_me".into(),
                        tipe: parse_quote!(u8),
                        source: ArgSource::Event,
                    }],
                    output: parse_quote!(Vec<String>),
                }),
                Cqrs::CqrsQuery(CqrsSig {
                    fn_ident: "get_objects_as_string".into(),
                    receiver: Receiver::Ref,
                    input: vec![Arg {
                        ident: "Ignore_me".into(),
                        tipe: parse_quote!(u8),
                        source: ArgSource::Event,
                    }],
                    output: parse_quote!(Vec<String>),
                }),
                Cqrs::CqrsQuery(CqrsSig {
                    fn_ident: "get_object".into(),
                    receiver: Receiver::Ref,
                    input: vec![Arg {
                        ident: "Ignore_me".into(),
                        tipe: parse_quote!(u8),
                        source: ArgSource::Event,
                    }],
                    output: parse_quote!(AnyType),
                }),
            ],
        );

        let result = quote! {
            #generated_cqrs_outcome_enum_model_1
            #generated_cqrs_outcome_enum_model_2
        };
        let expected = quote! {
            #[derive(Debug, Serialize, Deserialize)]
            pub enum MyGoodDomainModelQueryOutcome {
                AllItems(Vec<MyGoodModel>),
                GetItemsAsString(Vec<String>),
                GetItem(MyGoodModel)
            }
            #[derive(Debug, Serialize, Deserialize)]
            pub enum MySecondDomainModelQueryOutcome {
                AllObjects(Vec<String>),
                GetItemsAsString(Vec<String>),
                GetObjectsAsString(Vec<String>),
                GetObject(AnyType)
            }
        };

        assert_eq!(expected.to_string(), result.to_string());
    }

    #[test]
    #[should_panic(expected = "cqrs_commands provided contains a cqrs query!")]
    fn generate_cqrs_commands_test_fail_because_query() {
        let domain_model_struct_ident = PascalCaseIdent::from("MyGoodDomainModel");
        let all_domain_idents = vec![domain_model_struct_ident.clone()];
        let cqrs_fns = [
            Cqrs::CqrsCommand(CqrsSig {
                fn_ident: "a_command".into(),
                receiver: Receiver::RefMut,
                input: vec![Arg {
                    ident: "command_arg0".into(),
                    tipe: parse_quote!(u8),
                    source: ArgSource::Event,
                }],
                output: parse_quote!(String),
            }),
            Cqrs::CqrsQuery(CqrsSig {
                fn_ident: "a_query".into(),
                receiver: Receiver::Ref,
                input: vec![Arg {
                    ident: "query_arg0".into(),
                    tipe: parse_quote!(u16),
                    source: ArgSource::Event,
                }],
                output: parse_quote!(Vec<u8>),
            }),
            Cqrs::CqrsCommand(CqrsSig {
                fn_ident: "another_command".into(),
                receiver: Receiver::RefMut,
                input: vec![Arg {
                    ident: "another_command_arg0".into(),
                    tipe: parse_quote!(String),
                    source: ArgSource::Event,
                }],
                output: parse_quote!(u8),
            }),
        ];
        let _ = generate_cqrs_commands_impl(
            &domain_model_struct_ident,
            &cqrs_fns,
            &all_domain_idents,
            &[],
            &[],
        );
    }
    #[test]
    #[should_panic(expected = "there should be at least one cqrs_fn")]
    fn generate_cqrs_commands_test_empty() {
        let domain_model_struct_ident = PascalCaseIdent::from("MyGoodDomainModel");
        let all_domain_idents = vec![domain_model_struct_ident.clone()];
        let cqrs_fns = [];
        let result = generate_cqrs_commands_impl(
            &domain_model_struct_ident,
            &cqrs_fns,
            &all_domain_idents,
            &[],
            &[],
        );
        assert_eq!("", result.to_token_stream().to_string())
    }
    // Scenario: a `#[two_phase]` command's arm. `commit!(always)`: the
    // computing phase under the model's read lock, then the write lock,
    // the revision raised, the commit. `commit!()`: in a loop – the
    // revisions read with the computation and compared under the write
    // lock; after `TWO_PHASE_TRIES` changed ones, once wholly under the
    // write lock; the shell's arguments cloned for each try.
    #[test]
    fn a_two_phase_command_computes_under_the_read_lock_and_commits_under_the_write_lock() {
        let ast = syn::parse_file(CODE).expect("test oracle should be parsable");
        let model = PascalCaseIdent::from("MyGoodDomainModel");
        let processing_error = "MyGoodProcessingError".into();
        let (commands, _) =
            get_cqrs_functions(&model, &processing_error, &ast).expect("test oracle has cqrs fns");
        let arm_of = |mode| {
            let two_phase = [crate::two_phase::TwoPhaseCommand {
                model: model.clone(),
                command: quote::format_ident!("add_item"),
                mode,
            }];
            generate_cqrs_commands_impl(
                &model,
                &commands,
                std::slice::from_ref(&model),
                &[],
                &two_phase,
            )
            .to_token_stream()
            .to_string()
        };
        let always = arm_of(crate::two_phase::CommitMode::Always);
        let expected = quote! {
            MyGoodDomainModelCommand::AddItem(item, priority) => {
                let prepared = {
                    let my_good_domain_model = app_state.my_good_domain_model.read().map_err(|_| ProcessingError::ModelRecovering { model: "MyGoodDomainModel".to_string() })?;
                    my_good_domain_model.add_item(item, priority)?
                };
                let mut my_good_domain_model = app_state.my_good_domain_model.write().map_err(|_| ProcessingError::ModelRecovering { model: "MyGoodDomainModel".to_string() })?;
                app_state.revisions.my_good_domain_model.fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
                prepared.commit(&mut *my_good_domain_model)?.changed([UpdatedModelsFlag::MyGoodDomainModel])
            }
        };
        assert!(always.contains(&expected.to_string()), "{always}");

        let checked = arm_of(crate::two_phase::CommitMode::Checked);
        for part in [
            quote!(if tries == amboss_core::TWO_PHASE_TRIES),
            quote!((
                my_good_domain_model.add_item(
                    ::std::clone::Clone::clone(&item),
                    ::std::clone::Clone::clone(&priority)
                )?,
                [app_state
                    .revisions
                    .my_good_domain_model
                    .load(::std::sync::atomic::Ordering::SeqCst)]
            )),
            quote!(if [app_state.revisions.my_good_domain_model.load(::std::sync::atomic::Ordering::SeqCst)] == seen),
        ] {
            assert!(checked.contains(&part.to_string()), "{part} in {checked}");
        }
    }

    #[test]
    fn generate_cqrs_commands_test() {
        let ast = syn::parse_file(CODE).expect("test oracle should be parsable");
        let domain_model_struct_ident = PascalCaseIdent::from("MyGoodDomainModel");
        let all_domain_idents = vec![domain_model_struct_ident.clone()];
        let processing_error = "MyGoodProcessingError".into();
        let (cqrs_c, _) = get_cqrs_functions(&domain_model_struct_ident, &processing_error, &ast)
            .expect("test oracle has cqrs fns");
        let cqrs_commands_impl = generate_cqrs_commands_impl(
            &domain_model_struct_ident,
            &cqrs_c,
            &all_domain_idents,
            &[],
            &[],
        );
        let result = quote! {
           #cqrs_commands_impl
        };
        let expected = quote! {
            impl Event for MyGoodDomainModelCommand {
                fn process<Capabilities: runtime_api::AppCapabilities>(
                    self,
                    app_state: &AppState,
                    capabilities: &Capabilities,
                ) -> Result<EventOutcome, ProcessingError> {
                    let result = match self {
                        MyGoodDomainModelCommand::AddItem(item, priority) => {
                            let mut my_good_domain_model = app_state.my_good_domain_model.write().map_err(|_| ProcessingError::ModelRecovering { model: "MyGoodDomainModel".to_string() })?;
                            app_state.revisions.my_good_domain_model.fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
                            amboss_core::run_step(&mut *my_good_domain_model, |message| ProcessingError::StepPanicked { message }, |my_good_domain_model| { my_good_domain_model.add_item(item, priority).map_err(ProcessingError::from) },)?.changed([UpdatedModelsFlag::MyGoodDomainModel])
                        },
                        MyGoodDomainModelCommand::AddItem2Model(item, priority) => {
                            let mut my_good_domain_model = app_state.my_good_domain_model.write().map_err(|_| ProcessingError::ModelRecovering { model: "MyGoodDomainModel".to_string() })?;
                            app_state.revisions.my_good_domain_model.fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
                            amboss_core::run_step(&mut *my_good_domain_model, |message| ProcessingError::StepPanicked { message }, |my_good_domain_model| { my_good_domain_model.add_item_2_model(item, priority).map_err(ProcessingError::from) },)?.changed([UpdatedModelsFlag::MyGoodDomainModel])
                        },
                        MyGoodDomainModelCommand::ArgumentsHaveOptionAndCollections(
                            option,
                            vec_arg,
                            hash_set_arg,
                            hash_map_arg,
                            priority
                        ) => {
                            let mut my_good_domain_model = app_state.my_good_domain_model.write().map_err(|_| ProcessingError::ModelRecovering { model: "MyGoodDomainModel".to_string() })?;
                            app_state.revisions.my_good_domain_model.fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
                            amboss_core::run_step(&mut *my_good_domain_model, |message| ProcessingError::StepPanicked { message }, |my_good_domain_model| { my_good_domain_model.arguments_have_option_and_collections(
                                option,
                                vec_arg,
                                hash_set_arg,
                                hash_map_arg,
                                priority
                            ).map_err(ProcessingError::from) },)?.changed([UpdatedModelsFlag::MyGoodDomainModel])
                        },
                        MyGoodDomainModelCommand::CommandCleanList => {
                            let mut my_good_domain_model = app_state.my_good_domain_model.write().map_err(|_| ProcessingError::ModelRecovering { model: "MyGoodDomainModel".to_string() })?;
                            app_state.revisions.my_good_domain_model.fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
                            amboss_core::run_step(&mut *my_good_domain_model, |message| ProcessingError::StepPanicked { message }, |my_good_domain_model| { my_good_domain_model.command_clean_list().map_err(ProcessingError::from) },)?.changed([UpdatedModelsFlag::MyGoodDomainModel])
                        },
                        MyGoodDomainModelCommand::RemoveItem(item_pos) => {
                            let mut my_good_domain_model = app_state.my_good_domain_model.write().map_err(|_| ProcessingError::ModelRecovering { model: "MyGoodDomainModel".to_string() })?;
                            app_state.revisions.my_good_domain_model.fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
                            amboss_core::run_step(&mut *my_good_domain_model, |message| ProcessingError::StepPanicked { message }, |my_good_domain_model| { my_good_domain_model.remove_item(item_pos).map_err(ProcessingError::from) },)?.changed([UpdatedModelsFlag::MyGoodDomainModel])
                        },
                    };
                    Ok(result)
                }
            }
        };

        assert_eq!(expected.to_string(), result.to_string());
    }
    #[test]
    #[should_panic(expected = "cqrs_queries provided contains a cqrs command!")]
    fn generate_cqrs_queries_test_fail_because_query() {
        let domain_model_struct_ident = PascalCaseIdent::from("MyGoodDomainModel");
        let all_domain_idents = vec![domain_model_struct_ident.clone()];
        let cqrs_fns = [
            Cqrs::CqrsCommand(CqrsSig {
                fn_ident: "a_command".into(),
                receiver: Receiver::RefMut,
                input: vec![Arg {
                    ident: "command_arg0".into(),
                    tipe: parse_quote!(u8),
                    source: ArgSource::Event,
                }],
                output: parse_quote!(String),
            }),
            Cqrs::CqrsQuery(CqrsSig {
                fn_ident: "a_query".into(),
                receiver: Receiver::Ref,
                input: vec![Arg {
                    ident: "query_arg0".into(),
                    tipe: parse_quote!(u16),
                    source: ArgSource::Event,
                }],
                output: parse_quote!(Vec<u8>),
            }),
            Cqrs::CqrsCommand(CqrsSig {
                fn_ident: "another_command".into(),
                receiver: Receiver::RefMut,
                input: vec![Arg {
                    ident: "another_command_arg0".into(),
                    tipe: parse_quote!(String),
                    source: ArgSource::Event,
                }],
                output: parse_quote!(u8),
            }),
        ];
        let _ = generate_cqrs_queries_impl(
            &domain_model_struct_ident,
            &cqrs_fns,
            &all_domain_idents,
            &[],
        );
    }

    #[test]
    fn generate_cqrs_queries_test() {
        let ast = syn::parse_file(CODE).expect("test oracle should be parsable");
        let domain_model_struct_ident = PascalCaseIdent::from("MyGoodDomainModel");
        let all_domain_idents = vec![domain_model_struct_ident.clone()];
        let processing_error = "MyGoodProcessingError".into();
        let (_, cqrs_q) = get_cqrs_functions(&domain_model_struct_ident, &processing_error, &ast)
            .expect("test oracle has cqrs fns");
        let cqrs_queries = generate_cqrs_queries_impl(
            &domain_model_struct_ident,
            &cqrs_q,
            &all_domain_idents,
            &[],
        );
        let result = quote! {
           #cqrs_queries
        };

        let expected = quote! {
            impl Query for MyGoodDomainModelQuery {
                fn process<Capabilities: runtime_api::AppCapabilities>(
                    self,
                    app_state: &AppState,
                    capabilities: &Capabilities,
                ) -> Result<QueryOutcome, ProcessingError> {
                    match self {
                        MyGoodDomainModelQuery::AllItems => {
                            let my_good_domain_model = app_state.my_good_domain_model.read().map_err(|_| ProcessingError::ModelRecovering { model: "MyGoodDomainModel".to_string() })?;
                            let result = my_good_domain_model.all_items()?;
                            Ok(MyGoodDomainModelQueryOutcome::AllItems(result).into())
                        },
                        MyGoodDomainModelQuery::GetItemsAsString => {
                            let my_good_domain_model = app_state.my_good_domain_model.read().map_err(|_| ProcessingError::ModelRecovering { model: "MyGoodDomainModel".to_string() })?;
                            let result = my_good_domain_model.get_items_as_string()?;
                            Ok(MyGoodDomainModelQueryOutcome::GetItemsAsString(result).into())
                        },
                        MyGoodDomainModelQuery::QueryGetItem(item_pos) => {
                            let my_good_domain_model = app_state.my_good_domain_model.read().map_err(|_| ProcessingError::ModelRecovering { model: "MyGoodDomainModel".to_string() })?;
                            let result = my_good_domain_model.query_get_item(item_pos)?;
                            Ok(MyGoodDomainModelQueryOutcome::QueryGetItem(result).into())
                        },
                    }
                }
            }
        };

        assert_eq!(expected.to_string(), result.to_string());
    }
    #[test]
    fn generate_cqrs_fns_test() {
        let ast = syn::parse_file(CODE).expect("test oracle should be parsable");
        let domain_model_struct_ident = PascalCaseIdent::from("MyGoodDomainModel");
        let all_domain_idents = vec![domain_model_struct_ident.clone()];
        let processing_error = "MyGoodProcessingError".into();
        let (cqrs_c, cqrs_q) =
            get_cqrs_functions(&domain_model_struct_ident, &processing_error, &ast)
                .expect("test oracle has cqrs fns");
        let cqrs_queries = generate_cqrs_queries_impl(
            &domain_model_struct_ident,
            &cqrs_q,
            &all_domain_idents,
            &[],
        );
        let cqrs_commands = generate_cqrs_commands_impl(
            &domain_model_struct_ident,
            &cqrs_c,
            &all_domain_idents,
            &[],
            &[],
        );
        let result = quote! {
           #cqrs_queries
           #cqrs_commands
        };

        let expected = quote! {
            impl Query for MyGoodDomainModelQuery {
                fn process<Capabilities: runtime_api::AppCapabilities>(
                    self,
                    app_state: &AppState,
                    capabilities: &Capabilities,
                ) -> Result<QueryOutcome, ProcessingError> {
                    match self {
                        MyGoodDomainModelQuery::AllItems => {
                            let my_good_domain_model = app_state.my_good_domain_model.read().map_err(|_| ProcessingError::ModelRecovering { model: "MyGoodDomainModel".to_string() })?;
                            let result = my_good_domain_model.all_items()?;
                            Ok(MyGoodDomainModelQueryOutcome::AllItems(result).into())
                        },
                        MyGoodDomainModelQuery::GetItemsAsString => {
                            let my_good_domain_model = app_state.my_good_domain_model.read().map_err(|_| ProcessingError::ModelRecovering { model: "MyGoodDomainModel".to_string() })?;
                            let result = my_good_domain_model.get_items_as_string()?;
                            Ok(MyGoodDomainModelQueryOutcome::GetItemsAsString(result).into())
                        },
                        MyGoodDomainModelQuery::QueryGetItem(item_pos) => {
                            let my_good_domain_model = app_state.my_good_domain_model.read().map_err(|_| ProcessingError::ModelRecovering { model: "MyGoodDomainModel".to_string() })?;
                            let result = my_good_domain_model.query_get_item(item_pos)?;
                            Ok(MyGoodDomainModelQueryOutcome::QueryGetItem(result).into())
                        },
                    }
                }
            }
            impl Event for MyGoodDomainModelCommand {
                fn process<Capabilities: runtime_api::AppCapabilities>(
                    self,
                    app_state: &AppState,
                    capabilities: &Capabilities,
                ) -> Result<EventOutcome, ProcessingError> {
                    let result = match self {
                        MyGoodDomainModelCommand::AddItem(item, priority) => {
                            let mut my_good_domain_model = app_state.my_good_domain_model.write().map_err(|_| ProcessingError::ModelRecovering { model: "MyGoodDomainModel".to_string() })?;
                            app_state.revisions.my_good_domain_model.fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
                            amboss_core::run_step(&mut *my_good_domain_model, |message| ProcessingError::StepPanicked { message }, |my_good_domain_model| { my_good_domain_model.add_item(item, priority).map_err(ProcessingError::from) },)?.changed([UpdatedModelsFlag::MyGoodDomainModel])
                        },
                        MyGoodDomainModelCommand::AddItem2Model(item, priority) => {
                            let mut my_good_domain_model = app_state.my_good_domain_model.write().map_err(|_| ProcessingError::ModelRecovering { model: "MyGoodDomainModel".to_string() })?;
                            app_state.revisions.my_good_domain_model.fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
                            amboss_core::run_step(&mut *my_good_domain_model, |message| ProcessingError::StepPanicked { message }, |my_good_domain_model| { my_good_domain_model.add_item_2_model(item, priority).map_err(ProcessingError::from) },)?.changed([UpdatedModelsFlag::MyGoodDomainModel])
                         },
                        MyGoodDomainModelCommand::ArgumentsHaveOptionAndCollections(
                            option,
                            vec_arg,
                            hash_set_arg,
                            hash_map_arg,
                            priority
                        ) => {
                            let mut my_good_domain_model = app_state.my_good_domain_model.write().map_err(|_| ProcessingError::ModelRecovering { model: "MyGoodDomainModel".to_string() })?;
                            app_state.revisions.my_good_domain_model.fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
                            amboss_core::run_step(&mut *my_good_domain_model, |message| ProcessingError::StepPanicked { message }, |my_good_domain_model| { my_good_domain_model.arguments_have_option_and_collections(
                                option,
                                vec_arg,
                                hash_set_arg,
                                hash_map_arg,
                                priority
                            ).map_err(ProcessingError::from) },)?.changed([UpdatedModelsFlag::MyGoodDomainModel])
                        },
                        MyGoodDomainModelCommand::CommandCleanList => {
                            let mut my_good_domain_model = app_state.my_good_domain_model.write().map_err(|_| ProcessingError::ModelRecovering { model: "MyGoodDomainModel".to_string() })?;
                            app_state.revisions.my_good_domain_model.fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
                            amboss_core::run_step(&mut *my_good_domain_model, |message| ProcessingError::StepPanicked { message }, |my_good_domain_model| { my_good_domain_model.command_clean_list().map_err(ProcessingError::from) },)?.changed([UpdatedModelsFlag::MyGoodDomainModel])
                        },
                        MyGoodDomainModelCommand::RemoveItem(item_pos) => {
                            let mut my_good_domain_model = app_state.my_good_domain_model.write().map_err(|_| ProcessingError::ModelRecovering { model: "MyGoodDomainModel".to_string() })?;
                            app_state.revisions.my_good_domain_model.fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
                            amboss_core::run_step(&mut *my_good_domain_model, |message| ProcessingError::StepPanicked { message }, |my_good_domain_model| { my_good_domain_model.remove_item(item_pos).map_err(ProcessingError::from) },)?.changed([UpdatedModelsFlag::MyGoodDomainModel])
                        },
                    };
                    Ok(result)
                }
            }
        };

        assert_eq!(expected.to_string(), result.to_string());
    }

    #[test]
    fn generate_cqrs_api_test_two_parsed_models() {
        let ast = syn::parse_file(CODE).expect("test oracle for model one should be parsable");
        let ast2 = syn::parse_file(CODE_SECOND_MODEL)
            .expect("test oracle for second model one should be parsable");
        let actual_parsed_models = parse_models(&[
            ParsedDomain {
                base_path: parse_quote!(crate::MyGoodDomainModel),
                ast,
                domain_model_ident: "MyGoodDomainModel".into(),
                exported_idents: Vec::new(),
            },
            ParsedDomain {
                base_path: parse_quote!(crate::MySecondModel),
                ast: ast2,
                domain_model_ident: "MySecondDomainModel".into(),
                exported_idents: Vec::new(),
            },
        ])
        .expect("test oracle has cqrs fns");

        let generated_cqrs_api: Vec<TokenStream> =
            generate_cqrs_api_for_all_models(&actual_parsed_models, &[], &[])
                .iter()
                .map(|api| api.to_token_stream())
                .collect();

        let actual_generated_code = quote! {
            #(#generated_cqrs_api)*
        };
        let expected = quote! {
            #[derive(Clone, Debug, Serialize, Deserialize)]
            pub enum MyGoodDomainModelCommand {
                AddItem(String, usize),
                AddItem2Model(String, usize),
                ArgumentsHaveOptionAndCollections (Option<usize>, Vec<String>, HashSet<String>, HashMap<String>, usize),
                CommandCleanList,
                RemoveItem(usize)
            }
            impl Event for MyGoodDomainModelCommand {
                fn process<Capabilities: runtime_api::AppCapabilities>(
                    self,
                    app_state: &AppState,
                    capabilities: &Capabilities,
                ) -> Result<EventOutcome, ProcessingError> {
                    let result = match self {
                        MyGoodDomainModelCommand::AddItem(item, priority) => {
                            let mut my_good_domain_model = app_state.my_good_domain_model.write().map_err(|_| ProcessingError::ModelRecovering { model: "MyGoodDomainModel".to_string() })?;
                            app_state.revisions.my_good_domain_model.fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
                            amboss_core::run_step(&mut *my_good_domain_model, |message| ProcessingError::StepPanicked { message }, |my_good_domain_model| { my_good_domain_model.add_item(item, priority).map_err(ProcessingError::from) },)?.changed([UpdatedModelsFlag::MyGoodDomainModel])
                        },
                        MyGoodDomainModelCommand::AddItem2Model(item, priority) => {
                            let mut my_good_domain_model = app_state.my_good_domain_model.write().map_err(|_| ProcessingError::ModelRecovering { model: "MyGoodDomainModel".to_string() })?;
                            app_state.revisions.my_good_domain_model.fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
                            amboss_core::run_step(&mut *my_good_domain_model, |message| ProcessingError::StepPanicked { message }, |my_good_domain_model| { my_good_domain_model.add_item_2_model(item, priority).map_err(ProcessingError::from) },)?.changed([UpdatedModelsFlag::MyGoodDomainModel])
                        },
                        MyGoodDomainModelCommand::ArgumentsHaveOptionAndCollections(
                            option,
                            vec_arg,
                            hash_set_arg,
                            hash_map_arg,
                            priority
                        ) => {
                            let mut my_good_domain_model = app_state.my_good_domain_model.write().map_err(|_| ProcessingError::ModelRecovering { model: "MyGoodDomainModel".to_string() })?;
                            app_state.revisions.my_good_domain_model.fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
                            amboss_core::run_step(&mut *my_good_domain_model, |message| ProcessingError::StepPanicked { message }, |my_good_domain_model| { my_good_domain_model.arguments_have_option_and_collections(
                                option,
                                vec_arg,
                                hash_set_arg,
                                hash_map_arg,
                                priority
                            ).map_err(ProcessingError::from) },)?.changed([UpdatedModelsFlag::MyGoodDomainModel])
                        },
                        MyGoodDomainModelCommand::CommandCleanList => {
                            let mut my_good_domain_model = app_state.my_good_domain_model.write().map_err(|_| ProcessingError::ModelRecovering { model: "MyGoodDomainModel".to_string() })?;
                            app_state.revisions.my_good_domain_model.fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
                            amboss_core::run_step(&mut *my_good_domain_model, |message| ProcessingError::StepPanicked { message }, |my_good_domain_model| { my_good_domain_model.command_clean_list().map_err(ProcessingError::from) },)?.changed([UpdatedModelsFlag::MyGoodDomainModel])
                        },
                        MyGoodDomainModelCommand::RemoveItem(item_pos) => {
                            let mut my_good_domain_model = app_state.my_good_domain_model.write().map_err(|_| ProcessingError::ModelRecovering { model: "MyGoodDomainModel".to_string() })?;
                            app_state.revisions.my_good_domain_model.fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
                            amboss_core::run_step(&mut *my_good_domain_model, |message| ProcessingError::StepPanicked { message }, |my_good_domain_model| { my_good_domain_model.remove_item(item_pos).map_err(ProcessingError::from) },)?.changed([UpdatedModelsFlag::MyGoodDomainModel])
                        },
                    };
                    Ok(result)
                }
            }
            #[derive(Debug, Serialize, Deserialize)]
            pub enum MyGoodDomainModelQuery {
                AllItems,
                GetItemsAsString,
                QueryGetItem(usize)
            }
            #[derive(Debug, Serialize, Deserialize)]
            pub enum MyGoodDomainModelQueryOutcome {
                AllItems(Vec<MyGoodModel>),
                GetItemsAsString(Vec<String>),
                QueryGetItem(MyGoodModel)
            }
            impl Query for MyGoodDomainModelQuery {
                fn process<Capabilities: runtime_api::AppCapabilities>(
                    self,
                    app_state: &AppState,
                    capabilities: &Capabilities,
                ) -> Result<QueryOutcome, ProcessingError> {
                    match self {
                        MyGoodDomainModelQuery::AllItems => {
                            let my_good_domain_model = app_state.my_good_domain_model.read().map_err(|_| ProcessingError::ModelRecovering { model: "MyGoodDomainModel".to_string() })?;
                            let result = my_good_domain_model.all_items()?;
                            Ok(MyGoodDomainModelQueryOutcome::AllItems(result).into())
                        },
                        MyGoodDomainModelQuery::GetItemsAsString => {
                            let my_good_domain_model = app_state.my_good_domain_model.read().map_err(|_| ProcessingError::ModelRecovering { model: "MyGoodDomainModel".to_string() })?;
                            let result = my_good_domain_model.get_items_as_string()?;
                            Ok(MyGoodDomainModelQueryOutcome::GetItemsAsString(result).into())
                        },
                        MyGoodDomainModelQuery::QueryGetItem(item_pos) => {
                            let my_good_domain_model = app_state.my_good_domain_model.read().map_err(|_| ProcessingError::ModelRecovering { model: "MyGoodDomainModel".to_string() })?;
                            let result = my_good_domain_model.query_get_item(item_pos)?;
                            Ok(MyGoodDomainModelQueryOutcome::QueryGetItem(result).into())
                        },
                    }
                }
            }
            #[derive(Clone, Debug, Serialize, Deserialize)]
            pub enum MySecondDomainModelCommand {
                AddObject(String, usize),
                AddObject2Model(String, usize),
                CleanAllObjects,
                CopyItem(usize),
                MutateSecondModelAndFirstModel(usize),
                MutateSecondModelAndFirstModelSwitchedParams(usize),
                MutateSecondModelAndReadModel(usize)
            }
            impl Event for MySecondDomainModelCommand {
                fn process<Capabilities: runtime_api::AppCapabilities>(
                    self,
                    app_state: &AppState,
                    capabilities: &Capabilities,
                ) -> Result<EventOutcome, ProcessingError> {
                    let result = match self {
                        MySecondDomainModelCommand::AddObject(item, priority) => {
                            let mut my_second_domain_model = app_state.my_second_domain_model.write().map_err(|_| ProcessingError::ModelRecovering { model: "MySecondDomainModel".to_string() })?;
                            app_state.revisions.my_second_domain_model.fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
                            amboss_core::run_step(&mut *my_second_domain_model, |message| ProcessingError::StepPanicked { message }, |my_second_domain_model| { my_second_domain_model.add_object(item, priority).map_err(ProcessingError::from) },)?.changed([UpdatedModelsFlag::MySecondDomainModel])
                        },
                        MySecondDomainModelCommand::AddObject2Model(object, priority) => {
                            let mut my_second_domain_model = app_state.my_second_domain_model.write().map_err(|_| ProcessingError::ModelRecovering { model: "MySecondDomainModel".to_string() })?;
                            app_state.revisions.my_second_domain_model.fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
                            amboss_core::run_step(&mut *my_second_domain_model, |message| ProcessingError::StepPanicked { message }, |my_second_domain_model| { my_second_domain_model.add_object_2_model(object, priority).map_err(ProcessingError::from) },)?.changed([UpdatedModelsFlag::MySecondDomainModel])
                        },
                        MySecondDomainModelCommand::CleanAllObjects => {
                            let mut my_second_domain_model = app_state.my_second_domain_model.write().map_err(|_| ProcessingError::ModelRecovering { model: "MySecondDomainModel".to_string() })?;
                            app_state.revisions.my_second_domain_model.fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
                            amboss_core::run_step(&mut *my_second_domain_model, |message| ProcessingError::StepPanicked { message }, |my_second_domain_model| { my_second_domain_model.clean_all_objects().map_err(ProcessingError::from) },)?.changed([UpdatedModelsFlag::MySecondDomainModel])
                        },
                        MySecondDomainModelCommand::CopyItem(item_pos) => {
                            let mut my_second_domain_model = app_state.my_second_domain_model.write().map_err(|_| ProcessingError::ModelRecovering { model: "MySecondDomainModel".to_string() })?;
                            app_state.revisions.my_second_domain_model.fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
                            amboss_core::run_step(&mut *my_second_domain_model, |message| ProcessingError::StepPanicked { message }, |my_second_domain_model| { my_second_domain_model.copy_item(item_pos).map_err(ProcessingError::from) },)?.changed([UpdatedModelsFlag::MySecondDomainModel])
                        },
                        MySecondDomainModelCommand::MutateSecondModelAndFirstModel(index) => {
                            let mut _my_good_domain_model = app_state.my_good_domain_model.write().map_err(|_| ProcessingError::ModelRecovering { model: "MyGoodDomainModel".to_string() })?;
                            app_state.revisions.my_good_domain_model.fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
                            let mut my_second_domain_model = app_state.my_second_domain_model.write().map_err(|_| ProcessingError::ModelRecovering { model: "MySecondDomainModel".to_string() })?;
                            app_state.revisions.my_second_domain_model.fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
                            amboss_core::run_step(&mut *my_second_domain_model, |message| ProcessingError::StepPanicked { message }, |my_second_domain_model| { my_second_domain_model.mutate_second_model_and_first_model(&mut *_my_good_domain_model, index).map_err(ProcessingError::from) },)?.changed([UpdatedModelsFlag::MySecondDomainModel, UpdatedModelsFlag::MyGoodDomainModel])
                        },
                        MySecondDomainModelCommand::MutateSecondModelAndFirstModelSwitchedParams(index) => {
                            let mut _my_good_domain_model = app_state.my_good_domain_model.write().map_err(|_| ProcessingError::ModelRecovering { model: "MyGoodDomainModel".to_string() })?;
                            app_state.revisions.my_good_domain_model.fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
                            let mut my_second_domain_model = app_state.my_second_domain_model.write().map_err(|_| ProcessingError::ModelRecovering { model: "MySecondDomainModel".to_string() })?;
                            app_state.revisions.my_second_domain_model.fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
                            amboss_core::run_step(&mut *my_second_domain_model, |message| ProcessingError::StepPanicked { message }, |my_second_domain_model| { my_second_domain_model.mutate_second_model_and_first_model_switched_params(index, &mut *_my_good_domain_model).map_err(ProcessingError::from) },)?.changed([UpdatedModelsFlag::MySecondDomainModel, UpdatedModelsFlag::MyGoodDomainModel])
                        },
                        MySecondDomainModelCommand::MutateSecondModelAndReadModel(index) => {
                            let _my_good_domain_model = app_state.my_good_domain_model.read().map_err(|_| ProcessingError::ModelRecovering { model: "MyGoodDomainModel".to_string() })?;
                            let mut my_second_domain_model = app_state.my_second_domain_model.write().map_err(|_| ProcessingError::ModelRecovering { model: "MySecondDomainModel".to_string() })?;
                            app_state.revisions.my_second_domain_model.fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
                            amboss_core::run_step(&mut *my_second_domain_model, |message| ProcessingError::StepPanicked { message }, |my_second_domain_model| { my_second_domain_model.mutate_second_model_and_read_model(index, &*_my_good_domain_model).map_err(ProcessingError::from) },)?.changed([UpdatedModelsFlag::MySecondDomainModel])
                        },
                    };
                    Ok(result)
                }
            }
            #[derive(Debug, Serialize, Deserialize)]
            pub enum MySecondDomainModelQuery {
                AllObjects,
                GetItemsAsString,
                GetObjectsAsString,
                QueryGetObject(usize),
                QuerySameTodo(String)
            }
            #[derive(Debug, Serialize, Deserialize)]
            pub enum MySecondDomainModelQueryOutcome {
                AllObjects(Vec<String>),
                GetItemsAsString(Vec<String>),
                GetObjectsAsString(Vec<String>),
                QueryGetObject(AnyType),
                QuerySameTodo(bool)
            }
            impl Query for MySecondDomainModelQuery {
                fn process<Capabilities: runtime_api::AppCapabilities>(
                    self,
                    app_state: &AppState,
                    capabilities: &Capabilities,
                ) -> Result<QueryOutcome, ProcessingError> {
                    match self {
                        MySecondDomainModelQuery::AllObjects => {
                            let my_second_domain_model = app_state.my_second_domain_model.read().map_err(|_| ProcessingError::ModelRecovering { model: "MySecondDomainModel".to_string() })?;
                            let result = my_second_domain_model.all_objects()?;
                            Ok(MySecondDomainModelQueryOutcome::AllObjects(result).into())
                        },
                        MySecondDomainModelQuery::GetItemsAsString => {
                            let my_second_domain_model = app_state.my_second_domain_model.read().map_err(|_| ProcessingError::ModelRecovering { model: "MySecondDomainModel".to_string() })?;
                            let result = my_second_domain_model.get_items_as_string()?;
                            Ok(MySecondDomainModelQueryOutcome::GetItemsAsString(result).into())
                        },
                        MySecondDomainModelQuery::GetObjectsAsString => {
                            let my_second_domain_model = app_state.my_second_domain_model.read().map_err(|_| ProcessingError::ModelRecovering { model: "MySecondDomainModel".to_string() })?;
                            let result = my_second_domain_model.get_objects_as_string()?;
                            Ok(MySecondDomainModelQueryOutcome::GetObjectsAsString(result).into())
                        },
                        MySecondDomainModelQuery::QueryGetObject(item_pos) => {
                            let my_second_domain_model = app_state.my_second_domain_model.read().map_err(|_| ProcessingError::ModelRecovering { model: "MySecondDomainModel".to_string() })?;
                            let result = my_second_domain_model.query_get_object(item_pos)?;
                            Ok(MySecondDomainModelQueryOutcome::QueryGetObject(result).into())
                        },
                        MySecondDomainModelQuery::QuerySameTodo(item) => {
                            let _my_good_domain_model = app_state.my_good_domain_model.read().map_err(|_| ProcessingError::ModelRecovering { model: "MyGoodDomainModel".to_string() })?;
                            let my_second_domain_model = app_state.my_second_domain_model.read().map_err(|_| ProcessingError::ModelRecovering { model: "MySecondDomainModel".to_string() })?;
                            let result = my_second_domain_model.query_same_todo(item, &*_my_good_domain_model)?;
                            Ok(MySecondDomainModelQueryOutcome::QuerySameTodo(result).into())
                        },
                    }
                }
            }
        };

        assert_eq!(expected.to_string(), actual_generated_code.to_string());
    }
}
