use flutter_rust_bridge::frb as frb_api;
///types from crate::good_source_file
///these structs are ignored as they are not pub: SomePrivateStructToBeIgnored, SomePrivateStructWithPubField
pub use crate::good_source_file::DomainItem;
pub use crate::good_source_file::MyGoodDomainModel;
pub use crate::good_source_file::MyGoodProcessingError;
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[frb_api(mirror(DomainItem), unignore)]
pub struct DomainItemMirror {
    pub text: String,
}
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[frb_api(mirror(MyGoodDomainModel), unignore)]
pub struct MyGoodDomainModelMirror {
    pub items: HashMap<u64, DomainItem>,
}
#[derive(thiserror::Error, Debug, PartialEq, Serialize, Deserialize)]
#[frb_api(mirror(MyGoodProcessingError), unignore)]
pub enum MyGoodProcessingErrorMirror {
    #[error("The todo at index {0} does not exist!")]
    ItemDoesNotExist(usize),
}
///types from crate::second_model_file
pub use crate::second_model_file::MySecondDomainModel;
pub use crate::second_model_file::SecondItem;
pub use crate::second_model_file::MySecondDomainModelEffect;
pub use crate::second_model_file::MySecondDomainProcessingError;
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[frb_api(mirror(MySecondDomainModel), unignore)]
pub struct MySecondDomainModelMirror {
    pub items: HashMap<u8, SecondItem>,
}
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[frb_api(mirror(SecondItem), unignore)]
pub struct SecondItemMirror {
    pub text: String,
}
#[allow(dead_code)]
#[frb_api(mirror(MySecondDomainModelEffect), unignore)]
pub enum MySecondDomainModelEffectMirror {
    Alert,
}
#[derive(thiserror::Error, Debug, PartialEq, Serialize, Deserialize)]
#[frb_api(mirror(MySecondDomainProcessingError), unignore)]
pub enum MySecondDomainProcessingErrorMirror {
    #[error("The todo at index {0} does not exist!")]
    ItemDoesNotExist(u8),
    #[error("This is a second Error!")]
    SecondError,
}
///types from crate::third_model_file
pub use crate::third_model_file::MyThirdDomainModel;
pub use crate::third_model_file::ThirdDomainItem;
pub use crate::third_model_file::MyThirdDomainProcessingError;
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[frb_api(mirror(MyThirdDomainModel), unignore)]
pub struct MyThirdDomainModelMirror {
    pub items: std::collections::HashMap<i32, ThirdDomainItem>,
}
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[frb_api(mirror(ThirdDomainItem), unignore)]
pub struct ThirdDomainItemMirror {
    pub item: i32,
}
#[derive(thiserror::Error, Debug, PartialEq, Serialize, Deserialize)]
#[frb_api(mirror(MyThirdDomainProcessingError), unignore)]
pub enum MyThirdDomainProcessingErrorMirror {
    #[error("The todo at index {0} does not exist!")]
    ItemDoesNotExist(usize),
    #[error("This is a Third Error!")]
    ThirdError,
}
#[flutter_rust_bridge::frb(external)]
impl crate::good_source_file::MyGoodDomainModel {
    #[flutter_rust_bridge::frb(external, sync)]
    pub fn default() -> Self {}
}
#[flutter_rust_bridge::frb(external)]
impl crate::second_model_file::MySecondDomainModel {
    #[flutter_rust_bridge::frb(external, sync)]
    pub fn default() -> Self {}
}
#[flutter_rust_bridge::frb(external)]
impl crate::third_model_file::MyThirdDomainModel {
    #[flutter_rust_bridge::frb(external, sync)]
    pub fn default() -> Self {}
}
#[derive(Debug, Serialize, Deserialize)]
#[frb_api(unignore)]
pub enum Events {
    MyGoodDomainModelCommand(MyGoodDomainModelCommand),
    MySecondDomainModelCommand(MySecondDomainModelCommand),
    MyThirdDomainModelCommand(MyThirdDomainModelCommand),
}
impl From<MyGoodDomainModelCommand> for Events {
    fn from(inner: MyGoodDomainModelCommand) -> Self {
        Events::MyGoodDomainModelCommand(inner)
    }
}
impl From<MySecondDomainModelCommand> for Events {
    fn from(inner: MySecondDomainModelCommand) -> Self {
        Events::MySecondDomainModelCommand(inner)
    }
}
impl From<MyThirdDomainModelCommand> for Events {
    fn from(inner: MyThirdDomainModelCommand) -> Self {
        Events::MyThirdDomainModelCommand(inner)
    }
}
impl From<Events> for crate::runtime_api::Events {
    fn from(event: Events) -> Self {
        match event {
            Events::MyGoodDomainModelCommand(inner) => {
                crate::good_source_file::MyGoodDomainModelCommand::from(inner).into()
            }
            Events::MySecondDomainModelCommand(inner) => {
                crate::second_model_file::MySecondDomainModelCommand::from(inner).into()
            }
            Events::MyThirdDomainModelCommand(inner) => {
                crate::third_model_file::MyThirdDomainModelCommand::from(inner).into()
            }
        }
    }
}
impl Events {
    #[frb_api(sync)]
    pub fn my_good_domain_model_add_item(field0: String) -> Events {
        Events::MyGoodDomainModelCommand(MyGoodDomainModelCommand::AddItem(field0))
    }
    #[frb_api(sync)]
    pub fn my_good_domain_model_clean_list() -> Events {
        Events::MyGoodDomainModelCommand(MyGoodDomainModelCommand::CleanList)
    }
    #[frb_api(sync)]
    pub fn my_good_domain_model_remove_item(field0: usize) -> Events {
        Events::MyGoodDomainModelCommand(MyGoodDomainModelCommand::RemoveItem(field0))
    }
    #[frb_api(sync)]
    pub fn my_second_domain_model_add_second_item(field0: u8, field1: String) -> Events {
        Events::MySecondDomainModelCommand(
            MySecondDomainModelCommand::AddSecondItem(field0, field1),
        )
    }
    #[frb_api(sync)]
    pub fn my_second_domain_model_clean_list() -> Events {
        Events::MySecondDomainModelCommand(MySecondDomainModelCommand::CleanList)
    }
    #[frb_api(sync)]
    pub fn my_second_domain_model_replace_item(field0: u8, field1: String) -> Events {
        Events::MySecondDomainModelCommand(
            MySecondDomainModelCommand::ReplaceItem(field0, field1),
        )
    }
    #[frb_api(sync)]
    pub fn my_third_domain_model_append_value(field0: i32) -> Events {
        Events::MyThirdDomainModelCommand(MyThirdDomainModelCommand::AppendValue(field0))
    }
    #[frb_api(sync)]
    pub fn my_third_domain_model_event_with_follow_up() -> Events {
        Events::MyThirdDomainModelCommand(MyThirdDomainModelCommand::EventWithFollowUp)
    }
    #[frb_api(sync)]
    pub fn my_third_domain_model_event_with_follow_ups_once_saved() -> Events {
        Events::MyThirdDomainModelCommand(
            MyThirdDomainModelCommand::EventWithFollowUpsOnceSaved,
        )
    }
    #[frb_api(sync)]
    pub fn my_third_domain_model_event_with_merged_follow_ups() -> Events {
        Events::MyThirdDomainModelCommand(
            MyThirdDomainModelCommand::EventWithMergedFollowUps,
        )
    }
    #[frb_api(sync)]
    pub fn my_third_domain_model_reset_values() -> Events {
        Events::MyThirdDomainModelCommand(MyThirdDomainModelCommand::ResetValues)
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[frb_api(unignore)]
pub enum MyGoodDomainModelCommand {
    AddItem(String),
    CleanList,
    RemoveItem(usize),
}
impl From<MyGoodDomainModelCommand>
for crate::good_source_file::MyGoodDomainModelCommand {
    fn from(command: MyGoodDomainModelCommand) -> Self {
        match command {
            MyGoodDomainModelCommand::AddItem(field0) => Self::AddItem(field0),
            MyGoodDomainModelCommand::CleanList => Self::CleanList,
            MyGoodDomainModelCommand::RemoveItem(field0) => Self::RemoveItem(field0),
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[frb_api(unignore)]
pub enum MySecondDomainModelCommand {
    AddSecondItem(u8, String),
    CleanList,
    ReplaceItem(u8, String),
}
impl From<MySecondDomainModelCommand>
for crate::second_model_file::MySecondDomainModelCommand {
    fn from(command: MySecondDomainModelCommand) -> Self {
        match command {
            MySecondDomainModelCommand::AddSecondItem(field0, field1) => {
                Self::AddSecondItem(field0, field1)
            }
            MySecondDomainModelCommand::CleanList => Self::CleanList,
            MySecondDomainModelCommand::ReplaceItem(field0, field1) => {
                Self::ReplaceItem(field0, field1)
            }
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[frb_api(unignore)]
pub enum MyThirdDomainModelCommand {
    AppendValue(i32),
    EventWithFollowUp,
    EventWithFollowUpsOnceSaved,
    EventWithMergedFollowUps,
    ResetValues,
}
impl From<MyThirdDomainModelCommand>
for crate::third_model_file::MyThirdDomainModelCommand {
    fn from(command: MyThirdDomainModelCommand) -> Self {
        match command {
            MyThirdDomainModelCommand::AppendValue(field0) => Self::AppendValue(field0),
            MyThirdDomainModelCommand::EventWithFollowUp => Self::EventWithFollowUp,
            MyThirdDomainModelCommand::EventWithFollowUpsOnceSaved => {
                Self::EventWithFollowUpsOnceSaved
            }
            MyThirdDomainModelCommand::EventWithMergedFollowUps => {
                Self::EventWithMergedFollowUps
            }
            MyThirdDomainModelCommand::ResetValues => Self::ResetValues,
        }
    }
}
pub use crate::good_source_file::MyGoodDomainModelQuery;
#[derive(Debug, Serialize, Deserialize)]
#[frb_api(mirror(crate::good_source_file::MyGoodDomainModelQuery), unignore)]
pub enum MyGoodDomainModelQueryMirror {
    GetAllItems,
    GetItemsAsString,
}
pub use crate::third_model_file::MyThirdDomainModelQuery;
#[derive(Debug, Serialize, Deserialize)]
#[frb_api(mirror(crate::third_model_file::MyThirdDomainModelQuery), unignore)]
pub enum MyThirdDomainModelQueryMirror {
    ConvertItem(ThirdDomainItem),
    IsEmpty,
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
    pub async fn my_good_domain_model__get_all_items(
        &self,
    ) -> Result<MyGoodDomainModel, crate::runtime_api::ProcessingError> {
        let meta = QueryMeta {
            model: stringify!(MyGoodDomainModel),
            query: stringify!(get_all_items),
        };
        <Self as QueryBridge>::process_query(
            self,
            meta,
            |executor| {
                crate::good_source_file::MyGoodDomainModelQuery::get_all_items(executor)
            },
        )
    }
    #[allow(non_snake_case)]
    pub async fn my_good_domain_model__get_items_as_string(
        &self,
    ) -> Result<Vec<String>, crate::runtime_api::ProcessingError> {
        let meta = QueryMeta {
            model: stringify!(MyGoodDomainModel),
            query: stringify!(get_items_as_string),
        };
        <Self as QueryBridge>::process_query(
            self,
            meta,
            |executor| {
                crate::good_source_file::MyGoodDomainModelQuery::get_items_as_string(
                    executor,
                )
            },
        )
    }
    #[allow(non_snake_case)]
    pub async fn my_third_domain_model__convert_item(
        &self,
        item: ThirdDomainItem,
    ) -> Result<i32, crate::runtime_api::ProcessingError> {
        let meta = QueryMeta {
            model: stringify!(MyThirdDomainModel),
            query: stringify!(convert_item),
        };
        <Self as QueryBridge>::process_query(
            self,
            meta,
            |executor| {
                crate::third_model_file::MyThirdDomainModelQuery::convert_item(
                    executor,
                    item,
                )
            },
        )
    }
    #[allow(non_snake_case)]
    pub async fn my_third_domain_model__is_empty(
        &self,
    ) -> Result<bool, crate::runtime_api::ProcessingError> {
        let meta = QueryMeta {
            model: stringify!(MyThirdDomainModel),
            query: stringify!(is_empty),
        };
        <Self as QueryBridge>::process_query(
            self,
            meta,
            |executor| {
                crate::third_model_file::MyThirdDomainModelQuery::is_empty(executor)
            },
        )
    }
}
#[frb_api(
    unignore,
    dart_code = "\n}\n\nclass FrbResult<Ok, Err> {\n  final Ok? ok;\n  final Err? err;\n\n  const FrbResult._({this.ok, this.err});\n\n  const FrbResult.ok(Ok value) : this._(ok: value);\n\n  const FrbResult.err(Err error) : this._(err: error);\n\n  bool get isOk => err == null;\n\n  bool get isErr => err != null;\n\n  Ok unwrap() {\n    final value = ok;\n    if (value != null) {\n      return value;\n    }\n    final error = err;\n    if (error != null) {\n      throw error;\n    }\n    throw StateError('FrbResult contains neither ok nor err');\n  }\n}\n\nclass __FrbResultShimTail {\n  final int field0;\n\n  const __FrbResultShimTail({required this.field0});\n}\n\n\nextension GeneratedQueryBridgeFrbResult on GeneratedQueryBridge {\n  Future<FrbResult<List<String>, ProcessingError>> myGoodDomainModelGetItemsAsStringResult() async {\n    try {\n      return FrbResult.ok(await myGoodDomainModelGetItemsAsString());\n    } on ProcessingError catch (err) {\n      return FrbResult.err(err);\n    }\n  }\n\n  Future<FrbResult<MyGoodDomainModel, ProcessingError>> myGoodDomainModelGetAllItemsResult() async {\n    try {\n      return FrbResult.ok(await myGoodDomainModelGetAllItems());\n    } on ProcessingError catch (err) {\n      return FrbResult.err(err);\n    }\n  }\n\n  Future<FrbResult<bool, ProcessingError>> myThirdDomainModelIsEmptyResult() async {\n    try {\n      return FrbResult.ok(await myThirdDomainModelIsEmpty());\n    } on ProcessingError catch (err) {\n      return FrbResult.err(err);\n    }\n  }\n\n  Future<FrbResult<int, ProcessingError>> myThirdDomainModelConvertItemResult({required ThirdDomainItem item}) async {\n    try {\n      return FrbResult.ok(await myThirdDomainModelConvertItem(item: item));\n    } on ProcessingError catch (err) {\n      return FrbResult.err(err);\n    }\n  }\n}\n\nclass __FrbResultShimSink {\n  final int field0;\n\n  const __FrbResultShimSink({required this.field0});\n"
)]
pub struct FrbResultShim(pub i32);
#[derive(Debug, Serialize, Deserialize)]
#[frb_api(mirror(crate::runtime_api::ProcessingError), unignore)]
pub enum ProcessingError {
    MyGoodProcessingError(MyGoodProcessingError),
    MySecondDomainProcessingError(MySecondDomainProcessingError),
    MyThirdDomainProcessingError(MyThirdDomainProcessingError),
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
            crate::runtime_api::ProcessingError::MyGoodProcessingError(inner) => {
                ProcessingError::MyGoodProcessingError(inner)
            }
            crate::runtime_api::ProcessingError::MySecondDomainProcessingError(inner) => {
                ProcessingError::MySecondDomainProcessingError(inner)
            }
            crate::runtime_api::ProcessingError::MyThirdDomainProcessingError(inner) => {
                ProcessingError::MyThirdDomainProcessingError(inner)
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
            ProcessingError::MyGoodProcessingError(inner) => {
                crate::runtime_api::ProcessingError::MyGoodProcessingError(inner)
            }
            ProcessingError::MySecondDomainProcessingError(inner) => {
                crate::runtime_api::ProcessingError::MySecondDomainProcessingError(inner)
            }
            ProcessingError::MyThirdDomainProcessingError(inner) => {
                crate::runtime_api::ProcessingError::MyThirdDomainProcessingError(inner)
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
