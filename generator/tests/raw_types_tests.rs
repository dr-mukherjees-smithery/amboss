//! An app that spells names raw that need not be (`r#Loan`), and names calls
//! and parameters as Rust's keywords (`r#move`): what is generated of it names
//! them without the `r#`.

pub mod raw_effects_file;
pub mod raw_shelf_file;

pub mod domain {
    pub use super::raw_shelf_file as shelf_model;
}

use amboss_core::CoreOutcome;
use amboss_generator::generate_core_api;
use serde::*;

#[generate_core_api(
    scan: ["tests/raw_shelf_file"],
    effects: ["tests/raw_effects_file/mod.rs"],
)]
#[derive(Debug, Serialize, Deserialize)]
pub enum RawAppApi {}

#[derive(Default)]
struct MockPress;

impl PressEffects for MockPress {
    fn r#try(&mut self, r#type: String) -> Result<bool, raw_effects_file::PressEffectsError> {
        Ok(r#type == "proof")
    }

    fn r#use(&mut self) -> bool {
        true
    }
}

// Scenario: the types, the variants, the model and the error of an app are
// spelled raw where they are defined, or where they are named, or both. The
// schema of the shells names each without the prefix, and so do the tables
// its state is stored in.
#[test]
fn a_raw_spelled_type_is_named_without_its_prefix() {
    let schema = FLAT_SCHEMA;
    for line in [
        "table Loan {",
        "  state: LoanState;",
        "enum LoanState : ubyte { Open, Due }",
        "struct Spot {",
        "table Receipt_Stamped {",
        "table ShelfModelCommand_Lend {",
    ] {
        assert!(
            schema.contains(line),
            "the schema lacks `{line}`:\n{schema}"
        );
    }
    assert!(!schema.contains("r#"), "{schema}");
    assert!(!runtime_api::declared_schema().contains("r#"));
}

// Scenario: a command of that app stores a loan. The state saved and loaded
// again is the same, and a withheld type prints its name without the prefix.
#[test]
fn a_raw_spelled_apps_state_is_stored_and_loaded() {
    let mut model = ShelfModel::default();
    let loan = Loan {
        title: "Poems".to_string(),
        state: LoanState::Due,
    };
    let receipt = Receipt::Stamped {
        spot: Spot { x: 1.0, y: 2.0 },
        seal: Seal(vec![7]),
    };
    model
        .lend(3, loan.clone(), receipt.clone())
        .expect("the loan is stored");
    let mut connection = rusqlite::Connection::open_in_memory().expect("an in-memory store");
    connection
        .execute_batch(&runtime_api::declared_schema())
        .expect("the declared schema");
    let tx = connection.transaction().expect("a transaction");

    model.sql_save(&tx).expect("saved");
    let loaded = ShelfModel::sql_load(&tx).expect("loaded");

    assert_eq!(loaded.lent, [(3, loan)].into());
    assert_eq!(
        format!("{receipt:?}"),
        "Stamped { spot: Spot { x: 1.0, y: 2.0 }, seal: Seal(withheld) }"
    );
    assert_eq!(Name("Ada".to_string()).0, "Ada");
}

// Scenario: a command, an internal one, a query and a view of that app are
// named as Rust's keywords, and so are parameters of theirs and a field one
// borrows; a query is spelled raw that need not be. Each is called, the schema
// names each without the prefix, and the borrowed field's change is told.
#[test]
fn a_call_named_as_a_keyword_is_called() {
    let schema = FLAT_SCHEMA;
    for line in [
        "table ShelfModelCommand_Move {\n  type: int;\n  to: int;\n}",
        "table ShelfModelQuery_Match {\n  in: int;\n}",
        "table ShelfModelQuery_Count {\n  from: int;\n}",
        "table ViewArgs_While {\n  where: int;\n}",
    ] {
        assert!(
            schema.contains(line),
            "the schema lacks `{line}`:\n{schema}"
        );
    }
    assert!(!schema.contains("Yield"), "{schema}");

    let state = AppState::new();
    let capabilities = AppCapabilitiesImpl::new(MockPress);
    let loan = Loan {
        title: "Poems".to_string(),
        state: LoanState::Open,
    };
    for command in [
        ShelfModelCommand::Lend(3, loan.clone(), Receipt::None),
        ShelfModelCommand::Move(3, 4),
    ] {
        command
            .process(&state, &capabilities)
            .expect("the command runs");
    }
    assert_eq!(
        ShelfModelCommand::Yield(4)
            .process(&state, &capabilities)
            .expect("the command runs")
            .take_updated_models(),
        [
            UpdatedModelsFlag::ShelfModelLent,
            UpdatedModelsFlag::ShelfModelIn
        ]
    );
    assert!(
        ShelfModelCommand::Move(3, 4)
            .process(&state, &capabilities)
            .is_err()
    );
    let asked = |query: ShelfModelQuery| query.process(&state, &capabilities);
    assert!(
        asked(ShelfModelQuery::Match(4))
            .and_then(QueryOutcome::expect_shelf_model_match)
            .expect("the query is answered")
    );
    assert_eq!(
        asked(ShelfModelQuery::Count(4))
            .and_then(QueryOutcome::expect_shelf_model_count)
            .expect("the query is answered"),
        1
    );
    assert_eq!(
        ViewsQuery::While(4)
            .process(&state, &capabilities)
            .and_then(QueryOutcome::expect_views_while)
            .expect("the view is pulled"),
        [Loan {
            state: LoanState::Due,
            ..loan
        }]
    );
}

// Scenario: a capability's method and its parameter are named as keywords. A
// plan triggers it by its name, and the dispatch calls it.
#[test]
fn a_capabilitys_method_named_as_a_keyword_is_triggered() {
    let capabilities = std::sync::Arc::new(AppCapabilitiesImpl::new(MockPress));
    let mut outcome = EventOutcome::plan()
        .trigger_action__press_effects__try("proof".to_string())
        .on_result(|tried| match tried {
            amboss_core::ActionEnd::Returned(Ok(true)) => {
                vec![Events::from(ShelfModelCommand::Yield(1))]
            }
            _ => Vec::new(),
        })
        .no_further_follow_ups();

    let follow_ups = futures::executor::block_on(
        outcome.run_calls(&capabilities, &amboss_core::ActionsInFlight::default()),
    )
    .expect("the method is called");
    assert_eq!(follow_ups.len(), 1);
}
