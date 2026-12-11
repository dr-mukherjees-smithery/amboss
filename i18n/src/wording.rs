//! What the generated tables are made of, and how a wording becomes a
//! text.

use intl_pluralrules::{PluralRuleType, PluralRules};

/// A value a phrase carries.
pub enum Value {
    Number(i64),
    Text(String),
}

/// A piece of a wording: a literal, or the phrase's value at a position.
pub enum Part {
    Text(&'static str),
    Argument(usize),
}

/// The CLDR plural categories a number falls into.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PluralCategory {
    Zero,
    One,
    Two,
    Few,
    Many,
    Other,
}

/// A phrase in one language: one text, or one per plural category of the
/// number at `on`.
pub enum Wording {
    Plain(&'static [Part]),
    Plural {
        on: usize,
        forms: &'static [(PluralCategory, &'static [Part])],
    },
}

impl Wording {
    pub(crate) fn worded(&self, language: &str, values: &[Value]) -> String {
        let parts = match self {
            Wording::Plain(parts) => parts,
            Wording::Plural { on, forms } => {
                let category = match values.get(*on) {
                    Some(Value::Number(number)) => category_of(language, *number),
                    _ => PluralCategory::Other,
                };
                let form = |wanted: PluralCategory| {
                    forms
                        .iter()
                        .find(|(category, _)| *category == wanted)
                        .map(|(_, parts)| parts)
                };
                match form(category).or_else(|| form(PluralCategory::Other)) {
                    Some(parts) => parts,
                    None => return String::new(),
                }
            }
        };
        parts
            .iter()
            .map(|part| match part {
                Part::Text(text) => (*text).to_string(),
                Part::Argument(index) => match values.get(*index) {
                    Some(Value::Number(number)) => number.to_string(),
                    Some(Value::Text(text)) => text.clone(),
                    None => String::new(),
                },
            })
            .collect()
    }
}

/// The plural category of `number` in `language`: by the language's own
/// rules, else by those of its primary language (`de` for `de-CH`).
fn category_of(language: &str, number: i64) -> PluralCategory {
    let Ok(tag) = language.parse::<unic_langid::LanguageIdentifier>() else {
        return PluralCategory::Other;
    };
    let primary = unic_langid::LanguageIdentifier::from_parts(tag.language, None, None, &[]);
    [tag, primary]
        .into_iter()
        .find_map(|tag| PluralRules::create(tag, PluralRuleType::CARDINAL).ok())
        .and_then(|rules| rules.select(number).ok())
        .map_or(PluralCategory::Other, |category| match category {
            intl_pluralrules::PluralCategory::ZERO => PluralCategory::Zero,
            intl_pluralrules::PluralCategory::ONE => PluralCategory::One,
            intl_pluralrules::PluralCategory::TWO => PluralCategory::Two,
            intl_pluralrules::PluralCategory::FEW => PluralCategory::Few,
            intl_pluralrules::PluralCategory::MANY => PluralCategory::Many,
            intl_pluralrules::PluralCategory::OTHER => PluralCategory::Other,
        })
}
