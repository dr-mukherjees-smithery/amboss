use crate::effect_crypto_file::*;
use crate::effect_of_something_file::*;
use crate::good_source_file::{DomainItem, MyGoodDomainModel};
use crate::second_model_file::{
    MySecondDomainModel, MySecondDomainModelEffect, SecondItem,
};
use crate::third_model_file::{MyThirdDomainModel, ThirdDomainItem};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
///The id the app is published under, from `[workspace.metadata.amboss]` of the workspace's root `Cargo.toml`.
pub const APP_ID: ::amboss_capabilities::AppId = match ::amboss_capabilities::AppId::try_new(
    "ch.smithery.amboss.fixture",
) {
    Ok(id) => id,
    Err(_) => panic!("generate_core_api checked this app id"),
};
const _: &[u8] = include_bytes!(
    concat!(env!("CARGO_MANIFEST_DIR"), "/../../Cargo.toml")
);
pub mod runtime_api {
    use super::*;
    pub trait AppCapabilities {
        type AccountProvisioningEffectsCapability: AccountProvisioningEffects
            + Send
            + Sync
            + 'static;
        type UiEffectsCapability: UiEffects + Send + Sync + 'static;
        fn as_app_capabilities(
            &self,
        ) -> &AppCapabilitiesImpl<
            Self::AccountProvisioningEffectsCapability,
            Self::UiEffectsCapability,
        >;
    }
    impl<AccountProvisioningEffectsCapability, UiEffectsCapability> AppCapabilities
    for AppCapabilitiesImpl<AccountProvisioningEffectsCapability, UiEffectsCapability>
    where
        AccountProvisioningEffectsCapability: AccountProvisioningEffects + Send + Sync
            + 'static,
        UiEffectsCapability: UiEffects + Send + Sync + 'static,
    {
        type AccountProvisioningEffectsCapability = AccountProvisioningEffectsCapability;
        type UiEffectsCapability = UiEffectsCapability;
        fn as_app_capabilities(
            &self,
        ) -> &AppCapabilitiesImpl<
            AccountProvisioningEffectsCapability,
            UiEffectsCapability,
        > {
            self
        }
    }
    /// The complete state of the app: every model behind a lock of its
    /// own, so steps on different models run at the same time. The
    /// runtime holds the one instance.
    #[derive(Debug, Default)]
    pub struct AppState {
        pub(crate) my_good_domain_model: std::sync::RwLock<MyGoodDomainModel>,
        pub(crate) my_second_domain_model: std::sync::RwLock<MySecondDomainModel>,
        pub(crate) my_third_domain_model: std::sync::RwLock<MyThirdDomainModel>,
        pub(crate) revisions: ModelRevisions,
        /// The app state's saving as the runtime told it last – what
        /// a view borrows as `&SaveStanding`. Ephemeral.
        pub(crate) save_standing: amboss_core::SaveStandingShown,
    }
    /// A count per model, raised by every step that takes the model's
    /// write lock (and by a model replaced): a two-phase `commit!()`
    /// command compares it before and after its computation to see
    /// the model unchanged. Ephemeral – 0 at every start.
    #[derive(Debug, Default)]
    pub struct ModelRevisions {
        pub(crate) my_good_domain_model: ::std::sync::atomic::AtomicU64,
        pub(crate) my_second_domain_model: ::std::sync::atomic::AtomicU64,
        pub(crate) my_third_domain_model: ::std::sync::atomic::AtomicU64,
    }
    #[derive(Debug, Serialize, Deserialize)]
    pub struct AppStateSnapshot {
        my_good_domain_model: MyGoodDomainModel,
        my_second_domain_model: MySecondDomainModel,
        my_third_domain_model: MyThirdDomainModel,
    }
    impl serde::Serialize for AppState {
        fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
        where
            S: serde::Serializer,
        {
            use serde::ser::SerializeStruct;
            let mut st = serializer.serialize_struct("AppState", 3usize)?;
            st.serialize_field(
                "my_good_domain_model",
                &*self
                    .my_good_domain_model
                    .read()
                    .map_err(<S::Error as serde::ser::Error>::custom)?,
            )?;
            st.serialize_field(
                "my_second_domain_model",
                &*self
                    .my_second_domain_model
                    .read()
                    .map_err(<S::Error as serde::ser::Error>::custom)?,
            )?;
            st.serialize_field(
                "my_third_domain_model",
                &*self
                    .my_third_domain_model
                    .read()
                    .map_err(<S::Error as serde::ser::Error>::custom)?,
            )?;
            st.end()
        }
    }
    impl<'de> serde::Deserialize<'de> for AppState {
        fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
        where
            D: serde::Deserializer<'de>,
        {
            let persisted = AppStateSnapshot::deserialize(deserializer)?;
            Ok(Self {
                my_good_domain_model: std::sync::RwLock::new(
                    persisted.my_good_domain_model,
                ),
                my_second_domain_model: std::sync::RwLock::new(
                    persisted.my_second_domain_model,
                ),
                my_third_domain_model: std::sync::RwLock::new(
                    persisted.my_third_domain_model,
                ),
                revisions: ModelRevisions::default(),
                save_standing: amboss_core::SaveStandingShown::default(),
            })
        }
    }
    impl AppState {
        pub fn new() -> Self {
            log::trace!("creating new app state");
            Self {
                my_good_domain_model: std::sync::RwLock::new(
                    MyGoodDomainModel::default(),
                ),
                my_second_domain_model: std::sync::RwLock::new(
                    MySecondDomainModel::default(),
                ),
                my_third_domain_model: std::sync::RwLock::new(
                    MyThirdDomainModel::default(),
                ),
                revisions: ModelRevisions::default(),
                save_standing: amboss_core::SaveStandingShown::default(),
            }
        }
    }
    impl<'a> From<&'a AppState> for Vec<u8> {
        fn from(state: &'a AppState) -> Self {
            bincode::serde::encode_to_vec(state, bincode::config::standard())
                .expect("encoding AppState should not fail")
        }
    }
    impl TryFrom<Vec<u8>> for AppState {
        type Error = bincode::error::DecodeError;
        fn try_from(bytes: Vec<u8>) -> Result<Self, Self::Error> {
            bincode::serde::decode_from_slice(&bytes, bincode::config::standard())
                .map(|(state, _)| state)
        }
    }
    impl<'a> From<&'a AppState> for AppStateSnapshot {
        fn from(state: &'a AppState) -> Self {
            Self {
                my_good_domain_model: state
                    .my_good_domain_model
                    .read()
                    .expect("Lock is poisoned!")
                    .clone(),
                my_second_domain_model: state
                    .my_second_domain_model
                    .read()
                    .expect("Lock is poisoned!")
                    .clone(),
                my_third_domain_model: state
                    .my_third_domain_model
                    .read()
                    .expect("Lock is poisoned!")
                    .clone(),
            }
        }
    }
    impl AppState {
        /// Never panics: a poisoned model (a step panicked holding
        /// it, see [`AppState::recover_poisoned_models`]) is read as
        /// it is until the recovery replaces it.
        pub fn my_good_domain_snapshot(&self) -> MyGoodDomainModel {
            self.my_good_domain_model
                .read()
                .unwrap_or_else(::std::sync::PoisonError::into_inner)
                .clone()
        }
        /// Replaces the whole model — which also heals a poisoned one.
        pub fn set_my_good_domain(&self, model: MyGoodDomainModel) {
            *self
                .my_good_domain_model
                .write()
                .unwrap_or_else(::std::sync::PoisonError::into_inner) = model;
            self.my_good_domain_model.clear_poison();
            self.revisions
                .my_good_domain_model
                .fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
        }
        /// Never panics: a poisoned model (a step panicked holding
        /// it, see [`AppState::recover_poisoned_models`]) is read as
        /// it is until the recovery replaces it.
        pub fn my_second_domain_snapshot(&self) -> MySecondDomainModel {
            self.my_second_domain_model
                .read()
                .unwrap_or_else(::std::sync::PoisonError::into_inner)
                .clone()
        }
        /// Replaces the whole model — which also heals a poisoned one.
        pub fn set_my_second_domain(&self, model: MySecondDomainModel) {
            *self
                .my_second_domain_model
                .write()
                .unwrap_or_else(::std::sync::PoisonError::into_inner) = model;
            self.my_second_domain_model.clear_poison();
            self.revisions
                .my_second_domain_model
                .fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
        }
        /// Never panics: a poisoned model (a step panicked holding
        /// it, see [`AppState::recover_poisoned_models`]) is read as
        /// it is until the recovery replaces it.
        pub fn my_third_domain_snapshot(&self) -> MyThirdDomainModel {
            self.my_third_domain_model
                .read()
                .unwrap_or_else(::std::sync::PoisonError::into_inner)
                .clone()
        }
        /// Replaces the whole model — which also heals a poisoned one.
        pub fn set_my_third_domain(&self, model: MyThirdDomainModel) {
            *self
                .my_third_domain_model
                .write()
                .unwrap_or_else(::std::sync::PoisonError::into_inner) = model;
            self.my_third_domain_model.clear_poison();
            self.revisions
                .my_third_domain_model
                .fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
        }
        /// Whether one of `models` is poisoned – half-changed by a
        /// step that panicked, not reloaded yet
        /// ([`Self::recover_poisoned_models`]). A save leaves such a
        /// model out ([`Self::snapshot_dirty`]).
        pub fn any_poisoned(
            &self,
            models: &::std::collections::HashSet<ModelKind>,
        ) -> bool {
            <Self as amboss_core::CoreState<AppCore>>::any_poisoned(self, models)
        }
        /// Every model a panicking step left poisoned (it held the
        /// model's write lock, the model may be half-changed) is
        /// replaced by its persisted state – an ephemeral model by its
        /// default – and unpoisoned. One model lock at a time: the
        /// persisted models in alphabetical order, then the ephemeral
        /// ones. Returns the model-level flags of the reloaded
        /// models, for publishing. Their unpersisted changes are lost — what a process kill
        /// loses (the persist debounce) — and unpersisted fields reset
        /// to their defaults, as on a restart.
        pub fn recover_poisoned_models(
            &self,
            tx: &::rusqlite::Transaction<'_>,
        ) -> ::rusqlite::Result<Vec<UpdatedModelsFlag>> {
            <Self as amboss_core::CoreState<AppCore>>::recover_poisoned_models(self, tx)
        }
        /// Load every persisted model from the SQL store, returning a
        /// fresh `AppState`. Each per-model `sql_load` handles the
        /// empty-table case itself (`NotSet` for singletons, empty
        /// maps for the rest), so a freshly migrated DB always loads
        /// cleanly — any `Err` is an integrity failure and rolls back
        /// the surrounding transaction.
        pub fn sql_load(tx: &::rusqlite::Transaction<'_>) -> ::rusqlite::Result<Self> {
            <Self as amboss_core::CoreState<AppCore>>::sql_load(tx)
        }
        /// The models whose [`ModelKind`] appears in `dirty`, as a
        /// write saves them: their values kept in files first, then
        /// their rows ([`DirtyModels`]). Models not in `dirty` are
        /// skipped — not locked, not cloned. The caller writes the
        /// rows inside a single transaction so a crash mid-flush
        /// leaves the DB consistent.
        /// A poisoned model (see [`Self::recover_poisoned_models`])
        /// is skipped: its state is broken, the recovery reloads the
        /// persisted one.
        ///
        /// **Cross-model atomicity.** Read guards for every dirty
        /// model are acquired in alphabetical model order (matching
        /// the order writers use) and held in `let` bindings until
        /// the function returns. By the time cloning starts every
        /// dirty model is locked, so a concurrent multi-model
        /// command that touches any of them blocks on its first
        /// lock and can't sneak between our reads. The cloned
        /// snapshots (`snap_*`) form an atomic point-in-time
        /// snapshot of the dirty subset; locks are released
        /// (`drop(guard_*)`) before any SQL I/O so the writes
        /// happen unencumbered.
        ///
        /// Use [`UpdatedModelsFlag::containing_model`] to derive
        /// `ModelKind` values from per-event flags. `ModelKind`
        /// variants for models without SQL persistence are silently
        /// ignored — only models the persistence classifier
        /// recognised emit save logic here.
        pub fn snapshot_dirty(
            &self,
            dirty: &::std::collections::HashSet<ModelKind>,
        ) -> DirtyModels {
            <Self as amboss_core::CoreState<AppCore>>::snapshot_dirty(self, dirty)
        }
    }
    /// The dirty models as a write saves them
    /// ([`AppState::snapshot_dirty`]): a clone of each, taken at one
    /// point in time.
    pub struct DirtyModels {
        my_good_domain_model: ::std::option::Option<MyGoodDomainModel>,
        my_second_domain_model: ::std::option::Option<MySecondDomainModel>,
        my_third_domain_model: ::std::option::Option<MyThirdDomainModel>,
    }
    impl amboss_core::CoreSnapshot<AppCore> for DirtyModels {
        fn models_with_files(&self) -> ::std::vec::Vec<ModelKind> {
            #[allow(
                unused_mut,
                reason = "an app without a value kept in a file names none"
            )]
            let mut models = ::std::vec::Vec::new();
            models
        }
        fn files_mut(
            &mut self,
            visit: &mut dyn FnMut(ModelKind, &mut amboss_core::FileBytes),
        ) {
            let _ = visit;
        }
        fn sql_save(&self, tx: &::rusqlite::Transaction<'_>) -> ::rusqlite::Result<()> {
            if let ::std::option::Option::Some(model) = &self.my_good_domain_model {
                model.sql_save(tx)?;
            }
            if let ::std::option::Option::Some(model) = &self.my_second_domain_model {
                model.sql_save(tx)?;
            }
            if let ::std::option::Option::Some(model) = &self.my_third_domain_model {
                model.sql_save(tx)?;
            }
            Ok(())
        }
    }
    impl amboss_core::CoreState<AppCore> for AppState {
        type Snapshot = DirtyModels;
        fn any_poisoned(&self, models: &::std::collections::HashSet<ModelKind>) -> bool {
            false
                || (models.contains(&ModelKind::MyGoodDomain)
                    && self.my_good_domain_model.is_poisoned())
                || (models.contains(&ModelKind::MySecondDomain)
                    && self.my_second_domain_model.is_poisoned())
                || (models.contains(&ModelKind::MyThirdDomain)
                    && self.my_third_domain_model.is_poisoned())
        }
        fn save_standing(&self) -> &amboss_core::SaveStandingShown {
            &self.save_standing
        }
        fn recover_poisoned_models(
            &self,
            tx: &::rusqlite::Transaction<'_>,
        ) -> ::rusqlite::Result<Vec<UpdatedModelsFlag>> {
            let mut recovered = Vec::new();
            if self.my_good_domain_model.is_poisoned() {
                let persisted = MyGoodDomainModel::sql_load(tx)?;
                *self
                    .my_good_domain_model
                    .write()
                    .unwrap_or_else(::std::sync::PoisonError::into_inner) = persisted;
                self.my_good_domain_model.clear_poison();
                self.revisions
                    .my_good_domain_model
                    .fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
                recovered.push(UpdatedModelsFlag::MyGoodDomainModel);
            }
            if self.my_second_domain_model.is_poisoned() {
                let persisted = MySecondDomainModel::sql_load(tx)?;
                *self
                    .my_second_domain_model
                    .write()
                    .unwrap_or_else(::std::sync::PoisonError::into_inner) = persisted;
                self.my_second_domain_model.clear_poison();
                self.revisions
                    .my_second_domain_model
                    .fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
                recovered.push(UpdatedModelsFlag::MySecondDomainModel);
            }
            if self.my_third_domain_model.is_poisoned() {
                let persisted = MyThirdDomainModel::sql_load(tx)?;
                *self
                    .my_third_domain_model
                    .write()
                    .unwrap_or_else(::std::sync::PoisonError::into_inner) = persisted;
                self.my_third_domain_model.clear_poison();
                self.revisions
                    .my_third_domain_model
                    .fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
                recovered.push(UpdatedModelsFlag::MyThirdDomainModel);
            }
            Ok(recovered)
        }
        fn sql_load(tx: &::rusqlite::Transaction<'_>) -> ::rusqlite::Result<Self> {
            Ok(Self {
                my_good_domain_model: std::sync::RwLock::new(
                    MyGoodDomainModel::sql_load(tx)?,
                ),
                my_second_domain_model: std::sync::RwLock::new(
                    MySecondDomainModel::sql_load(tx)?,
                ),
                my_third_domain_model: std::sync::RwLock::new(
                    MyThirdDomainModel::sql_load(tx)?,
                ),
                revisions: ModelRevisions::default(),
                save_standing: amboss_core::SaveStandingShown::default(),
            })
        }
        fn snapshot_dirty(
            &self,
            dirty: &::std::collections::HashSet<ModelKind>,
        ) -> DirtyModels {
            let guard_my_good_domain_model = dirty
                .contains(&ModelKind::MyGoodDomain)
                .then(|| self.my_good_domain_model.read().ok())
                .flatten();
            let guard_my_second_domain_model = dirty
                .contains(&ModelKind::MySecondDomain)
                .then(|| self.my_second_domain_model.read().ok())
                .flatten();
            let guard_my_third_domain_model = dirty
                .contains(&ModelKind::MyThirdDomain)
                .then(|| self.my_third_domain_model.read().ok())
                .flatten();
            let snap_my_good_domain_model = guard_my_good_domain_model
                .as_ref()
                .map(|g| (**g).clone());
            let snap_my_second_domain_model = guard_my_second_domain_model
                .as_ref()
                .map(|g| (**g).clone());
            let snap_my_third_domain_model = guard_my_third_domain_model
                .as_ref()
                .map(|g| (**g).clone());
            ::std::mem::drop(guard_my_good_domain_model);
            ::std::mem::drop(guard_my_second_domain_model);
            ::std::mem::drop(guard_my_third_domain_model);
            DirtyModels {
                my_good_domain_model: snap_my_good_domain_model,
                my_second_domain_model: snap_my_second_domain_model,
                my_third_domain_model: snap_my_third_domain_model,
            }
        }
        fn files_loading(
            &self,
        ) -> ::std::vec::Vec<
            (ModelKind, ::std::collections::HashSet<amboss_core::FileKey>),
        > {
            #[allow(
                unused_mut,
                reason = "an app without a value kept in a file names none"
            )]
            let mut loading = ::std::vec::Vec::new();
            loading
        }
        fn land_files(
            &self,
            read: &amboss_core::FilesRead,
        ) -> ::std::vec::Vec<(UpdatedModelsFlag, amboss_core::Landed)> {
            let _ = read;
            #[allow(
                unused_mut,
                reason = "an app without a value kept in a file lands none"
            )]
            let mut landed = ::std::vec::Vec::new();
            landed
        }
    }
    /// Concatenation of every model's `SQL_SCHEMA` const — the single
    /// target schema that embedded migrations must produce. Joined
    /// with blank lines so callers can split on `;` for
    /// statement-level comparison.
    pub fn declared_schema() -> String {
        [
            MyGoodDomainModel::SQL_SCHEMA,
            MySecondDomainModel::SQL_SCHEMA,
            MyThirdDomainModel::SQL_SCHEMA,
        ]
            .join("\n\n")
    }
    pub use super::{
        AppCore, Event, EventOutcome, Events, FollowUp, ModelKind, ProcessingError,
        Queries, Query, QueryOutcome, UpdatedModelsFlag,
    };
    pub use super::{ViewKind, dirty_views};
    pub use super::{ShellFnKind, call_shell_fn, call_shell_fn_with};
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
pub use runtime_api::declared_schema;
pub mod shell_api {
    pub mod cqrs {
        pub use super::super::{
            MyGoodDomainModelCommand, MyGoodDomainModelQuery,
            MyGoodDomainModelQueryOutcome, MySecondDomainModelCommand,
            MyThirdDomainModelCommand, MyThirdDomainModelQuery,
            MyThirdDomainModelQueryOutcome, ProcessingError, Queries, QueryOutcome,
        };
        use super::super::*;
        use super::domain::my_good_domain_model::*;
        use super::domain::my_second_domain_model::*;
        use super::domain::my_third_domain_model::*;
        impl MyGoodDomainModelQuery {
            pub fn get_all_items(
                runtime: &impl super::super::runtime_api::ProcessQueryRuntime,
            ) -> Result<MyGoodDomainModel, ProcessingError> {
                runtime
                    .process_query_runtime(
                        Queries::MyGoodDomainModelQuery(
                            MyGoodDomainModelQuery::GetAllItems,
                        ),
                    )?
                    .expect_my_good_domain_model_get_all_items()
            }
            pub fn get_items_as_string(
                runtime: &impl super::super::runtime_api::ProcessQueryRuntime,
            ) -> Result<Vec<String>, ProcessingError> {
                runtime
                    .process_query_runtime(
                        Queries::MyGoodDomainModelQuery(
                            MyGoodDomainModelQuery::GetItemsAsString,
                        ),
                    )?
                    .expect_my_good_domain_model_get_items_as_string()
            }
        }
        impl MyThirdDomainModelQuery {
            pub fn convert_item(
                runtime: &impl super::super::runtime_api::ProcessQueryRuntime,
                item: ThirdDomainItem,
            ) -> Result<i32, ProcessingError> {
                runtime
                    .process_query_runtime(
                        Queries::MyThirdDomainModelQuery(
                            MyThirdDomainModelQuery::ConvertItem(item),
                        ),
                    )?
                    .expect_my_third_domain_model_convert_item()
            }
            pub fn is_empty(
                runtime: &impl super::super::runtime_api::ProcessQueryRuntime,
            ) -> Result<bool, ProcessingError> {
                runtime
                    .process_query_runtime(
                        Queries::MyThirdDomainModelQuery(
                            MyThirdDomainModelQuery::IsEmpty,
                        ),
                    )?
                    .expect_my_third_domain_model_is_empty()
            }
        }
    }
    pub mod domain {
        pub mod my_good_domain_model {
            pub use crate::domain::my_good_domain_model::*;
        }
        pub mod my_second_domain_model {
            pub use crate::domain::my_second_domain_model::*;
        }
        pub mod my_third_domain_model {
            pub use crate::domain::my_third_domain_model::*;
        }
    }
    pub mod capabilities {
        use super::super::runtime_api::AppState;
        pub use super::super::AppCapabilitiesImpl;
    }
}
#[derive(Debug, Serialize, Deserialize)]
pub enum TestApi {
    ExistingVariant,
    ExistingTupleVariant(u8),
    ExistingStructVariant { name: String },
    Events(Events),
    Queries(Queries),
}
impl From<Events> for TestApi {
    fn from(inner: Events) -> Self {
        TestApi::Events(inner)
    }
}
impl Event for TestApi {
    fn process<Capabilities: runtime_api::AppCapabilities>(
        self,
        app_state: &AppState,
        capabilities: &Capabilities,
    ) -> Result<EventOutcome, ProcessingError> {
        match self {
            Self::Events(inner) => inner.process(app_state, capabilities),
            _ => {
                Err(ProcessingError::TraitNotImplemented {
                    trait_name: "Event".to_string(),
                })
            }
        }
    }
}
impl From<Queries> for TestApi {
    fn from(inner: Queries) -> Self {
        TestApi::Queries(inner)
    }
}
impl Query for TestApi {
    fn process<Capabilities: runtime_api::AppCapabilities>(
        self,
        app_state: &AppState,
        capabilities: &Capabilities,
    ) -> Result<QueryOutcome, ProcessingError> {
        match self {
            Self::Queries(inner) => inner.process(app_state, capabilities),
            _ => {
                Err(ProcessingError::TraitNotImplemented {
                    trait_name: "Query".to_string(),
                })
            }
        }
    }
}
#[derive(Clone)]
#[derive(Debug, Serialize, Deserialize)]
pub enum Events {
    MyGoodDomainModelCommand(Box<MyGoodDomainModelCommand>),
    MySecondDomainModelCommand(Box<MySecondDomainModelCommand>),
    MyThirdDomainModelCommand(Box<MyThirdDomainModelCommand>),
}
#[derive(Debug, Serialize, Deserialize)]
pub enum Queries {
    MyGoodDomainModelQuery(MyGoodDomainModelQuery),
    MyThirdDomainModelQuery(MyThirdDomainModelQuery),
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Effects {
    AccountProvisioningEffectsGetOrCreateAsyncKey(String),
    AccountProvisioningEffectsDeleteAsyncKeypair(String),
    UiEffectsDisplayAlarm(String),
    UiEffectsDisplayChoiceDialog(String, String, String),
    UiEffectsSomeOtherArgTypes(u8),
    UiEffectsRendezvous,
}
impl From<MyGoodDomainModelCommand> for Events {
    fn from(inner: MyGoodDomainModelCommand) -> Self {
        Events::MyGoodDomainModelCommand(Box::new(inner))
    }
}
impl From<MySecondDomainModelCommand> for Events {
    fn from(inner: MySecondDomainModelCommand) -> Self {
        Events::MySecondDomainModelCommand(Box::new(inner))
    }
}
impl From<MyThirdDomainModelCommand> for Events {
    fn from(inner: MyThirdDomainModelCommand) -> Self {
        Events::MyThirdDomainModelCommand(Box::new(inner))
    }
}
impl Event for Events {
    fn process<Capabilities: runtime_api::AppCapabilities>(
        self,
        app_state: &AppState,
        capabilities: &Capabilities,
    ) -> Result<EventOutcome, ProcessingError> {
        match self {
            Self::MyGoodDomainModelCommand(inner) => {
                inner.process(app_state, capabilities)
            }
            Self::MySecondDomainModelCommand(inner) => {
                inner.process(app_state, capabilities)
            }
            Self::MyThirdDomainModelCommand(inner) => {
                inner.process(app_state, capabilities)
            }
            _ => {
                Err(ProcessingError::TraitNotImplemented {
                    trait_name: "Event".to_string(),
                })
            }
        }
    }
}
impl From<MyGoodDomainModelQuery> for Queries {
    fn from(inner: MyGoodDomainModelQuery) -> Self {
        Queries::MyGoodDomainModelQuery(inner)
    }
}
impl From<MyThirdDomainModelQuery> for Queries {
    fn from(inner: MyThirdDomainModelQuery) -> Self {
        Queries::MyThirdDomainModelQuery(inner)
    }
}
impl Query for Queries {
    fn process<Capabilities: runtime_api::AppCapabilities>(
        self,
        app_state: &AppState,
        capabilities: &Capabilities,
    ) -> Result<QueryOutcome, ProcessingError> {
        match self {
            Self::MyGoodDomainModelQuery(inner) => inner.process(app_state, capabilities),
            Self::MyThirdDomainModelQuery(inner) => {
                inner.process(app_state, capabilities)
            }
            _ => {
                Err(ProcessingError::TraitNotImplemented {
                    trait_name: "Query".to_string(),
                })
            }
        }
    }
}
#[derive(Debug, Serialize, Deserialize)]
pub enum QueryOutcome {
    MyGoodDomainModelQueryOutcome(MyGoodDomainModelQueryOutcome),
    MyThirdDomainModelQueryOutcome(MyThirdDomainModelQueryOutcome),
}
impl From<MyGoodDomainModelQueryOutcome> for QueryOutcome {
    fn from(inner: MyGoodDomainModelQueryOutcome) -> Self {
        QueryOutcome::MyGoodDomainModelQueryOutcome(inner)
    }
}
impl From<MyThirdDomainModelQueryOutcome> for QueryOutcome {
    fn from(inner: MyThirdDomainModelQueryOutcome) -> Self {
        QueryOutcome::MyThirdDomainModelQueryOutcome(inner)
    }
}
impl QueryOutcome {
    pub fn expect_my_good_domain_model_get_all_items(
        self,
    ) -> Result<MyGoodDomainModel, ProcessingError> {
        match self {
            QueryOutcome::MyGoodDomainModelQueryOutcome(
                MyGoodDomainModelQueryOutcome::GetAllItems(result),
            ) => Ok(result),
            _ => {
                Err(ProcessingError::TraitNotImplemented {
                    trait_name: concat!(
                        "QueryOutcome::", stringify!(MyGoodDomainModelQueryOutcome),
                        "::", stringify!(GetAllItems)
                    )
                        .to_string(),
                })
            }
        }
    }
    pub fn expect_my_good_domain_model_get_items_as_string(
        self,
    ) -> Result<Vec<String>, ProcessingError> {
        match self {
            QueryOutcome::MyGoodDomainModelQueryOutcome(
                MyGoodDomainModelQueryOutcome::GetItemsAsString(result),
            ) => Ok(result),
            _ => {
                Err(ProcessingError::TraitNotImplemented {
                    trait_name: concat!(
                        "QueryOutcome::", stringify!(MyGoodDomainModelQueryOutcome),
                        "::", stringify!(GetItemsAsString)
                    )
                        .to_string(),
                })
            }
        }
    }
    pub fn expect_my_third_domain_model_convert_item(
        self,
    ) -> Result<i32, ProcessingError> {
        match self {
            QueryOutcome::MyThirdDomainModelQueryOutcome(
                MyThirdDomainModelQueryOutcome::ConvertItem(result),
            ) => Ok(result),
            _ => {
                Err(ProcessingError::TraitNotImplemented {
                    trait_name: concat!(
                        "QueryOutcome::", stringify!(MyThirdDomainModelQueryOutcome),
                        "::", stringify!(ConvertItem)
                    )
                        .to_string(),
                })
            }
        }
    }
    pub fn expect_my_third_domain_model_is_empty(self) -> Result<bool, ProcessingError> {
        match self {
            QueryOutcome::MyThirdDomainModelQueryOutcome(
                MyThirdDomainModelQueryOutcome::IsEmpty(result),
            ) => Ok(result),
            _ => {
                Err(ProcessingError::TraitNotImplemented {
                    trait_name: concat!(
                        "QueryOutcome::", stringify!(MyThirdDomainModelQueryOutcome),
                        "::", stringify!(IsEmpty)
                    )
                        .to_string(),
                })
            }
        }
    }
}
#[derive(Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum UpdatedModelsFlag {
    MyGoodDomainModel,
    MyGoodDomainModelItems,
    MySecondDomainModel,
    MySecondDomainModelItems,
    MyThirdDomainModel,
    MyThirdDomainModelItems,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ModelKind {
    MyGoodDomain,
    MySecondDomain,
    MyThirdDomain,
}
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
            Self::MyGoodDomainModel | Self::MyGoodDomainModelItems => {
                Some(ModelKind::MyGoodDomain)
            }
            Self::MySecondDomainModel | Self::MySecondDomainModelItems => {
                Some(ModelKind::MySecondDomain)
            }
            Self::MyThirdDomainModel | Self::MyThirdDomainModelItems => {
                Some(ModelKind::MyThirdDomain)
            }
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
        matches!(
            self, Self::MyGoodDomainModel | Self::MySecondDomainModel |
            Self::MyThirdDomainModel
        )
    }
    /// The model whose saved state this change reaches: a model
    /// with a persisted field whole, or a persisted field; `None`
    /// for an ephemeral field or a model of ephemeral fields only –
    /// the change leaves nothing to save.
    pub fn persisted_model(&self) -> Option<ModelKind> {
        match self {
            Self::MyGoodDomainModel | Self::MyGoodDomainModelItems => {
                Some(ModelKind::MyGoodDomain)
            }
            Self::MySecondDomainModel | Self::MySecondDomainModelItems => {
                Some(ModelKind::MySecondDomain)
            }
            Self::MyThirdDomainModel | Self::MyThirdDomainModelItems => {
                Some(ModelKind::MyThirdDomain)
            }
        }
    }
}
/// One per view function.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize
)]
pub enum ViewKind {}
impl ViewKind {
    pub const ALL: [ViewKind; 0usize] = [];
    /// The view a shell names by its `u16` (`ViewKind as u16`).
    pub fn from_u16(kind: u16) -> Option<ViewKind> {
        ViewKind::ALL.get(usize::from(kind)).copied()
    }
    /// The `u16` a shell names the view by: its place in `ALL`.
    pub fn to_u16(self) -> u16 {
        match self {}
    }
    /// The models the view is made from — the ones its function
    /// borrows, whole or by a field.
    pub fn depends_on(self) -> &'static [ModelKind] {
        match self {}
    }
    /// What the view reads: a model it borrows whole by the
    /// model's flag, a field it borrows (`#[field(Model.name)]`)
    /// by the field's.
    pub fn watches(self) -> &'static [UpdatedModelsFlag] {
        match self {}
    }
}
/// The views a step's updated-model flags make stale: those
/// watching what a flag reaches (`UpdatedModelsFlag::covers`).
pub fn dirty_views(
    updated: &[UpdatedModelsFlag],
) -> std::collections::BTreeSet<ViewKind> {
    ViewKind::ALL
        .into_iter()
        .filter(|view| {
            view.watches()
                .iter()
                .any(|watched| updated.iter().any(|flag| watched.covers(flag)))
        })
        .collect()
}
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
    pub fn follow_up_events_in_sequence<I, E>(
        events: I,
    ) -> OutcomeBuilderEffectsTrigger<()>
    where
        I: IntoIterator<Item = E>,
        E: Into<Events>,
    {
        OutcomeBuilderEffectsTrigger::new(OutcomeBuilder::new(Vec::new()))
            .follow_up_events_in_sequence(events)
    }
    /// Independent follow-ups: they run at the same time; what comes
    /// after them starts once all of them finished.
    pub fn follow_up_events_in_parallel<I, E>(
        events: I,
    ) -> OutcomeBuilderEffectsTrigger<()>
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
    pub fn follow_up_events_once_saved<I, E>(
        events: I,
    ) -> OutcomeBuilderEffectsTrigger<()>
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
    pub async fn run_calls<AccountProvisioningEffectsCapability, UiEffectsCapability>(
        &mut self,
        capabilities: &std::sync::Arc<
            AppCapabilitiesImpl<
                AccountProvisioningEffectsCapability,
                UiEffectsCapability,
            >,
        >,
        actions: &amboss_core::ActionsInFlight,
    ) -> Result<Vec<FollowUp>, ProcessingError>
    where
        AccountProvisioningEffectsCapability: AccountProvisioningEffects + Send + Sync
            + 'static,
        UiEffectsCapability: UiEffects + Send + Sync + 'static,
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
        let mut pending: Vec<Option<Effects>> = follow_up_plan
            .effects
            .into_iter()
            .map(Some)
            .collect();
        for position in 0..effect_count {
            let members: Vec<(usize, Effects)> = match group_of[position] {
                None => pending[position].take().map(|effect| vec![(position, effect)]),
                Some(group) => {
                    Some(
                        follow_up_plan
                            .parallel_groups[group]
                            .iter()
                            .filter_map(|&id| {
                                pending.get_mut(id)?.take().map(|effect| (id, effect))
                            })
                            .collect(),
                    )
                }
            }
                .unwrap_or_default();
            let (sequential, parallel): (Vec<(usize, Effects)>, Vec<(usize, Effects)>) = if members
                .len() > 1
            {
                members.into_iter().partition(|(_, effect)| effect.is_async())
            } else {
                (members, Vec::new())
            };
            if !parallel.is_empty() {
                let results = &results;
                std::thread::scope(|scope| {
                    for (effect_id, effect) in parallel {
                        scope
                            .spawn(move || {
                                dispatch_blocking_effect(
                                    effect,
                                    effect_id,
                                    capabilities,
                                    actions,
                                    results,
                                )
                            });
                    }
                });
            }
            for (effect_id, effect) in sequential {
                match effect {
                    Effects::AccountProvisioningEffectsGetOrCreateAsyncKey(arg0) => {
                        let settled: amboss_core::ReadEnd<
                            Result<PublicKey, CryptoEffectsError>,
                        > = amboss_core::calls::read_once(|| {
                            capabilities
                                .account_provisioning_effects
                                .write()
                                .get_or_create_async_key(arg0)
                        });
                        results
                            .store::<
                                amboss_core::ReadEnd<Result<PublicKey, CryptoEffectsError>>,
                            >(effect_id, settled);
                    }
                    Effects::AccountProvisioningEffectsDeleteAsyncKeypair(arg0) => {
                        let settled: Result<bool, CryptoEffectsError> = capabilities
                            .account_provisioning_effects
                            .write()
                            .delete_async_keypair(arg0);
                        results
                            .store::<
                                Result<bool, CryptoEffectsError>,
                            >(effect_id, settled);
                    }
                    Effects::UiEffectsDisplayAlarm(arg0) => {
                        let settled: amboss_core::ActionEnd<
                            Result<(), UiEffectsError>,
                        > = match actions.begin("UiEffects::display_alarm", &()) {
                            None => amboss_core::ActionEnd::AlreadyRunning,
                            Some(_in_flight) => {
                                amboss_core::calls::act(|| {
                                    capabilities.ui_effects.write().display_alarm(arg0)
                                })
                            }
                        };
                        results
                            .store::<
                                amboss_core::ActionEnd<Result<(), UiEffectsError>>,
                            >(effect_id, settled);
                    }
                    Effects::UiEffectsDisplayChoiceDialog(arg0, arg1, arg2) => {
                        let settled: amboss_core::ActionEnd<
                            Result<bool, UiEffectsError>,
                        > = match actions
                            .begin("UiEffects::display_choice_dialog", &(&arg0,))
                        {
                            None => amboss_core::ActionEnd::AlreadyRunning,
                            Some(_in_flight) => {
                                amboss_core::calls::act(|| {
                                    capabilities
                                        .ui_effects
                                        .write()
                                        .display_choice_dialog(arg0, arg1, arg2)
                                })
                            }
                        };
                        results
                            .store::<
                                amboss_core::ActionEnd<Result<bool, UiEffectsError>>,
                            >(effect_id, settled);
                    }
                    Effects::UiEffectsSomeOtherArgTypes(arg0) => {
                        let settled: Result<i32, UiEffectsError> = capabilities
                            .ui_effects
                            .write()
                            .some_other_arg_types(arg0);
                        results.store::<Result<i32, UiEffectsError>>(effect_id, settled);
                    }
                    Effects::UiEffectsRendezvous => {
                        let settled: amboss_core::ReadEnd<
                            Result<bool, UiEffectsError>,
                        > = amboss_core::calls::read_once(|| {
                            capabilities.ui_effects.read().rendezvous()
                        });
                        results
                            .store::<
                                amboss_core::ReadEnd<Result<bool, UiEffectsError>>,
                            >(effect_id, settled);
                    }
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
        Self {
            builder,
            handles: (),
            follow_ups: std::marker::PhantomData,
        }
    }
}
impl<Handles, F: Into<Events>> OutcomeBuilderEffectsTrigger<Handles, F> {
    fn with_handles(builder: OutcomeBuilder, handles: Handles) -> Self {
        Self {
            builder,
            handles,
            follow_ups: std::marker::PhantomData,
        }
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
        self.builder
            .push_parallel_follow_up_events(events.into_iter().map(followed::<F, E>));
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
        self.builder
            .push_once_saved_follow_up_events(events.into_iter().map(followed::<F, E>));
        self
    }
    pub fn on_result<
        R: IntoFollowUps<F>,
        Act: Fn(Handles::SettledArgs) -> R + Send + Sync + 'static,
    >(self, action: Act) -> OutcomeBuilderEffectsTrigger<(), F>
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
    pub fn trigger_read__account_provisioning_effects__get_or_create_async_key(
        self,
        arg0: String,
    ) -> OutcomeBuilderEffectsTrigger<
        <Handles as AddHandle<
            EffectHandle<amboss_core::ReadEnd<Result<PublicKey, CryptoEffectsError>>>,
        >>::Output,
        F,
    >
    where
        amboss_core::ReadEnd<
            Result<PublicKey, CryptoEffectsError>,
        >: Send + Sync + 'static,
        Handles: AddHandle<
            EffectHandle<amboss_core::ReadEnd<Result<PublicKey, CryptoEffectsError>>>,
        >,
    {
        let mut builder = self.builder;
        let effect_id = builder
            .register_effect(
                Effects::AccountProvisioningEffectsGetOrCreateAsyncKey(arg0),
            );
        let handle = EffectHandle::<
            amboss_core::ReadEnd<Result<PublicKey, CryptoEffectsError>>,
        >::new(effect_id);
        let handles = self.handles.add_handle(handle);
        OutcomeBuilderEffectsTrigger::with_handles(builder, handles)
    }
    pub fn trigger_write__account_provisioning_effects__delete_async_keypair(
        self,
        _run: &amboss_core::JobRun,
        arg0: String,
    ) -> OutcomeBuilderEffectsTrigger<
        <Handles as AddHandle<EffectHandle<Result<bool, CryptoEffectsError>>>>::Output,
        F,
    >
    where
        Result<bool, CryptoEffectsError>: Send + Sync + 'static,
        Handles: AddHandle<EffectHandle<Result<bool, CryptoEffectsError>>>,
    {
        let mut builder = self.builder;
        let effect_id = builder
            .register_effect(
                Effects::AccountProvisioningEffectsDeleteAsyncKeypair(arg0),
            );
        let handle = EffectHandle::<Result<bool, CryptoEffectsError>>::new(effect_id);
        let handles = self.handles.add_handle(handle);
        OutcomeBuilderEffectsTrigger::with_handles(builder, handles)
    }
    pub fn trigger_action__ui_effects__display_alarm(
        self,
        arg0: String,
    ) -> OutcomeBuilderEffectsTrigger<
        <Handles as AddHandle<
            EffectHandle<amboss_core::ActionEnd<Result<(), UiEffectsError>>>,
        >>::Output,
        F,
    >
    where
        amboss_core::ActionEnd<Result<(), UiEffectsError>>: Send + Sync + 'static,
        Handles: AddHandle<
            EffectHandle<amboss_core::ActionEnd<Result<(), UiEffectsError>>>,
        >,
    {
        let mut builder = self.builder;
        let effect_id = builder.register_effect(Effects::UiEffectsDisplayAlarm(arg0));
        let handle = EffectHandle::<
            amboss_core::ActionEnd<Result<(), UiEffectsError>>,
        >::new(effect_id);
        let handles = self.handles.add_handle(handle);
        OutcomeBuilderEffectsTrigger::with_handles(builder, handles)
    }
    pub fn trigger_action__ui_effects__display_choice_dialog(
        self,
        arg0: String,
        arg1: String,
        arg2: String,
    ) -> OutcomeBuilderEffectsTrigger<
        <Handles as AddHandle<
            EffectHandle<amboss_core::ActionEnd<Result<bool, UiEffectsError>>>,
        >>::Output,
        F,
    >
    where
        amboss_core::ActionEnd<Result<bool, UiEffectsError>>: Send + Sync + 'static,
        Handles: AddHandle<
            EffectHandle<amboss_core::ActionEnd<Result<bool, UiEffectsError>>>,
        >,
    {
        let mut builder = self.builder;
        let effect_id = builder
            .register_effect(Effects::UiEffectsDisplayChoiceDialog(arg0, arg1, arg2));
        let handle = EffectHandle::<
            amboss_core::ActionEnd<Result<bool, UiEffectsError>>,
        >::new(effect_id);
        let handles = self.handles.add_handle(handle);
        OutcomeBuilderEffectsTrigger::with_handles(builder, handles)
    }
    pub fn trigger_write__ui_effects__some_other_arg_types(
        self,
        _run: &amboss_core::JobRun,
        arg0: u8,
    ) -> OutcomeBuilderEffectsTrigger<
        <Handles as AddHandle<EffectHandle<Result<i32, UiEffectsError>>>>::Output,
        F,
    >
    where
        Result<i32, UiEffectsError>: Send + Sync + 'static,
        Handles: AddHandle<EffectHandle<Result<i32, UiEffectsError>>>,
    {
        let mut builder = self.builder;
        let effect_id = builder
            .register_effect(Effects::UiEffectsSomeOtherArgTypes(arg0));
        let handle = EffectHandle::<Result<i32, UiEffectsError>>::new(effect_id);
        let handles = self.handles.add_handle(handle);
        OutcomeBuilderEffectsTrigger::with_handles(builder, handles)
    }
    pub fn trigger_read__ui_effects__rendezvous(
        self,
    ) -> OutcomeBuilderEffectsTrigger<
        <Handles as AddHandle<
            EffectHandle<amboss_core::ReadEnd<Result<bool, UiEffectsError>>>,
        >>::Output,
        F,
    >
    where
        amboss_core::ReadEnd<Result<bool, UiEffectsError>>: Send + Sync + 'static,
        Handles: AddHandle<
            EffectHandle<amboss_core::ReadEnd<Result<bool, UiEffectsError>>>,
        >,
    {
        let mut builder = self.builder;
        let effect_id = builder.register_effect(Effects::UiEffectsRendezvous);
        let handle = EffectHandle::<
            amboss_core::ReadEnd<Result<bool, UiEffectsError>>,
        >::new(effect_id);
        let handles = self.handles.add_handle(handle);
        OutcomeBuilderEffectsTrigger::with_handles(builder, handles)
    }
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
            self.continuations
                .push(
                    Continuation::immediate(
                        ContinuationAction::ImmediateInParallel(events),
                    ),
                );
        }
    }
    fn push_once_saved_follow_up_events<I, E>(&mut self, events: I)
    where
        I: IntoIterator<Item = E>,
        E: Into<Events>,
    {
        let events: Vec<Events> = events.into_iter().map(Into::into).collect();
        if !events.is_empty() {
            self.continuations
                .push(
                    Continuation::immediate(
                        ContinuationAction::ImmediateOnceSaved(events),
                    ),
                );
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
    >(&mut self, handles: H, action: Act) {
        let dependencies = handles.dependencies_settled();
        let handles_for_closure = handles.clone();
        let action_arc: std::sync::Arc<Act> = std::sync::Arc::new(action);
        let action_fn = std::sync::Arc::new(move |
            results: &EffectResults,
            effect_id_offset: usize,
        | -> Vec<Events> {
            let mut handles = handles_for_closure.clone();
            handles.offset_effect_ids(effect_id_offset);
            let args: H::SettledArgs = handles.extract_settled(results);
            (*action_arc)(args).into_follow_ups()
        });
        self.continuations.push(Continuation::new(dependencies, action_fn));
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
        self.parallel_groups
            .extend(
                other
                    .parallel_groups
                    .drain(..)
                    .map(|group| {
                        group
                            .into_iter()
                            .map(|id| id + effect_id_offset)
                            .collect::<Vec<usize>>()
                    }),
            );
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
        formatter.debug_struct("EffectHandle").field("id", &self.id).finish()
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
        (results.take_result::<A>(self.0.id()), results.take_result::<B>(self.1.id()))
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
            Dependency::settled(self.0.id()), Dependency::settled(self.1.id()),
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
        let settled = self
            .entries[id]
            .lock()
            .take()
            .expect("Effect result not available");
        *settled.downcast::<Settled>().expect("Unexpected result type for effect handle")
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
        action: std::sync::Arc<
            dyn Fn(&EffectResults, usize) -> Vec<Events> + Send + Sync,
        >,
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
        self.dependencies
            .iter()
            .all(|dependency| dependency.is_ready(results, self.effect_id_offset))
    }
    fn offset_effect_ids(&mut self, offset: usize) {
        self.effect_id_offset += offset;
    }
    fn take_follow_ups(self, results: &EffectResults) -> Vec<FollowUp> {
        match self.action {
            ContinuationAction::Dynamic(action) => {
                action(results, self.effect_id_offset)
                    .into_iter()
                    .map(FollowUp::InSequence)
                    .collect()
            }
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
#[derive(Debug)]
pub struct AppCapabilitiesImpl<AccountProvisioningEffectsCapability, UiEffectsCapability>
where
    AccountProvisioningEffectsCapability: AccountProvisioningEffects + Send + Sync
        + 'static,
    UiEffectsCapability: UiEffects + Send + Sync + 'static,
{
    pub account_provisioning_effects: parking_lot::RwLock<
        AccountProvisioningEffectsCapability,
    >,
    pub ui_effects: parking_lot::RwLock<UiEffectsCapability>,
}
impl<
    AccountProvisioningEffectsCapability,
    UiEffectsCapability,
> AppCapabilitiesImpl<AccountProvisioningEffectsCapability, UiEffectsCapability>
where
    AccountProvisioningEffectsCapability: AccountProvisioningEffects + Send + Sync
        + 'static,
    UiEffectsCapability: UiEffects + Send + Sync + 'static,
{
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        account_provisioning_effects: AccountProvisioningEffectsCapability,
        ui_effects: UiEffectsCapability,
    ) -> Self {
        Self {
            account_provisioning_effects: parking_lot::RwLock::new(
                account_provisioning_effects,
            ),
            ui_effects: parking_lot::RwLock::new(ui_effects),
        }
    }
}
impl Effects {
    /// Whether the capability call is async — such an effect runs on
    /// the step's task, never on a parallel group's thread.
    fn is_async(&self) -> bool {
        false
    }
}
/// One blocking effect of a parallel group, on its own thread.
fn dispatch_blocking_effect<AccountProvisioningEffectsCapability, UiEffectsCapability>(
    effect: Effects,
    effect_id: usize,
    capabilities: &std::sync::Arc<
        AppCapabilitiesImpl<AccountProvisioningEffectsCapability, UiEffectsCapability>,
    >,
    actions: &amboss_core::ActionsInFlight,
    results: &EffectResults,
)
where
    AccountProvisioningEffectsCapability: AccountProvisioningEffects + Send + Sync
        + 'static,
    UiEffectsCapability: UiEffects + Send + Sync + 'static,
{
    #[allow(unreachable_patterns)]
    match effect {
        Effects::AccountProvisioningEffectsGetOrCreateAsyncKey(arg0) => {
            let settled: amboss_core::ReadEnd<Result<PublicKey, CryptoEffectsError>> = amboss_core::calls::read_once(||
            {
                capabilities
                    .account_provisioning_effects
                    .write()
                    .get_or_create_async_key(arg0)
            });
            results
                .store::<
                    amboss_core::ReadEnd<Result<PublicKey, CryptoEffectsError>>,
                >(effect_id, settled);
        }
        Effects::AccountProvisioningEffectsDeleteAsyncKeypair(arg0) => {
            let settled: Result<bool, CryptoEffectsError> = capabilities
                .account_provisioning_effects
                .write()
                .delete_async_keypair(arg0);
            results.store::<Result<bool, CryptoEffectsError>>(effect_id, settled);
        }
        Effects::UiEffectsDisplayAlarm(arg0) => {
            let settled: amboss_core::ActionEnd<Result<(), UiEffectsError>> = match actions
                .begin("UiEffects::display_alarm", &())
            {
                None => amboss_core::ActionEnd::AlreadyRunning,
                Some(_in_flight) => {
                    amboss_core::calls::act(|| {
                        capabilities.ui_effects.write().display_alarm(arg0)
                    })
                }
            };
            results
                .store::<
                    amboss_core::ActionEnd<Result<(), UiEffectsError>>,
                >(effect_id, settled);
        }
        Effects::UiEffectsDisplayChoiceDialog(arg0, arg1, arg2) => {
            let settled: amboss_core::ActionEnd<Result<bool, UiEffectsError>> = match actions
                .begin("UiEffects::display_choice_dialog", &(&arg0,))
            {
                None => amboss_core::ActionEnd::AlreadyRunning,
                Some(_in_flight) => {
                    amboss_core::calls::act(|| {
                        capabilities
                            .ui_effects
                            .write()
                            .display_choice_dialog(arg0, arg1, arg2)
                    })
                }
            };
            results
                .store::<
                    amboss_core::ActionEnd<Result<bool, UiEffectsError>>,
                >(effect_id, settled);
        }
        Effects::UiEffectsSomeOtherArgTypes(arg0) => {
            let settled: Result<i32, UiEffectsError> = capabilities
                .ui_effects
                .write()
                .some_other_arg_types(arg0);
            results.store::<Result<i32, UiEffectsError>>(effect_id, settled);
        }
        Effects::UiEffectsRendezvous => {
            let settled: amboss_core::ReadEnd<Result<bool, UiEffectsError>> = amboss_core::calls::read_once(||
            capabilities.ui_effects.read().rendezvous());
            results
                .store::<
                    amboss_core::ReadEnd<Result<bool, UiEffectsError>>,
                >(effect_id, settled);
        }
        _ => {}
    }
}
/// The app, as the Amboss runtime sees it.
pub struct AppCore;
impl amboss_core::Core for AppCore {
    type State = AppState;
    type Event = Events;
    type Query = Queries;
    type QueryOutcome = QueryOutcome;
    type Flag = UpdatedModelsFlag;
    type ModelKind = ModelKind;
    type Outcome = EventOutcome;
    type Error = ProcessingError;
}
impl amboss_core::CoreFlag<AppCore> for UpdatedModelsFlag {
    fn containing_model(&self) -> Option<ModelKind> {
        UpdatedModelsFlag::containing_model(self)
    }
    fn save_standing() -> Option<Self> {
        None
    }
    fn persisted_model(&self) -> Option<ModelKind> {
        UpdatedModelsFlag::persisted_model(self)
    }
}
impl amboss_core::CoreOutcome<AppCore> for EventOutcome {
    fn take_updated_models(&mut self) -> Vec<UpdatedModelsFlag> {
        std::mem::take(&mut self.updated_models_flag)
    }
    fn take_saving_requests(&mut self) -> Vec<amboss_core::SavingRequest> {
        EventOutcome::take_saving_requests(self)
    }
    fn names_a_step(&self) -> bool {
        !self.follow_up_plan().is_empty()
    }
}
impl amboss_core::CoreError for ProcessingError {
    fn not_persisted(error: String, url: String) -> Self {
        ProcessingError::NotPersisted {
            error,
            url,
        }
    }
    fn step_panicked(message: String) -> Self {
        ProcessingError::StepPanicked {
            message,
        }
    }
    fn not_opened(reason: amboss_core::OpenFailure, error: String) -> Self {
        ProcessingError::NotOpened {
            reason: reason.name().to_string(),
            error,
        }
    }
    fn run_without_end(job: &'static str, steps: usize) -> Self {
        ProcessingError::RunWithoutEnd {
            job: job.to_string(),
            steps: u32::try_from(steps).unwrap_or(u32::MAX),
        }
    }
    fn is_model_recovering(&self) -> bool {
        matches!(self, ProcessingError::ModelRecovering { .. })
    }
}
impl amboss_core::CoreFlat for AppCore {
    fn event_from_flat(bytes: &[u8]) -> Result<Events, ProcessingError> {
        Events::from_flat(bytes)
    }
    fn query_from_flat(bytes: &[u8]) -> Result<Queries, ProcessingError> {
        Queries::from_flat(bytes)
    }
    fn outcome_to_flat(outcome: &QueryOutcome) -> Result<Vec<u8>, ProcessingError> {
        outcome
            .to_flat()
            .ok_or_else(|| ProcessingError::Malformed {
                reason: String::from("the query's result does not cross to the shells"),
            })
    }
    fn error_to_flat(error: &ProcessingError) -> Vec<u8> {
        error.to_flat()
    }
    fn stale_views(flags: &[UpdatedModelsFlag]) -> Vec<u16> {
        dirty_views(flags).into_iter().map(ViewKind::to_u16).collect()
    }
    fn open_views_from_flat(bytes: &[u8]) -> Result<Vec<OpenView>, ProcessingError> {
        open_views_from_flat(bytes)
    }
    fn open_answer_to_flat(
        opened: Result<Vec<OpenedView>, amboss_core::OpenFailed<ProcessingError>>,
    ) -> Vec<u8> {
        open_answer_to_flat(&OpenOutcome::from(opened))
    }
}
impl amboss_core::CoreEvent<AppCore> for Events {
    fn ordered_on(&self) -> Option<amboss_core::Ordered> {
        None
    }
    fn watchers_of(changed: &[UpdatedModelsFlag]) -> Vec<amboss_core::Watcher<Events>> {
        let watchers: [(&'static str, &[UpdatedModelsFlag], fn() -> Events); 0usize] = [];
        watchers
            .into_iter()
            .filter(|(_, watches, _)| {
                watches
                    .iter()
                    .any(|watched| changed.iter().any(|flag| watched.covers(flag)))
            })
            .map(|(name, _, event)| amboss_core::Watcher {
                name,
                event: event(),
            })
            .collect()
    }
}
/// The order groups the `#[ordered]` marks configure: which commands
/// keep the order the shell emitted their events in together. Print them
/// to check a group holds the commands it should.
pub const ORDER_GROUPS: &[amboss_core::OrderGroup] = &[];
///marker traits for code generation
pub trait DomainModel<
    K = FieldKey,
>: std::marker::Sized + Default + std::fmt::Debug + serde::Serialize + for<'de> serde::Deserialize<
        'de,
    > + amboss_sealed::Keyed<K> {}
impl DomainModel for crate::good_source_file::MyGoodDomainModel {}
impl DomainModel for crate::second_model_file::MySecondDomainModel {}
impl DomainModel for crate::third_model_file::MyThirdDomainModel {}
/// The key to the models' fields, made only by the generated code.
pub struct FieldKey {
    _sealed: (),
}
mod amboss_sealed {
    /// Implemented for the key only: a model is a `DomainModel`
    /// of no other key.
    pub trait Keyed<K> {}
    impl<T> Keyed<super::FieldKey> for T {}
}
///marker traits for code generation
pub trait Event: std::marker::Sized + std::fmt::Debug + serde::Serialize + for<'de> serde::Deserialize<
        'de,
    > {
    fn process<Capabilities: runtime_api::AppCapabilities>(
        self,
        app_state: &AppState,
        capabilities: &Capabilities,
    ) -> Result<EventOutcome, ProcessingError>;
}
pub trait Query: std::marker::Sized + std::fmt::Debug + serde::Serialize + for<'de> serde::Deserialize<
        'de,
    > {
    fn process<Capabilities: runtime_api::AppCapabilities>(
        self,
        app_state: &AppState,
        capabilities: &Capabilities,
    ) -> Result<QueryOutcome, ProcessingError>;
}
use crate::good_source_file::MyGoodProcessingError;
use crate::second_model_file::MySecondDomainProcessingError;
use crate::third_model_file::MyThirdDomainProcessingError;
#[derive(thiserror::Error, Debug)]
pub enum ProcessingError {
    #[error("Error during processing: {0}")]
    MyGoodProcessingError(MyGoodProcessingError),
    #[error("Error during processing: {0}")]
    MySecondDomainProcessingError(MySecondDomainProcessingError),
    #[error("Error during processing: {0}")]
    MyThirdDomainProcessingError(MyThirdDomainProcessingError),
    #[error(
        "Processing was fine, but state could not be persisted in url '{url}': {error}"
    )]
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
    #[error(
        "The runtime ended '{job}': a run of the job still named a step after {steps} askings, or the watcher was fired {steps} times in a chain"
    )]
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
impl From<MyGoodProcessingError> for ProcessingError {
    fn from(inner: MyGoodProcessingError) -> Self {
        ProcessingError::MyGoodProcessingError(inner)
    }
}
impl From<MySecondDomainProcessingError> for ProcessingError {
    fn from(inner: MySecondDomainProcessingError) -> Self {
        ProcessingError::MySecondDomainProcessingError(inner)
    }
}
impl From<MyThirdDomainProcessingError> for ProcessingError {
    fn from(inner: MyThirdDomainProcessingError) -> Self {
        ProcessingError::MyThirdDomainProcessingError(inner)
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum MyGoodDomainModelCommand {
    AddItem(String),
    CleanList,
    RemoveItem(usize),
}
impl Event for MyGoodDomainModelCommand {
    fn process<Capabilities: runtime_api::AppCapabilities>(
        self,
        app_state: &AppState,
        capabilities: &Capabilities,
    ) -> Result<EventOutcome, ProcessingError> {
        let result = match self {
            MyGoodDomainModelCommand::AddItem(item) => {
                let mut my_good_domain_model = app_state
                    .my_good_domain_model
                    .write()
                    .map_err(|_| ProcessingError::ModelRecovering {
                        model: "MyGoodDomainModel".to_string(),
                    })?;
                app_state
                    .revisions
                    .my_good_domain_model
                    .fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
                amboss_core::run_step(
                        &mut *my_good_domain_model,
                        |message| ProcessingError::StepPanicked {
                            message,
                        },
                        |my_good_domain_model| {
                            my_good_domain_model
                                .add_item(item)
                                .map_err(ProcessingError::from)
                        },
                    )?
                    .changed([UpdatedModelsFlag::MyGoodDomainModel])
            }
            MyGoodDomainModelCommand::CleanList => {
                let mut my_good_domain_model = app_state
                    .my_good_domain_model
                    .write()
                    .map_err(|_| ProcessingError::ModelRecovering {
                        model: "MyGoodDomainModel".to_string(),
                    })?;
                app_state
                    .revisions
                    .my_good_domain_model
                    .fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
                amboss_core::run_step(
                        &mut *my_good_domain_model,
                        |message| ProcessingError::StepPanicked {
                            message,
                        },
                        |my_good_domain_model| {
                            my_good_domain_model
                                .clean_list()
                                .map_err(ProcessingError::from)
                        },
                    )?
                    .changed([UpdatedModelsFlag::MyGoodDomainModel])
            }
            MyGoodDomainModelCommand::RemoveItem(todo_pos) => {
                let mut my_good_domain_model = app_state
                    .my_good_domain_model
                    .write()
                    .map_err(|_| ProcessingError::ModelRecovering {
                        model: "MyGoodDomainModel".to_string(),
                    })?;
                app_state
                    .revisions
                    .my_good_domain_model
                    .fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
                amboss_core::run_step(
                        &mut *my_good_domain_model,
                        |message| ProcessingError::StepPanicked {
                            message,
                        },
                        |my_good_domain_model| {
                            my_good_domain_model
                                .remove_item(todo_pos)
                                .map_err(ProcessingError::from)
                        },
                    )?
                    .changed([UpdatedModelsFlag::MyGoodDomainModel])
            }
        };
        Ok(result)
    }
}
#[derive(Debug, Serialize, Deserialize)]
pub enum MyGoodDomainModelQuery {
    GetAllItems,
    GetItemsAsString,
}
#[derive(Debug, Serialize, Deserialize)]
pub enum MyGoodDomainModelQueryOutcome {
    GetAllItems(MyGoodDomainModel),
    GetItemsAsString(Vec<String>),
}
impl Query for MyGoodDomainModelQuery {
    fn process<Capabilities: runtime_api::AppCapabilities>(
        self,
        app_state: &AppState,
        capabilities: &Capabilities,
    ) -> Result<QueryOutcome, ProcessingError> {
        match self {
            MyGoodDomainModelQuery::GetAllItems => {
                let my_good_domain_model = app_state
                    .my_good_domain_model
                    .read()
                    .map_err(|_| ProcessingError::ModelRecovering {
                        model: "MyGoodDomainModel".to_string(),
                    })?;
                let result = my_good_domain_model.get_all_items()?;
                Ok(MyGoodDomainModelQueryOutcome::GetAllItems(result).into())
            }
            MyGoodDomainModelQuery::GetItemsAsString => {
                let my_good_domain_model = app_state
                    .my_good_domain_model
                    .read()
                    .map_err(|_| ProcessingError::ModelRecovering {
                        model: "MyGoodDomainModel".to_string(),
                    })?;
                let result = my_good_domain_model.get_items_as_string()?;
                Ok(MyGoodDomainModelQueryOutcome::GetItemsAsString(result).into())
            }
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum MySecondDomainModelCommand {
    AddSecondItem(u8, String),
    CleanList,
    ReplaceItem(u8, String),
}
impl Event for MySecondDomainModelCommand {
    fn process<Capabilities: runtime_api::AppCapabilities>(
        self,
        app_state: &AppState,
        capabilities: &Capabilities,
    ) -> Result<EventOutcome, ProcessingError> {
        let result = match self {
            MySecondDomainModelCommand::AddSecondItem(key, item) => {
                let mut my_second_domain_model = app_state
                    .my_second_domain_model
                    .write()
                    .map_err(|_| ProcessingError::ModelRecovering {
                        model: "MySecondDomainModel".to_string(),
                    })?;
                app_state
                    .revisions
                    .my_second_domain_model
                    .fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
                amboss_core::run_step(
                        &mut *my_second_domain_model,
                        |message| ProcessingError::StepPanicked {
                            message,
                        },
                        |my_second_domain_model| {
                            my_second_domain_model
                                .add_second_item(key, item)
                                .map_err(ProcessingError::from)
                        },
                    )?
                    .changed([UpdatedModelsFlag::MySecondDomainModel])
            }
            MySecondDomainModelCommand::CleanList => {
                let mut my_second_domain_model = app_state
                    .my_second_domain_model
                    .write()
                    .map_err(|_| ProcessingError::ModelRecovering {
                        model: "MySecondDomainModel".to_string(),
                    })?;
                app_state
                    .revisions
                    .my_second_domain_model
                    .fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
                amboss_core::run_step(
                        &mut *my_second_domain_model,
                        |message| ProcessingError::StepPanicked {
                            message,
                        },
                        |my_second_domain_model| {
                            my_second_domain_model
                                .clean_list()
                                .map_err(ProcessingError::from)
                        },
                    )?
                    .changed([UpdatedModelsFlag::MySecondDomainModel])
            }
            MySecondDomainModelCommand::ReplaceItem(key, item) => {
                let mut my_second_domain_model = app_state
                    .my_second_domain_model
                    .write()
                    .map_err(|_| ProcessingError::ModelRecovering {
                        model: "MySecondDomainModel".to_string(),
                    })?;
                app_state
                    .revisions
                    .my_second_domain_model
                    .fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
                amboss_core::run_step(
                        &mut *my_second_domain_model,
                        |message| ProcessingError::StepPanicked {
                            message,
                        },
                        |my_second_domain_model| {
                            my_second_domain_model
                                .replace_item(key, item)
                                .map_err(ProcessingError::from)
                        },
                    )?
                    .changed([UpdatedModelsFlag::MySecondDomainModel])
            }
        };
        Ok(result)
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum MyThirdDomainModelCommand {
    AppendValue(i32),
    EventWithFollowUp,
    EventWithFollowUpsOnceSaved,
    EventWithMergedFollowUps,
    ResetValues,
}
impl Event for MyThirdDomainModelCommand {
    fn process<Capabilities: runtime_api::AppCapabilities>(
        self,
        app_state: &AppState,
        capabilities: &Capabilities,
    ) -> Result<EventOutcome, ProcessingError> {
        let result = match self {
            MyThirdDomainModelCommand::AppendValue(item) => {
                let mut my_third_domain_model = app_state
                    .my_third_domain_model
                    .write()
                    .map_err(|_| ProcessingError::ModelRecovering {
                        model: "MyThirdDomainModel".to_string(),
                    })?;
                app_state
                    .revisions
                    .my_third_domain_model
                    .fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
                amboss_core::run_step(
                        &mut *my_third_domain_model,
                        |message| ProcessingError::StepPanicked {
                            message,
                        },
                        |my_third_domain_model| {
                            my_third_domain_model
                                .append_value(item)
                                .map_err(ProcessingError::from)
                        },
                    )?
                    .changed([UpdatedModelsFlag::MyThirdDomainModel])
            }
            MyThirdDomainModelCommand::EventWithFollowUp => {
                let mut my_third_domain_model = app_state
                    .my_third_domain_model
                    .write()
                    .map_err(|_| ProcessingError::ModelRecovering {
                        model: "MyThirdDomainModel".to_string(),
                    })?;
                app_state
                    .revisions
                    .my_third_domain_model
                    .fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
                amboss_core::run_step(
                        &mut *my_third_domain_model,
                        |message| ProcessingError::StepPanicked {
                            message,
                        },
                        |my_third_domain_model| {
                            my_third_domain_model
                                .event_with_follow_up()
                                .map_err(ProcessingError::from)
                        },
                    )?
                    .changed([UpdatedModelsFlag::MyThirdDomainModel])
            }
            MyThirdDomainModelCommand::EventWithFollowUpsOnceSaved => {
                let mut my_third_domain_model = app_state
                    .my_third_domain_model
                    .write()
                    .map_err(|_| ProcessingError::ModelRecovering {
                        model: "MyThirdDomainModel".to_string(),
                    })?;
                app_state
                    .revisions
                    .my_third_domain_model
                    .fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
                amboss_core::run_step(
                        &mut *my_third_domain_model,
                        |message| ProcessingError::StepPanicked {
                            message,
                        },
                        |my_third_domain_model| {
                            my_third_domain_model
                                .event_with_follow_ups_once_saved()
                                .map_err(ProcessingError::from)
                        },
                    )?
                    .changed([UpdatedModelsFlag::MyThirdDomainModel])
            }
            MyThirdDomainModelCommand::EventWithMergedFollowUps => {
                let mut my_third_domain_model = app_state
                    .my_third_domain_model
                    .write()
                    .map_err(|_| ProcessingError::ModelRecovering {
                        model: "MyThirdDomainModel".to_string(),
                    })?;
                app_state
                    .revisions
                    .my_third_domain_model
                    .fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
                amboss_core::run_step(
                        &mut *my_third_domain_model,
                        |message| ProcessingError::StepPanicked {
                            message,
                        },
                        |my_third_domain_model| {
                            my_third_domain_model
                                .event_with_merged_follow_ups()
                                .map_err(ProcessingError::from)
                        },
                    )?
                    .changed([UpdatedModelsFlag::MyThirdDomainModel])
            }
            MyThirdDomainModelCommand::ResetValues => {
                let mut my_third_domain_model = app_state
                    .my_third_domain_model
                    .write()
                    .map_err(|_| ProcessingError::ModelRecovering {
                        model: "MyThirdDomainModel".to_string(),
                    })?;
                app_state
                    .revisions
                    .my_third_domain_model
                    .fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
                amboss_core::run_step(
                        &mut *my_third_domain_model,
                        |message| ProcessingError::StepPanicked {
                            message,
                        },
                        |my_third_domain_model| {
                            my_third_domain_model
                                .reset_values()
                                .map_err(ProcessingError::from)
                        },
                    )?
                    .changed([UpdatedModelsFlag::MyThirdDomainModel])
            }
        };
        Ok(result)
    }
}
#[derive(Debug, Serialize, Deserialize)]
pub enum MyThirdDomainModelQuery {
    ConvertItem(ThirdDomainItem),
    IsEmpty,
}
#[derive(Debug, Serialize, Deserialize)]
pub enum MyThirdDomainModelQueryOutcome {
    ConvertItem(i32),
    IsEmpty(bool),
}
impl Query for MyThirdDomainModelQuery {
    fn process<Capabilities: runtime_api::AppCapabilities>(
        self,
        app_state: &AppState,
        capabilities: &Capabilities,
    ) -> Result<QueryOutcome, ProcessingError> {
        match self {
            MyThirdDomainModelQuery::ConvertItem(item) => {
                let my_third_domain_model = app_state
                    .my_third_domain_model
                    .read()
                    .map_err(|_| ProcessingError::ModelRecovering {
                        model: "MyThirdDomainModel".to_string(),
                    })?;
                let result = my_third_domain_model.convert_item(item)?;
                Ok(MyThirdDomainModelQueryOutcome::ConvertItem(result).into())
            }
            MyThirdDomainModelQuery::IsEmpty => {
                let my_third_domain_model = app_state
                    .my_third_domain_model
                    .read()
                    .map_err(|_| ProcessingError::ModelRecovering {
                        model: "MyThirdDomainModel".to_string(),
                    })?;
                let result = my_third_domain_model.is_empty()?;
                Ok(MyThirdDomainModelQueryOutcome::IsEmpty(result).into())
            }
        }
    }
}
impl MyGoodDomainModel {
    pub const SQL_SCHEMA: &'static str = "CREATE TABLE my_good_domain (\n    u64  INTEGER NOT NULL PRIMARY KEY,\n    text TEXT    NOT NULL\n);";
    /// Persist this model's state into SQL inside the given transaction.
    /// Snapshot semantics: clears main + child tables, reinserts every
    /// entry. Generated by the hashmap-of-struct shape (stage 4d.a/b).
    pub fn sql_save(&self, tx: &::rusqlite::Transaction<'_>) -> ::rusqlite::Result<()> {
        tx.execute("DELETE FROM my_good_domain", [])?;
        let mut main_stmt = tx
            .prepare("INSERT INTO my_good_domain (u64, text) VALUES (?1, ?2)")?;
        for (k, v) in &(*self.amboss_fields(FieldKey { _sealed: () }).items) {
            main_stmt.execute(::rusqlite::params![((* k) as i64), & v.text])?;
        }
        ::std::result::Result::Ok(())
    }
    /// Load every row of the main + child tables into a fresh model.
    /// Generated by the hashmap-of-struct shape (stage 4d.a/b).
    pub fn sql_load(tx: &::rusqlite::Transaction<'_>) -> ::rusqlite::Result<Self> {
        let mut map: ::std::collections::HashMap<_, DomainItem> = ::std::collections::HashMap::new();
        {
            let mut stmt = tx.prepare("SELECT u64, text FROM my_good_domain")?;
            let mut rows = stmt.query([])?;
            while let ::std::option::Option::Some(row) = rows.next()? {
                let __raw_pk: i64 = row.get(0)?;
                let key = __raw_pk as u64;
                let col_text: ::std::string::String = row.get(1usize)?;
                let value = DomainItem { text: col_text };
                map.insert(key, value);
            }
        }
        ::std::result::Result::Ok({
            let mut __model = <MyGoodDomainModel as ::std::default::Default>::default();
            {
                let __fields = __model.amboss_fields_mut(FieldKey { _sealed: () });
                *__fields.items = map;
            }
            __model
        })
    }
}
impl MySecondDomainModel {
    pub const SQL_SCHEMA: &'static str = "CREATE TABLE my_second_domain (\n    u8   INTEGER NOT NULL PRIMARY KEY,\n    text TEXT    NOT NULL\n);";
    /// Persist this model's state into SQL inside the given transaction.
    /// Snapshot semantics: clears main + child tables, reinserts every
    /// entry. Generated by the hashmap-of-struct shape (stage 4d.a/b).
    pub fn sql_save(&self, tx: &::rusqlite::Transaction<'_>) -> ::rusqlite::Result<()> {
        tx.execute("DELETE FROM my_second_domain", [])?;
        let mut main_stmt = tx
            .prepare("INSERT INTO my_second_domain (u8, text) VALUES (?1, ?2)")?;
        for (k, v) in &(*self.amboss_fields(FieldKey { _sealed: () }).items) {
            main_stmt.execute(::rusqlite::params![((* k) as i64), & v.text])?;
        }
        ::std::result::Result::Ok(())
    }
    /// Load every row of the main + child tables into a fresh model.
    /// Generated by the hashmap-of-struct shape (stage 4d.a/b).
    pub fn sql_load(tx: &::rusqlite::Transaction<'_>) -> ::rusqlite::Result<Self> {
        let mut map: ::std::collections::HashMap<_, SecondItem> = ::std::collections::HashMap::new();
        {
            let mut stmt = tx.prepare("SELECT u8, text FROM my_second_domain")?;
            let mut rows = stmt.query([])?;
            while let ::std::option::Option::Some(row) = rows.next()? {
                let __raw_pk: i64 = row.get(0)?;
                let key = __raw_pk as u8;
                let col_text: ::std::string::String = row.get(1usize)?;
                let value = SecondItem { text: col_text };
                map.insert(key, value);
            }
        }
        ::std::result::Result::Ok({
            let mut __model = <MySecondDomainModel as ::std::default::Default>::default();
            {
                let __fields = __model.amboss_fields_mut(FieldKey { _sealed: () });
                *__fields.items = map;
            }
            __model
        })
    }
}
impl MyThirdDomainModel {
    pub const SQL_SCHEMA: &'static str = "CREATE TABLE my_third_domain (\n    item INTEGER NOT NULL PRIMARY KEY\n);";
    /// Persist this model's state into SQL inside the given transaction.
    /// Snapshot semantics: clears main + child tables, reinserts every
    /// entry. Generated by the hashmap-of-struct shape (stage 4d.a/b).
    pub fn sql_save(&self, tx: &::rusqlite::Transaction<'_>) -> ::rusqlite::Result<()> {
        tx.execute("DELETE FROM my_third_domain", [])?;
        let mut main_stmt = tx
            .prepare("INSERT INTO my_third_domain (item) VALUES (?1)")?;
        for (k, v) in &(*self.amboss_fields(FieldKey { _sealed: () }).items) {
            main_stmt.execute(::rusqlite::params![& (* k),])?;
        }
        ::std::result::Result::Ok(())
    }
    /// Load every row of the main + child tables into a fresh model.
    /// Generated by the hashmap-of-struct shape (stage 4d.a/b).
    pub fn sql_load(tx: &::rusqlite::Transaction<'_>) -> ::rusqlite::Result<Self> {
        let mut map: ::std::collections::HashMap<_, ThirdDomainItem> = ::std::collections::HashMap::new();
        {
            let mut stmt = tx.prepare("SELECT item FROM my_third_domain")?;
            let mut rows = stmt.query([])?;
            while let ::std::option::Option::Some(row) = rows.next()? {
                let __raw_pk: i32 = row.get(0)?;
                let key = __raw_pk;
                let value = ThirdDomainItem {
                    item: key.clone(),
                };
                map.insert(key, value);
            }
        }
        ::std::result::Result::Ok({
            let mut __model = <MyThirdDomainModel as ::std::default::Default>::default();
            {
                let __fields = __model.amboss_fields_mut(FieldKey { _sealed: () });
                *__fields.items = map;
            }
            __model
        })
    }
}
/// What crosses to the shells as FlatBuffers, as the `.fbs` the
/// shells' readers are written from (`flatc`): the schema these
/// writers and readers hold to.
pub const FLAT_SCHEMA: &str = "// Generated by Amboss from the app's Rust types: do not edit.\n\nnamespace amboss;\n\nenum OpenFailure : ubyte { StorageFull, NoAccess, Unreadable, NewerVersion, ShellMistake, Panicked, Other }\n\nstruct ThirdDomainItem {\n  item: int;\n}\n\nunion Event { Event_MyGoodDomainModel, Event_MySecondDomainModel, Event_MyThirdDomainModel }\n\nunion MyGoodDomainModelCommand { MyGoodDomainModelCommand_AddItem, MyGoodDomainModelCommand_CleanList, MyGoodDomainModelCommand_RemoveItem }\n\nunion MyGoodDomainModelQuery { MyGoodDomainModelQuery_GetItemsAsString }\n\nunion MyGoodProcessingError { MyGoodProcessingError_ItemDoesNotExist }\n\nunion MySecondDomainModelCommand { MySecondDomainModelCommand_AddSecondItem, MySecondDomainModelCommand_CleanList, MySecondDomainModelCommand_ReplaceItem }\n\nunion MySecondDomainProcessingError { MySecondDomainProcessingError_ItemDoesNotExist, MySecondDomainProcessingError_SecondError }\n\nunion MyThirdDomainModelCommand { MyThirdDomainModelCommand_AppendValue, MyThirdDomainModelCommand_EventWithFollowUp, MyThirdDomainModelCommand_EventWithFollowUpsOnceSaved, MyThirdDomainModelCommand_EventWithMergedFollowUps, MyThirdDomainModelCommand_ResetValues }\n\nunion MyThirdDomainModelQuery { MyThirdDomainModelQuery_ConvertItem, MyThirdDomainModelQuery_IsEmpty }\n\nunion MyThirdDomainProcessingError { MyThirdDomainProcessingError_ItemDoesNotExist, MyThirdDomainProcessingError_ThirdError }\n\nunion OpenOutcome { OpenOutcome_Opened, OpenOutcome_Failed }\n\nunion ProcessingError { ProcessingError_MyGoodProcessingError, ProcessingError_MySecondDomainProcessingError, ProcessingError_MyThirdDomainProcessingError, ProcessingError_NotPersisted, ProcessingError_TraitNotImplemented, ProcessingError_ShutdownError, ProcessingError_ModelRecovering, ProcessingError_StepPanicked, ProcessingError_OutsideJobRun, ProcessingError_RunWithoutEnd, ProcessingError_Malformed, ProcessingError_RefusedArgument, ProcessingError_ShellFnFailed, ProcessingError_NotOpened }\n\nunion Query { Query_MyGoodDomainModel, Query_MyThirdDomainModel }\n\ntable ErrorMessage {\n  error: ProcessingError;\n  message: string (required);\n}\n\ntable EventMessage {\n  event: Event;\n}\n\ntable Event_MyGoodDomainModel {\n  command: MyGoodDomainModelCommand;\n}\n\ntable Event_MySecondDomainModel {\n  command: MySecondDomainModelCommand;\n}\n\ntable Event_MyThirdDomainModel {\n  command: MyThirdDomainModelCommand;\n}\n\ntable MyGoodDomainModelCommand_AddItem {\n  item: string (required);\n}\n\ntable MyGoodDomainModelCommand_CleanList {}\n\ntable MyGoodDomainModelCommand_RemoveItem {\n  todo_pos: ulong;\n}\n\ntable MyGoodDomainModelQueryOutcome_GetItemsAsString {\n  value: [string] (required);\n}\n\ntable MyGoodDomainModelQuery_GetItemsAsString {}\n\ntable MyGoodProcessingError_ItemDoesNotExist {\n  field0: ulong;\n}\n\ntable MySecondDomainModelCommand_AddSecondItem {\n  key: ubyte;\n  item: string (required);\n}\n\ntable MySecondDomainModelCommand_CleanList {}\n\ntable MySecondDomainModelCommand_ReplaceItem {\n  key: ubyte;\n  item: string (required);\n}\n\ntable MySecondDomainProcessingError_ItemDoesNotExist {\n  field0: ubyte;\n}\n\ntable MySecondDomainProcessingError_SecondError {}\n\ntable MyThirdDomainModelCommand_AppendValue {\n  item: int;\n}\n\ntable MyThirdDomainModelCommand_EventWithFollowUp {}\n\ntable MyThirdDomainModelCommand_EventWithFollowUpsOnceSaved {}\n\ntable MyThirdDomainModelCommand_EventWithMergedFollowUps {}\n\ntable MyThirdDomainModelCommand_ResetValues {}\n\ntable MyThirdDomainModelQueryOutcome_ConvertItem {\n  value: int;\n}\n\ntable MyThirdDomainModelQueryOutcome_IsEmpty {\n  value: bool;\n}\n\ntable MyThirdDomainModelQuery_ConvertItem {\n  item: ThirdDomainItem;\n}\n\ntable MyThirdDomainModelQuery_IsEmpty {}\n\ntable MyThirdDomainProcessingError_ItemDoesNotExist {\n  field0: ulong;\n}\n\ntable MyThirdDomainProcessingError_ThirdError {}\n\ntable OpenAnswer {\n  outcome: OpenOutcome;\n}\n\ntable OpenOutcome_Failed {\n  error: ProcessingError;\n  message: string (required);\n  reason: OpenFailure;\n  may_open_again: bool;\n}\n\ntable OpenOutcome_Opened {\n  views: [OpenedView] (required);\n}\n\ntable OpenView {\n  kind: ushort;\n  args: [ubyte] (required);\n}\n\ntable OpenViews {\n  views: [OpenView] (required);\n}\n\ntable OpenedView {\n  kind: ushort;\n  args_digest: [ubyte];\n  bytes: [ubyte] (required);\n  digest: [ubyte] (required);\n}\n\ntable ProcessingError_Malformed {\n  reason: string (required);\n}\n\ntable ProcessingError_ModelRecovering {\n  model: string (required);\n}\n\ntable ProcessingError_MyGoodProcessingError {\n  field0: MyGoodProcessingError;\n}\n\ntable ProcessingError_MySecondDomainProcessingError {\n  field0: MySecondDomainProcessingError;\n}\n\ntable ProcessingError_MyThirdDomainProcessingError {\n  field0: MyThirdDomainProcessingError;\n}\n\ntable ProcessingError_NotOpened {\n  reason: string (required);\n  error: string (required);\n}\n\ntable ProcessingError_NotPersisted {\n  error: string (required);\n  url: string (required);\n}\n\ntable ProcessingError_OutsideJobRun {}\n\ntable ProcessingError_RefusedArgument {\n  field: string (required);\n  reason: string (required);\n}\n\ntable ProcessingError_RunWithoutEnd {\n  job: string (required);\n  steps: uint;\n}\n\ntable ProcessingError_ShellFnFailed {\n  function: string (required);\n  reason: string (required);\n}\n\ntable ProcessingError_ShutdownError {\n  reason: string (required);\n}\n\ntable ProcessingError_StepPanicked {\n  message: string (required);\n}\n\ntable ProcessingError_TraitNotImplemented {\n  trait_name: string (required);\n}\n\ntable QueryMessage {\n  query: Query;\n}\n\ntable Query_MyGoodDomainModel {\n  query: MyGoodDomainModelQuery;\n}\n\ntable Query_MyThirdDomainModel {\n  query: MyThirdDomainModelQuery;\n}\n";
impl ::core::convert::From<::amboss_core::flat::FlatError> for ProcessingError {
    fn from(error: ::amboss_core::flat::FlatError) -> Self {
        match error {
            ::amboss_core::flat::FlatError::Malformed(reason) => {
                ProcessingError::Malformed {
                    reason,
                }
            }
            ::amboss_core::flat::FlatError::Refused { field, reason, refusal } => {
                ProcessingError::RefusedArgument {
                    field,
                    reason,
                    refusal,
                }
            }
        }
    }
}
impl ::amboss_core::flat::WriteFlat<FieldKey>
for crate::good_source_file::MyGoodProcessingError {
    type Written = ::amboss_core::flat::UnionOffset;
    fn write_flat(
        &self,
        fbb: &mut ::amboss_core::flat::flatbuffers::FlatBufferBuilder<'_>,
    ) -> ::amboss_core::flat::UnionOffset {
        match self {
            crate::good_source_file::MyGoodProcessingError::ItemDoesNotExist(bound_0) => {
                ::amboss_core::flat::UnionOffset::new(
                    1u8,
                    {
                        let field_1 = (*bound_0) as u64;
                        let start_2 = fbb.start_table();
                        fbb.push_slot::<u64>(4u16, field_1, 0);
                        fbb.end_table(start_2)
                    },
                )
            }
        }
    }
}
impl ::amboss_core::flat::WriteFlat<FieldKey>
for crate::second_model_file::MySecondDomainProcessingError {
    type Written = ::amboss_core::flat::UnionOffset;
    fn write_flat(
        &self,
        fbb: &mut ::amboss_core::flat::flatbuffers::FlatBufferBuilder<'_>,
    ) -> ::amboss_core::flat::UnionOffset {
        match self {
            crate::second_model_file::MySecondDomainProcessingError::ItemDoesNotExist(
                bound_3,
            ) => {
                ::amboss_core::flat::UnionOffset::new(
                    1u8,
                    {
                        let field_4 = *bound_3;
                        let start_5 = fbb.start_table();
                        fbb.push_slot::<u8>(4u16, field_4, 0);
                        fbb.end_table(start_5)
                    },
                )
            }
            crate::second_model_file::MySecondDomainProcessingError::SecondError => {
                ::amboss_core::flat::UnionOffset::new(
                    2u8,
                    {
                        let start_6 = fbb.start_table();
                        fbb.end_table(start_6)
                    },
                )
            }
        }
    }
}
impl ::amboss_core::flat::WriteFlat<FieldKey>
for crate::third_model_file::MyThirdDomainProcessingError {
    type Written = ::amboss_core::flat::UnionOffset;
    fn write_flat(
        &self,
        fbb: &mut ::amboss_core::flat::flatbuffers::FlatBufferBuilder<'_>,
    ) -> ::amboss_core::flat::UnionOffset {
        match self {
            crate::third_model_file::MyThirdDomainProcessingError::ItemDoesNotExist(
                bound_7,
            ) => {
                ::amboss_core::flat::UnionOffset::new(
                    1u8,
                    {
                        let field_8 = (*bound_7) as u64;
                        let start_9 = fbb.start_table();
                        fbb.push_slot::<u64>(4u16, field_8, 0);
                        fbb.end_table(start_9)
                    },
                )
            }
            crate::third_model_file::MyThirdDomainProcessingError::ThirdError => {
                ::amboss_core::flat::UnionOffset::new(
                    2u8,
                    {
                        let start_10 = fbb.start_table();
                        fbb.end_table(start_10)
                    },
                )
            }
        }
    }
}
impl ::amboss_core::flat::WriteFlat<FieldKey> for OpenFailure {
    type Written = u8;
    fn write_flat(
        &self,
        fbb: &mut ::amboss_core::flat::flatbuffers::FlatBufferBuilder<'_>,
    ) -> u8 {
        {
            let _ = fbb;
            match self {
                OpenFailure::StorageFull => 0,
                OpenFailure::NoAccess => 1,
                OpenFailure::Unreadable => 2,
                OpenFailure::NewerVersion => 3,
                OpenFailure::ShellMistake => 4,
                OpenFailure::Panicked => 5,
                OpenFailure::Other => 6,
            }
        }
    }
}
impl ::amboss_core::flat::WriteFlat<FieldKey> for OpenOutcome {
    type Written = ::amboss_core::flat::UnionOffset;
    fn write_flat(
        &self,
        fbb: &mut ::amboss_core::flat::flatbuffers::FlatBufferBuilder<'_>,
    ) -> ::amboss_core::flat::UnionOffset {
        match self {
            OpenOutcome::Opened { views: bound_11, .. } => {
                ::amboss_core::flat::UnionOffset::new(
                    1u8,
                    {
                        let field_12 = {
                            let items_14: ::std::vec::Vec<_> = (bound_11)
                                .iter()
                                .map(|item_13| ::amboss_core::flat::WriteFlat::<
                                    FieldKey,
                                >::write_flat(item_13, fbb))
                                .collect();
                            fbb.create_vector(&items_14)
                        };
                        let start_15 = fbb.start_table();
                        fbb.push_slot_always(4u16, field_12);
                        fbb.end_table(start_15)
                    },
                )
            }
            OpenOutcome::Failed {
                error: bound_16,
                message: bound_17,
                reason: bound_18,
                may_open_again: bound_19,
                ..
            } => {
                ::amboss_core::flat::UnionOffset::new(
                    2u8,
                    {
                        let field_20 = ::amboss_core::flat::WriteFlat::<
                            FieldKey,
                        >::write_flat(bound_16, fbb);
                        let field_21 = fbb
                            .create_string(
                                ::core::convert::AsRef::<str>::as_ref(bound_17),
                            );
                        let field_22 = ::amboss_core::flat::WriteFlat::<
                            FieldKey,
                        >::write_flat(bound_18, fbb);
                        let field_23 = *bound_19;
                        let start_24 = fbb.start_table();
                        {
                            let union = field_20;
                            fbb.push_slot::<u8>(4u16, union.tag, 0);
                            fbb.push_slot_always(6u16, union.value);
                        }
                        fbb.push_slot_always(8u16, field_21);
                        fbb.push_slot::<u8>(10u16, field_22, 0);
                        fbb.push_slot::<bool>(12u16, field_23, false);
                        fbb.end_table(start_24)
                    },
                )
            }
        }
    }
}
impl ::amboss_core::flat::WriteFlat<FieldKey> for OpenedView {
    type Written = ::amboss_core::flat::TableOffset;
    fn write_flat(
        &self,
        fbb: &mut ::amboss_core::flat::flatbuffers::FlatBufferBuilder<'_>,
    ) -> ::amboss_core::flat::TableOffset {
        {
            {
                let field_25 = *&self.kind;
                let field_26 = match &self.args_digest {
                    ::core::option::Option::Some(item_27) => {
                        ::core::option::Option::Some(
                            fbb
                                .create_vector(
                                    ::core::convert::AsRef::<[u8]>::as_ref(item_27),
                                ),
                        )
                    }
                    ::core::option::Option::None => ::core::option::Option::None,
                };
                let field_28 = fbb
                    .create_vector(::core::convert::AsRef::<[u8]>::as_ref(&self.bytes));
                let field_29 = fbb
                    .create_vector(::core::convert::AsRef::<[u8]>::as_ref(&self.digest));
                let start_30 = fbb.start_table();
                fbb.push_slot::<u16>(4u16, field_25, 0);
                if let ::core::option::Option::Some(offset) = field_26 {
                    fbb.push_slot_always(6u16, offset);
                }
                fbb.push_slot_always(8u16, field_28);
                fbb.push_slot_always(10u16, field_29);
                fbb.end_table(start_30)
            }
        }
    }
}
impl ::amboss_core::flat::WriteFlat<FieldKey> for ProcessingError {
    type Written = ::amboss_core::flat::UnionOffset;
    fn write_flat(
        &self,
        fbb: &mut ::amboss_core::flat::flatbuffers::FlatBufferBuilder<'_>,
    ) -> ::amboss_core::flat::UnionOffset {
        match self {
            ProcessingError::MyGoodProcessingError(bound_31) => {
                ::amboss_core::flat::UnionOffset::new(
                    1u8,
                    {
                        let field_32 = ::amboss_core::flat::WriteFlat::<
                            FieldKey,
                        >::write_flat(bound_31, fbb);
                        let start_33 = fbb.start_table();
                        {
                            let union = field_32;
                            fbb.push_slot::<u8>(4u16, union.tag, 0);
                            fbb.push_slot_always(6u16, union.value);
                        }
                        fbb.end_table(start_33)
                    },
                )
            }
            ProcessingError::MySecondDomainProcessingError(bound_34) => {
                ::amboss_core::flat::UnionOffset::new(
                    2u8,
                    {
                        let field_35 = ::amboss_core::flat::WriteFlat::<
                            FieldKey,
                        >::write_flat(bound_34, fbb);
                        let start_36 = fbb.start_table();
                        {
                            let union = field_35;
                            fbb.push_slot::<u8>(4u16, union.tag, 0);
                            fbb.push_slot_always(6u16, union.value);
                        }
                        fbb.end_table(start_36)
                    },
                )
            }
            ProcessingError::MyThirdDomainProcessingError(bound_37) => {
                ::amboss_core::flat::UnionOffset::new(
                    3u8,
                    {
                        let field_38 = ::amboss_core::flat::WriteFlat::<
                            FieldKey,
                        >::write_flat(bound_37, fbb);
                        let start_39 = fbb.start_table();
                        {
                            let union = field_38;
                            fbb.push_slot::<u8>(4u16, union.tag, 0);
                            fbb.push_slot_always(6u16, union.value);
                        }
                        fbb.end_table(start_39)
                    },
                )
            }
            ProcessingError::NotPersisted { error: bound_40, url: bound_41, .. } => {
                ::amboss_core::flat::UnionOffset::new(
                    4u8,
                    {
                        let field_42 = fbb
                            .create_string(
                                ::core::convert::AsRef::<str>::as_ref(bound_40),
                            );
                        let field_43 = fbb
                            .create_string(
                                ::core::convert::AsRef::<str>::as_ref(bound_41),
                            );
                        let start_44 = fbb.start_table();
                        fbb.push_slot_always(4u16, field_42);
                        fbb.push_slot_always(6u16, field_43);
                        fbb.end_table(start_44)
                    },
                )
            }
            ProcessingError::TraitNotImplemented { trait_name: bound_45, .. } => {
                ::amboss_core::flat::UnionOffset::new(
                    5u8,
                    {
                        let field_46 = fbb
                            .create_string(
                                ::core::convert::AsRef::<str>::as_ref(bound_45),
                            );
                        let start_47 = fbb.start_table();
                        fbb.push_slot_always(4u16, field_46);
                        fbb.end_table(start_47)
                    },
                )
            }
            ProcessingError::ShutdownError { reason: bound_48, .. } => {
                ::amboss_core::flat::UnionOffset::new(
                    6u8,
                    {
                        let field_49 = fbb
                            .create_string(
                                ::core::convert::AsRef::<str>::as_ref(bound_48),
                            );
                        let start_50 = fbb.start_table();
                        fbb.push_slot_always(4u16, field_49);
                        fbb.end_table(start_50)
                    },
                )
            }
            ProcessingError::ModelRecovering { model: bound_51, .. } => {
                ::amboss_core::flat::UnionOffset::new(
                    7u8,
                    {
                        let field_52 = fbb
                            .create_string(
                                ::core::convert::AsRef::<str>::as_ref(bound_51),
                            );
                        let start_53 = fbb.start_table();
                        fbb.push_slot_always(4u16, field_52);
                        fbb.end_table(start_53)
                    },
                )
            }
            ProcessingError::StepPanicked { message: bound_54, .. } => {
                ::amboss_core::flat::UnionOffset::new(
                    8u8,
                    {
                        let field_55 = fbb
                            .create_string(
                                ::core::convert::AsRef::<str>::as_ref(bound_54),
                            );
                        let start_56 = fbb.start_table();
                        fbb.push_slot_always(4u16, field_55);
                        fbb.end_table(start_56)
                    },
                )
            }
            ProcessingError::OutsideJobRun => {
                ::amboss_core::flat::UnionOffset::new(
                    9u8,
                    {
                        let start_57 = fbb.start_table();
                        fbb.end_table(start_57)
                    },
                )
            }
            ProcessingError::RunWithoutEnd { job: bound_58, steps: bound_59, .. } => {
                ::amboss_core::flat::UnionOffset::new(
                    10u8,
                    {
                        let field_60 = fbb
                            .create_string(
                                ::core::convert::AsRef::<str>::as_ref(bound_58),
                            );
                        let field_61 = *bound_59;
                        let start_62 = fbb.start_table();
                        fbb.push_slot_always(4u16, field_60);
                        fbb.push_slot::<u32>(6u16, field_61, 0);
                        fbb.end_table(start_62)
                    },
                )
            }
            ProcessingError::Malformed { reason: bound_63, .. } => {
                ::amboss_core::flat::UnionOffset::new(
                    11u8,
                    {
                        let field_64 = fbb
                            .create_string(
                                ::core::convert::AsRef::<str>::as_ref(bound_63),
                            );
                        let start_65 = fbb.start_table();
                        fbb.push_slot_always(4u16, field_64);
                        fbb.end_table(start_65)
                    },
                )
            }
            ProcessingError::RefusedArgument {
                field: bound_66,
                reason: bound_67,
                ..
            } => {
                ::amboss_core::flat::UnionOffset::new(
                    12u8,
                    {
                        let field_68 = fbb
                            .create_string(
                                ::core::convert::AsRef::<str>::as_ref(bound_66),
                            );
                        let field_69 = fbb
                            .create_string(
                                ::core::convert::AsRef::<str>::as_ref(bound_67),
                            );
                        let start_70 = fbb.start_table();
                        fbb.push_slot_always(4u16, field_68);
                        fbb.push_slot_always(6u16, field_69);
                        fbb.end_table(start_70)
                    },
                )
            }
            ProcessingError::ShellFnFailed {
                function: bound_71,
                reason: bound_72,
                ..
            } => {
                ::amboss_core::flat::UnionOffset::new(
                    13u8,
                    {
                        let field_73 = fbb
                            .create_string(
                                ::core::convert::AsRef::<str>::as_ref(bound_71),
                            );
                        let field_74 = fbb
                            .create_string(
                                ::core::convert::AsRef::<str>::as_ref(bound_72),
                            );
                        let start_75 = fbb.start_table();
                        fbb.push_slot_always(4u16, field_73);
                        fbb.push_slot_always(6u16, field_74);
                        fbb.end_table(start_75)
                    },
                )
            }
            ProcessingError::NotOpened { reason: bound_76, error: bound_77, .. } => {
                ::amboss_core::flat::UnionOffset::new(
                    14u8,
                    {
                        let field_78 = fbb
                            .create_string(
                                ::core::convert::AsRef::<str>::as_ref(bound_76),
                            );
                        let field_79 = fbb
                            .create_string(
                                ::core::convert::AsRef::<str>::as_ref(bound_77),
                            );
                        let start_80 = fbb.start_table();
                        fbb.push_slot_always(4u16, field_78);
                        fbb.push_slot_always(6u16, field_79);
                        fbb.end_table(start_80)
                    },
                )
            }
        }
    }
}
impl ::amboss_core::flat::ReadFlat<FieldKey> for OpenView {
    type From<'flat> = ::amboss_core::flat::FlatTable<'flat>;
    fn read_flat(
        table: ::amboss_core::flat::FlatTable<'_>,
    ) -> ::core::result::Result<Self, ::amboss_core::flat::FlatError> {
        {
            let _ = table;
            ::core::result::Result::Ok(OpenView {
                kind: table.scalar::<u16>(4u16, 0)?,
                args: table
                    .bytes(6u16)?
                    .ok_or_else(|| ::amboss_core::flat::FlatError::missing(
                        "OpenView.args",
                    ))?
                    .to_vec(),
            })
        }
    }
}
impl ::amboss_core::flat::ReadFlat<FieldKey>
for crate::third_model_file::ThirdDomainItem {
    type From<'flat> = ::amboss_core::flat::FlatStruct<'flat>;
    fn read_flat(
        structure: ::amboss_core::flat::FlatStruct<'_>,
    ) -> ::core::result::Result<Self, ::amboss_core::flat::FlatError> {
        ::core::result::Result::Ok(crate::third_model_file::ThirdDomainItem {
            item: structure.scalar::<i32>(0)?,
        })
    }
}
impl ProcessingError {
    /// The error as the shells read it: an `ErrorMessage`, the
    /// error and its display text.
    pub fn to_flat(&self) -> ::std::vec::Vec<u8> {
        let mut builder = ::amboss_core::flat::flatbuffers::FlatBufferBuilder::new();
        let fbb = &mut builder;
        let root = {
            let field_81 = ::amboss_core::flat::WriteFlat::<
                FieldKey,
            >::write_flat(self, fbb);
            let field_82 = fbb
                .create_string(
                    ::core::convert::AsRef::<
                        str,
                    >::as_ref(&::std::string::ToString::to_string(self)),
                );
            let start_83 = fbb.start_table();
            {
                let union = field_81;
                fbb.push_slot::<u8>(4u16, union.tag, 0);
                fbb.push_slot_always(6u16, union.value);
            }
            fbb.push_slot_always(8u16, field_82);
            fbb.end_table(start_83)
        };
        ::amboss_core::flat::finish(builder, root)
    }
}
impl QueryOutcome {
    /// The result as the shells read it: a query's under its
    /// table (`<Model>QueryOutcome_<Query>`), a view's under its
    /// root; `None` for a query no shell reads as bytes – one
    /// returning a whole model, a job's check.
    pub fn to_flat(&self) -> ::core::option::Option<::std::vec::Vec<u8>> {
        match self {
            QueryOutcome::MyGoodDomainModelQueryOutcome(
                MyGoodDomainModelQueryOutcome::GetAllItems(_),
            ) => ::core::option::Option::None,
            QueryOutcome::MyGoodDomainModelQueryOutcome(
                MyGoodDomainModelQueryOutcome::GetItemsAsString(value_84),
            ) => {
                let mut builder = ::amboss_core::flat::flatbuffers::FlatBufferBuilder::new();
                let fbb = &mut builder;
                let root = {
                    let field_85 = {
                        let items_87: ::std::vec::Vec<_> = (value_84)
                            .iter()
                            .map(|item_86| {
                                fbb.create_string(
                                    ::core::convert::AsRef::<str>::as_ref(item_86),
                                )
                            })
                            .collect();
                        fbb.create_vector(&items_87)
                    };
                    let start_88 = fbb.start_table();
                    fbb.push_slot_always(4u16, field_85);
                    fbb.end_table(start_88)
                };
                ::core::option::Option::Some(::amboss_core::flat::finish(builder, root))
            }
            QueryOutcome::MyThirdDomainModelQueryOutcome(
                MyThirdDomainModelQueryOutcome::ConvertItem(value_89),
            ) => {
                let mut builder = ::amboss_core::flat::flatbuffers::FlatBufferBuilder::new();
                let fbb = &mut builder;
                let root = {
                    let field_90 = *value_89;
                    let start_91 = fbb.start_table();
                    fbb.push_slot::<i32>(4u16, field_90, 0);
                    fbb.end_table(start_91)
                };
                ::core::option::Option::Some(::amboss_core::flat::finish(builder, root))
            }
            QueryOutcome::MyThirdDomainModelQueryOutcome(
                MyThirdDomainModelQueryOutcome::IsEmpty(value_92),
            ) => {
                let mut builder = ::amboss_core::flat::flatbuffers::FlatBufferBuilder::new();
                let fbb = &mut builder;
                let root = {
                    let field_93 = *value_92;
                    let start_94 = fbb.start_table();
                    fbb.push_slot::<bool>(4u16, field_93, false);
                    fbb.end_table(start_94)
                };
                ::core::option::Option::Some(::amboss_core::flat::finish(builder, root))
            }
        }
    }
}
impl Events {
    ///The event a shell emitted, from its bytes: an `EventMessage`.
    pub fn from_flat(bytes: &[u8]) -> ::core::result::Result<Self, ProcessingError> {
        let buffer = ::amboss_core::flat::FlatBuffer::new(bytes);
        let message = buffer.root()?;
        let model = message
            .union(4, 6)?
            .ok_or_else(|| ::amboss_core::flat::FlatError::missing(
                "EventMessage.event",
            ))?;
        ::core::result::Result::Ok(
            match model.tag {
                1u8 => {
                    let call = model
                        .table
                        .union(4, 6)?
                        .ok_or_else(|| ::amboss_core::flat::FlatError::missing(
                            "Event_MyGoodDomainModel.command",
                        ))?;
                    match call.tag {
                        1u8 => {
                            Events::from(
                                MyGoodDomainModelCommand::AddItem(
                                    ::amboss_core::flat::read_at(
                                        "MyGoodDomainModel::add_item.item",
                                        || {
                                            let value = ::std::string::String::from(
                                                call
                                                    .table
                                                    .string(4u16)?
                                                    .ok_or_else(|| ::amboss_core::flat::FlatError::missing(
                                                        "MyGoodDomainModel::add_item.item",
                                                    ))?,
                                            );
                                            ::core::result::Result::Ok(value)
                                        },
                                    )?,
                                ),
                            )
                        }
                        2u8 => Events::from(MyGoodDomainModelCommand::CleanList),
                        3u8 => {
                            Events::from(
                                MyGoodDomainModelCommand::RemoveItem(
                                    ::amboss_core::flat::read_at(
                                        "MyGoodDomainModel::remove_item.todo_pos",
                                        || {
                                            let value = ::amboss_core::flat::narrow::<
                                                usize,
                                                u64,
                                            >(
                                                call.table.scalar::<u64>(4u16, 0)?,
                                                "MyGoodDomainModel::remove_item.todo_pos",
                                            )?;
                                            ::core::result::Result::Ok(value)
                                        },
                                    )?,
                                ),
                            )
                        }
                        tag => {
                            return ::core::result::Result::Err(
                                ::amboss_core::flat::FlatError::unknown_variant(
                                        "MyGoodDomainModelCommand",
                                        u16::from(tag),
                                    )
                                    .into(),
                            );
                        }
                    }
                }
                2u8 => {
                    let call = model
                        .table
                        .union(4, 6)?
                        .ok_or_else(|| ::amboss_core::flat::FlatError::missing(
                            "Event_MySecondDomainModel.command",
                        ))?;
                    match call.tag {
                        1u8 => {
                            Events::from(
                                MySecondDomainModelCommand::AddSecondItem(
                                    ::amboss_core::flat::read_at(
                                        "MySecondDomainModel::add_second_item.key",
                                        || {
                                            let value = call.table.scalar::<u8>(4u16, 0)?;
                                            ::core::result::Result::Ok(value)
                                        },
                                    )?,
                                    ::amboss_core::flat::read_at(
                                        "MySecondDomainModel::add_second_item.item",
                                        || {
                                            let value = ::std::string::String::from(
                                                call
                                                    .table
                                                    .string(6u16)?
                                                    .ok_or_else(|| ::amboss_core::flat::FlatError::missing(
                                                        "MySecondDomainModel::add_second_item.item",
                                                    ))?,
                                            );
                                            ::core::result::Result::Ok(value)
                                        },
                                    )?,
                                ),
                            )
                        }
                        2u8 => Events::from(MySecondDomainModelCommand::CleanList),
                        3u8 => {
                            Events::from(
                                MySecondDomainModelCommand::ReplaceItem(
                                    ::amboss_core::flat::read_at(
                                        "MySecondDomainModel::replace_item.key",
                                        || {
                                            let value = call.table.scalar::<u8>(4u16, 0)?;
                                            ::core::result::Result::Ok(value)
                                        },
                                    )?,
                                    ::amboss_core::flat::read_at(
                                        "MySecondDomainModel::replace_item.item",
                                        || {
                                            let value = ::std::string::String::from(
                                                call
                                                    .table
                                                    .string(6u16)?
                                                    .ok_or_else(|| ::amboss_core::flat::FlatError::missing(
                                                        "MySecondDomainModel::replace_item.item",
                                                    ))?,
                                            );
                                            ::core::result::Result::Ok(value)
                                        },
                                    )?,
                                ),
                            )
                        }
                        tag => {
                            return ::core::result::Result::Err(
                                ::amboss_core::flat::FlatError::unknown_variant(
                                        "MySecondDomainModelCommand",
                                        u16::from(tag),
                                    )
                                    .into(),
                            );
                        }
                    }
                }
                3u8 => {
                    let call = model
                        .table
                        .union(4, 6)?
                        .ok_or_else(|| ::amboss_core::flat::FlatError::missing(
                            "Event_MyThirdDomainModel.command",
                        ))?;
                    match call.tag {
                        1u8 => {
                            Events::from(
                                MyThirdDomainModelCommand::AppendValue(
                                    ::amboss_core::flat::read_at(
                                        "MyThirdDomainModel::append_value.item",
                                        || {
                                            let value = call.table.scalar::<i32>(4u16, 0)?;
                                            ::core::result::Result::Ok(value)
                                        },
                                    )?,
                                ),
                            )
                        }
                        2u8 => Events::from(MyThirdDomainModelCommand::EventWithFollowUp),
                        3u8 => {
                            Events::from(
                                MyThirdDomainModelCommand::EventWithFollowUpsOnceSaved,
                            )
                        }
                        4u8 => {
                            Events::from(
                                MyThirdDomainModelCommand::EventWithMergedFollowUps,
                            )
                        }
                        5u8 => Events::from(MyThirdDomainModelCommand::ResetValues),
                        tag => {
                            return ::core::result::Result::Err(
                                ::amboss_core::flat::FlatError::unknown_variant(
                                        "MyThirdDomainModelCommand",
                                        u16::from(tag),
                                    )
                                    .into(),
                            );
                        }
                    }
                }
                tag => {
                    return ::core::result::Result::Err(
                        ::amboss_core::flat::FlatError::unknown_variant(
                                "Event",
                                u16::from(tag),
                            )
                            .into(),
                    );
                }
            },
        )
    }
}
impl Queries {
    ///The shell's query from its bytes, a `QueryMessage`.
    pub fn from_flat(bytes: &[u8]) -> ::core::result::Result<Self, ProcessingError> {
        let buffer = ::amboss_core::flat::FlatBuffer::new(bytes);
        let message = buffer.root()?;
        let model = message
            .union(4, 6)?
            .ok_or_else(|| ::amboss_core::flat::FlatError::missing(
                "QueryMessage.query",
            ))?;
        ::core::result::Result::Ok(
            match model.tag {
                1u8 => {
                    let call = model
                        .table
                        .union(4, 6)?
                        .ok_or_else(|| ::amboss_core::flat::FlatError::missing(
                            "Query_MyGoodDomainModel.query",
                        ))?;
                    match call.tag {
                        1u8 => Queries::from(MyGoodDomainModelQuery::GetItemsAsString),
                        tag => {
                            return ::core::result::Result::Err(
                                ::amboss_core::flat::FlatError::unknown_variant(
                                        "MyGoodDomainModelQuery",
                                        u16::from(tag),
                                    )
                                    .into(),
                            );
                        }
                    }
                }
                2u8 => {
                    let call = model
                        .table
                        .union(4, 6)?
                        .ok_or_else(|| ::amboss_core::flat::FlatError::missing(
                            "Query_MyThirdDomainModel.query",
                        ))?;
                    match call.tag {
                        1u8 => {
                            Queries::from(
                                MyThirdDomainModelQuery::ConvertItem(
                                    ::amboss_core::flat::read_at(
                                        "MyThirdDomainModel::convert_item.item",
                                        || {
                                            let value = <crate::third_model_file::ThirdDomainItem as ::amboss_core::flat::ReadFlat<
                                                FieldKey,
                                            >>::read_flat(
                                                call
                                                    .table
                                                    .structure(4u16, 4)?
                                                    .ok_or_else(|| ::amboss_core::flat::FlatError::missing(
                                                        "MyThirdDomainModel::convert_item.item",
                                                    ))?,
                                            )?;
                                            ::core::result::Result::Ok(value)
                                        },
                                    )?,
                                ),
                            )
                        }
                        2u8 => Queries::from(MyThirdDomainModelQuery::IsEmpty),
                        tag => {
                            return ::core::result::Result::Err(
                                ::amboss_core::flat::FlatError::unknown_variant(
                                        "MyThirdDomainModelQuery",
                                        u16::from(tag),
                                    )
                                    .into(),
                            );
                        }
                    }
                }
                tag => {
                    return ::core::result::Result::Err(
                        ::amboss_core::flat::FlatError::unknown_variant(
                                "Query",
                                u16::from(tag),
                            )
                            .into(),
                    );
                }
            },
        )
    }
}
pub use ::amboss_core::flat::{OpenView, OpenedView};
pub use ::amboss_core::OpenFailure;
/// How the open went, as the open's answer holds it: the views
/// the shell named, pulled right after the app's state was
/// loaded, or the error the open failed with, its display text,
/// why, and whether opening again may work – the reason's
/// (`amboss_core::OpenFailure::may_open_again`), so no shell
/// guesses it.
#[derive(Debug)]
pub enum OpenOutcome {
    Opened { views: Vec<OpenedView> },
    Failed {
        error: ProcessingError,
        message: String,
        reason: OpenFailure,
        may_open_again: bool,
    },
}
impl ::core::convert::From<
    ::core::result::Result<
        ::std::vec::Vec<OpenedView>,
        ::amboss_core::OpenFailed<ProcessingError>,
    >,
> for OpenOutcome {
    /// The views pulled at the open, or the error it failed with,
    /// its display text, why and whether opening again may work.
    fn from(
        opened: ::core::result::Result<
            ::std::vec::Vec<OpenedView>,
            ::amboss_core::OpenFailed<ProcessingError>,
        >,
    ) -> Self {
        match opened {
            ::core::result::Result::Ok(views) => OpenOutcome::Opened { views },
            ::core::result::Result::Err(failed) => {
                OpenOutcome::Failed {
                    message: ::std::string::ToString::to_string(&failed.error),
                    error: failed.error,
                    reason: failed.reason,
                    may_open_again: failed.reason.may_open_again(),
                }
            }
        }
    }
}
/// The views a shell names at its open, from its bytes – an
/// `OpenViews`, which a typed layer's `ShellOpen.views` writes –,
/// each by its kind and the bytes of its arguments, in the order
/// named; no bytes name none. A malformed buffer is
/// `ProcessingError::Malformed`.
pub fn open_views_from_flat(
    bytes: &[u8],
) -> ::core::result::Result<::std::vec::Vec<OpenView>, ProcessingError> {
    if bytes.is_empty() {
        return ::core::result::Result::Ok(::std::vec::Vec::new());
    }
    let buffer = ::amboss_core::flat::FlatBuffer::new(bytes);
    let message = buffer.root()?;
    let views = ::amboss_core::flat::read_at(
        "OpenViews.views",
        || {
            let value = message
                .vector(4u16)?
                .ok_or_else(|| ::amboss_core::flat::FlatError::missing(
                    "OpenViews.views",
                ))?
                .tables()?
                .into_iter()
                .map(|
                    item_0,
                | -> ::core::result::Result<_, ::amboss_core::flat::FlatError> {
                    let element = <OpenView as ::amboss_core::flat::ReadFlat<
                        FieldKey,
                    >>::read_flat(
                        ::core::option::Option::Some(item_0)
                            .ok_or_else(|| ::amboss_core::flat::FlatError::missing(
                                "OpenViews.views",
                            ))?,
                    )?;
                    ::core::result::Result::Ok(element)
                })
                .collect::<::core::result::Result<_, ::amboss_core::flat::FlatError>>()?;
            ::core::result::Result::Ok(value)
        },
    )?;
    ::core::result::Result::Ok(views)
}
/// The open's answer as the shells read it, an `OpenAnswer`: the
/// app's constants – its `#[amboss::shell_start]` function's
/// value, for a failed open too – and the outcome.
pub fn open_answer_to_flat(outcome: &OpenOutcome) -> ::std::vec::Vec<u8> {
    let mut builder = ::amboss_core::flat::flatbuffers::FlatBufferBuilder::new();
    let fbb = &mut builder;
    let root = {
        let field_96 = ::amboss_core::flat::WriteFlat::<
            FieldKey,
        >::write_flat(outcome, fbb);
        let start_97 = fbb.start_table();
        {
            let union = field_96;
            fbb.push_slot::<u8>(4u16, union.tag, 0);
            fbb.push_slot_always(6u16, union.value);
        }
        fbb.end_table(start_97)
    };
    ::amboss_core::flat::finish(builder, root)
}
/// The app's shell functions (`#[amboss::shell_fn]`), by name: the
/// kind a shell calls one by is its place here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ShellFnKind {}
impl ShellFnKind {
    pub const ALL: [ShellFnKind; 0usize] = [];
    /// The shell function a shell names by its `u16`.
    pub fn from_u16(kind: u16) -> ::core::option::Option<ShellFnKind> {
        ShellFnKind::ALL.get(usize::from(kind)).copied()
    }
    /// The `u16` a shell names the function by: its place in `ALL`.
    pub fn to_u16(self) -> u16 {
        match self {}
    }
    /// The function's name.
    pub fn name(self) -> &'static str {
        match self {}
    }
}
/// Calls the shell function of the kind `kind` (`ShellFnKind as u16`) with the bytes of its arguments – a `ShellFnArgs_<Function>`, none for a function without parameters – and lends the bytes of its result, a `ShellFnResult_<Function>`, to `take`: they are written with the thread's kept builder (`amboss_core::flat::write_lent`), so a call allocates no buffer of its own. On the calling thread, without the runtime and without a lock.
///
/// # Errors
/// `ProcessingError::Malformed`: no function is of the kind, or
/// the bytes are no arguments of it;
/// `ProcessingError::RefusedArgument`: an argument's validating
/// function refused it, named `ShellFns::<function>.<parameter>`;
/// `ProcessingError::ShellFnFailed`: the function returned `Err`.
pub fn call_shell_fn_with<Taken>(
    kind: u16,
    args: &[u8],
    take: impl ::core::ops::FnOnce(&[u8]) -> Taken,
) -> ::core::result::Result<Taken, ProcessingError> {
    let function = ShellFnKind::from_u16(kind)
        .ok_or_else(|| ProcessingError::Malformed {
            reason: ::std::format!("no shell function is of the kind {kind}"),
        })?;
    let _ = (args, take);
    match function {}
}
/// [`call_shell_fn_with`], the bytes of the result as a `Vec`.
///
/// # Errors
/// As [`call_shell_fn_with`].
pub fn call_shell_fn(
    kind: u16,
    args: &[u8],
) -> ::core::result::Result<::std::vec::Vec<u8>, ProcessingError> {
    call_shell_fn_with(kind, args, <[u8]>::to_vec)
}
