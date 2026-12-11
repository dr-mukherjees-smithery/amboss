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
    pub items: Vec<DomainItem>,
}
#[derive(thiserror::Error, Debug, PartialEq)]
#[frb_api(mirror(MyGoodProcessingError), unignore)]
pub enum MyGoodProcessingErrorMirror {
    #[error("The todo at index {0} does not exist!")]
    ItemDoesNotExist(usize),
}
///types from crate::second_model_file
pub use crate::second_model_file::MySecondDomainModel;
pub use crate::second_model_file::MySecondDomainModelEffect;
pub use crate::second_model_file::MySecondDomainProcessingError;
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[frb_api(mirror(MySecondDomainModel), unignore)]
pub struct MySecondDomainModelMirror {
    pub items: HashMap<u8, String>,
}
#[allow(dead_code)]
#[frb_api(mirror(MySecondDomainModelEffect), unignore)]
pub enum MySecondDomainModelEffectMirror {
    Alert,
}
#[derive(thiserror::Error, Debug, PartialEq)]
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
    pub items: Vec<ThirdDomainItem>,
}
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[frb_api(mirror(ThirdDomainItem), unignore)]
pub struct ThirdDomainItemMirror {
    pub item: i32,
}
#[derive(thiserror::Error, Debug, PartialEq)]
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
#[frb_api(mirror(crate::runtime_api::Events), unignore)]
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
            Events::MyGoodDomainModelCommand(inner) => inner.into(),
            Events::MySecondDomainModelCommand(inner) => inner.into(),
            Events::MyThirdDomainModelCommand(inner) => inner.into(),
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
    pub fn my_third_domain_model_reset_values() -> Events {
        Events::MyThirdDomainModelCommand(MyThirdDomainModelCommand::ResetValues)
    }
}
pub use crate::good_source_file::MyGoodDomainModelCommand;
#[derive(Debug, Serialize, Deserialize)]
#[frb_api(mirror(MyGoodDomainModelCommand), unignore)]
pub enum MyGoodDomainModelCommandMirror {
    AddItem(String),
    CleanList,
    RemoveItem(usize),
}
pub use crate::second_model_file::MySecondDomainModelCommand;
#[derive(Debug, Serialize, Deserialize)]
#[frb_api(mirror(MySecondDomainModelCommand), unignore)]
pub enum MySecondDomainModelCommandMirror {
    AddSecondItem(u8, String),
    CleanList,
    ReplaceItem(u8, String),
}
pub use crate::third_model_file::MyThirdDomainModelCommand;
#[derive(Debug, Serialize, Deserialize)]
#[frb_api(mirror(MyThirdDomainModelCommand), unignore)]
pub enum MyThirdDomainModelCommandMirror {
    AppendValue(i32),
    EventWithFollowUp,
    ResetValues,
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
    fn with_executor<R>(&self, f: impl FnOnce(&Self::Runtime) -> R) -> R;
    fn on_query(&self, _meta: QueryMeta) {}
}
pub struct GeneratedQueryRuntime {
    state: crate::runtime_api::AppState,
}
impl GeneratedQueryRuntime {
    pub fn new(state: crate::runtime_api::AppState) -> Self {
        Self { state }
    }
}
impl crate::runtime_api::ProcessQueryRuntime for GeneratedQueryRuntime {
    fn app_state(&self) -> &crate::runtime_api::AppState {
        &self.state
    }
}
#[derive(Clone)]
pub struct GeneratedQueryBridge {
    inner: std::sync::Arc<std::sync::RwLock<GeneratedQueryRuntime>>,
}
impl GeneratedQueryBridge {
    pub fn new(state: crate::runtime_api::AppState) -> Self {
        Self::from_runtime(GeneratedQueryRuntime::new(state))
    }
    pub fn from_runtime(runtime: GeneratedQueryRuntime) -> Self {
        Self {
            inner: std::sync::Arc::new(std::sync::RwLock::new(runtime)),
        }
    }
    pub fn from_shared(
        runtime: std::sync::Arc<std::sync::RwLock<GeneratedQueryRuntime>>,
    ) -> Self {
        Self { inner: runtime }
    }
}
impl QueryBridge for GeneratedQueryBridge {
    type Runtime = GeneratedQueryRuntime;
    fn with_executor<R>(&self, f: impl FnOnce(&Self::Runtime) -> R) -> R {
        let guard = self
            .inner
            .read()
            .expect("query bridge runtime lock should not be poisoned");
        f(&*guard)
    }
}
impl GeneratedQueryBridge {
    #[allow(non_snake_case)]
    #[frb_api(sync)]
    pub fn my_good_domain_model__get_all_items(
        &self,
    ) -> Result<MyGoodDomainModel, crate::runtime_api::ProcessingError> {
        <Self as QueryBridge>::on_query(
            self,
            QueryMeta {
                model: stringify!(MyGoodDomainModel),
                query: stringify!(get_all_items),
            },
        );
        <Self as QueryBridge>::with_executor(
            self,
            |executor| {
                crate::good_source_file::MyGoodDomainModelQuery::get_all_items(executor)
            },
        )
    }
    #[allow(non_snake_case)]
    #[frb_api(sync)]
    pub fn my_good_domain_model__get_items_as_string(
        &self,
    ) -> Result<Vec<String>, crate::runtime_api::ProcessingError> {
        <Self as QueryBridge>::on_query(
            self,
            QueryMeta {
                model: stringify!(MyGoodDomainModel),
                query: stringify!(get_items_as_string),
            },
        );
        <Self as QueryBridge>::with_executor(
            self,
            |executor| {
                crate::good_source_file::MyGoodDomainModelQuery::get_items_as_string(
                    executor,
                )
            },
        )
    }
    #[allow(non_snake_case)]
    #[frb_api(sync)]
    pub fn my_third_domain_model__convert_item(
        &self,
        item: ThirdDomainItem,
    ) -> Result<i32, crate::runtime_api::ProcessingError> {
        <Self as QueryBridge>::on_query(
            self,
            QueryMeta {
                model: stringify!(MyThirdDomainModel),
                query: stringify!(convert_item),
            },
        );
        <Self as QueryBridge>::with_executor(
            self,
            |executor| {
                crate::third_model_file::MyThirdDomainModelQuery::convert_item(
                    executor,
                    item,
                )
            },
        )
    }
    #[allow(non_snake_case)]
    #[frb_api(sync)]
    pub fn my_third_domain_model__is_empty(
        &self,
    ) -> Result<bool, crate::runtime_api::ProcessingError> {
        <Self as QueryBridge>::on_query(
            self,
            QueryMeta {
                model: stringify!(MyThirdDomainModel),
                query: stringify!(is_empty),
            },
        );
        <Self as QueryBridge>::with_executor(
            self,
            |executor| {
                crate::third_model_file::MyThirdDomainModelQuery::is_empty(executor)
            },
        )
    }
}
#[frb_api(
    unignore,
    dart_code = "\n}\n\nclass FrbResult<Ok, Err> {\n  final Ok? ok;\n  final Err? err;\n\n  const FrbResult._({this.ok, this.err});\n\n  const FrbResult.ok(Ok value) : this._(ok: value);\n\n  const FrbResult.err(Err error) : this._(err: error);\n\n  bool get isOk => err == null;\n\n  bool get isErr => err != null;\n\n  Ok unwrap() {\n    final value = ok;\n    if (value != null) {\n      return value;\n    }\n    final error = err;\n    if (error != null) {\n      throw error;\n    }\n    throw StateError('FrbResult contains neither ok nor err');\n  }\n}\n\nclass __FrbResultShimTail {\n  final int field0;\n\n  const __FrbResultShimTail({required this.field0});\n}\n\n\nextension FlutterRuntimeQueriesFrbResult on FlutterRuntimeQueries {\n  FrbResult<List<String>, ProcessingError> myGoodDomainModelGetItemsAsStringResult() {\n    try {\n      return FrbResult.ok(myGoodDomainModelGetItemsAsString());\n    } on ProcessingError catch (err) {\n      return FrbResult.err(err);\n    }\n  }\n\n  FrbResult<MyGoodDomainModel, ProcessingError> myGoodDomainModelGetAllItemsResult() {\n    try {\n      return FrbResult.ok(myGoodDomainModelGetAllItems());\n    } on ProcessingError catch (err) {\n      return FrbResult.err(err);\n    }\n  }\n\n  FrbResult<bool, ProcessingError> myThirdDomainModelIsEmptyResult() {\n    try {\n      return FrbResult.ok(myThirdDomainModelIsEmpty());\n    } on ProcessingError catch (err) {\n      return FrbResult.err(err);\n    }\n  }\n\n  FrbResult<int, ProcessingError> myThirdDomainModelConvertItemResult({required ThirdDomainItem item}) {\n    try {\n      return FrbResult.ok(myThirdDomainModelConvertItem(item: item));\n    } on ProcessingError catch (err) {\n      return FrbResult.err(err);\n    }\n  }\n}\n\nclass __FrbResultShimSink {\n  final int field0;\n\n  const __FrbResultShimSink({required this.field0});\n"
)]
pub struct FrbResultShim(pub i32);
