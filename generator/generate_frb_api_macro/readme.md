# generate_frb_api_macro

A proc-macro that builds flutter_rust_bridge (FRB) bindings for our CQRS-style domain models plus the runtime bridge helpers used by `shell_flutter`.

## How it works

- Parses the Rust types you point it at (structs/enums) and mirrors them for FRB.
- Generates the shell's commands – per model the bridge's own enum under the core's name (`TodoListModelCommand`), the
  commands a shell may emit only (no `#[internal]` one), converted into the core's by `From`, and `Events` over them –,
  query mirrors and a `QueryBridge` implementation so runtime queries can cross the bridge. The commands are no mirror:
  FRB checks a mirror against the real enum exhaustively, and the core's holds the internal commands too.
- Emits extra Dart helpers (e.g. `tryNew()` wrappers and `FrbResult` helpers) via the `dart_code` hook FRB exposes. Because FRB cannot synthesize a reusable generic Result on its own, the macro still emits a tiny Rust marker (`FrbResultShim`) to hang that injected Dart on.

## Usage

In your Rust crate:

```rust
#[generate_frb_api(
    cqrs_module: app_wiring::api::shell_api::cqrs,
    types: [
        "app_core/src/domain/todo_model.rs" : app_wiring::api::shell_api::domain::todo_model,
        "app_core/src/domain/todo_lists_model.rs" : app_wiring::api::shell_api::domain::todo_lists_model,
        "app_core/src/domain/todo_item.rs" : app_wiring::api::shell_api::domain::todo_item,
    ],
)]
pub struct FlutterRuntime {
    // runtime state and helpers
}
```

- `types`: required list of files (as strings) or module paths to parse. You can optionally override the module path with `: module::path` after the file string.
- `cqrs_module`: optional module path to the CQRS API (used to locate commands/queries). If omitted, defaults to `crate::runtime_api`.
- `processing_error`: optional path to the `ProcessingError` enum emitted by `generate_core_api!`. If omitted, the macro mirrors the type exposed by `runtime_api`.

The generated query helpers still depend on a `QueryBridge` trait and a `QueryMeta` struct; every helper invokes
`QueryBridge::process_query(self, meta, |executor| ...)`, so you can implement `process_query` (and `on_query`) on your runtime
to run instrumentation before the CQRS query runs.

## Outputs

- FRB mirror types for every parsed struct/enum.
- The shell's command enums and `Events` (the bridge's own, `From` into the core's), query mirrors and `QueryBridge`
  shims so FRB can call back into Rust.
- Dart helper code injected through FRB’s `dart_code` facility:
  - `FrbResult` generic, `*Result()` convenience methods wrapping `ProcessingError`.
  - `tryNew` helpers for validated newtypes.
  - Small sink/tail helpers for stream plumbing.

## Development

- Run tests: `cargo test -p generate_frb_api_macro`.
- The expected FRB fixture files under `tests/expected_frb/` mirror the generated output; update them when changing codegen shape.
