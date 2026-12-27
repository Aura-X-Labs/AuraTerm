//! Shared low-level utilities used across transport modules and persistence.

use crate::ServiceContext;
use std::fs;
use std::io::Write;
use std::path::Path;

use crate::{PtyExitEvent, PtyOutputEvent};
pub use auraterm_session_core::pending_starts::{
    PendingStarts, StartTicket, CLOSED_WHILE_CONNECTING,
};

/// Incremental UTF-8 stream decoder.
///
/// Transport byte streams (local PTY, SSH, serial, telnet) are read in
/// fixed-size chunks, so a single multi-byte UTF-8 character — CJK text, emoji,
/// box-drawing glyphs — can be split across two reads. Decoding each chunk
/// independently with `String::from_utf8_lossy` turns the split bytes into
/// `U+FFFD` replacement characters and visibly corrupts the output.
///
/// `Utf8StreamDecoder` keeps any trailing bytes that form an *incomplete*
/// multi-byte sequence and prepends them to the next chunk, so characters that
/// straddle a read boundary decode correctly. Genuinely invalid bytes are still
/// replaced with `U+FFFD`, matching the previous lossy behaviour.
#[derive(Default)]
pub struct Utf8StreamDecoder {
    /// Trailing bytes of an incomplete multi-byte sequence (at most 3 bytes).
    remainder: Vec<u8>,
}

impl Utf8StreamDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Decode a freshly read chunk, returning the portion that forms complete
    /// UTF-8. Incomplete trailing bytes are buffered for the next call.
    pub fn push(&mut self, chunk: &[u8]) -> String {
        if self.remainder.is_empty() && chunk.is_empty() {
            return String::new();
        }

        // Combine any leftover bytes from the previous chunk with the new one.
        let buf: Vec<u8> = if self.remainder.is_empty() {
            chunk.to_vec()
        } else {
            let mut combined = std::mem::take(&mut self.remainder);
            combined.extend_from_slice(chunk);
            combined
        };

        let mut out = String::with_capacity(buf.len());
        let mut start = 0;

        loop {
            match std::str::from_utf8(&buf[start..]) {
                Ok(valid) => {
                    out.push_str(valid);
                    break;
                }
                Err(error) => {
                    let valid_up_to = error.valid_up_to();
                    // SAFETY: `valid_up_to()` guarantees this slice is valid UTF-8.
                    out.push_str(unsafe {
                        std::str::from_utf8_unchecked(&buf[start..start + valid_up_to])
                    });

                    match error.error_len() {
                        // Incomplete sequence at the end: stash for the next chunk.
                        None => {
                            self.remainder
                                .extend_from_slice(&buf[start + valid_up_to..]);
                            break;
                        }
                        // Genuinely invalid bytes: emit a replacement char and skip them.
                        Some(invalid_len) => {
                            out.push('\u{FFFD}');
                            start += valid_up_to + invalid_len;
                        }
                    }
                }
            }
        }

        out
    }
}

/// Atomically write `content` to `path`.
///
/// Writes to a temp file in the same directory, fsyncs it, then renames it over
/// the destination. This prevents a crash or power loss mid-write from leaving a
/// truncated/corrupt file — important for frequently-rewritten state such as
/// `settings.json` (workspace persistence) and `connections.json`.
pub fn write_atomic(path: &Path, content: &str) -> Result<(), String> {
    write_atomic_bytes(path, content.as_bytes(), false)
}

/// [`write_atomic`] for secrets (credential store, device key, encrypted sync
/// state): the temp file is created owner-only (0600 on unix) *before* any
/// byte is written, so the data is never readable by others, not even while
/// it is still being written.
pub fn write_private_atomic(path: &Path, content: &[u8]) -> Result<(), String> {
    write_atomic_bytes(path, content, true)
}

fn write_atomic_bytes(path: &Path, content: &[u8], private: bool) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("Invalid file path (no parent): {}", path.display()))?;
    let file_name = path
        .file_name()
        .and_then(|value| value.to_str())
        .ok_or_else(|| format!("Invalid file name: {}", path.display()))?;

    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    let tmp_path = parent.join(format!(".{file_name}.tmp-{}-{nonce}", std::process::id()));

    let mut options = fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(not(unix))]
    let _ = private;
    let mut tmp_file = options
        .open(&tmp_path)
        .map_err(|error| format!("Failed to open temp file: {error}"))?;

    let written = tmp_file
        .write_all(content)
        .map_err(|error| format!("Failed to write temp file: {error}"))
        .and_then(|()| {
            tmp_file
                .sync_all()
                .map_err(|error| format!("Failed to flush temp file: {error}"))
        });
    drop(tmp_file);
    if let Err(error) = written {
        let _ = fs::remove_file(&tmp_path);
        return Err(error);
    }

    fs::rename(&tmp_path, path).map_err(|error| {
        let _ = fs::remove_file(&tmp_path);
        format!("Failed to atomically replace file: {error}")
    })?;

    Ok(())
}

/// Build the per-session name for a streaming native event (`<base>:<id>`).
///
/// Per-session events (`pty-output`, `pty-exit`, `ssh-connected`, …) used to be
/// emitted under a single global name, so every mounted `TerminalComponent`
/// received every event and discarded the ones whose `id` did not match. With N
/// open panes/tabs that is an O(N) wake-up for *every* output chunk on the hot
/// path. Suffixing the session id makes each event reach only the owning
/// component's listener, which subscribes to `<base>:<its-own-id>`.
///
/// Keep the separator in sync with the native event router.
pub fn session_event(base: &str, id: &str) -> String {
    format!("{base}:{id}")
}

/// Process one raw terminal stream chunk through the optional Zmodem router,
/// the shared streaming UTF-8 decoder, and the per-session output event.
/// Protocol response bytes are returned to the transport-specific writer.
pub fn pump_stream_chunk(
    app: &ServiceContext,
    id: &str,
    decoder: &mut Utf8StreamDecoder,
    chunk: &[u8],
    zmodem: &crate::zmodem::ZmodemState,
) -> (String, Vec<u8>) {
    let processed = zmodem.process_incoming(app, id, chunk);
    let output = decoder.push(&processed.terminal);
    if !output.is_empty() {
        let _ = app.emit(
            &session_event("pty-output", id),
            PtyOutputEvent {
                id: id.to_string(),
                data: output.clone(),
            },
        );
    }
    (output, processed.response)
}

/// Emit a `pty-exit:<id>` event signalling the session ended (clean close,
/// read/write error, or timeout). Shared by the simple transport read loops.
pub fn emit_pty_exit(app: &ServiceContext, id: &str, message: impl Into<String>) {
    let _ = app.emit(
        &session_event("pty-exit", id),
        PtyExitEvent {
            id: id.to_string(),
            message: message.into(),
        },
    );
}

include!("telnet_codec.rs");

#[cfg(test)]
mod tests {
    use super::session_event;
    use super::Utf8StreamDecoder;
    use super::{
        telnet_escape_iac, telnet_escape_outbound, TelnetIacFilter, DO, DONT, IAC,
        MAX_SUBNEGOTIATION_LEN, SB, SE, TELNET_BINARY, TELNET_ECHO, TELNET_NAWS, TELNET_SGA,
        TELNET_TERMINAL_TYPE, TERMINAL_TYPE_SEND, WILL, WONT,
    };
    use crate::rfc2217::{
        subnegotiation, ComPortState, COM_PORT_OPTION, SET_BAUDRATE, SET_DATASIZE,
    };
    use crate::serial_params::{SerialFlowControl, SerialParams, SerialParity};

    #[test]
    fn session_event_appends_id_suffix() {
        assert_eq!(session_event("pty-output", "tab-0"), "pty-output:tab-0");
        assert_eq!(session_event("pty-exit", "tab-12"), "pty-exit:tab-12");
    }

    #[test]
    fn decodes_ascii_in_one_chunk() {
        let mut decoder = Utf8StreamDecoder::new();
        assert_eq!(decoder.push(b"hello"), "hello");
    }

    #[test]
    fn reassembles_multibyte_char_split_across_chunks() {
        // "中" is 0xE4 0xB8 0xAD in UTF-8.
        let bytes = "中".as_bytes();
        let mut decoder = Utf8StreamDecoder::new();
        // First two bytes arrive: incomplete, nothing emitted yet.
        assert_eq!(decoder.push(&bytes[..2]), "");
        // Final byte completes the character.
        assert_eq!(decoder.push(&bytes[2..]), "中");
    }

    #[test]
    fn reassembles_emoji_split_byte_by_byte() {
        // "😀" is a 4-byte sequence (U+1F600).
        let bytes = "😀".as_bytes();
        assert_eq!(bytes.len(), 4);
        let mut decoder = Utf8StreamDecoder::new();
        let mut out = String::new();
        for b in bytes {
            out.push_str(&decoder.push(&[*b]));
        }
        assert_eq!(out, "😀");
    }

    #[test]
    fn handles_mixed_ascii_and_split_multibyte() {
        let text = "ab中文cd";
        let bytes = text.as_bytes();
        let mut decoder = Utf8StreamDecoder::new();
        let mut out = String::new();
        // Split at an awkward boundary inside the first multibyte char.
        let split = 3; // 'a','b', then first byte of '中'
        out.push_str(&decoder.push(&bytes[..split]));
        out.push_str(&decoder.push(&bytes[split..]));
        assert_eq!(out, text);
    }

    #[test]
    fn replaces_genuinely_invalid_bytes() {
        let mut decoder = Utf8StreamDecoder::new();
        // 0xFF is never valid in UTF-8; it should become a replacement char,
        // and surrounding ASCII must survive.
        let out = decoder.push(&[b'a', 0xFF, b'b']);
        assert_eq!(out, "a\u{FFFD}b");
    }

    #[test]
    fn empty_chunk_yields_empty_string() {
        let mut decoder = Utf8StreamDecoder::new();
        assert_eq!(decoder.push(b""), "");
    }

    #[test]
    fn telnet_passes_plain_data_through() {
        let mut filter = TelnetIacFilter::new();
        let out = filter.push(b"hello world");
        assert_eq!(out.data, b"hello world");
        assert!(out.response.is_empty());
    }

    #[test]
    fn telnet_unescapes_doubled_iac_to_literal_ff() {
        let mut filter = TelnetIacFilter::new();
        // IAC IAC is the wire encoding of a literal 0xFF data byte.
        let out = filter.push(&[b'a', IAC, IAC, b'b']);
        assert_eq!(out.data, vec![b'a', 0xFF, b'b']);
        assert!(out.response.is_empty());
    }

    #[test]
    fn telnet_refuses_do_with_wont() {
        let mut filter = TelnetIacFilter::new();
        // Unknown options are refused.
        let out = filter.push(&[IAC, DO, 42]);
        assert!(out.data.is_empty());
        assert_eq!(out.response, vec![IAC, WONT, 42]);
    }

    #[test]
    fn telnet_refuses_will_with_dont() {
        let mut filter = TelnetIacFilter::new();
        let out = filter.push(&[IAC, WILL, 42]);
        assert!(out.data.is_empty());
        assert_eq!(out.response, vec![IAC, DONT, 42]);
    }

    #[test]
    fn telnet_does_not_reply_to_wont_dont() {
        let mut filter = TelnetIacFilter::new();
        let out = filter.push(&[IAC, WONT, 1, IAC, DONT, 3]);
        assert!(out.data.is_empty());
        assert!(out.response.is_empty());
    }

    #[test]
    fn telnet_acknowledges_dont_and_wont_for_enabled_options() {
        let mut filter = TelnetIacFilter::new();
        filter.push(&[IAC, DO, TELNET_NAWS, IAC, WILL, TELNET_ECHO]);
        // Turning off an option that is on must be acknowledged (RFC 854),
        // or the server waits for an answer that never comes.
        let out = filter.push(&[IAC, DONT, TELNET_NAWS, IAC, WONT, TELNET_ECHO]);
        assert_eq!(
            out.response,
            vec![IAC, WONT, TELNET_NAWS, IAC, DONT, TELNET_ECHO]
        );
        // Once off, a repeat is not answered again (no negotiation loop).
        let again = filter.push(&[IAC, DONT, TELNET_NAWS, IAC, WONT, TELNET_ECHO]);
        assert!(again.response.is_empty());
        // NAWS is off, so a resize no longer reports the window.
        assert!(filter.update_window_size(100, 30).is_empty());
    }

    #[test]
    fn telnet_does_not_answer_a_refusal_of_its_own_offer() {
        let mut filter =
            TelnetIacFilter::with_com_port(ComPortState::new(SerialParams::default(), false));
        filter.initial_negotiation();
        // We offered WILL/DO BINARY; DONT/WONT here is the peer saying no.
        let out = filter.push(&[IAC, DONT, TELNET_BINARY, IAC, WONT, TELNET_BINARY]);
        assert!(out.response.is_empty());
    }

    #[test]
    fn telnet_drops_the_nul_after_cr_outside_binary_mode() {
        let mut filter = TelnetIacFilter::new();
        // RFC 854: a bare CR travels as CR NUL. The NUL is padding, not data,
        // and left in it corrupts ZMODEM frames received over Telnet.
        assert_eq!(filter.push(b"a\r\0b\r\nc").data, b"a\rb\r\nc");
        // The pair can straddle two reads.
        assert_eq!(filter.push(b"x\r").data, b"x\r");
        assert_eq!(filter.push(b"\0y").data, b"y");
        // A NUL that does not follow CR is data.
        assert_eq!(filter.push(b"\0").data, b"\0");
    }

    #[test]
    fn telnet_keeps_the_nul_after_cr_in_binary_mode() {
        let mut filter = TelnetIacFilter::new();
        filter.push(&[IAC, WILL, TELNET_BINARY]);
        assert_eq!(filter.push(b"\r\0").data, b"\r\0");
    }

    #[test]
    fn telnet_bounds_the_subnegotiation_buffer() {
        let mut filter = TelnetIacFilter::new();
        filter.push(&[IAC, DO, TELNET_TERMINAL_TYPE]);
        // A peer that opens a subnegotiation and never closes it must not
        // make us buffer without limit.
        filter.push(&[IAC, SB, TELNET_TERMINAL_TYPE, TERMINAL_TYPE_SEND]);
        for _ in 0..64 {
            filter.push(&[b'z'; 4096]);
        }
        assert!(filter.subneg_data.len() <= MAX_SUBNEGOTIATION_LEN);
        // An oversized block is discarded rather than acted on, and the stream
        // carries on after it.
        let out = filter.push(&[IAC, SE, b'o', b'k']);
        assert!(out.response.is_empty());
        assert_eq!(out.data, b"ok");
    }

    #[test]
    fn telnet_strips_subnegotiation_block() {
        let mut filter = TelnetIacFilter::new();
        // IAC SB <option> <payload...> IAC SE, wrapped in data.
        let out = filter.push(&[b'x', IAC, SB, 24, 0, b'A', b'B', IAC, SE, b'y']);
        assert_eq!(out.data, b"xy");
        assert!(out.response.is_empty());
    }

    #[test]
    fn telnet_handles_sequence_split_across_pushes() {
        let mut filter = TelnetIacFilter::new();
        // An unsupported option split across reads is still refused.
        let first = filter.push(&[b'a', IAC]);
        assert_eq!(first.data, b"a");
        assert!(first.response.is_empty());
        let second = filter.push(&[DO, 42, b'b']);
        assert_eq!(second.data, b"b");
        assert_eq!(second.response, vec![IAC, WONT, 42]);
    }

    #[test]
    fn telnet_accepts_echo_and_reports_window_size() {
        let mut filter = TelnetIacFilter::with_window_size(120, 40);
        let echo = filter.push(&[IAC, WILL, TELNET_ECHO]);
        assert_eq!(echo.response, vec![IAC, DO, TELNET_ECHO]);

        let naws = filter.push(&[IAC, DO, TELNET_NAWS]);
        assert_eq!(
            naws.response,
            vec![
                IAC,
                WILL,
                TELNET_NAWS,
                IAC,
                SB,
                TELNET_NAWS,
                0,
                120,
                0,
                40,
                IAC,
                SE
            ],
        );
        assert_eq!(
            filter.update_window_size(132, 50),
            vec![IAC, SB, TELNET_NAWS, 0, 132, 0, 50, IAC, SE],
        );
    }

    #[test]
    fn telnet_answers_terminal_type_subnegotiation() {
        let mut filter = TelnetIacFilter::new();
        assert_eq!(
            filter.push(&[IAC, DO, TELNET_TERMINAL_TYPE]).response,
            vec![IAC, WILL, TELNET_TERMINAL_TYPE],
        );
        let response = filter
            .push(&[IAC, SB, TELNET_TERMINAL_TYPE, TERMINAL_TYPE_SEND, IAC, SE])
            .response;
        let mut expected = vec![IAC, SB, TELNET_TERMINAL_TYPE, 0];
        expected.extend_from_slice(b"xterm-256color");
        expected.extend_from_slice(&[IAC, SE]);
        assert_eq!(response, expected);
    }
    // ── Outbound escaping ────────────────────────────────────────────────────

    #[test]
    fn escapes_literal_ff_on_the_way_out() {
        assert_eq!(
            telnet_escape_iac(&[b'a', 0xFF, b'b']),
            vec![b'a', IAC, IAC, b'b']
        );
    }

    #[test]
    fn stuffs_bare_cr_with_nul_outside_binary_mode() {
        // NVT rules: a bare CR needs a following NUL, but CR LF is already a
        // complete line ending and must pass through untouched.
        assert_eq!(
            telnet_escape_outbound(b"a\rb", false),
            vec![b'a', b'\r', 0, b'b']
        );
        assert_eq!(telnet_escape_outbound(b"a\r\nb", false), b"a\r\nb".to_vec());
        // In binary mode the byte stream is passed through as-is.
        assert_eq!(telnet_escape_outbound(b"a\rb", true), b"a\rb".to_vec());
    }

    #[test]
    fn escapes_ff_in_both_modes() {
        assert_eq!(telnet_escape_outbound(&[0xFF], true), vec![IAC, IAC]);
        assert_eq!(telnet_escape_outbound(&[0xFF], false), vec![IAC, IAC]);
    }

    // ── RFC 2217 (com-port) profile ──────────────────────────────────────────

    fn com_port_filter() -> TelnetIacFilter {
        TelnetIacFilter::with_com_port(ComPortState::new(
            SerialParams {
                baud_rate: 115200,
                data_bits: 8,
                stop_bits: 1,
                parity: SerialParity::None,
                flow_control: SerialFlowControl::None,
            },
            false,
        ))
    }

    #[test]
    fn com_port_opens_with_binary_sga_and_option_44() {
        let mut filter = com_port_filter();
        assert_eq!(
            filter.initial_negotiation(),
            vec![
                IAC,
                WILL,
                TELNET_BINARY,
                IAC,
                DO,
                TELNET_BINARY,
                IAC,
                WILL,
                TELNET_SGA,
                IAC,
                DO,
                TELNET_SGA,
                IAC,
                WILL,
                COM_PORT_OPTION,
            ],
        );
    }

    #[test]
    fn com_port_mode_refuses_naws_and_terminal_type() {
        // A device server has no window and no terminal type; offering them
        // only puts noise on the wire.
        let mut filter = com_port_filter();
        assert_eq!(
            filter.push(&[IAC, DO, TELNET_NAWS]).response,
            vec![IAC, WONT, TELNET_NAWS],
        );
        assert_eq!(
            filter.push(&[IAC, DO, TELNET_TERMINAL_TYPE]).response,
            vec![IAC, WONT, TELNET_TERMINAL_TYPE],
        );
    }

    #[test]
    fn do_answering_our_offer_sends_the_parameter_block_not_another_will() {
        let mut filter = com_port_filter();
        filter.initial_negotiation();

        let response = filter.push(&[IAC, DO, COM_PORT_OPTION]).response;

        // The DO answers a WILL we already sent, so repeating it would bounce
        // negotiation back and forth (RFC 854 loop avoidance).
        assert!(!response.starts_with(&[IAC, WILL, COM_PORT_OPTION]));
        assert!(response.starts_with(&subnegotiation(SET_BAUDRATE, &115200u32.to_be_bytes(),)));
        assert!(filter.com_port().expect("com port").negotiated());
    }

    #[test]
    fn binary_flags_track_both_directions() {
        let mut filter = com_port_filter();
        filter.initial_negotiation();
        assert!(!filter.binary_out());

        // Server accepts our WILL BINARY: outbound is now 8-bit clean.
        filter.push(&[IAC, DO, TELNET_BINARY]);
        assert!(filter.binary_out());
        assert!(!filter.binary_both_ways());

        // Server also offers BINARY inbound. It answers our DO, so we must not
        // send another one.
        let response = filter.push(&[IAC, WILL, TELNET_BINARY]).response;
        assert!(response.is_empty());
        assert!(filter.binary_both_ways());
    }

    #[test]
    fn com_port_subnegotiation_survives_a_split_read() {
        let mut filter = com_port_filter();
        filter.initial_negotiation();
        filter.push(&[IAC, DO, COM_PORT_OPTION]);

        // 101 SET-BAUDRATE = 9600, arriving in two chunks.
        filter.push(&[IAC, SB, COM_PORT_OPTION, SET_BAUDRATE + 100, 0, 0]);
        let out = filter.push(&[0x25, 0x80, IAC, SE]);

        assert!(out.data.is_empty());
        let com_port = filter.com_port().expect("com port");
        assert_eq!(com_port.effective().baud_rate, 9600);
        assert_eq!(com_port.requested().baud_rate, 115200);
    }

    #[test]
    fn com_port_unescapes_doubled_ff_inside_a_subnegotiation() {
        let mut filter = com_port_filter();
        filter.initial_negotiation();
        filter.push(&[IAC, DO, COM_PORT_OPTION]);

        // A server reporting 255 baud has to double the 0xFF; the framing layer
        // collapses it before the codec sees the value.
        filter.push(&subnegotiation(SET_BAUDRATE, &255u32.to_be_bytes()));
        assert_eq!(
            filter.com_port().expect("com port").effective().baud_rate,
            255
        );
    }

    #[test]
    fn dont_on_option_44_degrades_instead_of_failing() {
        let mut filter = com_port_filter();
        filter.initial_negotiation();

        let out = filter.push(&[IAC, DONT, COM_PORT_OPTION, b'h', b'i']);

        // Refusing the option must not cost us the data stream.
        assert_eq!(out.data, b"hi");
        let com_port = filter.com_port().expect("com port");
        assert!(com_port.settled());
        assert!(!com_port.negotiated());
    }

    #[test]
    fn plain_telnet_still_offers_naws_and_sends_no_opening_bytes() {
        // The com-port profile must not leak into ordinary Telnet sessions.
        let mut filter = TelnetIacFilter::with_window_size(80, 24);
        assert!(filter.initial_negotiation().is_empty());
        assert_eq!(
            filter.push(&[IAC, DO, TELNET_NAWS]).response,
            vec![
                IAC,
                WILL,
                TELNET_NAWS,
                IAC,
                SB,
                TELNET_NAWS,
                0,
                80,
                0,
                24,
                IAC,
                SE
            ],
        );
    }

    #[test]
    fn data_size_reply_updates_the_effective_frame() {
        let mut filter = com_port_filter();
        filter.initial_negotiation();
        filter.push(&[IAC, DO, COM_PORT_OPTION]);
        filter.push(&subnegotiation(SET_DATASIZE + 100, &[7]));
        assert_eq!(
            filter.com_port().expect("com port").effective().data_bits,
            7
        );
    }

    #[test]
    fn private_atomic_write_replaces_the_file_owner_only_and_leaves_no_temp_file() {
        let dir = std::env::temp_dir().join(format!("auraterm-atomic-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("secret.enc");
        std::fs::write(&path, b"old contents that are longer").unwrap();

        super::write_private_atomic(&path, b"new").unwrap();

        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.file_name())
            .collect();
        assert_eq!(leftovers, vec![std::ffi::OsString::from("secret.enc")]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
