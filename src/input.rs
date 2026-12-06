use std::io::{self, Write};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TermEvent {
    ToggleLang,         // Ctrl+Space ONLY (0x00 or CSI 32;5u)
    Escape,             // Esc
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
    TabNext,            // Alt+Shift+] or Alt+Shift+Right
    TabPrev,            // Alt+Shift+[ or Alt+Shift+Left
    TabSelect(usize),   // Alt+Shift+1..8
    TabSelectLast,      // Alt+Shift+9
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
    NavBack,            // Alt+Shift+<
    NavForward,         // Alt+Shift+>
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
    ZoomOut,            // Alt+Shift+-
    ZoomReset,          // Alt+Shift+0
    TogglePureBlack,    // Alt+Shift+Y
    ToggleUserAgent,    // Alt+Shift+A
    OpenHelpHtml,       // Alt+Shift+F1 / Alt+Shift+?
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
        // \x1b[8l disables implicit BiDi in PC terminals; ?2004h enables Bracketed Paste; ?1000h/?1006h SGR mouse.
        let _ = io::stdout().write_all(b"\x1b[?1049h\x1b[?25l\x1b[?1000h\x1b[?1006h\x1b[?2004h\x1b[8l");
        let _ = io::stdout().flush();
        Self { saved, active }
    }
}

impl Drop for TermGuard {
    fn drop(&mut self) {
        let _ = io::stdout().write_all(b"\x1b[8h\x1b[0m\x1b[?2004l\x1b[?1006l\x1b[?1000l\x1b[?25h\x1b[?1049l");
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

fn map_alt_shift_byte(b: u8) -> Option<TermEvent> {
    match b {
        b'T' => Some(TermEvent::TabNew),
        b'W' => Some(TermEvent::TabClose),
        b']' => Some(TermEvent::TabNext),
        b'[' => Some(TermEvent::TabPrev),
        b'1'..=b'8' => Some(TermEvent::TabSelect((b - b'0') as usize)),
        b'9' => Some(TermEvent::TabSelectLast),
        b'D' => Some(TermEvent::TabDuplicate),
        b'M' => Some(TermEvent::TabMute),
        b'R' => Some(TermEvent::ContextMenu),
        b'C' => Some(TermEvent::CopyRealText),
        b'X' => Some(TermEvent::CutRealText),
        b'V' => Some(TermEvent::PasteSafe),
        b'H' => Some(TermEvent::OpenHistory),
        b'B' => Some(TermEvent::OpenBookmarks),
        b'K' => Some(TermEvent::AddBookmark),
        b'L' => Some(TermEvent::OpenUrlBar),
        b'<' | b',' => Some(TermEvent::NavBack),
        b'>' | b'.' => Some(TermEvent::NavForward),
        b'G' => Some(TermEvent::NavReload),
        b'P' => Some(TermEvent::NavStop),
        b'J' => Some(TermEvent::OpenDownloads),
        b'U' => Some(TermEvent::OpenUpload),
        b'S' => Some(TermEvent::SaveHtml),
        b'E' => Some(TermEvent::SaveResource),
        b'O' => Some(TermEvent::ToggleWasmServer),
        b'F' => Some(TermEvent::FindInPage),
        b'N' => Some(TermEvent::FindNext),
        b'+' | b'=' => Some(TermEvent::ZoomIn),
        b'-' | b'_' => Some(TermEvent::ZoomOut),
        b'0' | b')' => Some(TermEvent::ZoomReset),
        b'Y' => Some(TermEvent::TogglePureBlack),
        b'A' => Some(TermEvent::ToggleUserAgent),
        b'?' => Some(TermEvent::OpenHelpHtml),
        _ => None,
    }
}

pub fn poll_event() -> Option<TermEvent> {
    let mut pfd = libc::pollfd {
        fd: libc::STDIN_FILENO,
        events: libc::POLLIN,
        revents: 0,
    };
    let ready = unsafe { libc::poll(&mut pfd, 1, 0) };
    if ready <= 0 || (pfd.revents & libc::POLLIN) == 0 {
        return None;
    }

    let mut buf = [0u8; 4096];
    let n = unsafe { libc::read(libc::STDIN_FILENO, buf.as_mut_ptr() as *mut _, buf.len()) };
    if n <= 0 {
        return None;
    }
    let s = &buf[..n as usize];

    // Bracketed paste payload
    if s.starts_with(b"\x1b[200~") {
        let body = &s[6..];
        let trimmed = body.strip_suffix(b"\x1b[201~").unwrap_or(body);
        let text = String::from_utf8_lossy(trimmed).to_string();
        return Some(TermEvent::BracketedPaste(text));
    }

    match s {
        [0] => return Some(TermEvent::ToggleLang), // Ctrl+Space ONLY
        [27] => return Some(TermEvent::Escape),
        [13] | [10] => return Some(TermEvent::Enter),
        [9] => return Some(TermEvent::TabKey),
        [127] | [8] => return Some(TermEvent::Backspace),
        b"\x1b[A" => return Some(TermEvent::ArrowUp),
        b"\x1b[B" => return Some(TermEvent::ArrowDown),
        b"\x1b[C" => return Some(TermEvent::ArrowRight),
        b"\x1b[D" => return Some(TermEvent::ArrowLeft),
        b"\x1b[H" | b"\x1b[1~" => return Some(TermEvent::Home),
        b"\x1b[F" | b"\x1b[4~" => return Some(TermEvent::End),
        b"\x1b[5~" => return Some(TermEvent::PageUp),
        b"\x1b[6~" => return Some(TermEvent::PageDown),
        b"\x1b[3~" => return Some(TermEvent::Delete),
        b"\x1b[32;5u" | b"\x1b[32;5~" => return Some(TermEvent::ToggleLang),
        b"\x1b[1;4C" | b"\x1b[1;8C" => return Some(TermEvent::TabNext),
        b"\x1b[1;4D" | b"\x1b[1;8D" => return Some(TermEvent::TabPrev),
        b"\x1b[1;4P" | b"\x1b[1;8P" | b"\x1b[11;4~" | b"\x1b[11;8~" => {
            return Some(TermEvent::OpenHelpHtml)
        }
        _ if s.starts_with(b"\x1b[<") => return parse_sgr_mouse(&s[3..]),
        _ if s.len() == 2 && s[0] == 27 => {
            if let Some(ev) = map_alt_shift_byte(s[1]) {
                return Some(ev);
            }
            return None;
        }
        _ if s[0] == 27 => return None,
        _ => {}
    }

    if let Ok(text) = std::str::from_utf8(s) {
        if let Some(ch) = text.chars().next() {
            if !ch.is_control() {
                return Some(TermEvent::Char(ch));
            }
        }
    }
    None
}

fn parse_sgr_mouse(seq: &[u8]) -> Option<TermEvent> {
    let text = std::str::from_utf8(seq).ok()?;
    let end = text.find(['M', 'm'])?;
    let is_press = text.as_bytes()[end] == b'M';
    let mut parts = text[..end].split(';');
    let btn: u32 = parts.next()?.parse().ok()?;
    let col: usize = parts.next()?.parse::<usize>().ok()?.saturating_sub(1);
    let row: usize = parts.next()?.parse::<usize>().ok()?.saturating_sub(1);

    match btn {
        64 => Some(TermEvent::Scroll(-60)),
        65 => Some(TermEvent::Scroll(60)),
        0 if is_press => Some(TermEvent::Click(col, row)),
        2 if is_press => Some(TermEvent::RightClick(col, row)),
        _ => None,
    }
}
