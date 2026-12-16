// Generated from todo_app/locales. Do not edit.
//
// The Rust typed layer's `CorePhrase` worded by the app's tables:
// included beside the layer, in its module.

impl ::core::convert::From<CorePhrase> for crate::phrases::Phrase {
    fn from(phrase: CorePhrase) -> Self {
        match phrase {
            CorePhrase::Cancel => Self::Cancel,
            CorePhrase::DeleteTaskQuestion { number } => Self::DeleteTaskQuestion { number },
            CorePhrase::TitleAndDay { title, day } => Self::TitleAndDay { title, day },
            CorePhrase::TasksCount { count } => Self::TasksCount { count },
        }
    }
}

impl CorePhrase {
    /// The phrase in `language`, as the app words its `Phrase`.
    pub fn text(&self, language: crate::phrases::Language) -> String {
        crate::phrases::text(language, &crate::phrases::Phrase::from(self.clone()))
    }
}
