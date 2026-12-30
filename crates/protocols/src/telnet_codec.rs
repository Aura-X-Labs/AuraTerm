//! Stateful Telnet IAC parsing and outbound escaping for terminal and RFC 2217 sessions.

pub const IAC: u8 = 255; // Interpret As Command
pub const SB: u8 = 250; // Subnegotiation begin
pub const SE: u8 = 240; // Subnegotiation end
const WILL: u8 = 251;
const WONT: u8 = 252;
const DO: u8 = 253;
const DONT: u8 = 254;
const TELNET_BINARY: u8 = 0;
const TELNET_ECHO: u8 = 1;
const TELNET_SGA: u8 = 3;
const TELNET_TERMINAL_TYPE: u8 = 24;
const TELNET_NAWS: u8 = 31;
const TERMINAL_TYPE_IS: u8 = 0;
const TERMINAL_TYPE_SEND: u8 = 1;
/// Longest subnegotiation payload kept. The ones we act on (TERMINAL-TYPE,
/// COM-PORT-OPTION) are a few bytes; a longer block is skipped, not buffered.
const MAX_SUBNEGOTIATION_LEN: usize = 1024;

#[derive(Clone, Copy, Default, PartialEq)]
enum TelnetParse {
    /// Copying in-band data.
    #[default]
    Data,
    /// Saw an `IAC` byte; the next byte is a command.
    Iac,
    /// Saw `IAC WILL|WONT|DO|DONT`; the next byte is the option being negotiated.
    Option(u8),
    /// Waiting for the option byte after `IAC SB`.
    SubnegOption,
    /// Inside an `IAC SB ... IAC SE` subnegotiation block.
    Subneg,
    /// Inside a subnegotiation and just saw an `IAC` (next byte is `SE` to end, or escaped data).
    SubnegIac,
}

/// Strips Telnet `IAC` command sequences out of a raw TCP byte stream so option
/// bytes never reach the UTF-8 decoder / terminal (which would otherwise show
/// garbage and break multi-byte decoding), and produces the bytes to write back
/// to the server.
///
/// AuraTerm accepts the small option set needed by interactive shells (binary,
/// echo, suppress-go-ahead, terminal type, and NAWS) and politely refuses all
/// other options. The parser is stateful so commands may straddle read chunks.
pub struct TelnetIacFilter {
    state: TelnetParse,
    subneg_option: Option<u8>,
    subneg_data: Vec<u8>,
    /// The current subnegotiation outgrew [`MAX_SUBNEGOTIATION_LEN`].
    subneg_overflow: bool,
    /// The last in-band byte was a CR, so a NUL next is NVT padding.
    after_cr: bool,
    local_enabled: [bool; 256],
    remote_enabled: [bool; 256],
    /// Options we already volunteered a `WILL` for, so an incoming `DO` is an
    /// answer and must not be answered again (RFC 854 loop avoidance).
    local_offered: [bool; 256],
    /// Options we already asked for with `DO`, for the same reason.
    remote_requested: [bool; 256],
    cols: u16,
    rows: u16,
    /// Present only in RFC 2217 mode. Its presence switches the offered option
    /// set: a serial device server has neither a window nor a terminal type, so
    /// NAWS and TERMINAL-TYPE are dropped in favour of COM-PORT-OPTION.
    com_port: Option<crate::rfc2217::ComPortState>,
}

impl Default for TelnetIacFilter {
    fn default() -> Self {
        Self {
            state: TelnetParse::Data,
            subneg_option: None,
            subneg_data: Vec::new(),
            subneg_overflow: false,
            after_cr: false,
            local_enabled: [false; 256],
            remote_enabled: [false; 256],
            local_offered: [false; 256],
            remote_requested: [false; 256],
            cols: 80,
            rows: 24,
            com_port: None,
        }
    }
}

/// Result of feeding a chunk through [`TelnetIacFilter::push`].
pub struct TelnetFiltered {
    /// In-band data bytes, with all IAC sequences removed.
    pub data: Vec<u8>,
    /// Bytes to write back to the server (negotiation responses); may be empty.
    pub response: Vec<u8>,
}

impl TelnetIacFilter {
    #[cfg(test)]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_window_size(cols: u16, rows: u16) -> Self {
        Self {
            cols,
            rows,
            ..Self::default()
        }
    }

    /// Build a filter in RFC 2217 mode, driving `com_port` through the option
    /// 44 handshake.
    pub fn with_com_port(com_port: crate::rfc2217::ComPortState) -> Self {
        Self {
            com_port: Some(com_port),
            ..Self::default()
        }
    }

    /// Bytes to send immediately after the socket connects.
    ///
    /// Only RFC 2217 sessions open with an unsolicited offer: BINARY in both
    /// directions (a UART stream is 8-bit and must not be mangled by NVT rules),
    /// SGA (no line-at-a-time turn taking), and COM-PORT-OPTION itself. Plain
    /// Telnet keeps its purely reactive behaviour.
    pub fn initial_negotiation(&mut self) -> Vec<u8> {
        if self.com_port.is_none() {
            return Vec::new();
        }

        let mut response = Vec::new();
        for option in [TELNET_BINARY, TELNET_SGA] {
            response.extend_from_slice(&[IAC, WILL, option]);
            self.local_offered[option as usize] = true;
            response.extend_from_slice(&[IAC, DO, option]);
            self.remote_requested[option as usize] = true;
        }
        response.extend_from_slice(&[IAC, WILL, crate::rfc2217::COM_PORT_OPTION]);
        self.local_offered[crate::rfc2217::COM_PORT_OPTION as usize] = true;
        response
    }

    /// Whether outbound data may travel as raw 8-bit bytes. When false the
    /// stream is NVT and CR has to be stuffed with NUL.
    pub fn binary_out(&self) -> bool {
        self.local_enabled[TELNET_BINARY as usize]
    }

    /// Whether BINARY is in effect in both directions.
    pub fn binary_both_ways(&self) -> bool {
        self.local_enabled[TELNET_BINARY as usize] && self.remote_enabled[TELNET_BINARY as usize]
    }

    pub fn com_port(&self) -> Option<&crate::rfc2217::ComPortState> {
        self.com_port.as_ref()
    }

    pub fn com_port_mut(&mut self) -> Option<&mut crate::rfc2217::ComPortState> {
        self.com_port.as_mut()
    }

    pub fn update_window_size(&mut self, cols: u16, rows: u16) -> Vec<u8> {
        self.cols = cols;
        self.rows = rows;
        if self.local_enabled[TELNET_NAWS as usize] {
            self.naws_response()
        } else {
            Vec::new()
        }
    }

    pub fn push(&mut self, chunk: &[u8]) -> TelnetFiltered {
        let mut data = Vec::with_capacity(chunk.len());
        let mut response = Vec::new();

        for &byte in chunk {
            match self.state {
                TelnetParse::Data => {
                    if byte == IAC {
                        self.state = TelnetParse::Iac;
                    } else if byte == 0
                        && self.after_cr
                        && !self.remote_enabled[TELNET_BINARY as usize]
                    {
                        // NVT sends a bare CR as CR NUL (RFC 854); the NUL is
                        // padding. Passed through, it corrupts ZMODEM frames.
                        self.after_cr = false;
                    } else {
                        self.after_cr = byte == b'\r';
                        data.push(byte);
                    }
                }
                TelnetParse::Iac => match byte {
                    IAC => {
                        // Escaped literal 0xFF data byte.
                        data.push(IAC);
                        self.after_cr = false;
                        self.state = TelnetParse::Data;
                    }
                    WILL | WONT | DO | DONT => {
                        self.state = TelnetParse::Option(byte);
                    }
                    SB => {
                        self.subneg_option = None;
                        self.subneg_data.clear();
                        self.subneg_overflow = false;
                        self.state = TelnetParse::SubnegOption;
                    }
                    // Any other 2-byte command (NOP, GA, DM, …): consume and ignore.
                    _ => {
                        self.state = TelnetParse::Data;
                    }
                },
                TelnetParse::Option(verb) => {
                    match verb {
                        DO if self.supports_local(byte) => {
                            let already_enabled = self.local_enabled[byte as usize];
                            // A DO that answers our own WILL needs no reply.
                            let answers_offer = self.local_offered[byte as usize];
                            self.local_enabled[byte as usize] = true;
                            self.local_offered[byte as usize] = false;
                            if !already_enabled && !answers_offer {
                                response.extend_from_slice(&[IAC, WILL, byte]);
                            }
                            if byte == TELNET_NAWS {
                                response.extend_from_slice(&self.naws_response());
                            }
                            if byte == crate::rfc2217::COM_PORT_OPTION {
                                if let Some(com_port) = self.com_port.as_mut() {
                                    response.extend_from_slice(&com_port.on_do());
                                }
                            }
                        }
                        DO => response.extend_from_slice(&[IAC, WONT, byte]),
                        DONT => {
                            // Turning off an enabled option is acknowledged
                            // (RFC 854). A DONT for an option that is already
                            // off, or that refuses our own WILL, is not: that
                            // is what keeps negotiation from looping.
                            if self.local_enabled[byte as usize] {
                                response.extend_from_slice(&[IAC, WONT, byte]);
                            }
                            self.local_enabled[byte as usize] = false;
                            self.local_offered[byte as usize] = false;
                            if byte == crate::rfc2217::COM_PORT_OPTION {
                                if let Some(com_port) = self.com_port.as_mut() {
                                    com_port.on_dont();
                                }
                            }
                        }
                        WILL if supports_remote(byte) => {
                            let already_enabled = self.remote_enabled[byte as usize];
                            let answers_request = self.remote_requested[byte as usize];
                            self.remote_enabled[byte as usize] = true;
                            self.remote_requested[byte as usize] = false;
                            if !already_enabled && !answers_request {
                                response.extend_from_slice(&[IAC, DO, byte]);
                            }
                        }
                        WILL => response.extend_from_slice(&[IAC, DONT, byte]),
                        WONT => {
                            // Same rule as DONT, from the other side.
                            if self.remote_enabled[byte as usize] {
                                response.extend_from_slice(&[IAC, DONT, byte]);
                            }
                            self.remote_enabled[byte as usize] = false;
                            self.remote_requested[byte as usize] = false;
                        }
                        _ => {}
                    }
                    self.state = TelnetParse::Data;
                }
                TelnetParse::SubnegOption => {
                    self.subneg_option = Some(byte);
                    self.state = TelnetParse::Subneg;
                }
                TelnetParse::Subneg => {
                    if byte == IAC {
                        self.state = TelnetParse::SubnegIac;
                    } else {
                        self.push_subneg_byte(byte);
                    }
                }
                TelnetParse::SubnegIac => {
                    if byte == SE {
                        self.finish_subnegotiation(&mut response);
                        self.state = TelnetParse::Data;
                    } else if byte == IAC {
                        self.push_subneg_byte(IAC);
                        self.state = TelnetParse::Subneg;
                    } else {
                        self.state = TelnetParse::Subneg;
                    }
                }
            }
        }

        TelnetFiltered { data, response }
    }

    fn push_subneg_byte(&mut self, byte: u8) {
        if self.subneg_data.len() < MAX_SUBNEGOTIATION_LEN {
            self.subneg_data.push(byte);
        } else {
            self.subneg_overflow = true;
        }
    }

    fn finish_subnegotiation(&mut self, response: &mut Vec<u8>) {
        if self.subneg_overflow {
            // Truncated, so not something we can act on safely.
            self.subneg_option = None;
            self.subneg_data.clear();
            self.subneg_overflow = false;
            return;
        }

        if self.subneg_option == Some(TELNET_TERMINAL_TYPE)
            && self.local_enabled[TELNET_TERMINAL_TYPE as usize]
            && self.subneg_data.first() == Some(&TERMINAL_TYPE_SEND)
        {
            response.extend_from_slice(&[IAC, SB, TELNET_TERMINAL_TYPE, TERMINAL_TYPE_IS]);
            response.extend_from_slice(b"xterm-256color");
            response.extend_from_slice(&[IAC, SE]);
        }

        if self.subneg_option == Some(crate::rfc2217::COM_PORT_OPTION) {
            // `subneg_data` already has `IAC IAC` collapsed back to a single
            // 0xFF by the parser above, which is what the codec expects.
            if let Some(com_port) = self.com_port.as_mut() {
                com_port.handle_subnegotiation(&self.subneg_data);
            }
        }

        self.subneg_option = None;
        self.subneg_data.clear();
    }

    fn naws_response(&self) -> Vec<u8> {
        let mut response = vec![IAC, SB, TELNET_NAWS];
        for byte in self
            .cols
            .to_be_bytes()
            .into_iter()
            .chain(self.rows.to_be_bytes())
        {
            response.push(byte);
            if byte == IAC {
                response.push(IAC);
            }
        }
        response.extend_from_slice(&[IAC, SE]);
        response
    }
}

impl TelnetIacFilter {
    fn supports_local(&self, option: u8) -> bool {
        if self.com_port.is_some() {
            // A device server has no window and no terminal type; offering NAWS
            // or TERMINAL-TYPE there only puts noise on the wire and confuses
            // some older firmware.
            return matches!(
                option,
                TELNET_BINARY | TELNET_SGA | crate::rfc2217::COM_PORT_OPTION
            );
        }
        matches!(
            option,
            TELNET_BINARY | TELNET_SGA | TELNET_TERMINAL_TYPE | TELNET_NAWS
        )
    }
}

/// Double every literal `0xFF` so the peer reads it as data instead of `IAC`.
///
/// Telnet's escape rule applies to *everything* leaving the socket that is not
/// itself a command. Skipping it is invisible on ordinary text and then
/// corrupts any 8-bit payload (ZMODEM, a firmware image, a paste of binary
/// data) the moment a `0xFF` shows up.
fn telnet_escape_iac(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    for &byte in data {
        out.push(byte);
        if byte == IAC {
            out.push(IAC);
        }
    }
    out
}

/// Escape user data for a Telnet stream.
///
/// In BINARY mode this is just `telnet_escape_iac`. Otherwise the stream is
/// NVT, where a bare CR must be followed by NUL (RFC 854) — without it a peer
/// may read the CR as a line ending nobody asked for. `CR LF` is already a
/// complete NVT line ending and passes through untouched.
pub fn telnet_escape_outbound(data: &[u8], binary: bool) -> Vec<u8> {
    if binary {
        return telnet_escape_iac(data);
    }

    let mut out = Vec::with_capacity(data.len() + 8);
    let mut index = 0;
    while index < data.len() {
        match data[index] {
            IAC => out.extend_from_slice(&[IAC, IAC]),
            b'\r' => {
                out.push(b'\r');
                if data.get(index + 1) == Some(&b'\n') {
                    out.push(b'\n');
                    index += 1;
                } else {
                    // A CR that ends the chunk gets a NUL even if an LF opens
                    // the next one. Receivers discard NUL, so the worst case is
                    // one ignored byte.
                    out.push(0);
                }
            }
            byte => out.push(byte),
        }
        index += 1;
    }
    out
}

fn supports_remote(option: u8) -> bool {
    matches!(option, TELNET_BINARY | TELNET_ECHO | TELNET_SGA)
}

#[cfg(test)]
mod tests {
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
}
