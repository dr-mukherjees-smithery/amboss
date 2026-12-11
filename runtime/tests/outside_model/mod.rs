use std::collections::{HashMap, HashSet};

use amboss_core::{ActionEnd, JobDue, JobRun, Pace, ReadEnd};

use crate::outside_effects::OutsideError;
use crate::platform::{BellEvent, CountEvent};
use crate::{DomainModel, EventOutcome, Events, OutsideModelCommand};

/// The fixture's second model: counts per key that are synced to the
/// outside (`OutsideEffects`) – a look, then a put, a run –, what its
/// calls answered, and a ledger of puts owed per key – a second job, a
/// put after the other while any is owed.
#[derive(
    Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize, amboss_generator::Model,
)]
pub struct OutsideModel {
    #[persist]
    pub counts: HashMap<u64, Count>,
    /// The keys changed since their last run: when first, when last.
    #[ephemeral]
    pub unsynced: HashMap<u64, Unsynced>,
    /// The keys the outside refused: not synced again.
    #[ephemeral]
    pub refused: HashSet<u64>,
    /// Where each key's run is, between two askings of its command; no
    /// entry: not begun.
    #[ephemeral]
    pub passing: HashMap<u64, Passing>,
    /// How each bell's ring and each question ended, in order.
    #[ephemeral]
    pub ends: Vec<String>,
    /// The ledger: the puts each key still owes the outside.
    #[ephemeral]
    pub ledger: HashMap<u64, u32>,
    /// How often the ledger's run command was asked, per key.
    #[ephemeral]
    pub ledger_asked: HashMap<u64, u32>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Count {
    pub count: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Unsynced {
    pub first_ms: i64,
    pub last_ms: i64,
}

/// What the outside's platforms observed, as the model takes it: the
/// platform events of two of them in one type.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Seen {
    Count(u64, u32),
    Bell(u64),
}

impl From<CountEvent> for Seen {
    fn from(event: CountEvent) -> Self {
        Self::Count(event.key, event.count)
    }
}

impl From<BellEvent> for Seen {
    fn from(event: BellEvent) -> Self {
        Self::Bell(event.0)
    }
}

/// How far a key's run got: what its command reads when asked again.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Passing {
    /// The outside was looked at and held this.
    Looked(Option<u32>),
    /// The put ended and is recorded: the run is over, whatever the put
    /// answered and whatever changed meanwhile – that is the next run's.
    Put,
}

/// How a put ended, as the run records it.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Put {
    Written,
    Busy,
    Refused,
}

#[derive(thiserror::Error, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum OutsideModelProcessingError {
    #[error("no run for {0}")]
    NoRun(u64),
    #[error("the ledger's put for {0} is not recorded")]
    NotRecorded(u64),
}

/// The outside is synced once a key was left alone for 100 ms, at the
/// latest 400 ms after its first change not synced yet.
const PACE: Pace = Pace::new(
    std::time::Duration::from_millis(100),
    std::time::Duration::from_millis(400),
);

/// The key whose run fails, the one whose run panics, and the one whose
/// run ends well and leaves it due at once, every time.
pub const FAILING: u64 = 13;
pub const PANICKING: u64 = 14;
pub const RESTLESS: u64 = 15;

/// The ledger's keys: the one whose puts never get fewer, the one whose
/// second put is not recorded – its step fails –, and the one whose run
/// command panics when asked the second time.
pub const ENDLESS: u64 = 21;
pub const UNRECORDED: u64 = 22;
pub const PANICKING_AGAIN: u64 = 23;

impl OutsideModel {
    /// Sets `key`'s count at `at_ms` – a change only: nothing is written
    /// here, the key is unsynced from now on.
    #[amboss_generator::ordered(outside, by_id = key)]
    pub fn mark(
        &mut self,
        key: u64,
        count: u32,
        at_ms: i64,
    ) -> Result<EventOutcome, OutsideModelProcessingError> {
        self.counts.insert(key, Count { count });
        self.refused.remove(&key);
        self.unsynced
            .entry(key)
            .and_modify(|unsynced| unsynced.last_ms = at_ms)
            .or_insert(Unsynced {
                first_ms: at_ms,
                last_ms: at_ms,
            });
        Ok(EventOutcome::no_further_follow_ups())
    }

    /// Asks the outside for `key`'s count and adds it to the model's – the
    /// change ends at once, the answer lands when it is there.
    #[amboss_generator::ordered(outside, by_id = key)]
    pub fn look_up(&mut self, key: u64) -> Result<EventOutcome, OutsideModelProcessingError> {
        Ok(EventOutcome::plan()
            .trigger_read__outside_effects__look(key)
            .on_result(move |looked| {
                let found = looked.returned().and_then(Result::ok).flatten();
                [Events::from(OutsideModelCommand::LookedUp(key, found))]
            })
            .no_further_follow_ups())
    }

    /// The outside's answer, merged into the model as it is now.
    #[amboss_generator::internal]
    pub fn looked_up(
        &mut self,
        key: u64,
        found: Option<u32>,
    ) -> Result<EventOutcome, OutsideModelProcessingError> {
        let count = self.counts.get(&key).map_or(0, |count| count.count) + found.unwrap_or(0);
        self.counts.insert(key, Count { count });
        Ok(EventOutcome::no_further_follow_ups())
    }

    /// Hands `key` on, `hops` steps deep: each step names the next as its
    /// follow-up; the last but one notes the relay, the last looks the key
    /// up – a call that may wait on the outside.
    pub fn relay(
        &mut self,
        key: u64,
        hops: u32,
    ) -> Result<EventOutcome, OutsideModelProcessingError> {
        match hops {
            0 => self.look_up(key),
            _ => {
                if hops == 1 {
                    self.ends.push(format!("{key} relayed"));
                }
                Ok(EventOutcome::plan()
                    .follow_up_events_in_sequence([OutsideModelCommand::Relay(key, hops - 1)])
                    .no_further_follow_ups())
            }
        }
    }

    /// What the outside's platforms observed – counts it changed, bells
    /// someone rang –, in the order it came: noted.
    #[amboss_generator::platform_event(crate::platform::counts, crate::platform::bells)]
    pub fn outside_arrived(
        &mut self,
        seen: Vec<Seen>,
    ) -> Result<EventOutcome, OutsideModelProcessingError> {
        self.ends.push(format!("{seen:?} arrived"));
        Ok(EventOutcome::no_further_follow_ups())
    }

    /// Rings `key`'s bell and notes how it ended.
    pub fn ring(&mut self, key: u64) -> Result<EventOutcome, OutsideModelProcessingError> {
        Ok(EventOutcome::plan()
            .trigger_action__outside_effects__ring(key)
            .on_result(move |rang| {
                let end = match rang {
                    ActionEnd::Returned(Ok(times)) => format!("{key} rang {times}"),
                    ActionEnd::Returned(Err(error)) => format!("{key} failed {error:?}"),
                    ActionEnd::TimedOut => format!("{key} timed out"),
                    ActionEnd::Panicked => format!("{key} panicked"),
                    ActionEnd::AlreadyRunning => format!("{key} already running"),
                };
                [Events::from(OutsideModelCommand::Ended(end))]
            })
            .no_further_follow_ups())
    }

    /// Asks the user, who answers after `wait_ms`, and notes how it ended.
    pub fn ask(&mut self, wait_ms: u64) -> Result<EventOutcome, OutsideModelProcessingError> {
        Ok(EventOutcome::plan()
            .trigger_action__outside_effects__ask(wait_ms)
            .on_result(|asked| {
                let end = match asked {
                    ActionEnd::Returned(_) => "answered",
                    ActionEnd::TimedOut => "timed out",
                    ActionEnd::Panicked => "panicked",
                    ActionEnd::AlreadyRunning => "already running",
                };
                [Events::from(OutsideModelCommand::Ended(end.to_string()))]
            })
            .no_further_follow_ups())
    }

    /// Notes what the outside calls `key` – an inline call, under the
    /// model's lock, on the capability's inline view: none of its reads,
    /// writes or actions could be called here.
    pub fn label(
        &mut self,
        key: u64,
        outside: &impl crate::outside_effects::inline_outside_effects::InlineOutsideEffects,
    ) -> Result<EventOutcome, OutsideModelProcessingError> {
        self.ends.push(format!("{key} is {}", outside.name_of(key)));
        Ok(EventOutcome::no_further_follow_ups())
    }

    /// Probes the outside for `key` – a read with a timeout and retries –
    /// and notes how it ended.
    pub fn probe(&mut self, key: u64) -> Result<EventOutcome, OutsideModelProcessingError> {
        Ok(EventOutcome::plan()
            .trigger_read__outside_effects__probe(key)
            .on_result(move |probed| {
                let end = match probed {
                    ReadEnd::Returned(Ok(found)) => format!("probe {key} found {found}"),
                    ReadEnd::Returned(Err(error)) => format!("probe {key} failed {error:?}"),
                    ReadEnd::TimedOut => format!("probe {key} timed out"),
                    ReadEnd::Panicked => format!("probe {key} panicked"),
                };
                [Events::from(OutsideModelCommand::Ended(end))]
            })
            .no_further_follow_ups())
    }

    #[amboss_generator::internal]
    pub fn ended(&mut self, end: String) -> Result<EventOutcome, OutsideModelProcessingError> {
        self.ends.push(end);
        Ok(EventOutcome::no_further_follow_ups())
    }

    /// What is due, and by when: every unsynced key the outside did
    /// not refuse, at the pace.
    #[amboss_generator::job_check(outside)]
    pub fn outside_due(&self) -> Result<Vec<JobDue<u64>>, OutsideModelProcessingError> {
        Ok(self
            .unsynced
            .iter()
            .filter(|(key, _)| !self.refused.contains(key))
            .map(|(key, unsynced)| {
                JobDue::new(*key, PACE.due_ms(unsynced.first_ms, unsynced.last_ms))
            })
            .collect())
    }

    /// A run for `key`, asked until it names no step. It alone chooses,
    /// from where the run is: not begun – read the outside; looked – merge
    /// (the model wins) and write the model's count as it is now, or
    /// nothing if the outside holds it already; the put recorded – the
    /// run is over.
    #[amboss_generator::job_run(outside)]
    pub fn run_outside(
        &mut self,
        key: u64,
        run: &JobRun,
    ) -> Result<EventOutcome, OutsideModelProcessingError> {
        if key == FAILING {
            return Err(OutsideModelProcessingError::NoRun(key));
        }
        if key == PANICKING {
            // Half a step, then the panic: the run must leave no trace.
            self.unsynced.clear();
            panic!("the fixture's planned panic in a run");
        }
        if key == RESTLESS {
            self.ends.push("a restless run".to_string());
            return Ok(EventOutcome::no_further_follow_ups());
        }
        let outside = match self.passing.remove(&key) {
            None => {
                return Ok(EventOutcome::plan()
                    .trigger_read__outside_effects__look(key)
                    .on_result(move |looked: ReadEnd<Result<Option<u32>, OutsideError>>| {
                        let outside = looked.returned().and_then(Result::ok).flatten();
                        [Events::from(OutsideModelCommand::OutsideLooked(
                            key, outside,
                        ))]
                    })
                    .no_further_follow_ups());
            }
            Some(Passing::Put) => {
                return Ok(EventOutcome::no_further_follow_ups());
            }
            Some(Passing::Looked(outside)) => outside,
        };
        let Some(count) = self.counts.get(&key).map(|count| count.count) else {
            return Ok(EventOutcome::no_further_follow_ups());
        };
        if outside == Some(count) {
            self.unsynced.remove(&key);
            return Ok(EventOutcome::no_further_follow_ups());
        }
        Ok(EventOutcome::plan()
            .trigger_write__outside_effects__put(run, key, count)
            .on_result(move |put| {
                let put = match put {
                    Ok(()) => Put::Written,
                    Err(OutsideError::Busy) => Put::Busy,
                    Err(OutsideError::Refused) => Put::Refused,
                };
                [Events::from(OutsideModelCommand::RecordOutside(
                    key, count, put,
                ))]
            })
            .no_further_follow_ups())
    }

    /// What the outside held, recorded for the run's command. It names no
    /// step – what comes next is the run command's to say.
    #[amboss_generator::internal]
    pub fn outside_looked(
        &mut self,
        key: u64,
        outside: Option<u32>,
    ) -> Result<EventOutcome, OutsideModelProcessingError> {
        self.passing.insert(key, Passing::Looked(outside));
        Ok(EventOutcome::no_further_follow_ups())
    }

    /// The put's result, recorded: synced, unless the count changed during
    /// the run – then the key stays unsynced, from that change on. A
    /// refused key is not named again; a busy one stays due. Whatever it
    /// was, the run is over: this names no step, and the run's command
    /// names none after it.
    #[amboss_generator::internal]
    pub fn record_outside(
        &mut self,
        key: u64,
        written: u32,
        put: Put,
    ) -> Result<EventOutcome, OutsideModelProcessingError> {
        self.passing.insert(key, Passing::Put);
        let now = self.counts.get(&key).map(|count| count.count);
        match put {
            Put::Written if now == Some(written) => {
                self.unsynced.remove(&key);
            }
            Put::Written => {
                if let Some(unsynced) = self.unsynced.get_mut(&key) {
                    unsynced.first_ms = unsynced.last_ms;
                }
            }
            Put::Refused => {
                self.refused.insert(key);
            }
            Put::Busy => {}
        }
        Ok(EventOutcome::no_further_follow_ups())
    }

    /// `key` owes the outside `puts` more puts – a change only.
    pub fn owe(
        &mut self,
        key: u64,
        puts: u32,
    ) -> Result<EventOutcome, OutsideModelProcessingError> {
        *self.ledger.entry(key).or_default() += puts;
        Ok(EventOutcome::no_further_follow_ups())
    }

    /// `key` owes the outside `puts` more puts, and no view shows it: the
    /// command reports no model changed.
    pub fn owe_quietly(
        &mut self,
        key: u64,
        puts: u32,
    ) -> Result<EventOutcome, OutsideModelProcessingError> {
        *self.ledger.entry(key).or_default() += puts;
        Ok(EventOutcome::no_further_follow_ups())
    }

    /// What the ledger needs synced: every key that owes a put, at once –
    /// while the outside takes puts: asked under the model's lock, on the
    /// capability's inline view, as a check reads the clock.
    #[amboss_generator::job_check(ledger)]
    pub fn ledger_due(
        &self,
        outside: &impl crate::outside_effects::inline_outside_effects::InlineOutsideEffects,
    ) -> Result<Vec<JobDue<u64>>, OutsideModelProcessingError> {
        let open = outside.ledger_open();
        Ok(self
            .ledger
            .iter()
            .filter(|(_, owed)| open && **owed > 0)
            .map(|(key, _)| JobDue::new(*key, 0))
            .collect())
    }

    /// A run for `key`'s ledger, asked until it names no step: one put –
    /// of what the key owes now – while it owes any. It alone chooses.
    #[amboss_generator::job_run(ledger)]
    pub fn run_ledger(
        &mut self,
        key: u64,
        run: &JobRun,
    ) -> Result<EventOutcome, OutsideModelProcessingError> {
        let asked = self.ledger_asked.entry(key).or_default();
        *asked += 1;
        if key == PANICKING_AGAIN && *asked == 2 {
            // Half a step, then the panic: the run must leave no trace.
            self.ledger.clear();
            self.unsynced.clear();
            panic!("the fixture's planned panic at a run's second asking");
        }
        let owed = self.ledger.get(&key).copied().unwrap_or(0);
        if owed == 0 {
            return Ok(EventOutcome::no_further_follow_ups());
        }
        Ok(EventOutcome::plan()
            .trigger_write__outside_effects__put(run, key, owed)
            .on_result(move |put| {
                [Events::from(OutsideModelCommand::LedgerPut(
                    key,
                    put.is_ok(),
                ))]
            })
            .no_further_follow_ups())
    }

    /// The put's result, recorded: one put less owed. It names no step –
    /// what comes next is the run command's to say.
    #[amboss_generator::internal]
    pub fn ledger_put(
        &mut self,
        key: u64,
        written: bool,
    ) -> Result<EventOutcome, OutsideModelProcessingError> {
        let owed = self.ledger.entry(key).or_default();
        if key == UNRECORDED && *owed == 2 {
            return Err(OutsideModelProcessingError::NotRecorded(key));
        }
        if written && key != ENDLESS {
            *owed = owed.saturating_sub(1);
        }
        Ok(EventOutcome::no_further_follow_ups())
    }

    pub fn owed_by(&self, key: u64) -> Result<u32, OutsideModelProcessingError> {
        Ok(self.ledger.get(&key).copied().unwrap_or(0))
    }

    pub fn ledger_asked(&self, key: u64) -> Result<u32, OutsideModelProcessingError> {
        Ok(self.ledger_asked.get(&key).copied().unwrap_or(0))
    }

    pub fn count_of(&self, key: u64) -> Result<u32, OutsideModelProcessingError> {
        Ok(self.counts.get(&key).map_or(0, |count| count.count))
    }

    pub fn ends(&self) -> Result<Vec<String>, OutsideModelProcessingError> {
        Ok(self.ends.clone())
    }

    pub fn unsynced_keys(&self) -> Result<Vec<u64>, OutsideModelProcessingError> {
        let mut keys: Vec<u64> = self.unsynced.keys().copied().collect();
        keys.sort_unstable();
        Ok(keys)
    }
}
