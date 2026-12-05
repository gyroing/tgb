use std::io::{self, Write};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TermEvent {
    Quit,
    ToggleLang,      // Ctrl+Space (0x00)
    OpenUrlBar,      // Ctrl+L (0x0C)
    Escape,          // Esc (0x1B)
    Enter,           // CR / LF
    Backspace,       // 0x7F / 0x08
    Scroll(i32),
    Click(usize, usize),
    Char(char),      // Any UTF-8 character (ASCII or native Persian/Unicode)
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
        // \x1b[8l disables implicit BiDi in PC terminals (VTE/Konsole/Mintty); safe no-op elsewhere.
        let _ = io::stdout().write_all(b"\x1b[?1049h\x1b[?25l\x1b[?1000h\x1b[?1006h\x1b[8l");
        let _ = io::stdout().flush();
        Self { saved, active }
    }
}

impl Drop for TermGuard {
    fn drop(&mut self) {
        let _ = io::stdout().write_all(b"\x1b[8h\x1b[0m\x1b[?1006l\x1b[?1000l\x1b[?25h\x1b[?1049l");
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

    let mut buf = [0u8; 64];
    let n = unsafe { libc::read(libc::STDIN_FILENO, buf.as_mut_ptr() as *mut _, buf.len()) };
    if n <= 0 {
        return None;
    }
    let s = &buf[..n as usize];

    // Control keys & escape sequences
    match s {
        [0] => return Some(TermEvent::ToggleLang), // Ctrl+Space
        [3] | [17] => return Some(TermEvent::Quit), // Ctrl+C or Ctrl+Q
        [12] => return Some(TermEvent::OpenUrlBar), // Ctrl+L
        [27] => return Some(TermEvent::Escape),
        [13] | [10] => return Some(TermEvent::Enter),
        [127] | [8] => return Some(TermEvent::Backspace),
        b"\x1b[A" => return Some(TermEvent::Scroll(-48)),
        b"\x1b[B" => return Some(TermEvent::Scroll(48)),
        b"\x1b[5~" => return Some(TermEvent::Scroll(-240)),
        b"\x1b[6~" => return Some(TermEvent::Scroll(240)),
        _ if s.starts_with(b"\x1b[<") => return parse_sgr_mouse(&s[3..]),
        _ if s[0] == 27 => return None,
        _ => {}
    }

    // UTF-8 character (works for both ASCII on PC and native Persian/Unicode on Android & Linux)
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
        _ => None,
    }
}
