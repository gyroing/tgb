use std::collections::VecDeque;
use std::io::{self, Write};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TermEvent {
    ToggleLang,         // Ctrl+Space (0x00 / CSI 32;5u / CSI 27;5;32~)
    ToggleTextMode,     // Ctrl+T (0x14) or F2 (global PIX <-> TXT switch)
    ForceRedraw,        // Ctrl+L (0x0c)
    CtrlC,              // Ctrl+C (0x03)
    QuitApp,            // Ctrl+Q (0x11)
    ClearLine,          // Ctrl+U (0x15) in URL/Input bars
    Escape,             // Standalone Esc
    Enter,              // CR / LF
    Backspace,          // 0x7F / 0x08
    Delete,             // CSI 3~
    TabKey,             // 0x09
    ArrowUp,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    Home,
    End,
    PageUp,
    PageDown,
    Scroll(i32),
    Click(usize, usize),
    RightClick(usize, usize),
    BracketedPaste(String),
    Char(char),

    // Strict Alt+Shift Browser Bindings
    TabNew,             // Alt+Shift+T
    TabClose,           // Alt+Shift+W
    TabNext,            // Alt+Shift+] / Alt+Shift+} / Alt+Shift+Right
    TabPrev,            // Alt+Shift+[ / Alt+Shift+{ / Alt+Shift+Left
    TabSelect(usize),   // Alt+Shift+1..8 (or !@#$%^&*)
    TabSelectLast,      // Alt+Shift+9 (or ()
    TabDuplicate,       // Alt+Shift+D
    TabMute,            // Alt+Shift+M
    ContextMenu,        // Alt+Shift+R
    CopyRealText,       // Alt+Shift+C
    CutRealText,        // Alt+Shift+X
    PasteSafe,          // Alt+Shift+V
    OpenHistory,        // Alt+Shift+H
    OpenBookmarks,      // Alt+Shift+B
    AddBookmark,        // Alt+Shift+K
    OpenUrlBar,         // Alt+Shift+L
    NavBack,            // Alt+Shift+< / Alt+Shift+,
    NavForward,         // Alt+Shift+> / Alt+Shift+.
    NavReload,          // Alt+Shift+G
    NavStop,            // Alt+Shift+P
    OpenDownloads,      // Alt+Shift+J
    OpenUpload,         // Alt+Shift+U
    SaveHtml,           // Alt+Shift+S
    SaveResource,       // Alt+Shift+E
    ToggleWasmServer,   // Alt+Shift+O
    FindInPage,         // Alt+Shift+F
    FindNext,           // Alt+Shift+N
    ZoomIn,             // Alt+Shift+= / Alt+Shift++
    ZoomOut,            // Alt+Shift+- / Alt+Shift+_
    ZoomReset,          // Alt+Shift+0 / Alt+Shift+)
    ToggleColorMono,    // Alt+Shift+Y
    ToggleUserAgent,    // Alt+Shift+A
    OpenHelpHtml,       // Alt+Shift+F1 / Alt+Shift+?
    OpenImageAlbum,     // Alt+Shift+I
}

pub struct TermGuard {
    saved: libc::termios,
    active: bool,
}

impl TermGuard {
    pub fn enter() -> Self {
        let mut saved: libc::termios = unsafe { std::mem::zeroed() };
        let active = unsafe {
            if libc::tcgetattr(libc::STDIN_FILENO, &mut saved) == 0 {
                let mut raw = saved;
                libc::cfmakeraw(&mut raw);
                libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &raw) == 0
            } else {
                false
            }
        };
        // Alt screen, hide cursor, SGR mouse (1000+1006), Bracketed Paste (2004), PC BiDi off (8l)
        let _ = io::stdout().write_all(
            b"\x1b[?1049h\x1b[?25l\x1b[?1000h\x1b[?1006h\x1b[?2004h\x1b[8l",
        );
        let _ = io::stdout().flush();
        Self { saved, active }
    }
}

impl Drop for TermGuard {
    fn drop(&mut self) {
        let _ = io::stdout().write_all(
            b"\x1b[8h\x1b[0m\x1b[?2004l\x1b[?1006l\x1b[?1000l\x1b[?25h\x1b[?1049l",
        );
        let _ = io::stdout().flush();
        if self.active {
            unsafe {
                libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &self.saved);
            }
        }
    }
}

pub fn terminal_size() -> (usize, usize) {
    for fd in [libc::STDOUT_FILENO, libc::STDIN_FILENO, libc::STDERR_FILENO] {
        unsafe {
            let mut ws: libc::winsize = std::mem::zeroed();
            if libc::ioctl(fd, libc::TIOCGWINSZ as _, &mut ws) == 0
                && ws.ws_col > 0
                && ws.ws_row > 0
            {
                return (ws.ws_col as usize, ws.ws_row as usize);
            }
        }
    }
    (80, 24)
}

fn map_alt_shift_codepoint(cp: u32) -> Option<TermEvent> {
    let ch = char::from_u32(cp)?;
    match ch {
        'T' | 't' => Some(TermEvent::TabNew),
        'W' | 'w' => Some(TermEvent::TabClose),
        ']' | '}' => Some(TermEvent::TabNext),
        '[' | '{' => Some(TermEvent::TabPrev),
        '1' | '!' => Some(TermEvent::TabSelect(1)),
        '2' | '@' => Some(TermEvent::TabSelect(2)),
        '3' | '#' => Some(TermEvent::TabSelect(3)),
        '4' | '$' => Some(TermEvent::TabSelect(4)),
        '5' | '%' => Some(TermEvent::TabSelect(5)),
        '6' | '^' => Some(TermEvent::TabSelect(6)),
        '7' | '&' => Some(TermEvent::TabSelect(7)),
        '8' | '*' => Some(TermEvent::TabSelect(8)),
        '9' | '(' => Some(TermEvent::TabSelectLast),
        'D' | 'd' => Some(TermEvent::TabDuplicate),
        'M' | 'm' => Some(TermEvent::TabMute),
        'R' | 'r' => Some(TermEvent::ContextMenu),
        'C' | 'c' => Some(TermEvent::CopyRealText),
        'X' | 'x' => Some(TermEvent::CutRealText),
        'V' | 'v' => Some(TermEvent::PasteSafe),
        'H' | 'h' => Some(TermEvent::OpenHistory),
        'B' | 'b' => Some(TermEvent::OpenBookmarks),
        'K' | 'k' => Some(TermEvent::AddBookmark),
        'L' | 'l' => Some(TermEvent::OpenUrlBar),
        '<' | ',' => Some(TermEvent::NavBack),
        '>' | '.' => Some(TermEvent::NavForward),
        'G' | 'g' => Some(TermEvent::NavReload),
        'P' | 'p' => Some(TermEvent::NavStop),
        'J' | 'j' => Some(TermEvent::OpenDownloads),
        'U' | 'u' => Some(TermEvent::OpenUpload),
        'S' | 's' => Some(TermEvent::SaveHtml),
        'E' | 'e' => Some(TermEvent::SaveResource),
        'O' | 'o' => Some(TermEvent::ToggleWasmServer),
        'F' | 'f' => Some(TermEvent::FindInPage),
        'N' | 'n' => Some(TermEvent::FindNext),
        '+' | '=' => Some(TermEvent::ZoomIn),
        '-' | '_' => Some(TermEvent::ZoomOut),
        '0' | ')' => Some(TermEvent::ZoomReset),
        'Y' | 'y' => Some(TermEvent::ToggleColorMono),
        'A' | 'a' => Some(TermEvent::ToggleUserAgent),
        'I' | 'i' => Some(TermEvent::OpenImageAlbum),
        '?' | '/' => Some(TermEvent::OpenHelpHtml),
        _ => None,
    }
}

fn map_plain_codepoint(cp: u32) -> Option<TermEvent> {
    match cp {
        13 | 10 => Some(TermEvent::Enter),
        9 => Some(TermEvent::TabKey),
        27 => Some(TermEvent::Escape),
        127 | 8 => Some(TermEvent::Backspace),
        c if c >= 32 => char::from_u32(c).map(TermEvent::Char),
        _ => None,
    }
}

pub struct InputReader {
    buf: Vec<u8>,
    queue: VecDeque<TermEvent>,
    in_paste: bool,
    paste_buf: Vec<u8>,
    esc_since: Option<Instant>,
}

impl InputReader {
    pub fn new() -> Self {
        Self {
            buf: Vec::with_capacity(4096),
            queue: VecDeque::new(),
            in_paste: false,
            paste_buf: Vec::new(),
            esc_since: None,
        }
    }

    pub fn poll_event(&mut self) -> Option<TermEvent> {
        self.read_available();
        self.parse_buffer();
        self.queue.pop_front()
    }

    fn read_available(&mut self) {
        loop {
            let mut pfd = libc::pollfd {
                fd: libc::STDIN_FILENO,
                events: libc::POLLIN,
                revents: 0,
            };
            let ready = unsafe { libc::poll(&mut pfd, 1, 0) };
            if ready <= 0 || (pfd.revents & libc::POLLIN) == 0 {
                break;
            }
            let mut tmp = [0u8; 2048];
            let n = unsafe {
                libc::read(
                    libc::STDIN_FILENO,
                    tmp.as_mut_ptr() as *mut _,
                    tmp.len(),
                )
            };
            if n <= 0 {
                break;
            }
            self.buf.extend_from_slice(&tmp[..n as usize]);
        }
    }

    fn parse_buffer(&mut self) {
        while !self.buf.is_empty() {
            // 1. Inside Bracketed Paste mode: accumulate until ESC[201~
            if self.in_paste {
                if let Some(pos) = find_subslice(&self.buf, b"\x1b[201~") {
                    self.paste_buf.extend_from_slice(&self.buf[..pos]);
                    self.buf.drain(..pos + 6);
                    self.in_paste = false;
                    let text = String::from_utf8_lossy(&self.paste_buf).to_string();
                    self.paste_buf.clear();
                    self.queue.push_back(TermEvent::BracketedPaste(text));
                    continue;
                } else {
                    if self.buf.len() > 5 {
                        let take = self.buf.len() - 5;
                        self.paste_buf.extend_from_slice(&self.buf[..take]);
                        self.buf.drain(..take);
                    }
                    break;
                }
            }

            let b0 = self.buf[0];

            // 2. Global Ctrl shortcuts
            if b0 == 0x00 {
                self.buf.remove(0);
                self.esc_since = None;
                self.queue.push_back(TermEvent::ToggleLang);
                continue;
            }
            if b0 == 0x03 {
                self.buf.remove(0);
                self.esc_since = None;
                self.queue.push_back(TermEvent::CtrlC);
                continue;
            }
            if b0 == 0x0c {
                self.buf.remove(0);
                self.esc_since = None;
                self.queue.push_back(TermEvent::ForceRedraw);
                continue;
            }
            if b0 == 0x11 {
                self.buf.remove(0);
                self.esc_since = None;
                self.queue.push_back(TermEvent::QuitApp);
                continue;
            }
            if b0 == 0x14 {
                self.buf.remove(0);
                self.esc_since = None;
                self.queue.push_back(TermEvent::ToggleTextMode);
                continue;
            }

            // 3. ESC sequences
            if b0 == 0x1b {
                if self.buf.len() == 1 {
                    match self.esc_since {
                        None => {
                            self.esc_since = Some(Instant::now());
                            break;
                        }
                        Some(t) if t.elapsed() < Duration::from_millis(35) => {
                            break;
                        }
                        Some(_) => {
                            self.buf.remove(0);
                            self.esc_since = None;
                            self.queue.push_back(TermEvent::Escape);
                            continue;
                        }
                    }
                }

                self.esc_since = None;

                // Bracketed paste start: ESC[200~
                if self.buf.starts_with(b"\x1b[200~") {
                    self.buf.drain(..6);
                    self.in_paste = true;
                    self.paste_buf.clear();
                    continue;
                }

                let b1 = self.buf[1];

                // Legacy X10/Normal mouse report: ESC [ M <cb> <cx> <cy>
                if b1 == b'[' && self.buf.len() >= 3 && self.buf[2] == b'M' {
                    if self.buf.len() < 6 {
                        break;
                    }
                    let cb = self.buf[3].saturating_sub(32);
                    let col = self.buf[4].saturating_sub(33) as usize;
                    let row = self.buf[5].saturating_sub(33) as usize;
                    self.buf.drain(..6);
                    if (cb & 64) != 0 {
                        let dy = if (cb & 1) == 0 { -60 } else { 60 };
                        self.queue.push_back(TermEvent::Scroll(dy));
                    } else if (cb & 32) == 0 {
                        match cb & 3 {
                            0 => self.queue.push_back(TermEvent::Click(col, row)),
                            2 => self.queue.push_back(TermEvent::RightClick(col, row)),
                            _ => {}
                        }
                    }
                    continue;
                }

                // CSI sequence: ESC [ ... final_byte (0x40..=0x7E)
                if b1 == b'[' {
                    if self.buf.len() < 6 && b"\x1b[200~".starts_with(&self.buf) {
                        break;
                    }
                    let mut end = 2;
                    while end < self.buf.len() && !((0x40..=0x7e).contains(&self.buf[end])) {
                        end += 1;
                    }
                    if end >= self.buf.len() {
                        if self.buf.len() > 64 {
                            self.buf.drain(..2);
                            continue;
                        }
                        break;
                    }
                    let final_byte = self.buf[end];
                    let params = String::from_utf8_lossy(&self.buf[2..end]).to_string();
                    self.buf.drain(..=end);
                    if let Some(ev) = parse_csi(&params, final_byte) {
                        self.queue.push_back(ev);
                    }
                    continue;
                }

                // SS3 sequence: ESC O <byte> (F1=P, F2=Q, Home=H, End=F)
                if b1 == b'O' {
                    if self.buf.len() < 3 {
                        break;
                    }
                    let b2 = self.buf[2];
                    self.buf.drain(..3);
                    match b2 {
                        b'H' => self.queue.push_back(TermEvent::Home),
                        b'F' => self.queue.push_back(TermEvent::End),
                        b'P' => self.queue.push_back(TermEvent::OpenHelpHtml),
                        b'Q' => self.queue.push_back(TermEvent::ToggleTextMode),
                        _ => {}
                    }
                    continue;
                }

                // 2-byte ESC + <char>
                self.buf.drain(..2);
                if let Some(ev) = map_alt_shift_codepoint(b1 as u32) {
                    self.queue.push_back(ev);
                }
                continue;
            }

            self.esc_since = None;

            // 4. Standard single-byte control keys
            if b0 == b'\r' || b0 == b'\n' {
                self.buf.remove(0);
                self.queue.push_back(TermEvent::Enter);
                continue;
            }
            if b0 == b'\t' {
                self.buf.remove(0);
                self.queue.push_back(TermEvent::TabKey);
                continue;
            }
            if b0 == 0x7f || b0 == 0x08 {
                self.buf.remove(0);
                self.queue.push_back(TermEvent::Backspace);
                continue;
            }
            if b0 == 0x15 {
                self.buf.remove(0);
                self.queue.push_back(TermEvent::ClearLine);
                continue;
            }
            if b0 < 0x20 {
                self.buf.remove(0);
                continue;
            }

            // 5. UTF-8 character
            let need_len = utf8_char_len(b0);
            if self.buf.len() < need_len {
                break;
            }
            if let Ok(s) = std::str::from_utf8(&self.buf[..need_len]) {
                if let Some(ch) = s.chars().next() {
                    self.queue.push_back(TermEvent::Char(ch));
                }
                self.buf.drain(..need_len);
            } else {
                self.buf.remove(0);
            }
        }
    }
}

fn parse_csi(params: &str, final_byte: u8) -> Option<TermEvent> {
    // SGR Mouse: ESC [ < btn ; col ; row M/m
    if let Some(sgr) = params.strip_prefix('<') {
        let mut parts = sgr.split(';');
        let btn: u32 = parts.next()?.parse().ok()?;
        let col: usize = parts.next()?.parse::<usize>().ok()?.saturating_sub(1);
        let row: usize = parts.next()?.parse::<usize>().ok()?.saturating_sub(1);
        let is_press = final_byte == b'M';
        if (btn & 64) != 0 {
            return Some(TermEvent::Scroll(if (btn & 1) == 0 { -60 } else { 60 }));
        }
        if !is_press || (btn & 32) != 0 {
            return None;
        }
        return match btn & 3 {
            0 => Some(TermEvent::Click(col, row)),
            2 => Some(TermEvent::RightClick(col, row)),
            _ => None,
        };
    }

    // CSI u (Kitty / Termux / modern terminals): ESC [ <codepoint> ; <mod> u
    if final_byte == b'u' {
        let mut parts = params.split(';');
        let cp_str = parts.next()?.split(':').next()?;
        let cp: u32 = cp_str.parse().ok()?;
        let mod_val: u32 = parts
            .next()
            .and_then(|s| s.split(':').next())
            .and_then(|s| s.parse().ok())
            .unwrap_or(1);
        let mods = mod_val.saturating_sub(1);
        let has_ctrl = (mods & 4) != 0;
        let has_alt = (mods & 2) != 0;
        if has_ctrl {
            if cp == 32 { return Some(TermEvent::ToggleLang); }
            if cp == b't' as u32 || cp == b'T' as u32 { return Some(TermEvent::ToggleTextMode); }
            if cp == b'l' as u32 || cp == b'L' as u32 { return Some(TermEvent::ForceRedraw); }
            if cp == b'c' as u32 || cp == b'C' as u32 { return Some(TermEvent::CtrlC); }
            if cp == b'q' as u32 || cp == b'Q' as u32 { return Some(TermEvent::QuitApp); }
            return None;
        }
        if has_alt {
            return map_alt_shift_codepoint(cp);
        }
        return map_plain_codepoint(cp);
    }

    // xterm modifyOtherKeys: ESC [ 27 ; <mod> ; <codepoint> ~
    if final_byte == b'~' && params.starts_with("27;") {
        let mut parts = params.split(';');
        let _27 = parts.next()?;
        let mod_val: u32 = parts.next()?.parse().ok()?;
        let cp: u32 = parts.next()?.parse().ok()?;
        let mods = mod_val.saturating_sub(1);
        let has_ctrl = (mods & 4) != 0;
        let has_alt = (mods & 2) != 0;
        if has_ctrl {
            if cp == 32 { return Some(TermEvent::ToggleLang); }
            if cp == b't' as u32 || cp == b'T' as u32 { return Some(TermEvent::ToggleTextMode); }
            if cp == b'l' as u32 || cp == b'L' as u32 { return Some(TermEvent::ForceRedraw); }
            if cp == b'c' as u32 || cp == b'C' as u32 { return Some(TermEvent::CtrlC); }
            if cp == b'q' as u32 || cp == b'Q' as u32 { return Some(TermEvent::QuitApp); }
            return None;
        }
        if has_alt {
            return map_alt_shift_codepoint(cp);
        }
        return map_plain_codepoint(cp);
    }

    // Ctrl+Space legacy CSI 32;5~
    if params == "32;5" && final_byte == b'~' {
        return Some(TermEvent::ToggleLang);
    }

    // Modified arrows / F1 / F2
    if let Some((first, mod_part)) = params.split_once(';') {
        let mod_val: u32 = mod_part.split(':').next().and_then(|s| s.parse().ok()).unwrap_or(1);
        let mods = mod_val.saturating_sub(1);
        let has_alt = (mods & 2) != 0;
        if has_alt {
            match (first, final_byte) {
                (_, b'C') => return Some(TermEvent::TabNext),
                (_, b'D') => return Some(TermEvent::TabPrev),
                ("1", b'P') | ("11", b'~') => return Some(TermEvent::OpenHelpHtml),
                ("1", b'Q') | ("12", b'~') => return Some(TermEvent::ToggleTextMode),
                _ => {}
            }
        }
    }

    let base_param = params.strip_suffix(";1").unwrap_or(params);
    match (base_param, final_byte) {
        ("" | "1", b'A') => Some(TermEvent::ArrowUp),
        ("" | "1", b'B') => Some(TermEvent::ArrowDown),
        ("" | "1", b'C') => Some(TermEvent::ArrowRight),
        ("" | "1", b'D') => Some(TermEvent::ArrowLeft),
        ("" | "1", b'H') | ("1", b'~') | ("7", b'~') => Some(TermEvent::Home),
        ("" | "1", b'F') | ("4", b'~') | ("8", b'~') => Some(TermEvent::End),
        ("" | "1", b'P') | ("11", b'~') => Some(TermEvent::OpenHelpHtml),
        ("" | "1", b'Q') | ("12", b'~') => Some(TermEvent::ToggleTextMode),
        ("5", b'~') => Some(TermEvent::PageUp),
        ("6", b'~') => Some(TermEvent::PageDown),
        ("3", b'~') => Some(TermEvent::Delete),
        _ => None,
    }
}

fn utf8_char_len(b: u8) -> usize {
    if b < 0x80 {
        1
    } else if (b & 0xE0) == 0xC0 {
        2
    } else if (b & 0xF0) == 0xE0 {
        3
    } else if (b & 0xF8) == 0xF0 {
        4
    } else {
        1
    }
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}
