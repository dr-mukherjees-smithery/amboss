use std::fmt;
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;

use unic_langid::LanguageIdentifier;

use crate::Phrases;

/// A language the app of the phrases `P` speaks: one with a file in its
/// `locales/`. Made by [`Language::negotiate`] or [`Language::from_tag`]
/// only, so there is no language without its texts.
pub struct Language<P> {
    index: usize,
    phrases: PhantomData<fn() -> P>,
}

impl<P: Phrases> Language<P> {
    /// The source language; every phrase has its English text.
    pub const ENGLISH: Language<P> = Language::at(0);

    const fn at(index: usize) -> Language<P> {
        Language {
            index,
            phrases: PhantomData,
        }
    }

    /// Every language the app speaks, English first.
    pub fn all() -> impl Iterator<Item = Language<P>> {
        (0..P::TAGS.len()).map(Language::at)
    }

    /// The language's tag, as its file is named (`de-CH`, `sr-Latn`).
    pub fn tag(self) -> &'static str {
        P::TAGS.get(self.index).copied().unwrap_or("en")
    }

    pub(crate) fn index(self) -> usize {
        self.index
    }

    /// The language the app speaks for `tag`; English when it speaks none
    /// that fits.
    pub fn from_tag(tag: &str) -> Language<P> {
        Language::spoken_for(tag).unwrap_or(Language::ENGLISH)
    }

    /// The language for a platform's list of preferred languages, the best
    /// first: the first one the app speaks, English when it speaks none.
    pub fn negotiate(preferred: &[String]) -> Language<P> {
        preferred
            .iter()
            .find_map(|tag| Language::spoken_for(tag))
            .unwrap_or(Language::ENGLISH)
    }

    fn spoken_for(tag: &str) -> Option<Language<P>> {
        let wanted: LanguageIdentifier = tag.parse().ok()?;
        candidates(&wanted).into_iter().find_map(|candidate| {
            P::TAGS
                .iter()
                .position(|tag| tag.eq_ignore_ascii_case(&candidate))
                .map(Language::at)
        })
    }
}

// By hand: a derive would ask of `P` what only the index has to be.
impl<P> Clone for Language<P> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<P> Copy for Language<P> {}

impl<P> PartialEq for Language<P> {
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index
    }
}

impl<P> Eq for Language<P> {}

impl<P> Hash for Language<P> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.index.hash(state);
    }
}

impl<P> fmt::Debug for Language<P> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("Language")
            .field(&self.index)
            .finish()
    }
}

/// The tags that serve `wanted`, the closest first: itself, then without
/// its region or its script, then what the bare language stands for where
/// the app has no file of that name, then the bare language.
fn candidates(wanted: &LanguageIdentifier) -> Vec<String> {
    let language = match wanted.language.as_str() {
        // The codes Android still reports for Hebrew and Indonesian, and
        // the Norwegian macrolanguage.
        "iw" => "he",
        "in" => "id",
        "no" => "nb",
        language => language,
    };
    let script = wanted.script.as_ref().map(|script| script.as_str());
    let region = wanted.region.as_ref().map(|region| region.as_str());
    let implied = match (language, script, region) {
        ("zh", None, Some("TW" | "HK" | "MO")) => Some("zh-Hant"),
        ("zh", None, _) => Some("zh-Hans"),
        ("pt", _, Some("BR") | None) => Some("pt-BR"),
        ("pt", _, Some(_)) => Some("pt-PT"),
        _ => None,
    };
    [
        script
            .zip(region)
            .map(|(script, region)| format!("{language}-{script}-{region}")),
        script.map(|script| format!("{language}-{script}")),
        region.map(|region| format!("{language}-{region}")),
        implied.map(str::to_string),
        Some(language.to_string()),
    ]
    .into_iter()
    .flatten()
    .collect()
}
