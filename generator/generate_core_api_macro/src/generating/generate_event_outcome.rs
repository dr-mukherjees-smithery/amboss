use crate::parsing::{
    basic_parsing::ParsedModel,
    parse_effects::{EffectKind, EffectMethodReceiver, ParsedEffect, ParsedEffectMethod},
};
use parse_rust_file_macro::parsing::extract_type::{PascalCaseIdent, SnakeCaseIdent};
use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote};
use syn::{ItemEnum, parse_quote};

struct CapabilitiesSupport {
    struct_def: TokenStream,
    fn_generics: TokenStream,
    handler_type: TokenStream,
    where_clause: TokenStream,
}

/// `phrasing`: the app words a type (`#[amboss::worded]`), so its
/// capabilities hold the phrasing its views are written with.
pub(crate) fn generate_event_outcome_items(
    parsed_effects: &[ParsedEffect],
    phrasing: bool,
) -> TokenStream {
    let spawn_methods = generate_spawn_methods(parsed_effects);
    let capabilities_support = generate_capabilities_support(parsed_effects, phrasing);
    let dispatch_match_arms = generate_dispatch_match_arms(parsed_effects, true);
    let blocking_match_arms = generate_dispatch_match_arms(parsed_effects, false);
    let async_patterns = generate_async_effect_patterns(parsed_effects);
    let CapabilitiesSupport {
        struct_def,
        fn_generics,
        handler_type,
        where_clause,
    } = capabilities_support;
    let is_async_body = if async_patterns.is_empty() {
        quote!(false)
    } else {
        quote!(matches!(self, #(#async_patterns)|*))
    };

    quote! {
        use std::cell::RefCell;

        /// What a command leads to: its calls and follow-ups. What it
        /// changed is not the command's to say: the dispatch adds every
        /// model the command borrowed `&mut` once it returned `Ok`
        /// ([`EventOutcome::changed`]).
        ///
        /// `F` is what may follow: any event (`Events`, the default), or a
        /// command's follow-up type (`#[follows(…)]`), whose variants are
        /// the commands it declared – an outcome of that type names no
        /// other. The dispatch erases it: every step ends as an
        /// `EventOutcome`.
        #[derive(Debug)]
        pub struct EventOutcome<F = Events> {
            updated_models_flag: Vec<UpdatedModelsFlag>,
            follow_up_plan: OutcomePlan,
            /// What the command asks of the app state's saving, in order
            /// (`pause_app_state_saving`, `resume_app_state_saving`,
            /// `check_app_state_saving`).
            saving_requests: Vec<amboss_core::SavingRequest>,
            follow_ups: std::marker::PhantomData<fn() -> F>,
        }

        impl<F> EventOutcome<F> {
            /// Adds `other`'s calls and follow-ups after this outcome's own.
            /// An outcome takes one whose follow-ups it may name
            /// (`G: Into<F>`): a declared type's into any event's, never
            /// any event's into a declared type's.
            pub fn merge<G: Into<F>>(&mut self, other: &mut EventOutcome<G>) {
                self.updated_models_flag.append(&mut other.updated_models_flag);
                self.follow_up_plan.merge(&mut other.follow_up_plan);
                self.saving_requests.append(&mut other.saving_requests);
            }

            /// The models the command borrowed `&mut`, added by the
            /// dispatch once the command returned `Ok` – the only way a
            /// change is named: what is saved and which views are stale
            /// follow from it. The follow-up type ends here: what the
            /// runtime takes is an `EventOutcome`. Private to the
            /// generated API.
            fn changed<const N: usize>(self, flags: [UpdatedModelsFlag; N]) -> EventOutcome {
                let mut updated_models_flag = self.updated_models_flag;
                for flag in flags {
                    if !updated_models_flag.contains(&flag) {
                        updated_models_flag.push(flag);
                    }
                }
                EventOutcome {
                    updated_models_flag,
                    follow_up_plan: self.follow_up_plan,
                    saving_requests: self.saving_requests,
                    follow_ups: std::marker::PhantomData,
                }
            }

            pub fn follow_up_plan(&self) -> &OutcomePlan {
                &self.follow_up_plan
            }

            /// What the command asks of the app state's saving, in order.
            pub fn saving_requests(&self) -> &[amboss_core::SavingRequest] {
                &self.saving_requests
            }

            /// What the command asks of the saving, taken: the runtime
            /// carries it out after the step.
            pub(crate) fn take_saving_requests(&mut self) -> Vec<amboss_core::SavingRequest> {
                std::mem::take(&mut self.saving_requests)
            }
        }

        impl EventOutcome {
            pub fn no_further_follow_ups() -> EventOutcome {
                OutcomeBuilder::new(Vec::new()).complete()
            }

            /// An outcome to name calls on (`trigger_read__…`,
            /// `trigger_action__…`, `trigger_write__…`) and follow-ups, ended
            /// by `no_further_follow_ups()`.
            pub fn plan() -> OutcomeBuilderEffectsTrigger<()> {
                OutcomeBuilderEffectsTrigger::new(OutcomeBuilder::new(Vec::new()))
            }

            /// Pauses the app state's saving while it fails, as the user's
            /// "Pause" does: no write is tried until it is resumed. The
            /// runtime carries it out after the step; a command that fails
            /// asks nothing.
            pub fn pause_app_state_saving() -> OutcomeBuilderEffectsTrigger<()> {
                Self::plan().pause_app_state_saving()
            }

            /// Resumes a paused saving, as the user's "Resume" does: its
            /// write is tried at once.
            pub fn resume_app_state_saving() -> OutcomeBuilderEffectsTrigger<()> {
                Self::plan().resume_app_state_saving()
            }

            /// Checks the saving now, as the user's "Solved" does: a failing
            /// write is tried at once, whatever its pace; a paused saving is
            /// left paused.
            pub fn check_app_state_saving() -> OutcomeBuilderEffectsTrigger<()> {
                Self::plan().check_app_state_saving()
            }

            /// Follow-ups that depend on each other: each one — with its own
            /// follow-ups — finishes before the next starts.
            pub fn follow_up_events_in_sequence<I, E>(events: I) -> OutcomeBuilderEffectsTrigger<()>
            where
                I: IntoIterator<Item = E>,
                E: Into<Events>,
            {
                OutcomeBuilderEffectsTrigger::new(OutcomeBuilder::new(Vec::new()))
                    .follow_up_events_in_sequence(events)
            }

            /// Independent follow-ups: they run at the same time; what comes
            /// after them starts once all of them finished.
            pub fn follow_up_events_in_parallel<I, E>(events: I) -> OutcomeBuilderEffectsTrigger<()>
            where
                I: IntoIterator<Item = E>,
                E: Into<Events>,
            {
                OutcomeBuilderEffectsTrigger::new(OutcomeBuilder::new(Vec::new()))
                    .follow_up_events_in_parallel(events)
            }

            /// Follow-ups that wait for the store: they run once this
            /// step's change is saved – one after the other, in the order
            /// named, not in a job run. With nothing unsaved they follow
            /// the step at once.
            pub fn follow_up_events_once_saved<I, E>(events: I) -> OutcomeBuilderEffectsTrigger<()>
            where
                I: IntoIterator<Item = E>,
                E: Into<Events>,
            {
                OutcomeBuilderEffectsTrigger::new(OutcomeBuilder::new(Vec::new()))
                    .follow_up_events_once_saved(events)
            }

            /// Runs the calls this outcome asked for – its reads, writes
            /// and actions, each as its kind promises (`amboss_core::calls`)
            /// – in trigger order, a parallel group at once, and returns
            /// what follows them. `actions`: the app's actions in flight.
            pub async fn run_calls #fn_generics(
                &mut self,
                capabilities: &std::sync::Arc<#handler_type>,
                actions: &amboss_core::ActionsInFlight,
            ) -> Result<Vec<FollowUp>, ProcessingError>
            #where_clause
            {
                let follow_up_plan = std::mem::take(&mut self.follow_up_plan);
                let effect_count = follow_up_plan.effects.len();
                let results = EffectResults::new(effect_count);
                let mut group_of: Vec<Option<usize>> = vec![None; effect_count];
                for (group, ids) in follow_up_plan.parallel_groups.iter().enumerate() {
                    for &id in ids {
                        if id < effect_count {
                            group_of[id] = Some(group);
                        }
                    }
                }
                let mut pending: Vec<Option<Effects>> =
                    follow_up_plan.effects.into_iter().map(Some).collect();

                for position in 0..effect_count {
                    // A group runs at its first member; the later members are
                    // taken by then.
                    let members: Vec<(usize, Effects)> = match group_of[position] {
                        None => pending[position].take().map(|effect| vec![(position, effect)]),
                        Some(group) => Some(
                            follow_up_plan.parallel_groups[group]
                                .iter()
                                .filter_map(|&id| pending.get_mut(id)?.take().map(|effect| (id, effect)))
                                .collect(),
                        ),
                    }
                    .unwrap_or_default();
                    let (sequential, parallel): (Vec<(usize, Effects)>, Vec<(usize, Effects)>) =
                        if members.len() > 1 {
                            members.into_iter().partition(|(_, effect)| effect.is_async())
                        } else {
                            (members, Vec::new())
                        };
                    if !parallel.is_empty() {
                        let results = &results;
                        std::thread::scope(|scope| {
                            for (effect_id, effect) in parallel {
                                scope.spawn(move || {
                                    dispatch_blocking_effect(effect, effect_id, capabilities, actions, results)
                                });
                            }
                        });
                    }
                    for (effect_id, effect) in sequential {
                        match effect {
                            #(#dispatch_match_arms)*
                        }
                    }
                }

                let mut follow_ups = Vec::new();
                for continuation in follow_up_plan.continuations {
                    if continuation.is_ready(&results) {
                        follow_ups.extend(continuation.take_follow_ups(&results));
                    }
                }

                Ok(follow_ups)
            }
        }

        /// What a step leaves to run after it — `amboss_core::FollowUp` over
        /// this app's events.
        pub type FollowUp = amboss_core::FollowUp<Events>;

        /// An outcome being built: its calls so far (`Handles`, what an
        /// `on_result` closure takes) and `F`, what may follow – as
        /// [`EventOutcome`]'s.
        pub struct OutcomeBuilderEffectsTrigger<Handles, F = Events> {
            builder: OutcomeBuilder,
            handles: Handles,
            follow_ups: std::marker::PhantomData<fn() -> F>,
        }

        impl<F> OutcomeBuilderEffectsTrigger<(), F> {
            fn new(builder: OutcomeBuilder) -> Self {
                Self { builder, handles: (), follow_ups: std::marker::PhantomData }
            }
        }

        impl<Handles, F: Into<Events>> OutcomeBuilderEffectsTrigger<Handles, F> {
            fn with_handles(builder: OutcomeBuilder, handles: Handles) -> Self {
                Self { builder, handles, follow_ups: std::marker::PhantomData }
            }

            pub fn follow_up_events_in_sequence<I, E>(mut self, events: I) -> Self
            where
                I: IntoIterator<Item = E>,
                E: Into<F>,
            {
                self.builder.push_follow_up_events(events.into_iter().map(followed::<F, E>));
                self
            }

            pub fn follow_up_events_in_parallel<I, E>(mut self, events: I) -> Self
            where
                I: IntoIterator<Item = E>,
                E: Into<F>,
            {
                self.builder.push_parallel_follow_up_events(events.into_iter().map(followed::<F, E>));
                self
            }

            /// Follow-ups that run once this step's change is saved
            /// (`amboss_core::FollowUp::OnceSaved`): kept by the runtime,
            /// in memory, until a write of the app state landed that holds
            /// the change; lost with it if the app is killed before.
            pub fn follow_up_events_once_saved<I, E>(mut self, events: I) -> Self
            where
                I: IntoIterator<Item = E>,
                E: Into<F>,
            {
                self.builder.push_once_saved_follow_up_events(events.into_iter().map(followed::<F, E>));
                self
            }

            pub fn on_result<
                R: IntoFollowUps<F>,
                Act: Fn(Handles::SettledArgs) -> R + Send + Sync + 'static,
            >(
                self,
                action: Act,
            ) -> OutcomeBuilderEffectsTrigger<(), F>
            where
                Handles: HandleSettledTuple,
            {
                let mut builder = self.builder;
                builder.push_settled_continuation::<Handles, F, R, Act>(self.handles, action);
                OutcomeBuilderEffectsTrigger::new(builder)
            }

            /// The effects triggered so far in this chain run at the same time
            /// rather than one after the other — for calls that do not depend
            /// on each other (a Bluetooth send beside a hotspot join). Their
            /// order is gone: effects whose order matters (frames on one wire)
            /// stay outside a group.
            pub fn in_parallel(mut self) -> Self
            where
                Handles: HandleSettledTuple,
            {
                let ids = self.handles.effect_ids();
                if ids.len() > 1 {
                    self.builder.parallel_groups.push(ids);
                }
                self
            }

            pub fn fire_and_forget(self) -> OutcomeBuilderEffectsTrigger<(), F> {
                OutcomeBuilderEffectsTrigger::new(self.builder)
            }

            /// Asks the runtime to pause the app state's saving while it
            /// fails (`amboss_core::SavingRequest::Pause`), after the step.
            pub fn pause_app_state_saving(mut self) -> Self {
                self.builder.saving_requests.push(amboss_core::SavingRequest::Pause);
                self
            }

            /// Asks the runtime to resume a paused saving
            /// (`amboss_core::SavingRequest::Resume`), after the step.
            pub fn resume_app_state_saving(mut self) -> Self {
                self.builder.saving_requests.push(amboss_core::SavingRequest::Resume);
                self
            }

            /// Asks the runtime to check the saving now
            /// (`amboss_core::SavingRequest::Check`), after the step.
            pub fn check_app_state_saving(mut self) -> Self {
                self.builder.saving_requests.push(amboss_core::SavingRequest::Check);
                self
            }

            #(#spawn_methods)*
        }

        impl<F> OutcomeBuilderEffectsTrigger<(), F> {
            pub fn no_further_follow_ups(self) -> EventOutcome<F> {
                self.builder.complete()
            }
        }

        /// A follow-up named as `E`, as the event it is: through `F`, the
        /// follow-ups the outcome may name.
        fn followed<F: Into<Events>, E: Into<F>>(event: E) -> Events {
            let follow_up: F = event.into();
            follow_up.into()
        }

        pub struct OutcomeBuilder {
            updated_models_flag: Vec<UpdatedModelsFlag>,
            effects: Vec<Effects>,
            continuations: Vec<Continuation>,
            parallel_groups: Vec<Vec<usize>>,
            saving_requests: Vec<amboss_core::SavingRequest>,
        }

        impl OutcomeBuilder {
            fn new(updated_models_flag: Vec<UpdatedModelsFlag>) -> Self {
                Self {
                    updated_models_flag,
                    effects: Vec::new(),
                    continuations: Vec::new(),
                    parallel_groups: Vec::new(),
                    saving_requests: Vec::new(),
                }
            }

            fn push_follow_up_events<I, E>(&mut self, events: I)
            where
                I: IntoIterator<Item = E>,
                E: Into<Events>,
            {
                let events: Vec<Events> = events.into_iter().map(Into::into).collect();
                if !events.is_empty() {
                    self.continuations
                        .push(Continuation::immediate(ContinuationAction::Immediate(events)));
                }
            }

            fn push_parallel_follow_up_events<I, E>(&mut self, events: I)
            where
                I: IntoIterator<Item = E>,
                E: Into<Events>,
            {
                let events: Vec<Events> = events.into_iter().map(Into::into).collect();
                if !events.is_empty() {
                    self.continuations.push(Continuation::immediate(
                        ContinuationAction::ImmediateInParallel(events),
                    ));
                }
            }

            fn push_once_saved_follow_up_events<I, E>(&mut self, events: I)
            where
                I: IntoIterator<Item = E>,
                E: Into<Events>,
            {
                let events: Vec<Events> = events.into_iter().map(Into::into).collect();
                if !events.is_empty() {
                    self.continuations.push(Continuation::immediate(
                        ContinuationAction::ImmediateOnceSaved(events),
                    ));
                }
            }

            fn complete<F>(self) -> EventOutcome<F> {
                self.finish_internal()
            }

            fn finish_internal<F>(self) -> EventOutcome<F> {
                EventOutcome {
                    updated_models_flag: self.updated_models_flag,
                    follow_up_plan: OutcomePlan {
                        effects: self.effects,
                        continuations: self.continuations,
                        parallel_groups: self.parallel_groups,
                    },
                    saving_requests: self.saving_requests,
                    follow_ups: std::marker::PhantomData,
                }
            }

            fn register_effect(&mut self, effect: Effects) -> usize {
                let id = self.effects.len();
                self.effects.push(effect);
                id
            }

            fn push_settled_continuation<
                H: HandleSettledTuple,
                F,
                R: IntoFollowUps<F>,
                Act: Fn(H::SettledArgs) -> R + Send + Sync + 'static,
            >(
                &mut self,
                handles: H,
                action: Act,
            ) {
                let dependencies = handles.dependencies_settled();
                let handles_for_closure = handles.clone();
                let action_arc: std::sync::Arc<Act> = std::sync::Arc::new(action);
                let action_fn = std::sync::Arc::new(
                    move |results: &EffectResults, effect_id_offset: usize| -> Vec<Events> {
                        let mut handles = handles_for_closure.clone();
                        handles.offset_effect_ids(effect_id_offset);
                        let args: H::SettledArgs = handles.extract_settled(results);
                        (*action_arc)(args).into_follow_ups()
                    },
                );
                self.continuations
                    .push(Continuation::new(dependencies, action_fn));
            }
        }

        /// A step's effects and what follows them. The effects run one after
        /// the other in trigger order — except each parallel group (effect
        /// ids), whose members run at the same time, at the position of the
        /// group's first member.
        #[derive(Debug, Default)]
        pub struct OutcomePlan {
            effects: Vec<Effects>,
            continuations: Vec<Continuation>,
            parallel_groups: Vec<Vec<usize>>,
        }

        impl OutcomePlan {
            pub fn effects(&self) -> &[Effects] {
                &self.effects
            }

            pub fn continuations(&self) -> &[Continuation] {
                &self.continuations
            }

            pub fn parallel_groups(&self) -> &[Vec<usize>] {
                &self.parallel_groups
            }

            /// Nothing follows the step: no call, no follow-up.
            pub fn is_empty(&self) -> bool {
                self.effects.is_empty() && self.continuations.is_empty()
            }

            pub fn merge(&mut self, other: &mut Self) {
                let effect_id_offset = self.effects.len();
                for continuation in &mut other.continuations {
                    continuation.offset_effect_ids(effect_id_offset);
                }

                self.parallel_groups.extend(other.parallel_groups.drain(..).map(|group| {
                    group.into_iter().map(|id| id + effect_id_offset).collect::<Vec<usize>>()
                }));
                self.effects.append(&mut other.effects);
                self.continuations.append(&mut other.continuations);
            }
        }

        /// A call asked for, by its place in the outcome. `Settled` is
        /// what its continuation takes: a read's `ReadEnd<Result<…>>`, a
        /// write's `Result<…>`, an action's `ActionEnd<Result<…>>`.
        pub struct EffectHandle<Settled> {
            id: usize,
            _marker: std::marker::PhantomData<Settled>,
        }

        impl<Settled> EffectHandle<Settled> {
            fn new(id: usize) -> Self {
                Self {
                    id,
                    _marker: std::marker::PhantomData,
                }
            }

            pub fn id(&self) -> usize {
                self.id
            }

            fn offset_id(&mut self, offset: usize) {
                self.id += offset;
            }
        }

        impl<Settled> Copy for EffectHandle<Settled> {}

        impl<Settled> Clone for EffectHandle<Settled> {
            fn clone(&self) -> Self {
                EffectHandle::new(self.id)
            }
        }

        impl<Settled> std::fmt::Debug for EffectHandle<Settled> {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter
                    .debug_struct("EffectHandle")
                    .field("id", &self.id)
                    .finish()
            }
        }

        /// What an `on_result` closure may return: follow-ups an outcome
        /// of `F` may name – one, a `Vec` or an array of them. A command's
        /// follow-up type (`#[follows(…)]`) implements it for itself.
        pub trait IntoFollowUps<F = Events> {
            fn into_follow_ups(self) -> Vec<Events>;
        }

        impl IntoFollowUps for Events {
            fn into_follow_ups(self) -> Vec<Events> {
                vec![self]
            }
        }

        impl IntoFollowUps for Vec<Events> {
            fn into_follow_ups(self) -> Vec<Events> {
                self
            }
        }

        impl<const N: usize> IntoFollowUps for [Events; N] {
            fn into_follow_ups(self) -> Vec<Events> {
                self.into_iter().collect()
            }
        }

        pub trait AddHandle<NewHandle> {
            type Output;
            fn add_handle(self, new: NewHandle) -> Self::Output;
        }

        impl<NewHandle> AddHandle<NewHandle> for () {
            type Output = (NewHandle,);

            fn add_handle(self, new: NewHandle) -> Self::Output {
                (new,)
            }
        }

        impl<A, NewHandle> AddHandle<NewHandle> for (A,) {
            type Output = (A, NewHandle);

            fn add_handle(self, new: NewHandle) -> Self::Output {
                (self.0, new)
            }
        }

        impl<A, B, NewHandle> AddHandle<NewHandle> for (A, B) {
            type Output = (A, B, NewHandle);

            fn add_handle(self, new: NewHandle) -> Self::Output {
                (self.0, self.1, new)
            }
        }

        pub trait HandleSettledTuple: Clone + Send + Sync + 'static {
            type SettledArgs;
            fn dependencies_settled(&self) -> Vec<Dependency>;
            fn extract_settled(&self, results: &EffectResults) -> Self::SettledArgs;
            fn offset_effect_ids(&mut self, offset: usize);
            fn effect_ids(&self) -> Vec<usize>;
        }

        impl<A> HandleSettledTuple for (EffectHandle<A>,)
        where
            A: Send + Sync + 'static,
        {
            type SettledArgs = A;

            fn dependencies_settled(&self) -> Vec<Dependency> {
                vec![Dependency::settled(self.0.id())]
            }

            fn extract_settled(&self, results: &EffectResults) -> Self::SettledArgs {
                results.take_result::<A>(self.0.id())
            }

            fn offset_effect_ids(&mut self, offset: usize) {
                self.0.offset_id(offset);
            }

            fn effect_ids(&self) -> Vec<usize> {
                vec![self.0.id()]
            }
        }

        impl<A, B> HandleSettledTuple for (EffectHandle<A>, EffectHandle<B>)
        where
            A: Send + Sync + 'static,
            B: Send + Sync + 'static,
        {
            type SettledArgs = (A, B);

            fn dependencies_settled(&self) -> Vec<Dependency> {
                vec![Dependency::settled(self.0.id()), Dependency::settled(self.1.id())]
            }

            fn extract_settled(&self, results: &EffectResults) -> Self::SettledArgs {
                (
                    results.take_result::<A>(self.0.id()),
                    results.take_result::<B>(self.1.id()),
                )
            }

            fn offset_effect_ids(&mut self, offset: usize) {
                self.0.offset_id(offset);
                self.1.offset_id(offset);
            }

            fn effect_ids(&self) -> Vec<usize> {
                vec![self.0.id(), self.1.id()]
            }
        }

        impl<A, B, C> HandleSettledTuple for (EffectHandle<A>, EffectHandle<B>, EffectHandle<C>)
        where
            A: Send + Sync + 'static,
            B: Send + Sync + 'static,
            C: Send + Sync + 'static,
        {
            type SettledArgs = (A, B, C);

            fn dependencies_settled(&self) -> Vec<Dependency> {
                vec![
                    Dependency::settled(self.0.id()),
                    Dependency::settled(self.1.id()),
                    Dependency::settled(self.2.id()),
                ]
            }

            fn extract_settled(&self, results: &EffectResults) -> Self::SettledArgs {
                (
                    results.take_result::<A>(self.0.id()),
                    results.take_result::<B>(self.1.id()),
                    results.take_result::<C>(self.2.id()),
                )
            }

            fn offset_effect_ids(&mut self, offset: usize) {
                self.0.offset_id(offset);
                self.1.offset_id(offset);
                self.2.offset_id(offset);
            }

            fn effect_ids(&self) -> Vec<usize> {
                vec![self.0.id(), self.1.id(), self.2.id()]
            }
        }

        /// How each call of a step ended. Behind a lock per entry: the
        /// calls of a parallel group store theirs from their own threads.
        pub struct EffectResults {
            entries: Vec<parking_lot::Mutex<Option<Box<dyn std::any::Any + Send + Sync>>>>,
        }

        impl EffectResults {
            fn new(count: usize) -> Self {
                Self {
                    entries: (0..count).map(|_| parking_lot::Mutex::new(None)).collect(),
                }
            }

            fn store<Settled: Send + Sync + 'static>(&self, id: usize, settled: Settled) {
                *self.entries[id].lock() = Some(Box::new(settled));
            }

            fn is_settled(&self, id: usize) -> bool {
                self.entries[id].lock().is_some()
            }

            fn take_result<Settled: Send + Sync + 'static>(&self, id: usize) -> Settled {
                let settled = self.entries[id]
                    .lock()
                    .take()
                    .expect("Effect result not available");
                *settled
                    .downcast::<Settled>()
                    .expect("Unexpected result type for effect handle")
            }
        }

        pub struct Continuation {
            dependencies: Vec<Dependency>,
            action: ContinuationAction,
            effect_id_offset: usize,
        }

        impl Continuation {
            fn new(
                dependencies: Vec<Dependency>,
                action: std::sync::Arc<dyn Fn(&EffectResults, usize) -> Vec<Events> + Send + Sync>,
            ) -> Self {
                Self {
                    dependencies,
                    action: ContinuationAction::Dynamic(action),
                    effect_id_offset: 0,
                }
            }

            /// Follow-ups named with the outcome: they wait for no call.
            fn immediate(action: ContinuationAction) -> Self {
                Self {
                    dependencies: Vec::new(),
                    action,
                    effect_id_offset: 0,
                }
            }

            fn is_ready(&self, results: &EffectResults) -> bool {
                self.dependencies.iter().all(|dependency| dependency.is_ready(
                    results,
                    self.effect_id_offset,
                ))
            }

            fn offset_effect_ids(&mut self, offset: usize) {
                self.effect_id_offset += offset;
            }

            fn take_follow_ups(self, results: &EffectResults) -> Vec<FollowUp> {
                match self.action {
                    ContinuationAction::Dynamic(action) => action(results, self.effect_id_offset)
                        .into_iter()
                        .map(FollowUp::InSequence)
                        .collect(),
                    ContinuationAction::Immediate(events) => {
                        events.into_iter().map(FollowUp::InSequence).collect()
                    }
                    ContinuationAction::ImmediateInParallel(events) => {
                        vec![FollowUp::InParallel(events)]
                    }
                    ContinuationAction::ImmediateOnceSaved(events) => {
                        vec![FollowUp::OnceSaved(events)]
                    }
                }
            }
        }

        impl std::fmt::Debug for Continuation {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter
                    .debug_struct("Continuation")
                    .field("dependencies", &self.dependencies)
                    .field("effect_id_offset", &self.effect_id_offset)
                    .finish()
            }
        }

        enum ContinuationAction {
            Dynamic(std::sync::Arc<dyn Fn(&EffectResults, usize) -> Vec<Events> + Send + Sync>),
            Immediate(Vec<Events>),
            ImmediateInParallel(Vec<Events>),
            ImmediateOnceSaved(Vec<Events>),
        }

        /// A call a continuation waits for.
        #[derive(Clone, Copy, Debug)]
        pub struct Dependency(usize);

        impl Dependency {
            fn settled(id: usize) -> Self {
                Self(id)
            }

            fn is_ready(&self, results: &EffectResults, offset: usize) -> bool {
                results.is_settled(self.0 + offset)
            }
        }

        #struct_def

        impl Effects {
            /// Whether the capability call is async — such an effect runs on
            /// the step's task, never on a parallel group's thread.
            fn is_async(&self) -> bool {
                #is_async_body
            }
        }

        /// One blocking effect of a parallel group, on its own thread.
        fn dispatch_blocking_effect #fn_generics (
            effect: Effects,
            effect_id: usize,
            capabilities: &std::sync::Arc<#handler_type>,
            actions: &amboss_core::ActionsInFlight,
            results: &EffectResults,
        )
        #where_clause
        {
            #[allow(unreachable_patterns)]
            match effect {
                #(#blocking_match_arms)*
                _ => {}
            }
        }
    }
}

/// The `Effects` variants of async capability methods, as patterns.
fn generate_async_effect_patterns(parsed_effects: &[ParsedEffect]) -> Vec<TokenStream> {
    parsed_effects
        .iter()
        .flat_map(|effect| {
            effect
                .methods
                .iter()
                .filter(|method| method.is_async)
                .map(move |method| {
                    let method_pascal: PascalCaseIdent = method.fn_ident.clone().into();
                    let variant_ident = syn::Ident::new(
                        &format!("{}{}", effect.trait_ident, method_pascal),
                        Span::call_site(),
                    );
                    if method.inputs.is_empty() {
                        quote!(Effects::#variant_ident)
                    } else {
                        quote!(Effects::#variant_ident(..))
                    }
                })
        })
        .collect()
}

/// What a call's continuation takes: the method's own result for a write,
/// wrapped in how the call ended for a read and an action.
fn settled_type(method: &ParsedEffectMethod) -> TokenStream {
    let ok_type = &method.ok_type;
    let err_type = &method.err_type;
    match method.mark.kind {
        EffectKind::Read => quote!(amboss_core::ReadEnd<Result<#ok_type, #err_type>>),
        EffectKind::Action => quote!(amboss_core::ActionEnd<Result<#ok_type, #err_type>>),
        _ => quote!(Result<#ok_type, #err_type>),
    }
}

/// One trigger per triggered method, named by its kind:
/// `trigger_read__…`, `trigger_write__…` (which takes the job run the
/// write is made in), `trigger_action__…`.
fn generate_spawn_methods(parsed_effects: &[ParsedEffect]) -> Vec<TokenStream> {
    parsed_effects
        .iter()
        .flat_map(|effect| {
            let trait_snake = SnakeCaseIdent::from(effect.trait_ident.clone());
            effect.methods.iter().map(move |method| {
                let method_snake = method.fn_ident.clone();
                let kind = match method.mark.kind {
                    EffectKind::Read => "read",
                    EffectKind::Action => "action",
                    _ => "write",
                };
                let fn_name = format_ident!("trigger_{}__{}__{}", kind, trait_snake, method_snake);
                let settled = settled_type(method);

                let arg_idents: Vec<syn::Ident> = method
                    .inputs
                    .iter()
                    .enumerate()
                    .map(|(idx, _)| syn::Ident::new(&format!("arg{idx}"), Span::call_site()))
                    .collect();

                let arg_types = &method.inputs;

                let method_pascal: PascalCaseIdent = method_snake.clone().into();
                let variant_ident = syn::Ident::new(
                    &format!("{}{}", effect.trait_ident, method_pascal),
                    Span::call_site(),
                );

                let effect_expr = if method.inputs.is_empty() {
                    quote!(Effects::#variant_ident)
                } else {
                    quote!(Effects::#variant_ident(#(#arg_idents),*))
                };
                // A write exists only inside a job run: its trigger takes
                // the run, which only a run's command and steps are handed.
                let run = (method.mark.kind == EffectKind::Write)
                    .then(|| quote!(_run: &amboss_core::JobRun,));

                quote! {
                    pub fn #fn_name(
                        self,
                        #run
                        #( #arg_idents : #arg_types ),*
                    ) -> OutcomeBuilderEffectsTrigger<
                        <Handles as AddHandle<EffectHandle<#settled>>>::Output,
                        F,
                    >
                    where
                        #settled: Send + Sync + 'static,
                        Handles: AddHandle<EffectHandle<#settled>>,
                    {
                        let mut builder = self.builder;
                        let effect_id = builder.register_effect(#effect_expr);
                        let handle = EffectHandle::<#settled>::new(effect_id);
                        let handles = self.handles.add_handle(handle);
                        OutcomeBuilderEffectsTrigger::with_handles(builder, handles)
                    }
                }
            })
        })
        .collect()
}

/// The capabilities' struct: a field per effect, and – the app wording a
/// type (`phrasing`) – the app's phrasing, which its views are written with
/// (`Phrasing`), the last argument of `new`: a bridge that hands none does
/// not compile.
fn generate_capabilities_support(
    parsed_effects: &[ParsedEffect],
    phrasing: bool,
) -> CapabilitiesSupport {
    let (phrasing_field, phrasing_param, phrasing_init) = if phrasing {
        (
            quote! {
                /// The app's phrasing of what it marks `#[amboss::worded]`:
                /// every view is written with it.
                pub phrasing: ::std::boxed::Box<dyn Phrasing>,
            },
            quote!(phrasing: impl Phrasing),
            quote!(phrasing: ::std::boxed::Box::new(phrasing),),
        )
    } else {
        (TokenStream::new(), TokenStream::new(), TokenStream::new())
    };
    if parsed_effects.is_empty() && phrasing {
        return CapabilitiesSupport {
            struct_def: quote! {
                #[derive(Debug)]
                pub struct AppCapabilitiesImpl {
                    #phrasing_field
                }

                impl AppCapabilitiesImpl {
                    pub fn new(#phrasing_param) -> Self {
                        Self { #phrasing_init }
                    }
                }
            },
            fn_generics: quote!(),
            handler_type: quote!(AppCapabilitiesImpl),
            where_clause: quote!(),
        };
    }
    if parsed_effects.is_empty() {
        return CapabilitiesSupport {
            struct_def: quote! {
                #[derive(Debug, Default)]
                pub struct AppCapabilitiesImpl;

                impl AppCapabilitiesImpl {
                    pub fn new() -> Self {
                        Self
                    }
                }
            },
            fn_generics: quote!(),
            handler_type: quote!(AppCapabilitiesImpl),
            where_clause: quote!(),
        };
    }

    let type_params: Vec<syn::Ident> = parsed_effects
        .iter()
        .map(|effect| {
            let trait_ident: syn::Ident = effect.trait_ident.clone().into();
            format_ident!("{}Capability", trait_ident)
        })
        .collect();

    let field_idents: Vec<syn::Ident> = parsed_effects
        .iter()
        .map(|effect| {
            syn::Ident::new(
                &SnakeCaseIdent::from(effect.trait_ident.clone()).to_string(),
                Span::call_site(),
            )
        })
        .collect();

    let trait_idents: Vec<syn::Ident> = parsed_effects
        .iter()
        .map(|effect| effect.trait_ident.clone().into())
        .collect();

    let mut new_params: Vec<TokenStream> = field_idents
        .iter()
        .zip(type_params.iter())
        .map(|(field_ident, type_param)| quote!(#field_ident: #type_param))
        .collect();
    if phrasing {
        new_params.push(phrasing_param);
    }

    let bounds: Vec<TokenStream> = parsed_effects
        .iter()
        .zip(type_params.iter().zip(trait_idents.iter()))
        .map(|(_effect, (type_param, trait_ident))| {
            quote!(#type_param: #trait_ident + Send + Sync + 'static)
        })
        .collect();

    let fn_generics = quote!(<#(#type_params),*>);
    let handler_type = quote!(AppCapabilitiesImpl<#(#type_params),*>);
    let where_clause = quote!(where #(#bounds),*);

    let struct_def = quote! {
        #[derive(Debug)]
        pub struct AppCapabilitiesImpl #fn_generics
        #where_clause
        {
            #(pub #field_idents: parking_lot::RwLock<#type_params>,)*
            #phrasing_field
        }

        impl #fn_generics AppCapabilitiesImpl<#(#type_params),*>
        #where_clause
        {
            // One argument per effect: as many as the app names.
            #[allow(clippy::too_many_arguments)]
            pub fn new(#(#new_params),*) -> Self {
                Self {
                    #(#field_idents: parking_lot::RwLock::new(#field_idents),)*
                    #phrasing_init
                }
            }
        }
    };

    CapabilitiesSupport {
        struct_def,
        fn_generics,
        handler_type,
        where_clause,
    }
}

/// One match arm per capability method, dispatching an `Effects` value;
/// `include_async: false` leaves the async methods out (the blocking
/// dispatch of a parallel group).
fn generate_dispatch_match_arms(
    parsed_effects: &[ParsedEffect],
    include_async: bool,
) -> Vec<TokenStream> {
    parsed_effects
        .iter()
        .flat_map(|effect| {
            let field_ident = syn::Ident::new(
                &SnakeCaseIdent::from(effect.trait_ident.clone()).to_string(),
                Span::call_site(),
            );
            effect
                .methods
                .iter()
                .filter(move |method| include_async || !method.is_async)
                .map(move |method| {
                    let method_pascal: PascalCaseIdent = method.fn_ident.clone().into();
                    let variant_ident = syn::Ident::new(
                        &format!("{}{}", effect.trait_ident, method_pascal),
                        Span::call_site(),
                    );
                    let method_ident: syn::Ident = method.fn_ident.clone().into();
                    let arg_idents: Vec<syn::Ident> = method
                        .inputs
                        .iter()
                        .enumerate()
                        .map(|(idx, _)| syn::Ident::new(&format!("arg{idx}"), Span::call_site()))
                        .collect();

                    let pattern = if method.inputs.is_empty() {
                        quote!(Effects::#variant_ident =>)
                    } else {
                        quote!(Effects::#variant_ident(#(#arg_idents),*) =>)
                    };

                    let lock_method = match method._receiver {
                        EffectMethodReceiver::Ref => quote!(read()),
                        EffectMethodReceiver::RefMut => quote!(write()),
                    };
                    let settled = settled_type(method);
                    let body = call_body(CallParts {
                        method,
                        field_ident: &field_ident,
                        method_ident: &method_ident,
                        lock_method: &lock_method,
                        arg_idents: &arg_idents,
                        action: &format!("{}::{}", effect.trait_ident, method.fn_ident),
                    });

                    quote! {
                        #pattern {
                            let settled: #settled = #body;
                            results.store::<#settled>(effect_id, settled);
                        }
                    }
                })
        })
        .collect()
}

/// What a call's dispatch is made of.
struct CallParts<'a> {
    method: &'a ParsedEffectMethod,
    field_ident: &'a syn::Ident,
    method_ident: &'a syn::Ident,
    lock_method: &'a TokenStream,
    arg_idents: &'a [syn::Ident],
    /// `Trait::method`, the action's name among the ones in flight.
    action: &'a str,
}

/// The call of a capability's method as its kind promises: a write hands
/// back the method's result; a read is retried and given up as declared;
/// an action takes its id's place among the ones in flight, or ends as
/// already running. A call with a timeout runs on a thread of its own,
/// which shares the capabilities.
fn call_body(parts: CallParts) -> TokenStream {
    let CallParts {
        method,
        field_ident,
        method_ident,
        lock_method,
        arg_idents,
        action,
    } = parts;
    let mark = &method.mark;
    let millis = |duration: std::time::Duration| {
        let millis = u64::try_from(duration.as_millis()).unwrap_or(u64::MAX);
        quote!(::std::time::Duration::from_millis(#millis))
    };
    if method.is_async {
        let call = quote! {
            {
                let mut capability = capabilities.#field_ident.#lock_method;
                capability.#method_ident(#(#arg_idents),*).await
            }
        };
        return match mark.kind {
            EffectKind::Read => quote!(amboss_core::ReadEnd::Returned(#call)),
            EffectKind::Action => {
                let id = action_id(method, arg_idents);
                quote! {
                    match actions.begin(#action, &#id) {
                        None => amboss_core::ActionEnd::AlreadyRunning,
                        Some(_in_flight) => amboss_core::ActionEnd::Returned(#call),
                    }
                }
            }
            _ => call,
        };
    }
    let call = quote!(capabilities.#field_ident.#lock_method.#method_ident(#(#arg_idents),*));
    let call_again =
        quote!(capabilities.#field_ident.#lock_method.#method_ident(#(#arg_idents.clone()),*));
    match mark.kind {
        EffectKind::Read => {
            let retries = mark.retries;
            let pause = millis(mark.pause);
            match (mark.timeout, mark.retries) {
                (None, 0) => quote!(amboss_core::calls::read_once(|| #call)),
                (None, _) => quote!(amboss_core::calls::read(#retries, #pause, || #call_again)),
                (Some(timeout), _) => {
                    let timeout = millis(timeout);
                    quote! {
                        {
                            let capabilities = std::sync::Arc::clone(capabilities);
                            amboss_core::calls::read_within(#timeout, #retries, #pause, move || #call_again)
                        }
                    }
                }
            }
        }
        EffectKind::Action => {
            let id = action_id(method, arg_idents);
            let run = match mark.timeout {
                None => quote!(amboss_core::calls::act(|| #call)),
                Some(timeout) => {
                    let timeout = millis(timeout);
                    quote! {
                        {
                            let capabilities = std::sync::Arc::clone(capabilities);
                            amboss_core::calls::act_within(#timeout, move || #call)
                        }
                    }
                }
            };
            quote! {
                match actions.begin(#action, &#id) {
                    None => amboss_core::ActionEnd::AlreadyRunning,
                    Some(_in_flight) => #run,
                }
            }
        }
        _ => call,
    }
}

/// The id an action is in flight for: its `by_id` parameters, or nothing
/// – then the method has one id.
fn action_id(method: &ParsedEffectMethod, arg_idents: &[syn::Ident]) -> TokenStream {
    let parts = method.by_id_places.iter().map(|place| &arg_idents[*place]);
    quote!((#(&#parts,)*))
}

/// The flag of a model's field: `<Model><Field>` (`TodoListModelItems`).
pub(crate) fn field_flag_ident(
    model: &impl std::fmt::Display,
    field: &impl std::fmt::Display,
) -> syn::Ident {
    syn::Ident::new(
        &format!("{model}{}", PascalCaseIdent::from(field.to_string())),
        Span::call_site(),
    )
}

pub(crate) fn generate_updated_models_flag(
    models: &[ParsedModel],
    save_standing_viewed: bool,
) -> ItemEnum {
    let mut variants = Vec::new();

    for model in models {
        let model_ident: syn::Ident = model.ident.clone().into();
        variants.push(quote!(#model_ident,));

        for field in &model.fields {
            let combined_ident = field_flag_ident(&model.ident, &field.ident);
            variants.push(quote!(#combined_ident,));
        }
    }
    if save_standing_viewed {
        variants.push(quote!(
            /// The app state's saving changed its standing
            /// (`amboss_core::SaveStanding`): what the views that borrow
            /// it watch. No model holds it.
            SaveStanding,
        ));
    }

    parse_quote!(
        #[derive(Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
        pub enum UpdatedModelsFlag {
            #(#variants)*
        }
    )
}

/// Emit `pub enum ModelKind { … }` — the model-level dimension of
/// `UpdatedModelsFlag`, with one variant per model and the trailing
/// `Model` suffix stripped (e.g. `TodoListModel` → `ModelKind::TodoList`).
/// This is the type returned by `UpdatedModelsFlag::containing_model`,
/// so callers can write exhaustive matches over the model dimension —
/// adding a new model becomes a compile error in every dispatch site
/// instead of silently falling through a `_ =>` arm.
pub(crate) fn generate_model_kind(models: &[ParsedModel]) -> ItemEnum {
    let variants: Vec<TokenStream> = models
        .iter()
        .map(|model| {
            let kind_variant = strip_model_suffix_pascal(&model.ident);
            quote!(#kind_variant,)
        })
        .collect();

    parse_quote!(
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        pub enum ModelKind {
            #(#variants)*
        }
    )
}

/// Emit `impl UpdatedModelsFlag { pub fn containing_model(&self) -> ModelKind {…} }`.
/// `containing_model` returns the `ModelKind` variant that owns the flag
/// — for any field-level variant (e.g. `TodoListModelItems`), it
/// returns the parent model's kind (`ModelKind::TodoList`); for a
/// model-level variant (`TodoListModel`), the same. The runtime executor
/// uses this to accumulate which models are dirty between persists, so
/// it can skip locks/saves for untouched models on flush. Returning the
/// distinct `ModelKind` type (rather than `Self`) lets dispatch sites
/// match exhaustively over the model dimension only.
pub(crate) fn generate_updated_models_flag_impl(
    models: &[ParsedModel],
    save_standing_viewed: bool,
) -> TokenStream {
    if models.is_empty() {
        return TokenStream::new();
    }
    let (standing_model, standing_persisted) = if save_standing_viewed {
        (
            quote!(Self::SaveStanding => None,),
            quote!(Self::SaveStanding => None,),
        )
    } else {
        (TokenStream::new(), TokenStream::new())
    };

    let arms: Vec<TokenStream> = models
        .iter()
        .map(|model| {
            let model_ident: syn::Ident = model.ident.clone().into();
            let kind_variant = strip_model_suffix_pascal(&model.ident);
            let mut patterns: Vec<TokenStream> = vec![quote!(Self::#model_ident)];
            for field in &model.fields {
                let combined_ident = field_flag_ident(&model.ident, &field.ident);
                patterns.push(quote!(Self::#combined_ident));
            }
            quote!(#(#patterns)|* => Some(ModelKind::#kind_variant),)
        })
        .collect();
    let whole_models: Vec<syn::Ident> = models
        .iter()
        .map(|model| model.ident.clone().into())
        .collect();
    // What is saved: a model with a persisted field whole, each persisted
    // field; an ephemeral field, a model of ephemeral fields only, is not.
    let flags_of = |model: &ParsedModel| {
        std::iter::once((model.ident.clone().into(), true))
            .chain(model.fields.iter().map(|field| {
                (
                    field_flag_ident(&model.ident, &field.ident),
                    field.persisted,
                )
            }))
            .collect::<Vec<(syn::Ident, bool)>>()
    };
    let persisted_arms: Vec<TokenStream> = models
        .iter()
        .map(|model| {
            let kind_variant = strip_model_suffix_pascal(&model.ident);
            let saved = model.fields.iter().any(|field| field.persisted);
            let (kept, ephemeral): (Vec<_>, Vec<_>) = flags_of(model)
                .into_iter()
                .partition(|(_, persisted)| saved && *persisted);
            let kept: Vec<syn::Ident> = kept.into_iter().map(|(flag, _)| flag).collect();
            let ephemeral: Vec<syn::Ident> = ephemeral.into_iter().map(|(flag, _)| flag).collect();
            let kept = (!kept.is_empty())
                .then(|| quote!(#(Self::#kept)|* => Some(ModelKind::#kind_variant),));
            let ephemeral = (!ephemeral.is_empty()).then(|| quote!(#(Self::#ephemeral)|* => None,));
            quote!(#kept #ephemeral)
        })
        .collect();
    quote!(
        impl UpdatedModelsFlag {
            /// Return the [`ModelKind`] variant that contains this
            /// flag. For a field-level variant (e.g.
            /// `TodoListModelItems`), returns its parent model
            /// (`ModelKind::TodoList`); for a model-level variant
            /// (`TodoListModel`), the same; `None` for the saving's
            /// standing, which no model holds. Used by the runtime
            /// executor to dedupe per-event flags into a per-model
            /// dirty set for selective persistence.
            pub fn containing_model(&self) -> Option<ModelKind> {
                match self {
                    #(#arms)*
                    #standing_model
                }
            }

            /// Whether a change named `changed` reaches what this flag
            /// names – what a view watches: the same model or field, a
            /// field of the model this flag names whole, or the whole model
            /// of the field this flag names (that change may have reached
            /// every field).
            pub fn covers(&self, changed: &UpdatedModelsFlag) -> bool {
                self == changed
                    || (self.containing_model() == changed.containing_model()
                        && (self.names_a_whole_model() || changed.names_a_whole_model()))
            }

            fn names_a_whole_model(&self) -> bool {
                matches!(self, #(Self::#whole_models)|*)
            }

            /// The model whose saved state this change reaches: a model
            /// with a persisted field whole, or a persisted field; `None`
            /// for an ephemeral field or a model of ephemeral fields only –
            /// the change leaves nothing to save.
            pub fn persisted_model(&self) -> Option<ModelKind> {
                match self {
                    #(#persisted_arms)*
                    #standing_persisted
                }
            }
        }
    )
}

/// Strip a trailing `Model` from a `PascalCaseIdent` so e.g.
/// `TodoListModel` becomes `TodoList`. Used to pick `ModelKind`
/// variant names; falls back to the full ident when stripping would
/// produce an empty string (model literally named `Model`) or when no
/// suffix is present. `pub(super)` so sibling generators (notably
/// `generate_app_state` for the matching `sql_save_dirty` patterns)
/// share the same convention.
pub(crate) fn strip_model_suffix_pascal(ident: &PascalCaseIdent) -> syn::Ident {
    let s = ident.to_string();
    let stripped = s
        .strip_suffix("Model")
        .filter(|stripped| !stripped.is_empty())
        .unwrap_or(&s);
    syn::Ident::new(stripped, Span::call_site())
}
