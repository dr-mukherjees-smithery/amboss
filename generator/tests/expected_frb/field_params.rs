use flutter_rust_bridge::frb as frb_api;
///types from crate::field_shelf_file
pub use crate::field_shelf_file::Book;
pub use crate::field_shelf_file::ShelfModel;
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[frb_api(mirror(Book), unignore)]
pub struct BookMirror {
    pub copies: u32,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[frb_api(mirror(ShelfModel), unignore)]
pub struct ShelfModelMirror {
    pub books: std::collections::HashMap<i32, Book>,
    pub lent: u32,
}
///types from crate::field_tally_file
pub use crate::field_tally_file::Tally;
pub use crate::field_tally_file::TallyModel;
pub use crate::field_tally_file::TallyModelProcessingError;
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[frb_api(mirror(Tally), unignore)]
pub struct TallyMirror {
    pub count: u32,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[frb_api(mirror(TallyModel), unignore)]
pub struct TallyModelMirror {
    pub tallies: std::collections::HashMap<i32, Tally>,
    pub primed: bool,
}
#[derive(thiserror::Error, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[frb_api(mirror(TallyModelProcessingError), unignore)]
pub enum TallyModelProcessingErrorMirror {
    #[error("key {0} has no tally")]
    NoTally(i32),
}
///types from crate::field_views_file
#[flutter_rust_bridge::frb(external)]
impl crate::field_shelf_file::ShelfModel {
    #[flutter_rust_bridge::frb(external, sync)]
    pub fn default() -> Self {}
}
#[flutter_rust_bridge::frb(external)]
impl crate::field_tally_file::TallyModel {
    #[flutter_rust_bridge::frb(external, sync)]
    pub fn default() -> Self {}
}
#[derive(Debug, Serialize, Deserialize)]
#[frb_api(unignore)]
pub enum Events {
    ShelfModelCommand(ShelfModelCommand),
    TallyModelCommand(TallyModelCommand),
}
impl From<ShelfModelCommand> for Events {
    fn from(inner: ShelfModelCommand) -> Self {
        Events::ShelfModelCommand(inner)
    }
}
impl From<TallyModelCommand> for Events {
    fn from(inner: TallyModelCommand) -> Self {
        Events::TallyModelCommand(inner)
    }
}
impl From<Events> for crate::runtime_api::Events {
    fn from(event: Events) -> Self {
        match event {
            Events::ShelfModelCommand(inner) => {
                crate::field_shelf_file::ShelfModelCommand::from(inner).into()
            }
            Events::TallyModelCommand(inner) => {
                crate::field_tally_file::TallyModelCommand::from(inner).into()
            }
        }
    }
}
impl Events {
    #[frb_api(sync)]
    pub fn shelf_model_lend() -> Events {
        Events::ShelfModelCommand(ShelfModelCommand::Lend)
    }
    #[frb_api(sync)]
    pub fn tally_model_count(field0: i32) -> Events {
        Events::TallyModelCommand(TallyModelCommand::Count(field0))
    }
    #[frb_api(sync)]
    pub fn tally_model_forget(field0: i32) -> Events {
        Events::TallyModelCommand(TallyModelCommand::Forget(field0))
    }
    #[frb_api(sync)]
    pub fn tally_model_ping(field0: i32) -> Events {
        Events::TallyModelCommand(TallyModelCommand::Ping(field0))
    }
    #[frb_api(sync)]
    pub fn tally_model_prime() -> Events {
        Events::TallyModelCommand(TallyModelCommand::Prime)
    }
    #[frb_api(sync)]
    pub fn tally_model_reset() -> Events {
        Events::TallyModelCommand(TallyModelCommand::Reset)
    }
    #[frb_api(sync)]
    pub fn tally_model_shelve(field0: i32) -> Events {
        Events::TallyModelCommand(TallyModelCommand::Shelve(field0))
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[frb_api(unignore)]
pub enum ShelfModelCommand {
    Lend,
}
impl From<ShelfModelCommand> for crate::field_shelf_file::ShelfModelCommand {
    fn from(command: ShelfModelCommand) -> Self {
        match command {
            ShelfModelCommand::Lend => Self::Lend,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[frb_api(unignore)]
pub enum TallyModelCommand {
    Count(i32),
    Forget(i32),
    Ping(i32),
    Prime,
    Reset,
    Shelve(i32),
}
impl From<TallyModelCommand> for crate::field_tally_file::TallyModelCommand {
    fn from(command: TallyModelCommand) -> Self {
        match command {
            TallyModelCommand::Count(field0) => Self::Count(field0),
            TallyModelCommand::Forget(field0) => Self::Forget(field0),
            TallyModelCommand::Ping(field0) => Self::Ping(field0),
            TallyModelCommand::Prime => Self::Prime,
            TallyModelCommand::Reset => Self::Reset,
            TallyModelCommand::Shelve(field0) => Self::Shelve(field0),
        }
    }
}
pub use crate::field_tally_file::TallyModelQuery;
#[derive(Debug, Serialize, Deserialize)]
#[frb_api(mirror(crate::field_tally_file::TallyModelQuery), unignore)]
pub enum TallyModelQueryMirror {
    Counted(i32),
}
#[derive(Clone, Copy, Debug)]
pub struct QueryMeta {
    pub model: &'static str,
    pub query: &'static str,
}
pub trait QueryBridge {
    type Runtime: crate::runtime_api::ProcessQueryRuntime;
    fn process_query<R>(
        &self,
        meta: QueryMeta,
        f: impl FnOnce(&Self::Runtime) -> Result<R, crate::runtime_api::ProcessingError>,
    ) -> Result<R, crate::runtime_api::ProcessingError>;
    fn on_query(&self, meta: QueryMeta);
}
impl GeneratedQueryBridge {
    #[allow(non_snake_case)]
    pub async fn tally_model__counted(
        &self,
        key: i32,
    ) -> Result<u32, crate::runtime_api::ProcessingError> {
        let meta = QueryMeta {
            model: stringify!(TallyModel),
            query: stringify!(counted),
        };
        <Self as QueryBridge>::process_query(
            self,
            meta,
            |executor| {
                crate::field_tally_file::TallyModelQuery::counted(executor, key)
            },
        )
    }
    #[allow(non_snake_case)]
    pub async fn views__primed(
        &self,
        label: String,
    ) -> Result<String, crate::runtime_api::ProcessingError> {
        let meta = QueryMeta {
            model: stringify!(Views),
            query: stringify!(primed),
        };
        <Self as QueryBridge>::process_query(
            self,
            meta,
            |executor| { crate::shell_api::cqrs::ViewsQuery::primed(executor, label) },
        )
    }
    #[allow(non_snake_case)]
    pub async fn views__shelved(
        &self,
    ) -> Result<usize, crate::runtime_api::ProcessingError> {
        let meta = QueryMeta {
            model: stringify!(Views),
            query: stringify!(shelved),
        };
        <Self as QueryBridge>::process_query(
            self,
            meta,
            |executor| { crate::shell_api::cqrs::ViewsQuery::shelved(executor) },
        )
    }
    #[allow(non_snake_case)]
    pub async fn views__tallied(
        &self,
    ) -> Result<usize, crate::runtime_api::ProcessingError> {
        let meta = QueryMeta {
            model: stringify!(Views),
            query: stringify!(tallied),
        };
        <Self as QueryBridge>::process_query(
            self,
            meta,
            |executor| { crate::shell_api::cqrs::ViewsQuery::tallied(executor) },
        )
    }
}
pub use crate::runtime_api::ViewKind;
/// One per view function: what a stale notice names.
#[frb_api(mirror(ViewKind), unignore)]
pub enum ViewKindMirror {
    Primed,
    Shelved,
    Tallied,
}
/// Every view once: what a shell shows first.
pub struct ViewSeed {
    pub primed: String,
    pub shelved: usize,
    pub tallied: usize,
}
impl GeneratedQueryBridge {
    /// Every view read at once, as the shell shows them first.
    #[frb_api(ignore)]
    #[allow(clippy::clone_on_copy)]
    pub fn view_seed(
        &self,
        label: String,
    ) -> Result<ViewSeed, crate::runtime_api::ProcessingError> {
        let meta = QueryMeta {
            model: "Views",
            query: "view_seed",
        };
        <Self as QueryBridge>::process_query(
            self,
            meta,
            |executor| {
                Ok(ViewSeed {
                    primed: crate::shell_api::cqrs::ViewsQuery::primed(
                        executor,
                        label.clone(),
                    )?,
                    shelved: crate::shell_api::cqrs::ViewsQuery::shelved(executor)?,
                    tallied: crate::shell_api::cqrs::ViewsQuery::tallied(executor)?,
                })
            },
        )
    }
}
#[frb_api(
    unignore,
    dart_code = "\n}\n\nclass FrbResult<Ok, Err> {\n  final Ok? ok;\n  final Err? err;\n\n  const FrbResult._({this.ok, this.err});\n\n  const FrbResult.ok(Ok value) : this._(ok: value);\n\n  const FrbResult.err(Err error) : this._(err: error);\n\n  bool get isOk => err == null;\n\n  bool get isErr => err != null;\n\n  Ok unwrap() {\n    final value = ok;\n    if (value != null) {\n      return value;\n    }\n    final error = err;\n    if (error != null) {\n      throw error;\n    }\n    throw StateError('FrbResult contains neither ok nor err');\n  }\n}\n\nclass __FrbResultShimTail {\n  final int field0;\n\n  const __FrbResultShimTail({required this.field0});\n}\n\n\nextension GeneratedQueryBridgeFrbResult on GeneratedQueryBridge {\n  Future<FrbResult<PlatformInt64, ProcessingError>> viewsShelvedResult() async {\n    try {\n      return FrbResult.ok(await viewsShelved());\n    } on ProcessingError catch (err) {\n      return FrbResult.err(err);\n    }\n  }\n\n  Future<FrbResult<PlatformInt64, ProcessingError>> viewsTalliedResult() async {\n    try {\n      return FrbResult.ok(await viewsTallied());\n    } on ProcessingError catch (err) {\n      return FrbResult.err(err);\n    }\n  }\n\n  Future<FrbResult<String, ProcessingError>> viewsPrimedResult({required String label}) async {\n    try {\n      return FrbResult.ok(await viewsPrimed(label: label));\n    } on ProcessingError catch (err) {\n      return FrbResult.err(err);\n    }\n  }\n\n  Future<FrbResult<int, ProcessingError>> tallyModelCountedResult({required int key}) async {\n    try {\n      return FrbResult.ok(await tallyModelCounted(key: key));\n    } on ProcessingError catch (err) {\n      return FrbResult.err(err);\n    }\n  }\n}\n\nclass __FrbResultShimSink {\n  final int field0;\n\n  const __FrbResultShimSink({required this.field0});\n"
)]
pub struct FrbResultShim(pub i32);
#[derive(Debug, Serialize, Deserialize)]
#[frb_api(mirror(crate::runtime_api::ProcessingError), unignore)]
pub enum ProcessingError {
    ShelfModelProcessingError(ShelfModelProcessingError),
    TallyModelProcessingError(TallyModelProcessingError),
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
impl From<crate::runtime_api::ProcessingError> for ProcessingError {
    fn from(error: crate::runtime_api::ProcessingError) -> Self {
        match error {
            crate::runtime_api::ProcessingError::ShelfModelProcessingError(inner) => {
                ProcessingError::ShelfModelProcessingError(inner)
            }
            crate::runtime_api::ProcessingError::TallyModelProcessingError(inner) => {
                ProcessingError::TallyModelProcessingError(inner)
            }
            crate::runtime_api::ProcessingError::NotPersisted { error, url } => {
                ProcessingError::NotPersisted {
                    error,
                    url,
                }
            }
            crate::runtime_api::ProcessingError::TraitNotImplemented { trait_name } => {
                ProcessingError::TraitNotImplemented {
                    trait_name,
                }
            }
            crate::runtime_api::ProcessingError::ShutdownError { reason } => {
                ProcessingError::ShutdownError {
                    reason,
                }
            }
            crate::runtime_api::ProcessingError::ModelRecovering { model } => {
                ProcessingError::ModelRecovering {
                    model,
                }
            }
            crate::runtime_api::ProcessingError::StepPanicked { message } => {
                ProcessingError::StepPanicked {
                    message,
                }
            }
            crate::runtime_api::ProcessingError::OutsideJobRun => {
                ProcessingError::OutsideJobRun
            }
            crate::runtime_api::ProcessingError::RunWithoutEnd { job, steps } => {
                ProcessingError::RunWithoutEnd {
                    job,
                    steps,
                }
            }
            crate::runtime_api::ProcessingError::Malformed { reason } => {
                ProcessingError::Malformed {
                    reason,
                }
            }
            crate::runtime_api::ProcessingError::RefusedArgument {
                field,
                reason,
                ..
            } => {
                ProcessingError::RefusedArgument {
                    field,
                    reason,
                }
            }
            crate::runtime_api::ProcessingError::ShellFnFailed { function, reason } => {
                ProcessingError::ShellFnFailed {
                    function,
                    reason,
                }
            }
            crate::runtime_api::ProcessingError::NotOpened { reason, error } => {
                ProcessingError::NotOpened {
                    reason,
                    error,
                }
            }
        }
    }
}
impl From<ProcessingError> for crate::runtime_api::ProcessingError {
    fn from(error: ProcessingError) -> Self {
        match error {
            ProcessingError::ShelfModelProcessingError(inner) => {
                crate::runtime_api::ProcessingError::ShelfModelProcessingError(inner)
            }
            ProcessingError::TallyModelProcessingError(inner) => {
                crate::runtime_api::ProcessingError::TallyModelProcessingError(inner)
            }
            ProcessingError::NotPersisted { error, url } => {
                crate::runtime_api::ProcessingError::NotPersisted {
                    error,
                    url,
                }
            }
            ProcessingError::TraitNotImplemented { trait_name } => {
                crate::runtime_api::ProcessingError::TraitNotImplemented {
                    trait_name,
                }
            }
            ProcessingError::ShutdownError { reason } => {
                crate::runtime_api::ProcessingError::ShutdownError {
                    reason,
                }
            }
            ProcessingError::ModelRecovering { model } => {
                crate::runtime_api::ProcessingError::ModelRecovering {
                    model,
                }
            }
            ProcessingError::StepPanicked { message } => {
                crate::runtime_api::ProcessingError::StepPanicked {
                    message,
                }
            }
            ProcessingError::OutsideJobRun => {
                crate::runtime_api::ProcessingError::OutsideJobRun
            }
            ProcessingError::RunWithoutEnd { job, steps } => {
                crate::runtime_api::ProcessingError::RunWithoutEnd {
                    job,
                    steps,
                }
            }
            ProcessingError::Malformed { reason } => {
                crate::runtime_api::ProcessingError::Malformed {
                    reason,
                }
            }
            ProcessingError::RefusedArgument { field, reason } => {
                crate::runtime_api::ProcessingError::RefusedArgument {
                    refusal: ::amboss_core::flat::ArgumentRefusal::new(reason.clone()),
                    field,
                    reason,
                }
            }
            ProcessingError::ShellFnFailed { function, reason } => {
                crate::runtime_api::ProcessingError::ShellFnFailed {
                    function,
                    reason,
                }
            }
            ProcessingError::NotOpened { reason, error } => {
                crate::runtime_api::ProcessingError::NotOpened {
                    reason,
                    error,
                }
            }
        }
    }
}
