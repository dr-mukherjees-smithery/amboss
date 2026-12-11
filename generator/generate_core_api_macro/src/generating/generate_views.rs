use parse_rust_file_macro::parsing::extract_type::{PascalCaseIdent, SnakeCaseIdent};
use proc_macro2::{Ident, Span, TokenStream};
use quote::{format_ident, quote};
use syn::{Result, Type, parse_quote};

use crate::generating::cqrs_data::{Arg, Cqrs, CqrsSig};
use crate::generating::generate_cqrs_api::{
    CalledFrom, CapabilityKinds, CommandLockSource, CommandLockTarget, CqrsApi, CqrsQueriesApi,
    LockAccess, capabilities_binding, capability_argument_refusal, collect_command_lock_targets,
    detect_capability_dependency_type, generate_command_lock_statement, generate_cqrs_enum,
    generate_cqrs_query_outcome_enum, is_model_dependency_arg,
};
use crate::generating::generate_event_outcome::{field_flag_ident, strip_model_suffix_pascal};

/// What the view functions become.
pub(crate) struct ViewsApi {
    /// `ViewsQuery`, `ViewsQueryOutcome` and `impl Query for ViewsQuery` —
    /// in the shape of a model's queries, so the umbrella enums, their
    /// converters and the shell re-exports take them like any other.
    pub(crate) cqrs_api: CqrsApi,
    /// `ViewKind`, `dirty_views`, the `QueryOutcome::expect_views_*`
    /// accessors and the byte path's `ViewsQuery::process_flat` and
    /// `view_to_flat`.
    pub(crate) items: TokenStream,
    /// `impl ViewsQuery { pub fn <view>(runtime, …) -> Result<View, _> }`.
    pub(crate) query_helper_impl: TokenStream,
}

/// The views have no model of their own; this name stands where a model's
/// would (`ViewsQuery`, `ViewsQueryOutcome`).
fn views_owner() -> PascalCaseIdent {
    PascalCaseIdent::from("Views")
}

/// The capabilities the views may take: every capability trait of the app
/// (`all`, for telling a capability from an owned argument), the ones with
/// an `#[effect(inline)]` method (`inline`, what a view that borrows a
/// model may name) and those with no other method (`only_inline`: named as
/// they are, the others by their inline view); the ones with an
/// `#[effect(read)]` method (`read`, what a view that borrows no model may
/// name too) and those with no method of another kind
/// (`only_inline_or_read`: named as they are, the others by their read
/// view).
pub(crate) struct ViewCapabilities<'a> {
    pub(crate) all: &'a [PascalCaseIdent],
    pub(crate) inline: &'a [PascalCaseIdent],
    pub(crate) only_inline: &'a [PascalCaseIdent],
    pub(crate) read: &'a [PascalCaseIdent],
    pub(crate) only_inline_or_read: &'a [PascalCaseIdent],
}

impl ViewCapabilities<'_> {
    /// The kinds of methods the capability `name` has.
    pub(crate) fn kinds_of(&self, name: &PascalCaseIdent) -> CapabilityKinds {
        CapabilityKinds {
            inline: self.inline.contains(name),
            read: self.read.contains(name),
            only_inline: self.only_inline.contains(name),
            only_inline_or_read: self.only_inline_or_read.contains(name),
        }
    }
}

pub(crate) fn generate_views_api(
    views: &[CqrsSig],
    all_domain_models: &[PascalCaseIdent],
    capabilities: &ViewCapabilities,
) -> Result<Option<ViewsApi>> {
    if views.is_empty() {
        return Ok(None);
    }
    let owner = views_owner();
    for view in views {
        validate_view_args(view, all_domain_models, capabilities, &owner)?;
    }
    let queries: Vec<Cqrs> = views.iter().cloned().map(Cqrs::CqrsQuery).collect();

    let cqrs_api = CqrsApi {
        base_path: parse_quote!(crate),
        commands_api: None,
        queries_api: Some(CqrsQueriesApi {
            queries_enum: generate_cqrs_enum(&owner, &queries),
            queries_enum_outcome: generate_cqrs_query_outcome_enum(&owner, &queries),
            queries_impl: generate_views_query_impl(views, all_domain_models, capabilities, &owner),
        }),
    };

    let view_kind = generate_view_kind(views, all_domain_models, capabilities, &owner);
    let expect_impl = generate_expect_impl(views, &owner);
    let flat_impl = generate_views_flat_impl(views, all_domain_models, capabilities, &owner);
    Ok(Some(ViewsApi {
        cqrs_api,
        items: quote! {
            #view_kind
            #expect_impl
            #flat_impl
        },
        query_helper_impl: generate_query_helper_impl(views, &owner),
    }))
}

/// A view borrows the models it reads (`&Model`) or their fields
/// (`#[field(Model.name)] alias: &T`), may borrow a capability and owns
/// everything else: the other arguments travel in the query. A view that
/// borrows a model runs under its read locks: it takes a capability with an
/// `#[effect(inline)]` method (`&impl ClockEffects`: a fast lookup) by its
/// inline view, `&` only. One that borrows no model holds no model lock: it
/// may take the capability by its read view too, `&mut` where the methods
/// need it (`gallery: &mut impl ReadMediaLibraryEffects`).
fn validate_view_args(
    view: &CqrsSig,
    all_domain_models: &[PascalCaseIdent],
    capabilities: &ViewCapabilities,
    owner: &PascalCaseIdent,
) -> Result<()> {
    let borrowed_model = borrowed_model(view, all_domain_models, owner);
    for arg in &view.input {
        if let Some(field) = arg.field() {
            if field.mutable {
                return Err(syn::Error::new(
                    Span::call_site(),
                    format!(
                        "view function `{}`, argument `{}`: a view only reads a field: take it as `&T`",
                        view.fn_ident, arg.ident
                    ),
                ));
            }
            continue;
        }
        if saving_fact(&arg.tipe).is_some() {
            continue;
        }
        if let Some(fact) = names_saving_fact(&arg.tipe) {
            return Err(syn::Error::new(
                Span::call_site(),
                format!(
                    "view function `{}`, argument `{}`: the saving's {} is the runtime's – \
                     a view only reads it: take it as `&{}`",
                    view.fn_ident,
                    arg.ident,
                    fact.what(),
                    fact.type_name()
                ),
            ));
        }
        let is_model = is_model_dependency_arg(&arg.tipe, all_domain_models, owner);
        let capability = detect_capability_dependency_type(&arg.tipe, capabilities.all);
        let problem = match (&arg.tipe, is_model, capability) {
            (_, _, Some(capability))
                if capability.access == LockAccess::Write && borrowed_model.is_some() =>
            {
                Some(format!(
                    "a view only reads: take a capability as `&impl Trait`, not `&mut` – a view \
                     that borrows no model may take its read view `&mut`; this one borrows `{}`",
                    borrowed_model.as_deref().unwrap_or_default()
                ))
            }
            (_, _, Some(capability)) => {
                let kinds = capabilities.kinds_of(&capability.trait_ident);
                match &borrowed_model {
                    Some(model) => capability_argument_refusal(
                        &capability,
                        kinds,
                        CalledFrom::ModelLocks,
                    )
                    .map(|refusal| {
                        format!("a view runs under the models' read locks (it borrows `{model}`): {refusal}")
                    }),
                    None => capability_argument_refusal(&capability, kinds, CalledFrom::NoModelLock)
                        .map(|refusal| format!("a view that borrows no model: {refusal}")),
                }
            }
            (Type::Reference(reference), true, None) if reference.mutability.is_none() => None,
            (_, true, None) => Some("a view only reads a model: take it as `&Model`".to_string()),
            (Type::Reference(_), false, None) => Some(
                "only models and capabilities are borrowed; any other argument is owned"
                    .to_string(),
            ),
            (_, false, None) => None,
        };
        if let Some(problem) = problem {
            return Err(syn::Error::new(
                Span::call_site(),
                format!(
                    "view function `{}`, argument `{}`: {problem}",
                    view.fn_ident, arg.ident
                ),
            ));
        }
    }
    Ok(())
}

/// The flag a change of the saving's standing is told by – and the type a
/// view borrows the standing by, `amboss_core::SaveStanding`, by its last
/// path segment.
const SAVE_STANDING: &str = "SaveStanding";

/// What a view may borrow of the saving: the runtime's, bound from the
/// app state as the runtime told it last, under no model's lock; a view
/// that borrows either watches the standing's flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SavingFact {
    /// `saving: &SaveStanding`.
    Standing,
    /// `spell: &UnsoundSpell` – which unsound spell the standing is of.
    Spell,
}

impl SavingFact {
    /// The type the view borrows it by, by its last path segment.
    fn type_name(self) -> &'static str {
        match self {
            Self::Standing => SAVE_STANDING,
            Self::Spell => "UnsoundSpell",
        }
    }

    /// What it is, in a refusal.
    fn what(self) -> &'static str {
        match self {
            Self::Standing => "standing",
            Self::Spell => "unsound spell",
        }
    }

    /// The app state's copy of it, for the view's call.
    fn bound(self) -> TokenStream {
        match self {
            Self::Standing => quote!(&app_state.save_standing.get()),
            Self::Spell => quote!(&app_state.save_standing.spell()),
        }
    }
}

/// What of the saving `tipe` names, borrowed or not.
fn names_saving_fact(tipe: &Type) -> Option<SavingFact> {
    match tipe {
        Type::Reference(reference) => names_saving_fact(&reference.elem),
        Type::Path(path) => path.path.segments.last().and_then(|segment| {
            [SavingFact::Standing, SavingFact::Spell]
                .into_iter()
                .find(|fact| segment.ident == fact.type_name())
        }),
        Type::Paren(paren) => names_saving_fact(&paren.elem),
        Type::Group(group) => names_saving_fact(&group.elem),
        _ => None,
    }
}

/// What of the saving a view's argument borrows: `&SaveStanding` or
/// `&UnsoundSpell`; None: no fact of the saving, or not borrowed `&`.
pub(crate) fn saving_fact(tipe: &Type) -> Option<SavingFact> {
    match tipe {
        Type::Reference(reference) if reference.mutability.is_none() => {
            names_saving_fact(&reference.elem)
        }
        _ => None,
    }
}

/// The first model a view borrows – whole or by a field –, by name; None:
/// it borrows none, so it holds no model lock.
fn borrowed_model(
    view: &CqrsSig,
    all_domain_models: &[PascalCaseIdent],
    owner: &PascalCaseIdent,
) -> Option<String> {
    view.input.iter().find_map(|arg| match arg.field() {
        Some(field) => Some(field.model.to_string()),
        None => all_domain_models
            .iter()
            .find(|model| is_model_dependency_arg(&arg.tipe, std::slice::from_ref(model), owner))
            .map(ToString::to_string),
    })
}

/// What a view reads under a lock — the models it borrows, then the
/// capabilities it takes, in the order every lock is taken in (the
/// commands').
fn view_lock_targets(
    view: &CqrsSig,
    all_domain_models: &[PascalCaseIdent],
    capabilities: &ViewCapabilities,
    owner: &PascalCaseIdent,
) -> Vec<CommandLockTarget> {
    collect_command_lock_targets(
        owner,
        std::slice::from_ref(&Cqrs::CqrsQuery(view.clone())),
        all_domain_models,
        capabilities.all,
        None,
    )
    .into_iter()
    .filter(|target| {
        !matches!(&target.source,
            CommandLockSource::Model { pascal_ident, .. } if pascal_ident == owner)
    })
    .collect()
}

/// The models a view reads, by name.
fn view_models(targets: &[CommandLockTarget]) -> impl Iterator<Item = &PascalCaseIdent> {
    targets.iter().filter_map(|target| match &target.source {
        CommandLockSource::Model { pascal_ident, .. } => Some(pascal_ident),
        CommandLockSource::Capability { .. } => None,
    })
}

/// The arguments that travel in the query: not a model, a field or a
/// capability.
fn plain_args(view: &CqrsSig) -> impl Iterator<Item = &Arg> {
    view.input.iter().filter(|arg| arg.is_event_arg())
}

fn query_enum_ident(owner: &PascalCaseIdent) -> Ident {
    Ident::new(&format!("{owner}Query"), Span::call_site())
}

fn variant_pattern(view: &CqrsSig, owner: &PascalCaseIdent) -> TokenStream {
    let enum_ident = query_enum_ident(owner);
    let variant = PascalCaseIdent::from(view.fn_ident.clone());
    let args: Vec<Ident> = plain_args(view)
        .map(|arg| arg.ident.clone().into())
        .collect();
    if args.is_empty() {
        quote!(#enum_ident::#variant)
    } else {
        quote!(#enum_ident::#variant(#(#args),*))
    }
}

/// One arm per view: it locks what the view borrows, calls the view
/// function and ends in `answer` of the view's outcome
/// (`ViewsQueryOutcome::<View>(result)`) – still under the locks.
fn view_arms(
    views: &[CqrsSig],
    all_domain_models: &[PascalCaseIdent],
    capabilities: &ViewCapabilities,
    owner: &PascalCaseIdent,
    answer: impl Fn(&TokenStream) -> TokenStream,
) -> Vec<TokenStream> {
    let outcome_ident = Ident::new(&format!("{owner}QueryOutcome"), Span::call_site());
    views
        .iter()
        .map(|view| {
            let targets = view_lock_targets(view, all_domain_models, capabilities, owner);
            let lock_statements: Vec<TokenStream> = targets
                .iter()
                .map(generate_command_lock_statement)
                .collect();
            let pattern = variant_pattern(view, owner);
            let variant = PascalCaseIdent::from(view.fn_ident.clone());
            let fn_ident: Ident = view.fn_ident.clone().into();
            let call_args: Vec<TokenStream> = view
                .input
                .iter()
                .map(|arg| {
                    // The saving's standing or its spell, as the runtime
                    // told it last: a copy, under no model's lock.
                    if let Some(fact) = saving_fact(&arg.tipe) {
                        return fact.bound();
                    }
                    if let Some(field) = arg.field() {
                        let model = field.model.to_string();
                        let guard = targets
                            .iter()
                            .find(|target| matches!(&target.source,
                                CommandLockSource::Model { pascal_ident, .. } if pascal_ident.to_string() == model))
                            .map(|target| &target.guard_ident)
                            .expect("the field's model is locked");
                        let name = &field.field;
                        return quote!(&*#guard.amboss_fields(FieldKey { _sealed: () }).#name);
                    }
                    let guard = targets.iter().find(|target| match &target.source {
                        CommandLockSource::Model { pascal_ident, .. } => is_model_dependency_arg(
                            &arg.tipe,
                            std::slice::from_ref(pascal_ident),
                            owner,
                        ),
                        CommandLockSource::Capability { trait_ident, .. } => {
                            detect_capability_dependency_type(
                                &arg.tipe,
                                std::slice::from_ref(trait_ident),
                            )
                            .is_some()
                        }
                    });
                    match guard {
                        // A capability taken `&mut` – by a view that
                        // borrows no model – under its write lock.
                        Some(target) if target.lock_access == LockAccess::Write => {
                            let guard = &target.guard_ident;
                            quote!(&mut *#guard)
                        }
                        Some(target) => {
                            let guard = &target.guard_ident;
                            quote!(&*#guard)
                        }
                        None => {
                            let ident: Ident = arg.ident.clone().into();
                            quote!(#ident)
                        }
                    }
                })
                .collect();
            let answered = answer(&quote!(#outcome_ident::#variant(result)));
            quote! {
                #pattern => {
                    #(#lock_statements)*
                    // Through the module: an argument may be named as its
                    // view (`page(…, page)`) and would shadow the function.
                    let result = self::#fn_ident(#(#call_args),*);
                    #answered
                }
            }
        })
        .collect()
}

/// The capabilities the views' arms take, bound once before the match.
fn views_capabilities_binding(
    views: &[CqrsSig],
    all_domain_models: &[PascalCaseIdent],
    capabilities: &ViewCapabilities,
    owner: &PascalCaseIdent,
) -> TokenStream {
    capabilities_binding(
        views
            .iter()
            .flat_map(|view| view_lock_targets(view, all_domain_models, capabilities, owner))
            .collect::<Vec<_>>()
            .iter(),
    )
}

fn generate_views_query_impl(
    views: &[CqrsSig],
    all_domain_models: &[PascalCaseIdent],
    capabilities: &ViewCapabilities,
    owner: &PascalCaseIdent,
) -> syn::ItemImpl {
    let enum_ident = query_enum_ident(owner);
    let arms = view_arms(
        views,
        all_domain_models,
        capabilities,
        owner,
        |outcome| quote!(Ok(#outcome.into())),
    );
    let capabilities_binding =
        views_capabilities_binding(views, all_domain_models, capabilities, owner);
    parse_quote! {
        impl Query for #enum_ident {
            fn process<Capabilities: runtime_api::AppCapabilities>(
                self,
                app_state: &AppState,
                capabilities: &Capabilities,
            ) -> Result<QueryOutcome, ProcessingError> {
                #capabilities_binding
                match self {
                    #(#arms,)*
                }
            }
        }
    }
}

/// The byte path of a pull: `ViewsQuery::process_view` reads the view
/// under the read locks of what it borrows – the view function's owned
/// value, of one state as the typed answer is – and lets them go as it
/// returns; `ViewsQuery::process_flat` writes that value as the shells
/// read it (`ViewsQueryOutcome::to_flat`) only then, so no change waits
/// for the writing. `view_to_flat` reads the pull (`ViewsQuery::
/// from_flat`) and writes its view.
fn generate_views_flat_impl(
    views: &[CqrsSig],
    all_domain_models: &[PascalCaseIdent],
    capabilities: &ViewCapabilities,
    owner: &PascalCaseIdent,
) -> TokenStream {
    let enum_ident = query_enum_ident(owner);
    let outcome_ident = Ident::new(&format!("{owner}QueryOutcome"), Span::call_site());
    let arms = view_arms(
        views,
        all_domain_models,
        capabilities,
        owner,
        |outcome| quote!(Ok(#outcome)),
    );
    let capabilities_binding =
        views_capabilities_binding(views, all_domain_models, capabilities, owner);
    quote! {
        impl #enum_ident {
            /// The view written as the shells read it: read under the read
            /// locks of what it borrows, written once they are let go – a
            /// worded value with the phrasing the capabilities hold.
            pub fn process_flat<Capabilities: runtime_api::AppCapabilities>(
                self,
                app_state: &AppState,
                capabilities: &Capabilities,
            ) -> Result<::amboss_core::flat::Finished, ProcessingError> {
                self.process_view(app_state, capabilities)
                    .map(|outcome| outcome.to_pulled_flat(capabilities))
            }

            /// The view's value, read under the read locks of what it
            /// borrows: they are let go as this returns.
            fn process_view<Capabilities: runtime_api::AppCapabilities>(
                self,
                app_state: &AppState,
                capabilities: &Capabilities,
            ) -> Result<#outcome_ident, ProcessingError> {
                #capabilities_binding
                match self {
                    #(#arms,)*
                }
            }
        }

        /// The view a shell pulls – its kind (`ViewKind as u16`) and the
        /// bytes of its arguments – written as the shells read it.
        pub fn view_to_flat<Capabilities: runtime_api::AppCapabilities>(
            kind: u16,
            args: &[u8],
            app_state: &AppState,
            capabilities: &Capabilities,
        ) -> Result<::amboss_core::flat::Finished, ProcessingError> {
            #enum_ident::from_flat(kind, args)?.process_flat(app_state, capabilities)
        }
    }
}

/// `ViewKind` and `dirty_views` of an app without views: no kind, no view
/// ever stale – what a shell is told of exists before the first view. No
/// pull names a view: `view_to_flat` refuses every kind.
pub(crate) fn generate_no_view_kind(all_domain_models: &[PascalCaseIdent]) -> TokenStream {
    let view_kind = generate_view_kind(
        &[],
        all_domain_models,
        &ViewCapabilities {
            all: &[],
            inline: &[],
            only_inline: &[],
            read: &[],
            only_inline_or_read: &[],
        },
        &views_owner(),
    );
    quote! {
        #view_kind

        /// The view a shell pulls: the app has none.
        pub fn view_to_flat<Capabilities: runtime_api::AppCapabilities>(
            kind: u16,
            args: &[u8],
            app_state: &AppState,
            capabilities: &Capabilities,
        ) -> Result<::amboss_core::flat::Finished, ProcessingError> {
            let _ = (args, app_state, capabilities);
            Err(ProcessingError::Malformed {
                reason: format!("no view is of the kind {kind}"),
            })
        }
    }
}

/// `ViewKind` names every view; `depends_on` is what its function borrows,
/// and `dirty_views` turns a step's flags into the views to refresh.
fn generate_view_kind(
    views: &[CqrsSig],
    all_domain_models: &[PascalCaseIdent],
    capabilities: &ViewCapabilities,
    owner: &PascalCaseIdent,
) -> TokenStream {
    let variants: Vec<PascalCaseIdent> = views
        .iter()
        .map(|view| PascalCaseIdent::from(view.fn_ident.clone()))
        .collect();
    let count = variants.len();
    let depends_on_arms: Vec<TokenStream> = views
        .iter()
        .zip(&variants)
        .map(|(view, variant)| {
            let targets = view_lock_targets(view, all_domain_models, capabilities, owner);
            let models: Vec<Ident> = view_models(&targets)
                .map(strip_model_suffix_pascal)
                .collect();
            quote!(ViewKind::#variant => &[#(ModelKind::#models),*])
        })
        .collect();
    let watches_arms: Vec<TokenStream> = views
        .iter()
        .zip(&variants)
        .map(|(view, variant)| {
            let flags = watched_flags(view, all_domain_models, owner);
            quote!(ViewKind::#variant => &[#(UpdatedModelsFlag::#flags),*])
        })
        .collect();
    // A shell names a view by its `u16` (a pull, a stale notice): its
    // place in `ALL`. A `repr` on an enum without variants does not build.
    let (repr, to_u16) = if variants.is_empty() {
        (TokenStream::new(), quote!(match self {}))
    } else {
        (quote!(#[repr(u16)]), quote!(self as u16))
    };
    quote! {
        /// One per view function.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #repr
        pub enum ViewKind {
            #(#variants,)*
        }

        impl ViewKind {
            pub const ALL: [ViewKind; #count] = [#(ViewKind::#variants),*];

            /// The view a shell names by its `u16` (`ViewKind as u16`).
            pub fn from_u16(kind: u16) -> Option<ViewKind> {
                ViewKind::ALL.get(usize::from(kind)).copied()
            }

            /// The `u16` a shell names the view by: its place in `ALL`.
            pub fn to_u16(self) -> u16 {
                #to_u16
            }

            /// The models the view is made from — the ones its function
            /// borrows, whole or by a field.
            pub fn depends_on(self) -> &'static [ModelKind] {
                match self {
                    #(#depends_on_arms,)*
                }
            }

            /// What the view reads: a model it borrows whole by the
            /// model's flag, a field it borrows (`#[field(Model.name)]`)
            /// by the field's.
            pub fn watches(self) -> &'static [UpdatedModelsFlag] {
                match self {
                    #(#watches_arms,)*
                }
            }
        }

        /// The views a step's updated-model flags make stale: those
        /// watching what a flag reaches (`UpdatedModelsFlag::covers`).
        pub fn dirty_views(updated: &[UpdatedModelsFlag]) -> std::collections::BTreeSet<ViewKind> {
            ViewKind::ALL
                .into_iter()
                .filter(|view| {
                    view.watches()
                        .iter()
                        .any(|watched| updated.iter().any(|flag| watched.covers(flag)))
                })
                .collect()
        }
    }
}

/// The flags a view watches, in its parameters' order: `&Model` the
/// model's, `#[field(Model.name)]` the field's, `&SaveStanding` and
/// `&UnsoundSpell` the saving's standing's – once.
fn watched_flags(
    view: &CqrsSig,
    all_domain_models: &[PascalCaseIdent],
    owner: &PascalCaseIdent,
) -> Vec<Ident> {
    view.input
        .iter()
        .filter_map(|arg| match arg.field() {
            Some(field) => Some(field_flag_ident(&field.model, &field.field)),
            None if saving_fact(&arg.tipe).is_some() => {
                Some(Ident::new(SAVE_STANDING, Span::call_site()))
            }
            None => all_domain_models
                .iter()
                .find(|model| {
                    is_model_dependency_arg(&arg.tipe, std::slice::from_ref(model), owner)
                })
                .map(|model| model.clone().into()),
        })
        .fold(Vec::new(), |mut flags, flag| {
            if !flags.contains(&flag) {
                flags.push(flag);
            }
            flags
        })
}

fn expect_ident(view: &CqrsSig, owner: &PascalCaseIdent) -> Ident {
    let owner_snake: SnakeCaseIdent = owner.clone().into();
    format_ident!("expect_{}_{}", owner_snake, view.fn_ident)
}

fn generate_expect_impl(views: &[CqrsSig], owner: &PascalCaseIdent) -> TokenStream {
    let outcome_ident = Ident::new(&format!("{owner}QueryOutcome"), Span::call_site());
    let methods: Vec<TokenStream> = views
        .iter()
        .map(|view| {
            let helper_ident = expect_ident(view, owner);
            let variant = PascalCaseIdent::from(view.fn_ident.clone());
            let output = &view.output;
            quote! {
                pub fn #helper_ident(self) -> Result<#output, ProcessingError> {
                    match self {
                        QueryOutcome::#outcome_ident(#outcome_ident::#variant(result)) => Ok(result),
                        _ => Err(ProcessingError::TraitNotImplemented {
                            trait_name: concat!(
                                "QueryOutcome::",
                                stringify!(#outcome_ident),
                                "::",
                                stringify!(#variant)
                            )
                            .to_string(),
                        }),
                    }
                }
            }
        })
        .collect();
    quote! {
        impl QueryOutcome {
            #(#methods)*
        }
    }
}

fn generate_query_helper_impl(views: &[CqrsSig], owner: &PascalCaseIdent) -> TokenStream {
    let enum_ident = query_enum_ident(owner);
    let methods: Vec<TokenStream> = views
        .iter()
        .map(|view| {
            let fn_ident: Ident = view.fn_ident.clone().into();
            let helper_ident = expect_ident(view, owner);
            let args: Vec<TokenStream> = plain_args(view)
                .map(|arg| {
                    let ident: Ident = arg.ident.clone().into();
                    let tipe = &arg.tipe;
                    quote!(#ident: #tipe)
                })
                .collect();
            let query = variant_pattern(view, owner);
            let output = &view.output;
            quote! {
                pub fn #fn_ident(
                    runtime: &impl super::super::runtime_api::ProcessQueryRuntime,
                    #(#args),*
                ) -> Result<#output, ProcessingError> {
                    runtime
                        .process_query_runtime(Queries::#enum_ident(#query))?
                        .#helper_ident()
                }
            }
        })
        .collect();
    quote! {
        impl #enum_ident {
            #(#methods)*
        }
    }
}

#[cfg(test)]
mod tests {
    use parse_rust_file_macro::parsing::extract_type::{PascalCaseIdent, SnakeCaseIdent};
    use pretty_assertions::assert_eq;
    use quote::{ToTokens, quote};
    use syn::parse_quote;

    use super::{ViewCapabilities, generate_no_view_kind, generate_views_api};
    use crate::generating::cqrs_data::{Arg, ArgSource, CqrsSig, Receiver};

    fn models() -> Vec<PascalCaseIdent> {
        vec!["MyGoodDomainModel".into(), "MySecondDomainModel".into()]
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

    /// The app's capabilities: a clock (a fast lookup), a hotspot (a slow
    /// one, only a command's), a crypto (inline and other methods), a gallery
    /// (inline answers, reads, actions) and a folder (reads only).
    fn caps() -> ViewCapabilities<'static> {
        let all: &'static [PascalCaseIdent] = Box::leak(
            vec![
                "ClockEffects".into(),
                "HotspotEffects".into(),
                "CryptoEffects".into(),
                "GalleryEffects".into(),
                "FolderEffects".into(),
            ]
            .into_boxed_slice(),
        );
        let inline: &'static [PascalCaseIdent] = Box::leak(
            vec![
                "ClockEffects".into(),
                "CryptoEffects".into(),
                "GalleryEffects".into(),
            ]
            .into_boxed_slice(),
        );
        let only_inline: &'static [PascalCaseIdent] =
            Box::leak(vec!["ClockEffects".into()].into_boxed_slice());
        let read: &'static [PascalCaseIdent] =
            Box::leak(vec!["GalleryEffects".into(), "FolderEffects".into()].into_boxed_slice());
        let only_inline_or_read: &'static [PascalCaseIdent] =
            Box::leak(vec!["ClockEffects".into(), "FolderEffects".into()].into_boxed_slice());
        ViewCapabilities {
            all,
            inline,
            only_inline,
            read,
            only_inline_or_read,
        }
    }

    /// An argument as the parser reads it: a borrowed one is a model or a
    /// capability the query hands in, an owned one travels.
    fn arg(name: &str, tipe: syn::Type) -> Arg {
        let source = if matches!(tipe, syn::Type::Reference(_)) {
            ArgSource::ByType
        } else {
            ArgSource::Event
        };
        Arg {
            ident: SnakeCaseIdent::from(name),
            tipe,
            source,
        }
    }

    fn views() -> Vec<CqrsSig> {
        vec![
            CqrsSig {
                fn_ident: "all_todos".into(),
                receiver: Receiver::None,
                input: vec![
                    arg("second", parse_quote!(&MySecondDomainModel)),
                    arg("good", parse_quote!(&MyGoodDomainModel)),
                ],
                output: parse_quote!(Vec<String>),
            },
            CqrsSig {
                fn_ident: "summary".into(),
                receiver: Receiver::None,
                input: vec![
                    arg("good", parse_quote!(&MyGoodDomainModel)),
                    arg("now_ms", parse_quote!(i64)),
                ],
                output: parse_quote!(Summary),
            },
        ]
    }

    // Scenario: two views. `all_todos` reads two models, `summary` one and
    // takes a clock. Each query arm locks exactly what its view reads, in
    // model order, and hands the clock through from the query.
    #[test]
    fn a_view_is_a_query_that_locks_what_it_reads() {
        let api = generate_views_api(&views(), &models(), &caps())
            .expect("valid views")
            .expect("there are views");
        let expected = quote! {
            #[derive(Debug, Serialize, Deserialize)]
            pub enum ViewsQuery {
                AllTodos,
                Summary(i64)
            }
            #[derive(Debug, Serialize, Deserialize)]
            pub enum ViewsQueryOutcome {
                AllTodos(Vec<String>),
                Summary(Summary)
            }
            impl Query for ViewsQuery {
                fn process<Capabilities: runtime_api::AppCapabilities>(
                    self,
                    app_state: &AppState,
                    capabilities: &Capabilities,
                ) -> Result<QueryOutcome, ProcessingError> {
                    match self {
                        ViewsQuery::AllTodos => {
                            let _my_good_domain_model = app_state.my_good_domain_model.read().map_err(|_| ProcessingError::ModelRecovering { model: "MyGoodDomainModel".to_string() })?;
                            let _my_second_domain_model = app_state.my_second_domain_model.read().map_err(|_| ProcessingError::ModelRecovering { model: "MySecondDomainModel".to_string() })?;
                            let result = self::all_todos(&*_my_second_domain_model, &*_my_good_domain_model);
                            Ok(ViewsQueryOutcome::AllTodos(result).into())
                        },
                        ViewsQuery::Summary(now_ms) => {
                            let _my_good_domain_model = app_state.my_good_domain_model.read().map_err(|_| ProcessingError::ModelRecovering { model: "MyGoodDomainModel".to_string() })?;
                            let result = self::summary(&*_my_good_domain_model, now_ms);
                            Ok(ViewsQueryOutcome::Summary(result).into())
                        },
                    }
                }
            }
        };
        assert_eq!(
            expected.to_string(),
            api.cqrs_api.to_token_stream().to_string()
        );
    }

    // Scenario: the same two views. A view depends on the models its
    // function borrows; `dirty_views` is derived from that alone.
    #[test]
    fn the_fan_out_is_what_each_view_borrows() {
        let api = generate_views_api(&views(), &models(), &caps())
            .expect("valid views")
            .expect("there are views");
        let generated = api.items.to_string();
        let depends_on = quote! {
            pub fn depends_on(self) -> &'static [ModelKind] {
                match self {
                    ViewKind::AllTodos => &[ModelKind::MyGoodDomain, ModelKind::MySecondDomain],
                    ViewKind::Summary => &[ModelKind::MyGoodDomain],
                }
            }
        };
        assert!(
            generated.contains(&depends_on.to_string()),
            "generated: {generated}"
        );
        let all = quote!(
            pub const ALL: [ViewKind; 2usize] = [ViewKind::AllTodos, ViewKind::Summary];
        );
        assert!(
            generated.contains(&all.to_string()),
            "generated: {generated}"
        );
    }

    // Scenario: the same two views pulled as bytes. Each arm locks what its
    // view reads, as the typed query does, and hands the view's outcome –
    // its value – out of `process_view`, which lets the locks go as it
    // returns; `process_flat` writes the outcome as the shells read it only
    // then, so no change waits for the writing. `view_to_flat` reads the
    // pull and writes its view. A shell names a view by its place in `ALL`,
    // both ways.
    #[test]
    fn a_pulled_view_is_read_under_its_locks_and_written_after() {
        let api = generate_views_api(&views(), &models(), &caps())
            .expect("valid views")
            .expect("there are views");
        let generated = api.items.to_string();
        let arm = quote! {
            ViewsQuery::Summary(now_ms) => {
                let _my_good_domain_model = app_state.my_good_domain_model.read().map_err(|_| ProcessingError::ModelRecovering { model: "MyGoodDomainModel".to_string() })?;
                let result = self::summary(&*_my_good_domain_model, now_ms);
                Ok(ViewsQueryOutcome::Summary(result))
            }
        };
        let read = quote! {
            fn process_view<Capabilities: runtime_api::AppCapabilities>(
                self,
                app_state: &AppState,
                capabilities: &Capabilities,
            ) -> Result<ViewsQueryOutcome, ProcessingError>
        };
        let written = quote! {
            self.process_view(app_state, capabilities)
                .map(|outcome| outcome.to_pulled_flat(capabilities))
        };
        let pull = quote!(ViewsQuery::from_flat(kind, args)?.process_flat(app_state, capabilities));
        let to_u16 = quote!(
            pub fn to_u16(self) -> u16 {
                self as u16
            }
        );
        for expected in [arm, read, written, pull, to_u16] {
            assert!(
                generated.contains(&expected.to_string()),
                "missing {expected}: {generated}"
            );
        }
    }

    // Scenario: an app without views. No kind has a `u16`, and every pull
    // is refused: no view is of its kind.
    #[test]
    fn without_views_every_pull_is_refused() {
        let generated = generate_no_view_kind(&models()).to_string();
        let to_u16 = quote!(
            pub fn to_u16(self) -> u16 {
                match self {}
            }
        );
        let refused = quote!(reason: format!("no view is of the kind {kind}"));
        for expected in [to_u16, refused] {
            assert!(
                generated.contains(&expected.to_string()),
                "missing {expected}: {generated}"
            );
        }
    }

    // Scenario: the same two views watch the models they borrow whole –
    // in the models' order, as they are locked –; a view borrowing a
    // field watches the field, and one borrowing it `&mut` is refused.
    #[test]
    fn a_view_watches_what_it_borrows_and_reads_a_field_only() {
        let api = generate_views_api(&views(), &models(), &caps())
            .expect("valid views")
            .expect("there are views");
        let generated = api.items.to_string();
        let watches = quote! {
            pub fn watches(self) -> &'static [UpdatedModelsFlag] {
                match self {
                    ViewKind::AllTodos => &[UpdatedModelsFlag::MySecondDomainModel, UpdatedModelsFlag::MyGoodDomainModel],
                    ViewKind::Summary => &[UpdatedModelsFlag::MyGoodDomainModel],
                }
            }
        };
        assert!(
            generated.contains(&watches.to_string()),
            "generated: {generated}"
        );
        let field = |mutable: bool| {
            vec![CqrsSig {
                fn_ident: "items".into(),
                receiver: Receiver::None,
                input: vec![Arg {
                    ident: SnakeCaseIdent::from("items"),
                    tipe: if mutable {
                        parse_quote!(&mut Vec<u32>)
                    } else {
                        parse_quote!(&Vec<u32>)
                    },
                    source: ArgSource::Field(crate::generating::cqrs_data::FieldBorrow {
                        model: parse_quote!(MyGoodDomainModel),
                        field: parse_quote!(items),
                        mutable,
                    }),
                }],
                output: parse_quote!(usize),
            }]
        };
        let generated = generate_views_api(&field(false), &models(), &caps())
            .expect("a view reads a field")
            .expect("there are views");
        let items = generated.items.to_string();
        assert!(
            items.contains(
                &quote!(ViewKind::Items => &[UpdatedModelsFlag::MyGoodDomainModelItems])
                    .to_string()
            ),
            "generated: {items}"
        );
        let refused = generate_views_api(&field(true), &models(), &caps())
            .err()
            .expect("a view does not change a field");
        assert!(
            refused
                .to_string()
                .contains("view function `items`, argument `items`: a view only reads a field"),
            "{refused}"
        );
    }

    // Scenario: the shell calls a view by name with the plain arguments
    // only; the models never appear in the helper.
    #[test]
    fn the_helper_takes_the_plain_arguments() {
        let api = generate_views_api(&views(), &models(), &caps())
            .expect("valid views")
            .expect("there are views");
        let expected = quote! {
            pub fn summary(
                runtime: &impl super::super::runtime_api::ProcessQueryRuntime,
                now_ms: i64
            ) -> Result<Summary, ProcessingError> {
                runtime
                    .process_query_runtime(Queries::ViewsQuery(ViewsQuery::Summary(now_ms)))?
                    .expect_views_summary()
            }
        };
        let generated = api.query_helper_impl.to_string();
        assert!(
            generated.contains(&expected.to_string()),
            "generated: {generated}"
        );
    }

    // Scenario: a view that asks for a model mutably, or borrows something
    // that is no model, is refused.
    #[test]
    fn a_view_only_reads() {
        let mutable = vec![CqrsSig {
            fn_ident: "summary".into(),
            receiver: Receiver::None,
            input: vec![arg("good", parse_quote!(&mut MyGoodDomainModel))],
            output: parse_quote!(Summary),
        }];
        let error = generate_views_api(&mutable, &models(), &caps())
            .err()
            .expect("a mutable model is an error");
        assert!(error.to_string().contains("only reads a model"));

        let borrowed = vec![CqrsSig {
            fn_ident: "summary".into(),
            receiver: Receiver::None,
            input: vec![arg("scope", parse_quote!(&[u8]))],
            output: parse_quote!(Summary),
        }];
        let error = generate_views_api(&borrowed, &models(), &caps())
            .err()
            .expect("a borrowed plain argument is an error");
        assert!(
            error
                .to_string()
                .contains("only models and capabilities are borrowed")
        );
    }

    // Scenario: no view functions — nothing is generated.
    #[test]
    fn no_views_no_api() {
        assert!(
            generate_views_api(&[], &models(), &caps())
                .expect("no views is fine")
                .is_none()
        );
    }

    // Scenario: a view takes the clock capability next to a model. Its arm
    // reads the model, then the clock, both under read locks, and hands both
    // through; the clock is no argument of the query, the helper or the
    // dirty fan-out (a capability is no model).
    #[test]
    fn a_view_may_take_an_inline_capability() {
        let views = vec![CqrsSig {
            fn_ident: "day".into(),
            receiver: Receiver::None,
            input: vec![
                arg("good", parse_quote!(&MyGoodDomainModel)),
                arg("clock", parse_quote!(&impl ClockEffects)),
                arg("scope", parse_quote!(u8)),
            ],
            output: parse_quote!(DayView),
        }];
        let api = generate_views_api(&views, &models(), &caps())
            .expect("valid view")
            .expect("there are views");
        let generated = without_trailing_commas(&api.cqrs_api.to_token_stream().to_string());
        for expected in [
            quote!(let app_capabilities = capabilities.as_app_capabilities();),
            quote!(ViewsQuery::Day(scope) =>),
            quote!(let _cap_clock_effects = app_capabilities.clock_effects.read();),
            quote!(let result = self::day(&*_my_good_domain_model, &*_cap_clock_effects, scope);),
            quote!(
                pub enum ViewsQuery {
                    Day(u8),
                }
            ),
        ] {
            let expected = without_trailing_commas(&expected.to_string());
            assert!(
                generated.contains(&expected),
                "{expected}\n\ngenerated: {generated}"
            );
        }
        let helper = api.query_helper_impl.to_string();
        let expected = quote!(
            pub fn day(
                runtime: &impl super::super::runtime_api::ProcessQueryRuntime,
                scope: u8
            ) -> Result<DayView, ProcessingError>
        )
        .to_string();
        assert!(helper.contains(&expected), "helper: {helper}");
        let fan_out = api.items.to_string();
        let depends = quote!(ViewKind::Day => &[ModelKind::MyGoodDomain]).to_string();
        assert!(fan_out.contains(&depends), "fan-out: {fan_out}");
    }

    // Scenario: a view that borrows a model (`good`) runs under its read
    // lock: it takes a capability that is not a fast lookup (a hotspot), or
    // takes the clock mutably: both are refused, naming why.
    #[test]
    fn a_view_takes_only_a_fast_capability_and_only_reads_it() {
        let good = || arg("good", parse_quote!(&MyGoodDomainModel));
        let slow = vec![CqrsSig {
            fn_ident: "day".into(),
            receiver: Receiver::None,
            input: vec![good(), arg("hotspot", parse_quote!(&impl HotspotEffects))],
            output: parse_quote!(DayView),
        }];
        let error = generate_views_api(&slow, &models(), &caps())
            .err()
            .expect("a slow capability is an error")
            .to_string();
        assert!(
            error.contains("`HotspotEffects` has no `#[effect(inline)]` method"),
            "{error}"
        );

        // Scenario: the crypto capability has inline methods (a hash) and
        // others (a key deleted): a view naming the trait itself could call
        // those under the read locks – refused, naming the inline view;
        // named by its inline view it is taken, and read as the trait is.
        let whole = vec![CqrsSig {
            fn_ident: "day".into(),
            receiver: Receiver::None,
            input: vec![good(), arg("crypto", parse_quote!(&impl CryptoEffects))],
            output: parse_quote!(DayView),
        }];
        let error = generate_views_api(&whole, &models(), &caps())
            .err()
            .expect("the whole trait is an error")
            .to_string();
        assert!(
            error.contains("take its inline view, `&impl InlineCryptoEffects`"),
            "{error}"
        );
        let view = vec![CqrsSig {
            fn_ident: "day".into(),
            receiver: Receiver::None,
            input: vec![
                good(),
                arg("crypto", parse_quote!(&impl InlineCryptoEffects)),
            ],
            output: parse_quote!(DayView),
        }];
        let api = generate_views_api(&view, &models(), &caps())
            .expect("the inline view is taken")
            .expect("there are views");
        let generated = api.cqrs_api.to_token_stream().to_string();
        let read =
            quote!(let _cap_crypto_effects = app_capabilities.crypto_effects.read();).to_string();
        assert!(generated.contains(&read), "{generated}");

        let writing = vec![CqrsSig {
            fn_ident: "day".into(),
            receiver: Receiver::None,
            input: vec![good(), arg("clock", parse_quote!(&mut impl ClockEffects))],
            output: parse_quote!(DayView),
        }];
        let error = generate_views_api(&writing, &models(), &caps())
            .err()
            .expect("a mutable capability is an error")
            .to_string();
        assert!(error.contains("not `&mut`"), "{error}");
        assert!(
            error.contains("this one borrows `MyGoodDomainModel`"),
            "{error}"
        );
    }

    // Scenario: if a view takes a model lock, only quick capabilities can be
    // called. A view that borrows a model – whole or by a field – and takes
    // the gallery by its read view (whose photo read may take a second) is
    // refused: the message says it runs under the model locks and names the
    // inline view and the model-free view as the ways out.
    #[test]
    fn a_view_that_borrows_a_model_takes_no_read_view() {
        for borrowing in [
            arg("good", parse_quote!(&MyGoodDomainModel)),
            Arg {
                ident: SnakeCaseIdent::from("title"),
                tipe: parse_quote!(&String),
                source: ArgSource::Field(crate::generating::cqrs_data::FieldBorrow {
                    model: parse_quote!(MyGoodDomainModel),
                    field: parse_quote!(title),
                    mutable: false,
                }),
            },
        ] {
            for taken in [
                parse_quote!(&impl ReadGalleryEffects),
                parse_quote!(&mut impl ReadGalleryEffects),
            ] {
                let refused = vec![CqrsSig {
                    fn_ident: "photo".into(),
                    receiver: Receiver::None,
                    input: vec![borrowing.clone(), arg("gallery", taken)],
                    output: parse_quote!(Vec<u8>),
                }];
                let error = generate_views_api(&refused, &models(), &caps())
                    .err()
                    .expect("a read view under a model lock is an error")
                    .to_string();
                assert!(error.contains("borrows `MyGoodDomainModel`"), "{error}");
                assert!(
                    error.contains("only quick capabilities can be called")
                        || error.contains("not `&mut`"),
                    "{error}"
                );
            }
        }
        let refused = vec![CqrsSig {
            fn_ident: "photo".into(),
            receiver: Receiver::None,
            input: vec![
                arg("good", parse_quote!(&MyGoodDomainModel)),
                arg("gallery", parse_quote!(&impl ReadGalleryEffects)),
            ],
            output: parse_quote!(Vec<u8>),
        }];
        let error = generate_views_api(&refused, &models(), &caps())
            .err()
            .expect("refused")
            .to_string();
        for named in [
            "if a query takes a model lock, only quick capabilities can be called",
            "take its inline view, `&impl InlineGalleryEffects`",
            "a view or a query that borrows no model",
        ] {
            assert!(error.contains(named), "{named}: {error}");
        }
    }

    // Scenario: a view that borrows no model holds no model lock: it takes
    // the gallery by its read view `&mut` (the photo read needs the
    // platform's handle mutably) and is handed the capability under its
    // write lock; the folder (reads only) as the trait itself, `&`. The
    // gallery's whole trait – its delete and save – is refused, naming the
    // read view; the hotspot (actions only) is refused as nothing to read.
    #[test]
    fn a_view_that_borrows_no_model_reads_a_capability() {
        let reading = vec![
            CqrsSig {
                fn_ident: "photo".into(),
                receiver: Receiver::None,
                input: vec![
                    arg("gallery", parse_quote!(&mut impl ReadGalleryEffects)),
                    arg("id", parse_quote!(String)),
                ],
                output: parse_quote!(Vec<u8>),
            },
            CqrsSig {
                fn_ident: "listed".into(),
                receiver: Receiver::None,
                input: vec![arg("folder", parse_quote!(&impl FolderEffects))],
                output: parse_quote!(Vec<String>),
            },
        ];
        let api = generate_views_api(&reading, &models(), &caps())
            .expect("a model-free view takes a read view")
            .expect("there are views");
        let generated = without_trailing_commas(&api.cqrs_api.to_token_stream().to_string());
        for expected in [
            quote!(let mut _cap_gallery_effects = app_capabilities.gallery_effects.write();),
            quote!(let result = self::photo(&mut *_cap_gallery_effects, id);),
            quote!(let _cap_folder_effects = app_capabilities.folder_effects.read();),
            quote!(let result = self::listed(&*_cap_folder_effects);),
        ] {
            let expected = without_trailing_commas(&expected.to_string());
            assert!(generated.contains(&expected), "{expected}\n\n{generated}");
        }
        assert!(
            !generated.contains("_my_good_domain_model"),
            "a model-free view locks no model: {generated}"
        );

        let whole = vec![CqrsSig {
            fn_ident: "photo".into(),
            receiver: Receiver::None,
            input: vec![arg("gallery", parse_quote!(&mut impl GalleryEffects))],
            output: parse_quote!(Vec<u8>),
        }];
        let error = generate_views_api(&whole, &models(), &caps())
            .err()
            .expect("the whole gallery is an error")
            .to_string();
        assert!(
            error.contains("take its read view, `&impl ReadGalleryEffects`"),
            "{error}"
        );
        let slow = vec![CqrsSig {
            fn_ident: "joined".into(),
            receiver: Receiver::None,
            input: vec![arg("hotspot", parse_quote!(&impl HotspotEffects))],
            output: parse_quote!(bool),
        }];
        let error = generate_views_api(&slow, &models(), &caps())
            .err()
            .expect("a capability with nothing to read is an error")
            .to_string();
        assert!(
            error.contains("no `#[effect(inline)]` and no `#[effect(read)]` method"),
            "{error}"
        );
    }

    // Scenario: the problem bar's line of the saving borrows the runtime's
    // standing: bound from the app state as the runtime told it last, under
    // no model's lock; the view watches the standing's flag. Borrowed
    // `&mut` or taken owned it is refused – the standing is the runtime's.
    #[test]
    fn a_view_borrows_the_saving_s_standing() {
        let line = vec![CqrsSig {
            fn_ident: "saving_line".into(),
            receiver: Receiver::None,
            input: vec![arg("saving", parse_quote!(&amboss_core::SaveStanding))],
            output: parse_quote!(SavingLine),
        }];
        let api = generate_views_api(&line, &models(), &caps())
            .expect("a view borrows the standing")
            .expect("there are views");
        let generated = api.cqrs_api.to_token_stream().to_string();
        let call =
            quote!(let result = self::saving_line(&app_state.save_standing.get());).to_string();
        assert!(generated.contains(&call), "{generated}");
        assert!(!generated.contains(".read()"), "no lock: {generated}");
        let watches =
            quote!(ViewKind::SavingLine => &[UpdatedModelsFlag::SaveStanding]).to_string();
        assert!(api.items.to_string().contains(&watches), "{}", api.items);

        for refused in [parse_quote!(&mut SaveStanding), parse_quote!(SaveStanding)] {
            let view = vec![CqrsSig {
                fn_ident: "saving_line".into(),
                receiver: Receiver::None,
                input: vec![arg("saving", refused)],
                output: parse_quote!(SavingLine),
            }];
            let error = generate_views_api(&view, &models(), &caps())
                .err()
                .expect("refused")
                .to_string();
            assert!(error.contains("take it as `&SaveStanding`"), "{error}");
        }
    }

    // Scenario: the line shows which unsound spell the saving is in: the
    // view borrows the spell beside the standing, both bound from the app
    // state as the runtime told them last; it watches the standing's
    // flag, once. `&mut` or owned, the spell is refused as the standing is.
    #[test]
    fn a_view_borrows_the_saving_s_unsound_spell() {
        let line = vec![CqrsSig {
            fn_ident: "saving_line".into(),
            receiver: Receiver::None,
            input: vec![
                arg("saving", parse_quote!(&amboss_core::SaveStanding)),
                arg("spell", parse_quote!(&amboss_core::UnsoundSpell)),
            ],
            output: parse_quote!(SavingLine),
        }];
        let api = generate_views_api(&line, &models(), &caps())
            .expect("a view borrows the spell")
            .expect("there are views");
        let generated = api.cqrs_api.to_token_stream().to_string();
        let call = quote!(let result = self::saving_line(
            &app_state.save_standing.get(),
            &app_state.save_standing.spell()
        );)
        .to_string();
        assert!(generated.contains(&call), "{generated}");
        let watches =
            quote!(ViewKind::SavingLine => &[UpdatedModelsFlag::SaveStanding]).to_string();
        assert!(api.items.to_string().contains(&watches), "{}", api.items);

        for refused in [parse_quote!(&mut UnsoundSpell), parse_quote!(UnsoundSpell)] {
            let view = vec![CqrsSig {
                fn_ident: "saving_spell".into(),
                receiver: Receiver::None,
                input: vec![arg("spell", refused)],
                output: parse_quote!(u32),
            }];
            let error = generate_views_api(&view, &models(), &caps())
                .err()
                .expect("refused")
                .to_string();
            assert!(error.contains("take it as `&UnsoundSpell`"), "{error}");
        }
    }
}
