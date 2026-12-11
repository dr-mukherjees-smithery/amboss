use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::sealed_parts_file::Label;
use crate::{DomainModel, EventOutcome};

// A model of the hashmap-of-enum shape whose field is private; the
// variants' payload a struct with private fields.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, amboss_generator::Model)]
pub struct RosterModel {
    #[persist]
    seats: HashMap<u32, Seat>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Seat {
    Taken(Taker),
    Reserved(Label),
}

#[amboss_generator::validated]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Taker {
    name: Label,
    since: u64,
}

#[derive(thiserror::Error, Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum RosterModelProcessingError {}

impl RosterModel {
    /// Seats a taker and reserves the next seat.
    pub fn seat(
        &mut self,
        key: u32,
        name: String,
    ) -> Result<EventOutcome, RosterModelProcessingError> {
        self.seats.insert(
            key,
            Seat::Taken(Taker {
                name: Label::new(&name),
                since: 7,
            }),
        );
        self.seats
            .insert(key + 1, Seat::Reserved(Label::new("reserved")));
        Ok(EventOutcome::no_further_follow_ups())
    }

    /// Every seat as text, by its key.
    pub fn seated(&self) -> Result<Vec<String>, RosterModelProcessingError> {
        let mut seats: Vec<_> = self.seats.iter().collect();
        seats.sort_by_key(|(key, _)| **key);
        Ok(seats
            .into_iter()
            .map(|(key, seat)| match seat {
                Seat::Taken(taker) => format!("{key}: {} since {}", taker.name.text(), taker.since),
                Seat::Reserved(label) => format!("{key}: {}", label.text()),
            })
            .collect())
    }
}
