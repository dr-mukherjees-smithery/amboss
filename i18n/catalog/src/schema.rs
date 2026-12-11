//! The phrases' part of the app's schema: what a phrase is as FlatBuffers,
//! for the shells' readers and their typed layers (`amboss_schema`).
//!
//! The union `TextPhrase` holds a table per phrase, `TextPhrase_<Variant>`
//! in the English file's order, its values its fields in the order English
//! names them – a number `long`, a text `string`; a phrase without values
//! an empty table. `PhraseMessage { phrase: TextPhrase }` roots a phrase on
//! its own. That is the mapping `amboss_schema` gives the generated
//! `Phrase` – a data enum is a union of a table per variant – under the
//! name `TextPhrase`, which no type of an app's domain takes (the recovery
//! phrase of Amboss's crypto contract is `Phrase`). One exception: a
//! catalog none of whose texts has a value is a union too, not an enum, so
//! the first value a text gets changes no shell's type.
//!
//! The Rust writer of the generated `Phrase` (`rust_tables`) writes the
//! same slots ([`voffset`]).

use std::collections::BTreeSet;

use amboss_schema::{
    CrossingType, Field, FlatType, Mapped, Origin, Scalar, Schema, SchemaError, Shape, Text,
    UnionMember, Width, emit_fbs,
};

use crate::catalog::{ArgumentKind, Catalog, Message};
use crate::rust_tables::variant;

/// The union a phrase is in the schema – the one a worded type
/// (`#[amboss::worded]`) crosses as, so `amboss_schema` names it.
pub use amboss_schema::PHRASE_UNION;
/// The table a phrase on its own is rooted in.
pub const PHRASE_MESSAGE: &str = "PhraseMessage";
/// The most texts a catalog may hold as FlatBuffers: a union's type tag is
/// a `ubyte`, 0 meaning none.
pub const MOST_PHRASES: usize = 255;

/// The voffset of the value at `slot` of a phrase's table – one slot per
/// value, as `amboss_schema` counts them (`4 + 2·slot`).
pub(crate) fn voffset(slot: usize) -> usize {
    4 + 2 * slot
}

impl Catalog {
    /// The phrases' part of the app's schema: the union `TextPhrase`, its
    /// tables and `PhraseMessage`; nothing for a catalog without texts.
    ///
    /// # Errors
    /// When the catalog holds more than [`MOST_PHRASES`] texts, or a name
    /// is no Rust identifier (the generated `Phrase` would not compile
    /// either).
    pub fn schema_part(&self) -> Result<Schema, SchemaError> {
        let messages = self.messages();
        if messages.is_empty() {
            return Ok(Schema {
                types: Vec::new(),
                views: Vec::new(),
                shell_fns: Vec::new(),
                withheld: BTreeSet::new(),
            });
        }
        if messages.len() > MOST_PHRASES {
            return Err(SchemaError::of(format!(
                "the catalog holds {} texts; a phrase crosses to the shells as a union of \
                 at most {MOST_PHRASES}",
                messages.len()
            )));
        }
        let union = ident(PHRASE_UNION)?;
        let mut types = Vec::new();
        let mut members = Vec::new();
        for message in messages {
            let variant = ident(&variant(message))?;
            let table = format!("{PHRASE_UNION}_{variant}");
            types.push(CrossingType {
                name: table.clone(),
                origin: Origin::Variant {
                    owner: union.clone(),
                    variant: variant.clone(),
                },
                shape: Shape::Table(fields(message)?),
            });
            members.push(UnionMember { variant, table });
        }
        types.push(CrossingType {
            name: PHRASE_UNION.to_string(),
            origin: Origin::Generated {
                ident: union.clone(),
            },
            shape: Shape::Union(members),
        });
        types.push(CrossingType {
            name: PHRASE_MESSAGE.to_string(),
            origin: Origin::Generated {
                ident: ident(PHRASE_MESSAGE)?,
            },
            shape: Shape::Table(vec![Field {
                name: "phrase".to_string(),
                member: Some(syn::Member::Named(ident("phrase")?)),
                mapped: Mapped::Union { ident: union },
                flat: FlatType::Union(PHRASE_UNION.to_string()),
                slot: 0,
            }]),
        });
        // In the schema's own order: by name.
        types.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(Schema {
            types,
            views: Vec::new(),
            shell_fns: Vec::new(),
            withheld: BTreeSet::new(),
        })
    }

    /// The phrases' part as a `.fbs` of its own, in the namespace of the
    /// app's schema.
    ///
    /// # Errors
    /// As [`Catalog::schema_part`].
    pub fn schema_part_fbs(&self) -> Result<String, SchemaError> {
        Ok(emit_fbs(&self.schema_part()?.types))
    }
}

/// A phrase's table: a field per value, at a slot each.
fn fields(message: &Message) -> Result<Vec<Field>, SchemaError> {
    message
        .arguments()
        .iter()
        .enumerate()
        .map(|(slot, argument)| {
            let (mapped, flat) = match argument.kind {
                ArgumentKind::Number => (
                    Mapped::Scalar {
                        scalar: Scalar::I64,
                        width: Width::Exact,
                    },
                    FlatType::Scalar(Scalar::I64),
                ),
                ArgumentKind::Text => (Mapped::Text(Text::String), FlatType::String),
            };
            Ok(Field {
                name: argument.name.clone(),
                member: Some(syn::Member::Named(ident(&argument.name)?)),
                mapped,
                flat,
                slot: u16::try_from(slot).map_err(|_| {
                    SchemaError::of(format!("`{}` has too many values", message.id()))
                })?,
            })
        })
        .collect()
}

fn ident(name: &str) -> Result<syn::Ident, SchemaError> {
    syn::parse_str(name).map_err(|_| SchemaError::of(format!("`{name}` is no Rust identifier")))
}

#[cfg(test)]
mod tests {
    use amboss_schema::{Roots, Schema, Shape, TypeRegistry, emit_fbs, reachable};
    use pretty_assertions::assert_eq;

    use super::voffset;
    use crate::Catalog;
    use crate::test_catalog::three_messages;

    /// The generated `Phrase` of a catalog under its schema name, and the
    /// message rooting it, as Rust the schema maps.
    fn mapped_by_the_schema(catalog: &Catalog) -> Schema {
        let tables = catalog.rust_tables();
        let start = tables
            .find("pub enum Phrase {")
            .expect("the tables declare Phrase");
        let end = start + tables[start..].find("\n}\n").expect("Phrase ends") + 3;
        let phrase = tables[start..end].replace("pub enum Phrase {", "pub enum TextPhrase {");
        let generated: Vec<syn::Item> = vec![
            syn::parse_str(&phrase).expect("the generated Phrase parses"),
            syn::parse_quote!(
                pub struct PhraseMessage {
                    pub phrase: TextPhrase,
                }
            ),
        ];
        let registry = TypeRegistry::build([]).expect("an empty registry");
        let roots = Roots {
            types: vec![syn::parse_quote!(PhraseMessage)],
            ..Roots::default()
        };
        reachable(&registry, &generated, &roots).expect("the phrases map")
    }

    // Scenario: the three messages' part – a union of a table per phrase,
    // a value per field in the English order (a number `long`, a text
    // `string`, required), the unit phrase an empty table, the root message
    // holding the union.
    #[test]
    fn the_part_is_a_union_of_a_table_per_phrase() {
        assert_eq!(
            three_messages().schema_part_fbs().unwrap(),
            "// Generated by Amboss from the app's Rust types: do not edit.

namespace amboss;

union TextPhrase { TextPhrase_Cancel, TextPhrase_TaskOn, TextPhrase_TasksCount }

table PhraseMessage {
  phrase: TextPhrase;
}

table TextPhrase_Cancel {}

table TextPhrase_TaskOn {
  title: string (required);
  day: long;
}

table TextPhrase_TasksCount {
  count: long;
}
"
        );
    }

    // Scenario: the generated `Phrase`, renamed `TextPhrase`, mapped by
    // `amboss_schema` as an app's data enum is mapped: the same types, field
    // for field and slot for slot, as the catalog's part.
    #[test]
    fn the_part_is_the_schemas_mapping_of_the_generated_phrase() {
        let catalog = three_messages();
        assert_eq!(
            catalog.schema_part().unwrap().types,
            mapped_by_the_schema(&catalog).types
        );
    }

    // Scenario: a catalog none of whose texts has a value. The schema maps
    // such an enum to an `enum`; the part stays a union, so a first value
    // changes no shell's type.
    #[test]
    fn a_catalog_without_values_is_a_union_too() {
        let catalog = Catalog::parse(&[("en", "cancel = Cancel\ndone = Done\n")]).unwrap();
        let part = catalog.schema_part().unwrap();
        assert!(matches!(
            part.get("TextPhrase").map(|union| &union.shape),
            Some(Shape::Union(members)) if members.len() == 2
        ));
        assert!(
            emit_fbs(&mapped_by_the_schema(&catalog).types).contains("enum TextPhrase : ubyte")
        );
    }

    // Scenario: the writer's slots are the schema's – each value's voffset
    // in the generated `write_flat` is its field's in the part.
    #[test]
    fn the_writer_writes_the_parts_slots() {
        let catalog = three_messages();
        let part = catalog.schema_part().unwrap();
        let Some(Shape::Table(fields)) = part.get("TextPhrase_TaskOn").map(|t| &t.shape) else {
            panic!("TextPhrase_TaskOn is a table");
        };
        let slots: Vec<(String, usize)> = fields
            .iter()
            .map(|field| (field.name.clone(), usize::from(field.voffset())))
            .collect();
        assert_eq!(
            slots,
            [
                ("title".to_string(), voffset(0)),
                ("day".to_string(), voffset(1))
            ]
        );
        let tables = catalog.rust_tables();
        assert!(
            tables.contains("fbb.push_slot_always(4, title__);"),
            "{tables}"
        );
        assert!(
            tables.contains("fbb.push_slot::<i64>(6, *day_, 0);"),
            "{tables}"
        );
    }

    // Scenario: a catalog without texts has no part – no union of no
    // member, which `flatc` would refuse.
    #[test]
    fn a_catalog_without_texts_has_no_part() {
        let catalog = Catalog::parse(&[("en", "")]).unwrap();
        assert!(catalog.schema_part().unwrap().types.is_empty());
    }

    // Scenario: the three messages' part on its own, compiled by `flatc`
    // 25.9.23 for Dart, Rust and Swift. Skipped, with a message, where
    // `flatc` is not installed (the dev shell has it).
    #[test]
    fn flatc_compiles_the_part() {
        let found = std::process::Command::new("flatc")
            .arg("--version")
            .output();
        if !found.is_ok_and(|output| output.status.success()) {
            eprintln!("skipped: `flatc` is not on the path (the dev shell has it)");
            return;
        }
        let dir =
            std::env::temp_dir().join(format!("amboss_i18n_catalog_flatc_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let fbs = dir.join("phrases.fbs");
        std::fs::write(&fbs, three_messages().schema_part_fbs().unwrap()).unwrap();
        for language in ["dart", "rust", "swift"] {
            let compiled = std::process::Command::new("flatc")
                .arg(format!("--{language}"))
                .arg("-o")
                .arg(dir.join(language))
                .arg(&fbs)
                .output()
                .unwrap();
            assert!(
                compiled.status.success(),
                "flatc --{language}: {}",
                String::from_utf8_lossy(&compiled.stderr)
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    // Scenario: 256 texts. A union's tag is a `ubyte`: refused, saying so.
    #[test]
    fn more_texts_than_a_union_holds_are_refused() {
        let english: String = (0..256)
            .map(|n| format!("text-n{n} = Text {n}\n"))
            .collect();
        let catalog = Catalog::parse(&[("en", &english)]).unwrap();
        let refused = catalog.schema_part().unwrap_err();
        assert!(refused.problems[0].contains("holds 256 texts"), "{refused}");
    }
}
