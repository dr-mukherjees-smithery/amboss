use serde::{Deserialize, Serialize};

use crate::{
    DomainModel, EventOutcome, LedgerModelAskFollowUps, LedgerModelTallyByHelperFollowUps,
    LedgerModelTallyFollowUps,
};

// A model whose commands declare their follow-ups (`#[follows(…)]`) –
// beside one that does not, and may name any event.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, amboss_generator::Model)]
pub struct LedgerModel {
    #[ephemeral]
    pub entries: Vec<u32>,
}

#[derive(thiserror::Error, Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum LedgerModelProcessingError {}

/// A helper of a declaring command: an outcome of its follow-up type.
fn noted(value: u32) -> EventOutcome<LedgerModelTallyByHelperFollowUps> {
    LedgerModelTallyByHelperFollowUps::follow_up_events_in_sequence([
        LedgerModelTallyByHelperFollowUps::Note(value),
    ])
    .no_further_follow_ups()
}

#[amboss_generator::model]
impl LedgerModel {
    /// Notes `value`.
    pub fn note(
        #[field] entries: &mut Vec<u32>,
        value: u32,
    ) -> Result<EventOutcome, LedgerModelProcessingError> {
        entries.push(value);
        Ok(EventOutcome::no_further_follow_ups())
    }

    /// Notes `value` and the next, then rings the bell – the follow-ups
    /// it declares, of its own model and of the bell's.
    #[amboss_generator::follows(note, BellModel::ring)]
    pub fn tally(
        value: u32,
    ) -> Result<EventOutcome<LedgerModelTallyFollowUps>, LedgerModelProcessingError> {
        Ok(LedgerModelTallyFollowUps::follow_up_events_in_sequence([
            LedgerModelTallyFollowUps::Note(value),
            LedgerModelTallyFollowUps::Note(value + 1),
        ])
        .follow_up_events_in_parallel([LedgerModelTallyFollowUps::BellModelRing])
        .no_further_follow_ups())
    }

    /// Notes `value` through a helper whose outcome it merges.
    #[amboss_generator::follows(note)]
    pub fn tally_by_helper(
        value: u32,
    ) -> Result<EventOutcome<LedgerModelTallyByHelperFollowUps>, LedgerModelProcessingError> {
        let mut outcome = LedgerModelTallyByHelperFollowUps::no_further_follow_ups();
        outcome.merge(&mut noted(value));
        Ok(outcome)
    }

    /// Shows an alarm and notes `value` once it was shown: the call's
    /// settle is a declared follow-up too.
    #[amboss_generator::follows(note)]
    pub fn ask(
        value: u32,
    ) -> Result<EventOutcome<LedgerModelAskFollowUps>, LedgerModelProcessingError> {
        Ok(LedgerModelAskFollowUps::plan()
            .trigger_action__ui_effects__display_alarm(format!("note {value}?"))
            .on_result(move |_shown| [LedgerModelAskFollowUps::Note(value)])
            .no_further_follow_ups())
    }

    /// Declares nothing: merges the declared helper's outcome into its
    /// own, which may name any event.
    pub fn note_by_helper(value: u32) -> Result<EventOutcome, LedgerModelProcessingError> {
        let mut outcome = EventOutcome::no_further_follow_ups();
        outcome.merge(&mut noted(value));
        Ok(outcome)
    }
}
