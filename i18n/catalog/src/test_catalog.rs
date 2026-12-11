//! The catalog the emitters' tests share.

use crate::Catalog;

/// Three messages – a plain text, a text with a text and a number
/// argument, a plural – in English and German; German lacks the first and
/// orders the second's arguments the other way.
pub(crate) fn three_messages() -> Catalog {
    let english = "cancel = Cancel\n\
        task-on = Task “{ $title }”, day { NUMBER($day) }\n\
        tasks-count = { $count ->\n    [one] { $count } task\n   *[other] { $count } tasks\n}\n";
    let german = "task-on = Tag { $day }: Aufgabe „{ $title }“\n\
        tasks-count = { $count ->\n    [one] { $count } Aufgabe\n   *[other] { $count } Aufgaben\n}\n";
    Catalog::parse(&[("en", english), ("de", german)]).expect("the test catalog")
}
