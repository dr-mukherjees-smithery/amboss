//! An app that keeps the gallery's ids: the generated code checks an id a
//! shell sends, and takes one the database holds as it is.

pub mod photo_album_file;

pub mod domain {
    pub use super::photo_album_file as album_model;
}

use amboss_capabilities::media_library::PlatformIdError;
use amboss_core::flat::{finish, flatbuffers::FlatBufferBuilder};
use amboss_generator::generate_core_api;
use serde::*;

#[generate_core_api(scan: ["tests/photo_album_file", "amboss_capabilities::media_library"])]
#[derive(Debug, Serialize, Deserialize)]
pub enum AlbumApi {}

/// The query `AlbumModel::times_shown(id)` as a shell sends it.
fn times_shown_message(id: &str) -> Vec<u8> {
    let mut fbb = FlatBufferBuilder::new();
    let text = fbb.create_string(id);
    let start = fbb.start_table();
    fbb.push_slot_always(4, text);
    let platform_id = fbb.end_table(start);
    let start = fbb.start_table();
    fbb.push_slot_always(4, platform_id);
    let times_shown = fbb.end_table(start);
    let start = fbb.start_table();
    fbb.push_slot::<u8>(4, 1, 0);
    fbb.push_slot_always(6, times_shown);
    let of_the_album = fbb.end_table(start);
    let start = fbb.start_table();
    fbb.push_slot::<u8>(4, 1, 0);
    fbb.push_slot_always(6, of_the_album);
    let message = fbb.end_table(start);
    finish(fbb, message)
}

// Scenario: a shell asks for a photo by the gallery's id. An id no gallery
// gives – blank, with a control character – is refused where it is read,
// named at the parameter and with the constructor's error; any other
// reaches the query.
#[test]
fn an_id_a_shell_sends_is_checked() {
    for (id, refused) in [
        (" ", PlatformIdError::Empty),
        (
            "42\n",
            PlatformIdError::Malformed("it holds the control character U+000A".to_string()),
        ),
    ] {
        match Queries::from_flat(&times_shown_message(id)) {
            Err(ProcessingError::RefusedArgument {
                field,
                reason,
                refusal,
            }) => {
                assert_eq!(field, "AlbumModel::times_shown.photo (PlatformId)");
                assert_eq!(reason, refused.to_string());
                assert_eq!(refusal.error::<PlatformIdError>(), Some(&refused));
            }
            read => panic!("{id:?}: {read:?}"),
        }
    }
    let read = Queries::from_flat(&times_shown_message("99D53A1F/L0/001"));
    assert!(
        matches!(
            &read,
            Ok(Queries::AlbumModelQuery(AlbumModelQuery::TimesShown(id))) if id.as_str() == "99D53A1F/L0/001"
        ),
        "{read:?}"
    );
}

// Scenario: the database of an app holds photos under ids the constructor
// refuses – an app stored them before it checked anything, a peer sent
// them. The state loads, every photo in it, and is saved again unchanged.
#[test]
fn a_stored_id_the_constructor_refuses_is_loaded_as_it_is() {
    let unreal = ["", " ", "42\n", "a\u{7}b"];
    let photos = unreal
        .into_iter()
        .chain(["42"])
        .map(|id| PlatformId { id: id.to_string() })
        .map(|id| {
            let photo = Photo {
                times_shown: 3,
                copy: Some(id.clone()),
            };
            (id, photo)
        })
        .collect();
    let model = AlbumModel { photos };
    let mut connection = rusqlite::Connection::open_in_memory().expect("an in-memory store");
    connection
        .execute_batch(&runtime_api::declared_schema())
        .expect("the declared schema");
    let tx = connection.transaction().expect("a transaction");

    model.sql_save(&tx).expect("saved");
    let loaded = AlbumModel::sql_load(&tx).expect("loaded");

    assert_eq!(loaded, model);
    for id in unreal {
        assert!(PlatformId::try_new(id.to_string()).is_err(), "{id:?}");
    }
}
