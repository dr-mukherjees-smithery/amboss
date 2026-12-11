use std::collections::HashMap;

use crate::{DomainModel, EventOutcome, SafeModelCommand};

/// The fixture's secret: its bytes are never printed.
#[amboss_generator::withheld]
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SafeKey(pub Vec<u8>);

/// What the user answered, whichever it is: withheld whole.
#[amboss_generator::withheld]
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Word {
    Spoken { word: String },
    Refused,
}

/// A union whose variant holds the secret, itself not marked.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Answer {
    Sealed(SafeKey),
    Declined,
}

#[derive(
    Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize, amboss_generator::Model,
)]
pub struct SafeModel {
    /// Saved: the store holds a withheld value whole.
    #[persist]
    pub locks: HashMap<u64, Lock>,
    #[ephemeral]
    pub kept: Vec<SafeKey>,
    #[ephemeral]
    pub words: Vec<Word>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Lock {
    pub key: SafeKey,
}

#[derive(thiserror::Error, Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum SafeModelProcessingError {
    #[error("the key does not fit")]
    DoesNotFit(SafeKey),
}

impl SafeModel {
    /// Keeps `key`, in an event's field, beside it in a union's payload, a
    /// list, an option and a result; the follow-up fails, the key in its
    /// error.
    pub fn keep(
        &mut self,
        key: SafeKey,
        answer: Answer,
        spares: Vec<SafeKey>,
        word: Option<Word>,
    ) -> Result<EventOutcome, SafeModelProcessingError> {
        self.kept.push(key.clone());
        self.kept.extend(spares);
        self.words.extend(word);
        let opened = match answer {
            Answer::Sealed(sealed) => Ok(sealed),
            Answer::Declined => Err("declined".to_string()),
        };
        Ok(EventOutcome::plan()
            .follow_up_events_in_sequence([SafeModelCommand::Opened(opened, Some(key))])
            .no_further_follow_ups())
    }

    #[amboss_generator::internal]
    pub fn opened(
        &mut self,
        opened: Result<SafeKey, String>,
        with: Option<SafeKey>,
    ) -> Result<EventOutcome, SafeModelProcessingError> {
        let key = with.or(opened.ok()).unwrap_or(SafeKey(Vec::new()));
        Err(SafeModelProcessingError::DoesNotFit(key))
    }

    /// Tries `key` in the lock `lock`: the next try of the lock supersedes
    /// this one.
    #[amboss_generator::ordered(by_id = lock, superseded)]
    pub fn try_key(
        &mut self,
        lock: u64,
        key: SafeKey,
    ) -> Result<EventOutcome, SafeModelProcessingError> {
        self.locks.insert(lock, Lock { key });
        Ok(EventOutcome::no_further_follow_ups())
    }

    pub fn key_of(&self, lock: u64) -> Result<Option<SafeKey>, SafeModelProcessingError> {
        Ok(self.locks.get(&lock).map(|lock| lock.key.clone()))
    }

    pub fn kept(&self) -> Result<Vec<SafeKey>, SafeModelProcessingError> {
        Ok(self.kept.clone())
    }
}
