use amboss_generator::effect;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum DownloadStagingError {
    #[error("staged download not found: {0}")]
    NotFound(String),
    /// The file system refused, for a reason that may pass – or one not
    /// told as lasting.
    #[error("staging IO failed: {0}")]
    Io(String),
    /// The device's storage is full (`ENOSPC`, `EDQUOT`): no retry helps
    /// until the user frees space.
    #[error("no space left for the staged download: {0}")]
    NoSpace(String),
    /// The app may not write in its staging folder (`EACCES`, `EPERM`,
    /// `EROFS`): no retry helps.
    #[error("the staging folder cannot be written: {0}")]
    NoPermission(String),
}

/// Why a failure lasts – what the user has to do before the same call can
/// work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum StagingLastingCause {
    /// The storage is full ([`DownloadStagingError::NoSpace`]).
    NoSpace,
    /// The staging folder may not be written
    /// ([`DownloadStagingError::NoPermission`]).
    NoPermission,
}

/// What a failure means to a caller that would try the call again – a job
/// after a failed run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum StagingFailureKind {
    /// The staging's answer – no file staged under the key: the same call
    /// answers the same. The caller decides what follows.
    Answer,
    /// May pass by itself, or not told as lasting: try again later.
    Passing,
    /// Fails until the user acts: no retry helps.
    Lasting(StagingLastingCause),
}

impl DownloadStagingError {
    /// What the failure means to a caller that would try again.
    pub fn kind(&self) -> StagingFailureKind {
        match self {
            Self::NotFound(_) => StagingFailureKind::Answer,
            Self::Io(_) => StagingFailureKind::Passing,
            Self::NoSpace(_) => StagingFailureKind::Lasting(StagingLastingCause::NoSpace),
            Self::NoPermission(_) => StagingFailureKind::Lasting(StagingLastingCause::NoPermission),
        }
    }

    /// Whether the failure lasts until the user acts – a job stops trying
    /// instead of trying again later.
    pub fn is_lasting(&self) -> bool {
        matches!(self.kind(), StagingFailureKind::Lasting(_))
    }
}

/// A staged download read whole: its bytes and their SHA-256, made where
/// the bytes were read – in the staging's read, which runs after the step
/// and off every model's lock, so the command that takes the read compares
/// two digests and hashes nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StagedBytes {
    pub bytes: Vec<u8>,
    pub sha256: [u8; 32],
}

impl StagedBytes {
    /// `bytes` with their digest – the one place it is made.
    pub fn of(bytes: Vec<u8>) -> Self {
        use sha2::Digest;
        let sha256 = sha2::Sha256::digest(&bytes).into();
        Self { bytes, sha256 }
    }
}

/// Bytes that belong at `offset` of a staged file and are not written
/// there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnwrittenBlock {
    pub offset: u64,
    pub bytes: Vec<u8>,
}

/// Where the blocks of an original wait while it arrives — a file per
/// download, named by `key` (the domain's, filesystem-safe), outside the
/// database: a video's blocks are megabytes. Survives a restart, so a
/// transfer resumes the next day.
pub trait DownloadStagingEffects {
    /// Writes `bytes` at `offset` of the staged file `key`, creating it.
    #[effect(write)]
    fn write_block(
        &mut self,
        key: String,
        offset: u64,
        bytes: Vec<u8>,
    ) -> Result<(), DownloadStagingError>;

    /// The whole staged file `key`, with its digest.
    #[effect(read)]
    fn read_staged(&mut self, key: String) -> Result<StagedBytes, DownloadStagingError>;

    /// The staged file `key` as it would be with `unwritten` written into
    /// it, each block at its offset, in the order given – nothing is
    /// written. No file under the key: the blocks alone (a gap reads as
    /// zeros); no file and no block: [`DownloadStagingError::NotFound`].
    #[effect(read)]
    fn read_staged_with(
        &mut self,
        key: String,
        unwritten: Vec<UnwrittenBlock>,
    ) -> Result<StagedBytes, DownloadStagingError>;

    /// Removes the staged file `key`; a missing one is no error.
    #[effect(write)]
    fn discard_staged(&mut self, key: String) -> Result<(), DownloadStagingError>;

    /// The keys staged now — for dropping files no transfer owns any more.
    #[effect(read)]
    fn staged_keys(&mut self) -> Result<Vec<String>, DownloadStagingError>;
}

#[cfg(test)]
mod tests {
    use super::StagedBytes;

    // Scenario: a staged read's digest is the SHA-256 of its bytes – the
    // standard's vectors for "abc" and for nothing.
    #[test]
    fn the_digest_of_a_staged_read_is_the_sha_256_of_its_bytes() {
        let hex = |staged: StagedBytes| {
            staged
                .sha256
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        };
        let abc = StagedBytes::of(b"abc".to_vec());
        assert_eq!(abc.bytes, b"abc");
        assert_eq!(
            hex(abc),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hex(StagedBytes::of(Vec::new())),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }
}
