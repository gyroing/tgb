use std::io::Write;
use std::process::{Command, Stdio};

pub fn write_system_clipboard(text: &str) -> bool {
    let candidates: &[(&str, &[&str])] = &[
        ("termux-clipboard-set", &[]),
        ("wl-copy", &[]),
        ("xclip", &["-i", "-selection", "clipboard"]),
        ("xsel", &["-ib"]),
    ];
    for (bin, args) in candidates {
        if let Ok(mut child) = Command::new(bin).args(*args).stdin(Stdio::piped()).spawn() {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(text.as_bytes());
            }
            if let Ok(st) = child.wait() {
                if st.success() {
                    return true;
                }
            }
        }
    }
    false
}

pub fn read_system_clipboard() -> Option<String> {
    let candidates: &[(&str, &[&str])] = &[
        ("termux-clipboard-get", &[]),
        ("wl-paste", &["--no-newline"]),
        ("xclip", &["-o", "-selection", "clipboard"]),
        ("xsel", &["-ob"]),
    ];
    for (bin, args) in candidates {
        if let Ok(out) = Command::new(bin).args(*args).output() {
            if out.status.success() {
                let s = String::from_utf8_lossy(&out.stdout).to_string();
                if !s.is_empty() {
                    return Some(s);
                }
            }
        }
    }
    None
}

pub fn sanitize_paste_for_single_line(raw: &str) -> String {
    raw.replace("\r\n", " ").replace('\n', " ").replace('\r', " ")
}
