use parse_rust_file_macro::parsing::extract_type::{PascalCaseIdent, SnakeCaseIdent};
use proc_macro2::TokenStream;
use quote::{format_ident, quote};

use super::generate_event_outcome::strip_model_suffix_pascal;

pub(crate) fn generate_app_state(
    models_ident: &mut Vec<&PascalCaseIdent>,
    models_with_sql: &[&PascalCaseIdent],
    models_with_files: &[&PascalCaseIdent],
    ephemeral_models: &[&PascalCaseIdent],
) -> TokenStream {
    // should already be sorted. But as this is fast, let's sort them again for any case.
    models_ident.sort();

    let models_var_ident: Vec<SnakeCaseIdent> = models_ident
        .iter()
        .map(|domain_ident| SnakeCaseIdent::from((*domain_ident).clone()))
        .collect();

    // helper struct name
    let snapshot_ident = format_ident!("AppStateSnapshot");

    // Need string field names for serde::ser::SerializeStruct
    let models_var_ident_str: Vec<String> =
        models_var_ident.iter().map(|i| i.to_string()).collect();

    let field_count = models_var_ident.len();

    let persistence_glue =
        generate_persistence_glue(models_with_sql, models_with_files, ephemeral_models);

    quote!(
        /// The complete state of the app: every model behind a lock of its
        /// own, so steps on different models run at the same time. The
        /// runtime holds the one instance.
        #[derive(Debug, Default)]
        pub struct AppState {
            #(pub(crate) #models_var_ident: std::sync::RwLock<#models_ident>,)*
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
            #(pub(crate) #models_var_ident: ::std::sync::atomic::AtomicU64,)*
        }

        // struct to persist: plain models, no locks/atomics. Makes deserialization easier.
        #[derive(Debug, Serialize, Deserialize)]
        pub struct #snapshot_ident {
            #(#models_var_ident: #models_ident,)*
        }

        impl serde::Serialize for AppState {
            fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
            where
                S: serde::Serializer,
            {
                use serde::ser::SerializeStruct;

                // NOTE: we intentionally do NOT serialize `dirty`.
                let mut st = serializer.serialize_struct("AppState", #field_count)?;
                #(
                    st.serialize_field(
                        #models_var_ident_str,
                        &*self.#models_var_ident
                            .read()
                            .map_err(<S::Error as serde::ser::Error>::custom)?
                    )?;
                )*
                st.end()
            }
        }

        impl<'de> serde::Deserialize<'de> for AppState {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: serde::Deserializer<'de>,
            {
                let persisted = #snapshot_ident::deserialize(deserializer)?;
                Ok(Self {
                    #(#models_var_ident: std::sync::RwLock::new(persisted.#models_var_ident),)*
                    revisions: ModelRevisions::default(),
                    save_standing: amboss_core::SaveStandingShown::default(),
                })
            }
        }

        impl AppState {
            pub fn new() -> Self {
                log::trace!("creating new app state");
                Self {
                    #(#models_var_ident: std::sync::RwLock::new(#models_ident::default()),)*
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

        impl<'a> From<&'a AppState> for #snapshot_ident {
            fn from(state: &'a AppState) -> Self {
                Self{
                    #(#models_var_ident: state.#models_var_ident.read().expect("Lock is poisoned!").clone(),)*
                }
            }
        }

        #persistence_glue
    )
}

/// Emits per-model `*_snapshot()` / `set_*()` accessors on `AppState`, the
/// whole-state `AppState::sql_load` helper, the selective save the runtime
/// uses – `AppState::snapshot_dirty` and the `DirtyModels` it returns,
/// whose values kept in files the runtime writes before their rows –, the
/// files' read after the load (`files_loading`, `land_files`), and the
/// top-level `declared_schema()` function — but only for models that actually have
/// a generated `SQL_SCHEMA` const (i.e. their shape was recognised by one
/// of the SQL persistence classifiers). A model whose fields are all
/// `#[ephemeral]` (`ephemeral_models`) is `Default` at the load and at a
/// panic's reload, and never saved. Emitted for every app, one of
/// ephemeral models only too, with the runtime's `CoreState` impl: the
/// bodies are the trait's and `AppState`'s methods call it fully
/// qualified, so no method resolves to itself (an app of ephemeral models
/// once looped forever at its load).
fn generate_persistence_glue(
    models_with_sql: &[&PascalCaseIdent],
    models_with_files: &[&PascalCaseIdent],
    ephemeral_models: &[&PascalCaseIdent],
) -> TokenStream {
    // With no persisted model nothing reads the transaction, the dirty set
    // or the models asked about, and no schema is declared.
    let (unread_tx, unread_dirty, unread_models, declared_schema_body) =
        if models_with_sql.is_empty() {
            (
                quote!(let _ = tx;),
                quote!(let _ = dirty;),
                quote!(let _ = models;),
                quote!(String::new()),
            )
        } else {
            (
                TokenStream::new(),
                TokenStream::new(),
                TokenStream::new(),
                quote!(
                    [
                        #(#models_with_sql::SQL_SCHEMA,)*
                    ]
                    .join("\n\n")
                ),
            )
        };
    // With no model holding a value kept in a file nothing reads the
    // visit, nor the files read.
    let (unread_visit, unread_read) = if models_with_files.is_empty() {
        (quote!(let _ = visit;), quote!(let _ = read;))
    } else {
        (TokenStream::new(), TokenStream::new())
    };
    let file_models: Vec<TokenStream> = models_with_files
        .iter()
        .map(|model_ident| {
            let field_ident = SnakeCaseIdent::from((*model_ident).clone());
            let kind_variant = strip_model_suffix_pascal(model_ident);
            quote!(
                if self.#field_ident.is_some() {
                    models.push(ModelKind::#kind_variant);
                }
            )
        })
        .collect();
    let file_visits: Vec<TokenStream> = models_with_files
        .iter()
        .map(|model_ident| {
            let field_ident = SnakeCaseIdent::from((*model_ident).clone());
            let kind_variant = strip_model_suffix_pascal(model_ident);
            quote!(
                if let ::std::option::Option::Some(model) = &mut self.#field_ident {
                    model.amboss_files_mut(&mut |value| visit(ModelKind::#kind_variant, value));
                }
            )
        })
        .collect();
    let files_loading: Vec<TokenStream> = models_with_files
        .iter()
        .map(|model_ident| {
            let field_ident = SnakeCaseIdent::from((*model_ident).clone());
            let kind_variant = strip_model_suffix_pascal(model_ident);
            quote!(
                if let ::std::result::Result::Ok(model) = self.#field_ident.read() {
                    let mut keys = ::std::collections::HashSet::new();
                    model.amboss_files(&mut |value| {
                        if let amboss_core::FileBytes::Loading(key) = value {
                            keys.insert(*key);
                        }
                    });
                    loading.push((ModelKind::#kind_variant, keys));
                }
            )
        })
        .collect();
    let files_landing: Vec<TokenStream> = models_with_files
        .iter()
        .map(|model_ident| {
            let field_ident = SnakeCaseIdent::from((*model_ident).clone());
            quote!(
                if let ::std::result::Result::Ok(mut model) = self.#field_ident.write() {
                    let mut change = amboss_core::Landed::Nothing;
                    model.amboss_files_mut(&mut |value| match value.amboss_land(read) {
                        amboss_core::Landed::Absent => change = amboss_core::Landed::Absent,
                        amboss_core::Landed::Loaded if change == amboss_core::Landed::Nothing => {
                            change = amboss_core::Landed::Loaded;
                        }
                        _ => {}
                    });
                    if change != amboss_core::Landed::Nothing {
                        self.revisions.#field_ident.fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
                        landed.push((UpdatedModelsFlag::#model_ident, change));
                    }
                }
            )
        })
        .collect();
    let dirty_fields: Vec<TokenStream> = models_with_sql
        .iter()
        .map(|model_ident| {
            let field_ident = SnakeCaseIdent::from((*model_ident).clone());
            quote!(#field_ident: ::std::option::Option<#model_ident>,)
        })
        .collect();
    let dirty_inits: Vec<TokenStream> = models_with_sql
        .iter()
        .map(|model_ident| {
            let field_ident = SnakeCaseIdent::from((*model_ident).clone());
            let snap_ident = format_ident!("snap_{}", field_ident.to_string());
            quote!(#field_ident: #snap_ident,)
        })
        .collect();

    let snapshot_methods: Vec<TokenStream> = models_with_sql
        .iter()
        .map(|model_ident| {
            let field_ident = SnakeCaseIdent::from((*model_ident).clone());
            let accessor_base = strip_model_suffix(&field_ident);
            let snapshot_fn = format_ident!("{}_snapshot", accessor_base);
            let set_fn = format_ident!("set_{}", accessor_base);
            quote!(
                /// Never panics: a poisoned model (a step panicked holding
                /// it, see [`AppState::recover_poisoned_models`]) is read as
                /// it is until the recovery replaces it.
                pub fn #snapshot_fn(&self) -> #model_ident {
                    self.#field_ident
                        .read()
                        .unwrap_or_else(::std::sync::PoisonError::into_inner)
                        .clone()
                }

                /// Replaces the whole model — which also heals a poisoned one.
                pub fn #set_fn(&self, model: #model_ident) {
                    *self
                        .#field_ident
                        .write()
                        .unwrap_or_else(::std::sync::PoisonError::into_inner) = model;
                    self.#field_ident.clear_poison();
                    self.revisions.#field_ident.fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
                }
            )
        })
        .collect();

    let sql_load_field_inits: Vec<TokenStream> = models_with_sql
        .iter()
        .map(|model_ident| {
            let field_ident = SnakeCaseIdent::from((*model_ident).clone());
            quote!(#field_ident: std::sync::RwLock::new(#model_ident::sql_load(tx)?))
        })
        .chain(ephemeral_models.iter().map(|model_ident| {
            let field_ident = SnakeCaseIdent::from((*model_ident).clone());
            quote!(#field_ident: std::sync::RwLock::new(#model_ident::default()))
        }))
        .collect();

    let sql_save_dirty_guards: Vec<TokenStream> = models_with_sql
        .iter()
        .map(|model_ident| {
            let field_ident = SnakeCaseIdent::from((*model_ident).clone());
            let kind_variant = strip_model_suffix_pascal(model_ident);
            let guard_ident = format_ident!("guard_{}", field_ident.to_string());
            quote!(
                let #guard_ident = dirty
                    .contains(&ModelKind::#kind_variant)
                    .then(|| self.#field_ident.read().ok())
                    .flatten();
            )
        })
        .collect();

    let sql_save_dirty_clones: Vec<TokenStream> = models_with_sql
        .iter()
        .map(|model_ident| {
            let field_ident = SnakeCaseIdent::from((*model_ident).clone());
            let guard_ident = format_ident!("guard_{}", field_ident.to_string());
            let snap_ident = format_ident!("snap_{}", field_ident.to_string());
            quote!(
                let #snap_ident = #guard_ident.as_ref().map(|g| (**g).clone());
            )
        })
        .collect();

    let sql_save_dirty_drops: Vec<TokenStream> = models_with_sql
        .iter()
        .map(|model_ident| {
            let field_ident = SnakeCaseIdent::from((*model_ident).clone());
            let guard_ident = format_ident!("guard_{}", field_ident.to_string());
            quote!(::std::mem::drop(#guard_ident);)
        })
        .collect();

    let sql_save_dirty_saves: Vec<TokenStream> = models_with_sql
        .iter()
        .map(|model_ident| {
            let field_ident = SnakeCaseIdent::from((*model_ident).clone());
            quote!(
                if let ::std::option::Option::Some(model) = &self.#field_ident {
                    model.sql_save(tx)?;
                }
            )
        })
        .collect();

    let recover_steps: Vec<TokenStream> = models_with_sql
        .iter()
        .map(|model_ident| {
            let field_ident = SnakeCaseIdent::from((*model_ident).clone());
            quote!(
                if self.#field_ident.is_poisoned() {
                    let persisted = #model_ident::sql_load(tx)?;
                    *self
                        .#field_ident
                        .write()
                        .unwrap_or_else(::std::sync::PoisonError::into_inner) = persisted;
                    self.#field_ident.clear_poison();
                    self.revisions.#field_ident.fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
                    recovered.push(UpdatedModelsFlag::#model_ident);
                }
            )
        })
        .chain(ephemeral_models.iter().map(|model_ident| {
            let field_ident = SnakeCaseIdent::from((*model_ident).clone());
            quote!(
                if self.#field_ident.is_poisoned() {
                    *self
                        .#field_ident
                        .write()
                        .unwrap_or_else(::std::sync::PoisonError::into_inner) = #model_ident::default();
                    self.#field_ident.clear_poison();
                    self.revisions.#field_ident.fetch_add(1, ::std::sync::atomic::Ordering::SeqCst);
                    recovered.push(UpdatedModelsFlag::#model_ident);
                }
            )
        }))
        .collect();

    let poisoned_checks: Vec<TokenStream> = models_with_sql
        .iter()
        .map(|model_ident| {
            let field_ident = SnakeCaseIdent::from((*model_ident).clone());
            let kind_variant = strip_model_suffix_pascal(model_ident);
            quote!(
                (models.contains(&ModelKind::#kind_variant) && self.#field_ident.is_poisoned())
            )
        })
        .collect();

    quote!(
        impl AppState {
            #(#snapshot_methods)*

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
            pub fn sql_load(
                tx: &::rusqlite::Transaction<'_>,
            ) -> ::rusqlite::Result<Self> {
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
            #(#dirty_fields)*
        }

        impl amboss_core::CoreSnapshot<AppCore> for DirtyModels {
            fn models_with_files(&self) -> ::std::vec::Vec<ModelKind> {
                #[allow(unused_mut, reason = "an app without a value kept in a file names none")]
                let mut models = ::std::vec::Vec::new();
                #(#file_models)*
                models
            }

            fn files_mut(
                &mut self,
                visit: &mut dyn FnMut(ModelKind, &mut amboss_core::FileBytes),
            ) {
                #unread_visit
                #(#file_visits)*
            }

            fn sql_save(
                &self,
                tx: &::rusqlite::Transaction<'_>,
            ) -> ::rusqlite::Result<()> {
                #unread_tx
                #(#sql_save_dirty_saves)*
                Ok(())
            }
        }

        // The bodies are the trait's, so `CoreState` exists for every app
        // with its methods' own code, and `AppState`'s methods name it
        // fully qualified: neither can resolve to itself.
        impl amboss_core::CoreState<AppCore> for AppState {
            type Snapshot = DirtyModels;

            fn any_poisoned(
                &self,
                models: &::std::collections::HashSet<ModelKind>,
            ) -> bool {
                #unread_models
                false #(|| #poisoned_checks)*
            }

            fn save_standing(&self) -> &amboss_core::SaveStandingShown {
                &self.save_standing
            }

            fn recover_poisoned_models(
                &self,
                tx: &::rusqlite::Transaction<'_>,
            ) -> ::rusqlite::Result<Vec<UpdatedModelsFlag>> {
                #unread_tx
                let mut recovered = Vec::new();
                #(#recover_steps)*
                Ok(recovered)
            }

            fn sql_load(
                tx: &::rusqlite::Transaction<'_>,
            ) -> ::rusqlite::Result<Self> {
                #unread_tx
                Ok(Self {
                    #(#sql_load_field_inits,)*
                    revisions: ModelRevisions::default(),
                    save_standing: amboss_core::SaveStandingShown::default(),
                })
            }

            fn snapshot_dirty(
                &self,
                dirty: &::std::collections::HashSet<ModelKind>,
            ) -> DirtyModels {
                #unread_dirty
                #(#sql_save_dirty_guards)*
                #(#sql_save_dirty_clones)*
                #(#sql_save_dirty_drops)*
                DirtyModels {
                    #(#dirty_inits)*
                }
            }

            fn files_loading(
                &self,
            ) -> ::std::vec::Vec<(ModelKind, ::std::collections::HashSet<amboss_core::FileKey>)> {
                #[allow(unused_mut, reason = "an app without a value kept in a file names none")]
                let mut loading = ::std::vec::Vec::new();
                #(#files_loading)*
                loading
            }

            fn land_files(
                &self,
                read: &amboss_core::FilesRead,
            ) -> ::std::vec::Vec<(UpdatedModelsFlag, amboss_core::Landed)> {
                #unread_read
                #[allow(unused_mut, reason = "an app without a value kept in a file lands none")]
                let mut landed = ::std::vec::Vec::new();
                #(#files_landing)*
                landed
            }
        }

        /// Concatenation of every model's `SQL_SCHEMA` const — the single
        /// target schema that embedded migrations must produce. Joined
        /// with blank lines so callers can split on `;` for
        /// statement-level comparison.
        pub fn declared_schema() -> String {
            #declared_schema_body
        }
    )
}

/// Drop a trailing `_model` from a snake-cased ident so e.g.
/// `todo_lists_model` becomes `todo_lists`. Models end
/// in `Model` by convention, so accessors read better without it
/// (`todo_lists_snapshot()` rather than `todo_lists_model_snapshot()`).
/// Falls back to the full name when the suffix is absent.
fn strip_model_suffix(ident: &SnakeCaseIdent) -> String {
    let s = ident.to_string();
    s.strip_suffix("_model").map(str::to_owned).unwrap_or(s)
}
