const RECEIVE_SIGNATURE: &[u8] = b"**\x18B00";
const SEND_SIGNATURE: &[u8] = b"**\x18B01";

#[derive(Clone, Copy, Debug, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Direction {
    Upload,
    Download,
}

#[derive(Default)]
pub(crate) struct Detector {
    pending: Vec<u8>,
}

impl Detector {
    pub(crate) fn push(&mut self, bytes: &[u8]) -> (Vec<u8>, Option<(Direction, Vec<u8>)>) {
        self.pending.extend_from_slice(bytes);
        if let Some((index, direction)) = find_signature(&self.pending) {
            let terminal = self.pending[..index].to_vec();
            let protocol = self.pending.split_off(index);
            self.reset();
            return (terminal, Some((direction, protocol)));
        }

        let keep = longest_signature_prefix_suffix(&self.pending);
        let emit_len = self.pending.len().saturating_sub(keep);
        let terminal = self.pending.drain(..emit_len).collect();
        (terminal, None)
    }

    pub(crate) fn reset(&mut self) {
        let _ = self.finish();
    }

    /// A partial signature is ordinary terminal text at end of stream.
    pub(crate) fn finish(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.pending)
    }
}

pub(crate) fn find_signature(bytes: &[u8]) -> Option<(usize, Direction)> {
    for index in 0..bytes.len() {
        if bytes[index..].starts_with(RECEIVE_SIGNATURE) {
            return Some((index, Direction::Download));
        }
        if bytes[index..].starts_with(SEND_SIGNATURE) {
            return Some((index, Direction::Upload));
        }
    }
    None
}

pub(crate) fn longest_signature_prefix_suffix(bytes: &[u8]) -> usize {
    let max = bytes.len().min(RECEIVE_SIGNATURE.len().saturating_sub(1));
    (1..=max)
        .rev()
        .find(|length| {
            let suffix = &bytes[bytes.len() - length..];
            RECEIVE_SIGNATURE.starts_with(suffix) || SEND_SIGNATURE.starts_with(suffix)
        })
        .unwrap_or(0)
}
