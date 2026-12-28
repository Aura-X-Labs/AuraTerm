const RECEIVE_SIGNATURE: &[u8] = b"**\x18B00";
const SEND_SIGNATURE: &[u8] = b"**\x18B01";

#[derive(Clone, Copy, Debug, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Upload,
    Download,
}

#[derive(Default)]
pub struct Detector {
    pending: Vec<u8>,
}

impl Detector {
    /// Ordinary output needs no staging. Preserve candidates at packet boundaries.
    pub fn passthrough(&self, bytes: &[u8]) -> bool {
        self.pending.is_empty()
            && !bytes.ends_with(b"*")
            && (!bytes.contains(&0x18)
                || (find_signature(bytes).is_none() && longest_signature_prefix_suffix(bytes) == 0))
    }

    pub fn push(&mut self, bytes: &[u8]) -> (Vec<u8>, Option<(Direction, Vec<u8>)>) {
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

    pub fn reset(&mut self) {
        let _ = self.finish();
    }

    /// A partial signature is ordinary terminal text at end of stream.
    pub fn finish(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.pending)
    }
}

fn find_signature(bytes: &[u8]) -> Option<(usize, Direction)> {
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

fn longest_signature_prefix_suffix(bytes: &[u8]) -> usize {
    let max = bytes.len().min(RECEIVE_SIGNATURE.len().saturating_sub(1));
    (1..=max)
        .rev()
        .find(|length| {
            let suffix = &bytes[bytes.len() - length..];
            RECEIVE_SIGNATURE.starts_with(suffix) || SEND_SIGNATURE.starts_with(suffix)
        })
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::{find_signature, longest_signature_prefix_suffix, Detector, Direction};

    #[test]
    fn ordinary_output_bypasses_staging_without_missing_split_headers() {
        let mut detector = Detector::default();
        for bytes in [b"normal".as_slice(), b"status * bar", b"hello\x18X"] {
            assert!(detector.passthrough(bytes));
        }
        for cut in 1..=super::RECEIVE_SIGNATURE.len() {
            let (head, tail) = super::RECEIVE_SIGNATURE.split_at(cut);
            assert!(!detector.passthrough(head));
            let (_, transfer) = detector.push(head);
            if !tail.is_empty() {
                assert!(!detector.passthrough(tail));
                assert!(detector.push(tail).1.is_some());
            } else {
                assert!(transfer.is_some());
            }
            assert!(detector.passthrough(b"plain"));
        }
    }

    #[test]
    fn detector_preserves_normal_output_and_split_signatures() {
        let mut detector = Detector::default();
        let (first, found) = detector.push(b"hello **\x18");
        assert_eq!(first, b"hello ");
        assert!(found.is_none());
        let (second, found) = detector.push(b"B00000000000000");
        assert!(second.is_empty());
        assert!(matches!(found, Some((Direction::Download, _))));
    }

    #[test]
    fn detector_identifies_upload_handshake() {
        assert!(matches!(
            find_signature(b"rz\r**\x18B0100"),
            Some((3, Direction::Upload))
        ));
        assert_eq!(longest_signature_prefix_suffix(b"text*"), 1);
    }
}
