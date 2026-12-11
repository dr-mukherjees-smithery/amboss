//! A model whose command takes a capability's answer – a `Result` –
//! without `#[internal]`, read by the macros' tests only (never
//! compiled): a shell macro refuses it, a shell has no answer to give.

#[derive(Clone, Debug, Default, PartialEq, amboss_generator::Model)]
pub struct SettleModel {
    #[persist]
    pub title: String,
}


impl SettleModel {
    pub fn set_title(&mut self, title: String) -> Result<EventOutcome, SettleModelProcessingError> {
        todo!()
    }

    pub fn title_written(
        &mut self,
        written: Result<(), String>,
    ) -> Result<EventOutcome, SettleModelProcessingError> {
        todo!()
    }
}

pub enum SettleModelProcessingError {
    NotWritten,
}
