//! The catalog the emitters' tests share.

use crate::{Catalog, Reach};

/// The catalog of English core texts alone, beside a shell's file without
/// a text.
pub(crate) fn core_texts(english: &str) -> Catalog {
    Catalog::parse(&[("en", Reach::Core, english), ("en", Reach::Shell, "")])
        .expect("the test catalog")
}

/// The catalog of English shell texts alone.
pub(crate) fn shell_texts(english: &str) -> Catalog {
    Catalog::parse(&[("en", Reach::Shell, english)]).expect("the test catalog")
}

/// Three core messages – a plain text, a text with a text and a number
/// argument, a plural – in English and German; German lacks the first and
/// orders the second's arguments the other way. The shell's file holds no
/// text.
pub(crate) fn three_messages() -> Catalog {
    let english = "cancel = Cancel\n\
        task-on = Task “{ $title }”, day { NUMBER($day) }\n\
        tasks-count = { $count ->\n    [one] { $count } task\n   *[other] { $count } tasks\n}\n";
    let german = "task-on = Tag { $day }: Aufgabe „{ $title }“\n\
        tasks-count = { $count ->\n    [one] { $count } Aufgabe\n   *[other] { $count } Aufgaben\n}\n";
    Catalog::parse(&[
        ("en", Reach::Core, english),
        ("en", Reach::Shell, ""),
        ("de", Reach::Core, german),
    ])
    .expect("the test catalog")
}

/// Five messages in English and German: two phrases in the core's files,
/// one without and one with a value, and three shell texts in the
/// shell's, one without values, one with two text values, a plural on its
/// number. German lacks the first shell text.
pub(crate) fn two_kinds() -> Catalog {
    let english_core = "saved = Saved\n\
        lost = Lost { NUMBER($count) }\n";
    let english_shell = "tab-home = Home\n\
        photo-of = Photo { $position } of { $total }\n\
        photos-count = { $count ->\n    [one] { $count } photo\n   *[other] { $count } photos\n}\n";
    let german_core = "saved = Gesichert\n\
        lost = { $count } verloren\n";
    let german_shell = "photo-of = Foto { $position } von { $total }\n\
        photos-count = { $count ->\n    [one] { $count } Foto\n   *[other] { $count } Fotos\n}\n";
    Catalog::parse(&[
        ("en", Reach::Core, english_core),
        ("en", Reach::Shell, english_shell),
        ("de", Reach::Core, german_core),
        ("de", Reach::Shell, german_shell),
    ])
    .expect("the test catalog")
}
