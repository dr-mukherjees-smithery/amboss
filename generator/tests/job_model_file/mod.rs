//! A model with two jobs, read by the macros' tests only (never
//! compiled): a shell command; the job `title`'s check, its run
//! and the command recording a call's result; the job `ledger`'s check
//! and its run, of a thing per line.

#[derive(Clone, Debug, Default, PartialEq, amboss_generator::Model)]
pub struct JobModel {
    #[persist]
    pub title: String,
}


impl JobModel {
    pub fn set_title(&mut self, title: String) -> Result<EventOutcome, JobModelProcessingError> {
        todo!()
    }

    #[amboss_generator::job_check(title)]
    pub fn title_due(&self) -> Result<Vec<amboss_core::JobDue<()>>, JobModelProcessingError> {
        todo!()
    }

    #[job_run(title)]
    pub fn run_title(
        &mut self,
        run: &amboss_core::JobRun,
    ) -> Result<EventOutcome, JobModelProcessingError> {
        todo!()
    }

    #[amboss_generator::internal]
    pub fn title_written(
        &mut self,
        written: Result<(), String>,
    ) -> Result<EventOutcome, JobModelProcessingError> {
        todo!()
    }

    #[amboss_generator::job_check(ledger)]
    pub fn ledger_due(&self) -> Result<Vec<amboss_core::JobDue<u64>>, JobModelProcessingError> {
        todo!()
    }

    #[amboss_generator::job_run(ledger)]
    pub fn run_ledger(
        &mut self,
        line: u64,
        run: &amboss_core::JobRun,
    ) -> Result<EventOutcome, JobModelProcessingError> {
        todo!()
    }

    pub fn title_length(&self) -> Result<usize, JobModelProcessingError> {
        todo!()
    }
}

pub enum JobModelProcessingError {
    NotWritten,
}
