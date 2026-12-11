//! A fixture app whose types cross to the shells in every shape the
//! schema maps – a struct, a newtype, a fieldless enum, an enum with data,
//! an empty enum, options, vectors, sets and maps (keys with an order of
//! their own and without), tuples, bytes, a UUID, a box, a type keeping an
//! invariant, a worded type a view holds (`#[amboss::worded]`,
//! `ShelfNotice`: its phrase, of the catalog in `locales/`), types whose
//! values are never printed (`#[amboss::withheld]`, `domain::shelf_case`) –
//! for the writers and readers the generator writes for it,
//! and what a shell opens it with (`open::Opening`). Its model-free
//! sub-crate `shelf_geometry` holds its shell functions
//! (`#[amboss::shell_fn]`): pure functions a shell calls synchronously,
//! through the generated `api::call_shell_fn`; and its constants
//! (`#[amboss::shell_start]`, `shelf_geometry::constants`), which the open's
//! answer holds (`api::open_answer_to_flat`).
//! `amboss_flat_tests` reads what they write, and writes what they read,
//! with `flatc`'s Rust readers of the schema the generator emits
//! (`api::FLAT_SCHEMA`).

pub mod api;
pub mod cover_store;
pub mod domain;
pub mod open;
pub mod views;
