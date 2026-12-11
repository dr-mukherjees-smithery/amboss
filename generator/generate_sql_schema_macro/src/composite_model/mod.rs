//! Composite model shape: a domain model struct whose fields are
//! persisted across **multiple tables** (one per field), unified under a
//! single generated `impl`.
//!
//! The shape is fully defined by structure — there's no hardcoded
//! dependency on any specific model name. The tests at the end of this
//! file hold a model of the shape.
//!
//! Persisted fields — the two marked `#[persist]`, in declaration order:
//!   0. Newtype wrapping `HashMap<K, enum V>` with composite PK and
//!      nested payload flattening → [`main_table`] sub-shape.
//!   1. Singleton unit-only-enum → [`singleton_field`] sub-shape.
//!
//! Every unmarked field, wherever it sits, is **ephemeral** — skipped on
//! save and reconstructed via `Default::default()` on load (use case:
//! in-memory error caches that re-emerge on next failure).
//!
//! Generated output is wrapped in `const _: () = { … };` so the local
//! glob imports (variant payload types, newtypes) don't pollute the
//! crate namespace. Associated items on the impl remain globally
//! visible because impls are global regardless of where syntactically
//! declared.

mod main_table;
mod singleton_field;

use proc_macro2::{Span, TokenStream};
use quote::quote;
use syn::Ident;

use super::TypeRegistry;
use super::walker::{build_model, named_fields, split_persisted};

/// Entry point called by the shape dispatcher.
pub(super) fn emit_for_composite_model(
    model_ident: &str,
    reg: &TypeRegistry,
) -> Option<TokenStream> {
    let shape = CompositeModelShape::classify(model_ident, reg)?;
    Some(shape.emit_impl_block(reg))
}

struct CompositeModelShape {
    model_ident: Ident,
    main: main_table::MainTable,
    singleton: singleton_field::Singleton,
    /// Fields without `#[persist]` — populated with `Default::default()`
    /// on load (ephemeral state, not persisted).
    skipped_fields: Vec<Ident>,
}

impl CompositeModelShape {
    fn classify(model_ident: &str, reg: &TypeRegistry) -> Option<Self> {
        let s = reg.get_struct(model_ident)?;
        let named = named_fields(s)?;

        let (persisted, skipped_fields) = split_persisted(named)?;
        let [f_main, f_singleton] = persisted.as_slice() else {
            return None;
        };

        let main = main_table::MainTable::classify(f_main, reg)?;
        let singleton = singleton_field::Singleton::classify(f_singleton, reg)?;

        Some(Self {
            model_ident: Ident::new(model_ident, Span::call_site()),
            main,
            singleton,
            skipped_fields,
        })
    }

    fn emit_impl_block(&self, reg: &TypeRegistry) -> TokenStream {
        let model = &self.model_ident;
        let schema = format!("{}\n\n{}", self.main.ddl(), self.singleton.ddl());
        let save = self.emit_sql_save(reg);
        let load = self.emit_sql_load(reg);
        // Wrap in an anonymous const so we can pull in persistence-only
        // imports (variant payload types, newtypes, external enums) via
        // local globs without polluting the crate's top-level namespace.
        // The associated items on the impl remain visible outside.
        //
        // One glob per module whose types the models reach — so the set
        // adapts automatically when a model's fields change.
        let use_globs: Vec<TokenStream> = reg
            .import_paths()
            .iter()
            .map(|path| {
                quote! {
                    #[allow(unused_imports)]
                    use #path::*;
                }
            })
            .collect();

        quote! {
            const _: () = {
                #(#use_globs)*

                impl #model {
                    pub const SQL_SCHEMA: &'static str = #schema;

                    #save

                    #load
                }
            };
        }
    }

    fn emit_sql_save(&self, reg: &TypeRegistry) -> TokenStream {
        let main = self.main.emit_save(reg);
        let perm = self.singleton.emit_save();
        quote! {
            /// Persist this model's state into SQL inside the given
            /// transaction. Snapshot semantics: clears each table then
            /// rewrites. Skipped fields are ephemeral and not persisted.
            pub fn sql_save(&self, tx: &::rusqlite::Transaction<'_>) -> ::rusqlite::Result<()> {
                #main
                #perm
                ::std::result::Result::Ok(())
            }
        }
    }

    fn emit_sql_load(&self, reg: &TypeRegistry) -> TokenStream {
        let model = &self.model_ident;
        let load_main = self.main.emit_load(reg);
        let load_perm = self.singleton.emit_load();
        let main_model_field = &self.main.model_field;
        let perm_model_field = &self.singleton.model_field;
        let loaded = build_model(
            model,
            &[
                (main_model_field.clone(), quote!(#main_model_field)),
                (perm_model_field.clone(), quote!(#perm_model_field)),
            ],
            &self.skipped_fields,
        );

        quote! {
            /// Load this model from SQL inside the given transaction.
            pub fn sql_load(tx: &::rusqlite::Transaction<'_>) -> ::rusqlite::Result<Self> {
                let #main_model_field = { #load_main };
                let #perm_model_field = { #load_perm };
                ::std::result::Result::Ok(#loaded)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use parse_rust_file_macro::parsing::read_rust_files::{ParsedFile, SourceCodeString};
    use quote::format_ident;
    use syn::Path as SynPath;

    fn file(src: &str) -> ParsedFile {
        ParsedFile {
            base_path: SynPath::from(format_ident!("egal")),
            source_code: SourceCodeString(src.to_string()),
        }
    }

    fn todo_files() -> Vec<ParsedFile> {
        vec![file(
            r#"
            use std::collections::HashMap;
            pub struct PlainTodoModel {
                #[persist]
                pub items: ItemStore,
                #[persist]
                pub folder_permission_status: Permission,
            }
            pub struct TodoModel {
                #[persist]
                pub items: ItemStore,
                pub probed: Option<String>,
                #[persist]
                pub folder_permission_status: Permission,
                pub scheduled: bool,
            }
            pub struct ItemStore { pub store: HashMap<ItemKey, Item> }
            pub struct ItemKey { pub list: u64, pub serial: u64 }
            pub enum Item { Gone, Kept(KeptItem) }
            pub struct KeptItem { pub name: String }
            pub enum Permission { Granted, Denied }
            "#,
        )]
    }

    fn schema(shape: &CompositeModelShape) -> String {
        format!("{}\n\n{}", shape.main.ddl(), shape.singleton.ddl())
    }

    // Scenario: a composite model interleaves session state with its two
    // persisted fields — one unmarked field BETWEEN them, one after. The
    // marked fields keep their roles (main table, singleton) by
    // declaration order; the schema is the two-field model's and load
    // defaults both unmarked fields.
    #[test]
    fn unmarked_fields_are_ephemeral_wherever_they_sit() {
        let files = todo_files();
        let reg = TypeRegistry::build(files.iter()).unwrap();
        let plain = CompositeModelShape::classify("PlainTodoModel", &reg).expect("classifies");
        let shape = CompositeModelShape::classify("TodoModel", &reg).expect("still classifies");
        assert_eq!(schema(&shape), schema(&plain));
        assert_eq!(
            shape.skipped_fields,
            vec![format_ident!("probed"), format_ident!("scheduled")]
        );
        let load = shape.emit_impl_block(&reg).to_string().replace(' ', "");
        assert!(load.contains("*__fields.probed=::std::default::Default::default();"));
        assert!(load.contains("*__fields.scheduled=::std::default::Default::default();"));
    }

    // Scenario: the key of a composite model's store is made of two
    // newtypes, bytes and text, whose names say nothing about what they
    // hold. Each key column takes the SQL type of the value inside – the
    // one the save and load code binds –, never one read off the type's
    // name.
    #[test]
    fn a_key_column_takes_the_sql_type_of_the_value_it_holds() {
        let files = [file(
            r#"
            use std::collections::HashMap;
            pub struct ShelfModel {
                #[persist]
                pub items: ItemStore,
                #[persist]
                pub folder_permission_status: Permission,
            }
            pub struct ItemStore { pub store: HashMap<ItemRef, Item> }
            pub struct ItemRef { pub origin: Origin, pub slot: SlotKey }
            pub struct Origin { pub bytes: [u8; 33] }
            pub struct SlotKey { pub label: String }
            pub enum Item { Gone, Kept(KeptItem) }
            pub struct KeptItem { pub name: String }
            pub enum Permission { Granted, Denied }
            "#,
        )];
        let reg = TypeRegistry::build(files.iter()).unwrap();
        let shape = CompositeModelShape::classify("ShelfModel", &reg).expect("classifies");
        let ddl = shape.main.ddl();
        assert!(
            ddl.contains("origin       BLOB    NOT NULL"),
            "bytes:\n{ddl}"
        );
        assert!(
            ddl.contains("slot         TEXT    NOT NULL"),
            "text:\n{ddl}"
        );
    }

    // Scenario: a composite model's items keep their thumbnails in files –
    // one in a variant's struct, one in another variant's nested struct.
    // Each is a TEXT column naming the file, NULL when absent or when the
    // row's variant has none; the save writes its key, the load reads it
    // back as a value waiting for its file.
    #[test]
    fn a_value_kept_in_a_file_is_a_nullable_text_column() {
        let files = [file(
            r#"
            use std::collections::HashMap;
            pub struct GalleryModel {
                #[persist]
                pub items: ItemStore,
                #[persist]
                pub folder_permission_status: Permission,
            }
            pub struct ItemStore { pub store: HashMap<ItemKey, Item> }
            pub struct ItemKey { pub serial: u64 }
            pub enum Item { Asked, Remote(RemoteItem), Gone(GoneItem) }
            pub struct RemoteItem { pub name: String, pub thumbnail: FileBytes }
            pub struct GoneItem { pub at_ms: i64, pub common: Common }
            pub struct Common { pub last_thumbnail: FileBytes, pub name: String }
            pub enum Permission { Granted, Denied }
            "#,
        )];
        let reg = TypeRegistry::build(files.iter()).unwrap();
        let shape = CompositeModelShape::classify("GalleryModel", &reg).expect("classifies");
        let ddl = shape.main.ddl();
        let columns: Vec<&str> = ddl
            .lines()
            .filter(|line| line.contains("thumbnail"))
            .map(str::trim)
            .collect();
        assert_eq!(columns.len(), 2, "{ddl}");
        assert!(
            columns
                .iter()
                .all(|column| column.contains("TEXT") && !column.contains("NOT NULL")),
            "{columns:?}"
        );
        let emitted = shape.emit_impl_block(&reg).to_string().replace(' ', "");
        assert!(emitted.contains(".amboss_column()"), "{emitted}");
        assert!(
            emitted.contains("::amboss_core::FileBytes::amboss_from_column("),
            "{emitted}"
        );
    }
}
