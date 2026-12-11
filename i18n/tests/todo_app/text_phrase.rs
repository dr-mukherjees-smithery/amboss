// Generated from todo_app/locales. Do not edit.
//
// The Rust typed layer's `TextPhrase` worded by the app's tables:
// included beside the layer, in its module.

impl ::core::convert::From<TextPhrase> for crate::phrases::Phrase {
    fn from(phrase: TextPhrase) -> Self {
        match phrase {
            TextPhrase::Cancel => Self::Cancel,
            TextPhrase::DeleteTaskQuestion { number } => Self::DeleteTaskQuestion { number },
            TextPhrase::TitleAndDay { title, day } => Self::TitleAndDay { title, day },
            TextPhrase::TasksCount { count } => Self::TasksCount { count },
        }
    }
}

impl TextPhrase {
    /// The phrase in `language`, as the app words its `Phrase`.
    pub fn text(&self, language: crate::phrases::Language) -> String {
        crate::phrases::text(language, &crate::phrases::Phrase::from(self.clone()))
    }
}
