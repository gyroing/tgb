use std::fs;
use std::path::{Path, PathBuf};

pub const HELP_HTML_EMBEDDED: &str = include_str!("../assets/tgb-help.html");

pub struct ProfileStore {
    pub profile_dir: PathBuf,
    pub downloads_dir: PathBuf,
    pub history: Vec<String>,
    pub bookmarks: Vec<String>,
    pub downloads: Vec<String>,
    pub last_session_urls: Vec<String>,
}

impl ProfileStore {
    pub fn load() -> Self {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
        let profile_dir = PathBuf::from(format!("{}/.config/tgb", home));
        let downloads_dir = PathBuf::from(format!("{}/Downloads/tgb", home));
        let _ = fs::create_dir_all(&profile_dir);
        let _ = fs::create_dir_all(&downloads_dir);

        let history = read_lines(&profile_dir.join("history.txt"));
        let bookmarks = read_lines(&profile_dir.join("bookmarks.txt"));
        let downloads = read_lines(&profile_dir.join("downloads.txt"));
        let last_session_urls = read_lines(&profile_dir.join("session.txt"));

        Self {
            profile_dir,
            downloads_dir,
            history,
            bookmarks,
            downloads,
            last_session_urls,
        }
    }

    pub fn save_session(&mut self, urls: &[String]) {
        self.last_session_urls = urls
            .iter()
            .filter(|u| !u.is_empty() && u.as_str() != "about:blank")
            .cloned()
            .collect();
        write_lines(&self.profile_dir.join("session.txt"), &self.last_session_urls);
    }

    pub fn record_history(&mut self, url: &str) {
        if url.is_empty() || url == "about:blank" {
            return;
        }
        if self.history.last().map(|s| s.as_str()) != Some(url) {
            self.history.push(url.to_string());
            write_lines(&self.profile_dir.join("history.txt"), &self.history);
        }
    }

    pub fn add_bookmark(&mut self, url: &str) {
        if !url.is_empty() && !self.bookmarks.iter().any(|b| b == url) {
            self.bookmarks.push(url.to_string());
            write_lines(&self.profile_dir.join("bookmarks.txt"), &self.bookmarks);
        }
    }

    pub fn record_download(&mut self, label: &str) {
        self.downloads.push(label.to_string());
        write_lines(&self.profile_dir.join("downloads.txt"), &self.downloads);
    }

    pub fn save_standard_file(&mut self, raw_filename: &str, bytes: &[u8]) -> Result<PathBuf, String> {
        if bytes.is_empty() {
            return Err("empty content".to_string());
        }
        let safe = sanitize_filename(raw_filename);
        let path = self.downloads_dir.join(&safe);
        fs::write(&path, bytes).map_err(|e| e.to_string())?;
        self.record_download(&format!("{} ({} B)", path.display(), bytes.len()));
        Ok(path)
    }

    pub fn ensure_help_html_url(&self) -> String {
        let help_path = self.profile_dir.join("tgb-help.html");
        let _ = fs::write(&help_path, HELP_HTML_EMBEDDED);
        local_path_to_file_url(&help_path)
    }
}

pub fn sanitize_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('_');
    if trimmed.is_empty() {
        "download.bin".to_string()
    } else {
        trimmed.chars().take(64).collect()
    }
}

pub fn local_path_to_file_url(path: &Path) -> String {
    let can = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let mut enc = String::new();
    for ch in can.to_string_lossy().chars() {
        match ch {
            ' ' => enc.push_str("%20"),
            '#' => enc.push_str("%23"),
            '?' => enc.push_str("%3F"),
            '%' => enc.push_str("%25"),
            other => enc.push(other),
        }
    }
    format!("file://{}", enc)
}

fn read_lines(path: &Path) -> Vec<String> {
    fs::read_to_string(path)
        .map(|s| s.lines().filter(|l| !l.trim().is_empty()).map(|l| l.to_string()).collect())
        .unwrap_or_default()
}

fn write_lines(path: &Path, lines: &[String]) {
    let _ = fs::write(path, lines.join("\n"));
}
