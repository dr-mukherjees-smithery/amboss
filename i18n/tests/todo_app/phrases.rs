/// A text of the app, with the values it is worded with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phrase {
    #[doc = "Cancel"]
    Cancel,
    #[doc = "Delete task {number}?"]
    DeleteTaskQuestion { number: i64 },
    #[doc = "{title} · day {day}"]
    TitleAndDay { title: String, day: i64 },
    #[doc = "{count} tasks"]
    TasksCount { count: i64 },
}

impl Phrase {
    /// The phrase's id in the translation files.
    pub fn id(&self) -> &'static str {
        match self {
            Phrase::Cancel => "cancel",
            Phrase::DeleteTaskQuestion { .. } => "delete-task-question",
            Phrase::TitleAndDay { .. } => "title-and-day",
            Phrase::TasksCount { .. } => "tasks-count",
        }
    }
}

impl amboss_i18n::Phrases for Phrase {
    const TAGS: &'static [&'static str] = &["en", "ar", "de", "de-CH", "fr", "gsw", "he", "ja", "pt-BR", "pt-PT", "ru", "sr", "sr-Latn", "zh-Hans", "zh-Hant", ];

    const TABLES: &'static [&'static [Option<amboss_i18n::Wording>]] = {
        use amboss_i18n::{Part, PluralCategory, Wording};
        &[
            &[
                Some(Wording::Plain(&[Part::Text("Cancel")])),
                Some(Wording::Plain(&[Part::Text("Delete task "), Part::Argument(0), Part::Text("?")])),
                Some(Wording::Plain(&[Part::Argument(0), Part::Text(" · day "), Part::Argument(1)])),
                Some(Wording::Plural { on: 0, forms: &[(PluralCategory::One, &[Part::Argument(0), Part::Text(" task")]), (PluralCategory::Other, &[Part::Argument(0), Part::Text(" tasks")])] }),
            ],
            &[
                None,
                None,
                None,
                Some(Wording::Plural { on: 0, forms: &[(PluralCategory::Zero, &[Part::Text("لا مهام ("), Part::Argument(0), Part::Text(")")]), (PluralCategory::One, &[Part::Text("مهمة واحدة ("), Part::Argument(0), Part::Text(")")]), (PluralCategory::Two, &[Part::Text("مهمتان ("), Part::Argument(0), Part::Text(")")]), (PluralCategory::Few, &[Part::Argument(0), Part::Text(" مهام")]), (PluralCategory::Many, &[Part::Argument(0), Part::Text(" مهمة\u{64b}")]), (PluralCategory::Other, &[Part::Argument(0), Part::Text(" مهمة")])] }),
            ],
            &[
                Some(Wording::Plain(&[Part::Text("Abbrechen")])),
                Some(Wording::Plain(&[Part::Text("Aufgabe "), Part::Argument(0), Part::Text(" löschen?")])),
                Some(Wording::Plain(&[Part::Text("Tag "), Part::Argument(1), Part::Text(" · "), Part::Argument(0)])),
                Some(Wording::Plural { on: 0, forms: &[(PluralCategory::One, &[Part::Argument(0), Part::Text(" Aufgabe")]), (PluralCategory::Other, &[Part::Argument(0), Part::Text(" Aufgaben")])] }),
            ],
            &[
                None,
                None,
                None,
                Some(Wording::Plural { on: 0, forms: &[(PluralCategory::One, &[Part::Argument(0), Part::Text(" Aufgabe")]), (PluralCategory::Other, &[Part::Argument(0), Part::Text(" Aufgaben")])] }),
            ],
            &[
                Some(Wording::Plain(&[Part::Text("Cancel (fr)")])),
                None,
                None,
                None,
            ],
            &[
                Some(Wording::Plain(&[Part::Text("Cancel (gsw)")])),
                None,
                None,
                None,
            ],
            &[
                Some(Wording::Plain(&[Part::Text("Cancel (he)")])),
                None,
                None,
                None,
            ],
            &[
                None,
                None,
                None,
                Some(Wording::Plural { on: 0, forms: &[(PluralCategory::Other, &[Part::Text("タスク"), Part::Argument(0), Part::Text("件")])] }),
            ],
            &[
                Some(Wording::Plain(&[Part::Text("Cancel (pt-BR)")])),
                None,
                None,
                None,
            ],
            &[
                Some(Wording::Plain(&[Part::Text("Cancel (pt-PT)")])),
                None,
                None,
                None,
            ],
            &[
                None,
                None,
                None,
                Some(Wording::Plural { on: 0, forms: &[(PluralCategory::One, &[Part::Argument(0), Part::Text(" задача")]), (PluralCategory::Few, &[Part::Argument(0), Part::Text(" задачи")]), (PluralCategory::Many, &[Part::Argument(0), Part::Text(" задач")]), (PluralCategory::Other, &[Part::Argument(0), Part::Text(" задачи")])] }),
            ],
            &[
                Some(Wording::Plain(&[Part::Text("Cancel (sr)")])),
                None,
                None,
                None,
            ],
            &[
                Some(Wording::Plain(&[Part::Text("Cancel (sr-Latn)")])),
                None,
                None,
                None,
            ],
            &[
                Some(Wording::Plain(&[Part::Text("Cancel (zh-Hans)")])),
                None,
                None,
                None,
            ],
            &[
                Some(Wording::Plain(&[Part::Text("Cancel (zh-Hant)")])),
                None,
                None,
                None,
            ],
        ]
    };

    fn id(&self) -> &'static str {
        Phrase::id(self)
    }

    fn index(&self) -> usize {
        match self {
            Phrase::Cancel => 0,
            Phrase::DeleteTaskQuestion { .. } => 1,
            Phrase::TitleAndDay { .. } => 2,
            Phrase::TasksCount { .. } => 3,
        }
    }

    fn values(&self) -> Vec<amboss_i18n::Value> {
        match self {
            Phrase::Cancel => vec![],
            Phrase::DeleteTaskQuestion { number } => vec![amboss_i18n::Value::Number(*number)],
            Phrase::TitleAndDay { title, day } => vec![amboss_i18n::Value::Text(title.clone()), amboss_i18n::Value::Number(*day)],
            Phrase::TasksCount { count } => vec![amboss_i18n::Value::Number(*count)],
        }
    }

    fn write_flat(
        &self,
        fbb: &mut amboss_i18n::flatbuffers::FlatBufferBuilder<'_>,
    ) -> amboss_i18n::PhraseOffset {
        match self {
            Phrase::Cancel => {
                let start = fbb.start_table();
                amboss_i18n::PhraseOffset::new(1, fbb.end_table(start))
            }
            Phrase::DeleteTaskQuestion { number: number_ } => {
                let start = fbb.start_table();
                fbb.push_slot::<i64>(4, *number_, 0);
                amboss_i18n::PhraseOffset::new(2, fbb.end_table(start))
            }
            Phrase::TitleAndDay { title: title_, day: day_ } => {
                let title__ = fbb.create_string(title_);
                let start = fbb.start_table();
                fbb.push_slot_always(4, title__);
                fbb.push_slot::<i64>(6, *day_, 0);
                amboss_i18n::PhraseOffset::new(3, fbb.end_table(start))
            }
            Phrase::TasksCount { count: count_ } => {
                let start = fbb.start_table();
                fbb.push_slot::<i64>(4, *count_, 0);
                amboss_i18n::PhraseOffset::new(4, fbb.end_table(start))
            }
        }
    }
}

/// A language the app speaks: one with a file in `locales/`.
pub type Language = amboss_i18n::Language<Phrase>;

pub use amboss_i18n::text;

/// Hands every phrase to the macro named: its variant and its fields.
/// A bridge builds its mirror of [`Phrase`] with it.
#[macro_export]
macro_rules! for_each_phrase {
    ($callback:ident) => {
        $callback! {
            #[doc = "Cancel"]
            Cancel,
            #[doc = "Delete task {number}?"]
            DeleteTaskQuestion { number: i64 },
            #[doc = "{title} · day {day}"]
            TitleAndDay { title: String, day: i64 },
            #[doc = "{count} tasks"]
            TasksCount { count: i64 },
        }
    };
}
