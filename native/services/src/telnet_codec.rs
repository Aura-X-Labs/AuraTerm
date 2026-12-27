// ── Telnet IAC (Interpret As Command) stream filter ───────────────────────────

pub(crate) const IAC: u8 = 255; // Interpret As Command
pub(crate) const SB: u8 = 250; // Subnegotiation begin
pub(crate) const SE: u8 = 240; // Subnegotiation end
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
pub(crate) const MAX_SUBNEGOTIATION_LEN: usize = 1024;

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
        Self { cols, rows, ..Self::default() }
    }

    /// Build a filter in RFC 2217 mode, driving `com_port` through the option
    /// 44 handshake.
    pub fn with_com_port(com_port: crate::rfc2217::ComPortState) -> Self {
        Self { com_port: Some(com_port), ..Self::default() }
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
        for byte in self.cols.to_be_bytes().into_iter().chain(self.rows.to_be_bytes()) {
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
        matches!(option, TELNET_BINARY | TELNET_SGA | TELNET_TERMINAL_TYPE | TELNET_NAWS)
    }
}

/// Double every literal `0xFF` so the peer reads it as data instead of `IAC`.
///
/// Telnet's escape rule applies to *everything* leaving the socket that is not
/// itself a command. Skipping it is invisible on ordinary text and then
/// corrupts any 8-bit payload (ZMODEM, a firmware image, a paste of binary
/// data) the moment a `0xFF` shows up.
pub(crate) fn telnet_escape_iac(data: &[u8]) -> Vec<u8> {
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
/// In BINARY mode this is just [`telnet_escape_iac`]. Otherwise the stream is
/// NVT, where a bare CR must be followed by NUL (RFC 854) — without it a peer
/// may read the CR as a line ending nobody asked for. `CR LF` is already a
/// complete NVT line ending and passes through untouched.
pub(crate) fn telnet_escape_outbound(data: &[u8], binary: bool) -> Vec<u8> {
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
