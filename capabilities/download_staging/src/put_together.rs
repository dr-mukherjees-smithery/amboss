//! A staged file with blocks laid over it – what
//! [`crate::DownloadStagingEffects::read_staged_with`] answers, the same
//! for [`crate::FileDownloadStaging`] and [`crate::MockDownloadStaging`];
//! and a block laid into a file's bytes, the mock's write.

use crate::{DownloadStagingError, StagedBytes, UnwrittenBlock};

/// Lays `bytes` into `file` at `offset`, over what is there; a file that
/// ends before the block grows, the gap zeros.
pub(crate) fn lay(
    file: &mut Vec<u8>,
    offset: u64,
    bytes: Vec<u8>,
) -> Result<(), DownloadStagingError> {
    let range = usize::try_from(offset)
        .ok()
        .and_then(|start| Some(start..start.checked_add(bytes.len())?))
        .ok_or_else(|| {
            DownloadStagingError::Io(format!("a block at {offset} does not fit in memory"))
        })?;
    if file.len() < range.end {
        file.resize(range.end, 0);
    }
    file.splice(range, bytes);
    Ok(())
}

/// The staged file `key` – `file`, none if nothing is staged under the key
/// – as it would be with `unwritten` written into it, in the order given,
/// and its digest, made once over the result. No file and no block:
/// [`DownloadStagingError::NotFound`].
pub(crate) fn put_together(
    key: String,
    file: Option<Vec<u8>>,
    unwritten: Vec<UnwrittenBlock>,
) -> Result<StagedBytes, DownloadStagingError> {
    if file.is_none() && unwritten.is_empty() {
        return Err(DownloadStagingError::NotFound(key));
    }
    let mut bytes = file.unwrap_or_default();
    unwritten
        .into_iter()
        .try_for_each(|block| lay(&mut bytes, block.offset, block.bytes))?;
    Ok(StagedBytes::of(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(offset: u64, bytes: &[u8]) -> UnwrittenBlock {
        UnwrittenBlock {
            offset,
            bytes: bytes.to_vec(),
        }
    }

    // Scenario: blocks that were not written are laid over the staged
    // file. Over a shorter file they extend it; over a file they overlap
    // they replace what is there, the rest stays; given in an order, a
    // later block wins where two overlap; a gap no block and no file
    // covers reads as zeros.
    #[test]
    fn blocks_are_laid_over_the_file_in_the_order_given() {
        let put = |file: &[u8], blocks: Vec<UnwrittenBlock>| {
            put_together("k".into(), Some(file.to_vec()), blocks).map(|staged| staged.bytes)
        };
        assert_eq!(put(&[1, 2], vec![block(2, &[3, 4])]), Ok(vec![1, 2, 3, 4]));
        assert_eq!(
            put(&[1, 2, 3, 4], vec![block(1, &[8, 9])]),
            Ok(vec![1, 8, 9, 4])
        );
        assert_eq!(
            put(&[1, 2, 3], vec![block(2, &[7, 7]), block(3, &[5])]),
            Ok(vec![1, 2, 7, 5])
        );
        assert_eq!(put(&[1], vec![block(3, &[9])]), Ok(vec![1, 0, 0, 9]));
    }

    // Scenario: nothing is staged under the key. The blocks alone are the
    // file, a gap before them zeros; without a block there is nothing to
    // read. A staged file without blocks is the file.
    #[test]
    fn no_file_is_the_blocks_alone_and_no_block_neither_is_not_found() {
        let alone = put_together("k".into(), None, vec![block(2, &[5]), block(0, &[4])]);
        assert_eq!(alone.map(|staged| staged.bytes), Ok(vec![4, 0, 5]));
        assert_eq!(
            put_together("k".into(), None, Vec::new()),
            Err(DownloadStagingError::NotFound("k".into()))
        );
        assert_eq!(
            put_together("k".into(), Some(vec![1, 2]), Vec::new()),
            Ok(StagedBytes::of(vec![1, 2]))
        );
    }

    // Scenario: the digest handed out is the one of the bytes handed out –
    // of the file with the blocks in it, not of the file as staged.
    #[test]
    fn the_digest_is_of_the_bytes_put_together() {
        let together = put_together("k".into(), Some(b"a".to_vec()), vec![block(1, b"bc")])
            .expect("put together");
        assert_eq!(together, StagedBytes::of(b"abc".to_vec()));
        assert_ne!(together.sha256, StagedBytes::of(b"a".to_vec()).sha256);
    }

    // Scenario: a block whose end is past what an address holds cannot be
    // laid: the read fails, it does not wrap around.
    #[test]
    fn a_block_past_the_address_space_fails_the_read() {
        let failed = put_together("k".into(), None, vec![block(u64::MAX, &[1])]);
        assert!(
            matches!(failed, Err(DownloadStagingError::Io(_))),
            "{failed:?}"
        );
    }
}
