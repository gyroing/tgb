use std::io::{self, Write};

#[derive(Debug, Clone, Copy)]
pub enum TermEvent {
    Quit,
    ToggleTextOverlay,
    ForceRedraw,
    Scroll(i32),
    Click(usize, usize),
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
        let _ = io::stdout().write_all(b"\x1b[?1049h\x1b[?25l\x1b[?1000h\x1b[?1006h");
        let _ = io::stdout().flush();
        Self { saved, active }
    }
}

impl Drop for TermGuard {
    fn drop(&mut self) {
        let _ = io::stdout().write_all(b"\x1b[0m\x1b[?1006l\x1b[?1000l\x1b[?25h\x1b[?1049l");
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

    let mut buf = [0u8; 32];
    let n = unsafe { libc::read(libc::STDIN_FILENO, buf.as_mut_ptr() as *mut _, buf.len()) };
    if n <= 0 {
        return None;
    }
    let s = &buf[..n as usize];

    match s {
        [3] | [b'q'] | [b'Q'] => Some(TermEvent::Quit),
        [b't'] | [b'T'] => Some(TermEvent::ToggleTextOverlay),
        [b'r'] | [b'R'] | [12] => Some(TermEvent::ForceRedraw),
        b"\x1b[A" | [b'k'] => Some(TermEvent::Scroll(-40)),
        b"\x1b[B" | [b'j'] => Some(TermEvent::Scroll(40)),
        b"\x1b[5~" => Some(TermEvent::Scroll(-240)),
        b"\x1b[6~" => Some(TermEvent::Scroll(240)),
        _ if s.starts_with(b"\x1b[<") => parse_sgr_mouse(&s[3..]),
        _ => None,
    }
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
