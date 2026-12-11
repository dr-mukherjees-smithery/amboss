//! The fixture's capability: something outside the app – a store of counts
//! per key, a bell – with a method of every kind the domain triggers, and
//! one it calls under the model's lock (its inline view).

#[amboss_generator::capability]
pub trait OutsideEffects {
    /// What the outside calls `key` – known at once, nothing asked.
    #[amboss_generator::effect(inline)]
    fn name_of(&self, key: u64) -> String;

    /// Whether the outside takes the ledger's puts now – known at once.
    #[amboss_generator::effect(inline)]
    fn ledger_open(&self) -> bool;

    /// What the outside holds for `key`.
    #[amboss_generator::effect(read)]
    fn look(&self, key: u64) -> Result<Option<u32>, OutsideError>;

    /// What the outside holds for `key`, asked patiently: tried again
    /// twice after an error, 10 ms apart, given up 300 ms after it started.
    #[amboss_generator::effect(read, timeout = "300 ms", retries = 2, pause = "10 ms")]
    fn probe(&self, key: u64) -> Result<u32, OutsideError>;

    /// Brings the outside's count of `key` to `count`.
    #[amboss_generator::effect(write)]
    fn put(&self, key: u64, count: u32) -> Result<(), OutsideError>;

    /// Rings `key`'s bell – once: a ring cannot be taken back.
    #[amboss_generator::effect(action, by_id = key)]
    fn ring(&self, key: u64) -> Result<u32, OutsideError>;

    /// Asks the user, who answers after `wait_ms` – or not in time.
    #[amboss_generator::effect(action, timeout = "100 ms")]
    fn ask(&self, wait_ms: u64) -> Result<(), OutsideError>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum OutsideError {
    /// Try again later.
    Busy,
    /// Never: trying again does not help.
    Refused,
}
