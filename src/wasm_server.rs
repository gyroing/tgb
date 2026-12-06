use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

pub struct LocalWasmServer {
    running: Arc<AtomicBool>,
    bound_addr: Option<SocketAddr>,
    worker: Option<JoinHandle<()>>,
}

impl LocalWasmServer {
    pub fn new() -> Self {
        Self {
            running: Arc::new(AtomicBool::new(false)),
            bound_addr: None,
            worker: None,
        }
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    pub fn bound_addr(&self) -> Option<SocketAddr> {
        self.bound_addr
    }

    pub fn toggle(&mut self, root_dir: &Path) -> Result<bool, String> {
        if self.is_running() {
            self.stop();
            Ok(false)
        } else {
            self.start(root_dir)?;
            Ok(true)
        }
    }

    pub fn start(&mut self, root_dir: &Path) -> Result<SocketAddr, String> {
        if self.is_running() {
            if let Some(a) = self.bound_addr {
                return Ok(a);
            }
        }
        let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|e| e.to_string())?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let addr = listener.local_addr().map_err(|e| e.to_string())?;
        let root = root_dir.to_path_buf();
        let flag = Arc::clone(&self.running);
        flag.store(true, Ordering::SeqCst);
        self.bound_addr = Some(addr);

        let handle = thread::spawn(move || {
            while flag.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = serve_one(&mut stream, &root);
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(15));
                    }
                    Err(_) => break,
                }
            }
        });

        self.worker = Some(handle);
        Ok(addr)
    }

    pub fn stop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
        self.bound_addr = None;
    }
}

impl Drop for LocalWasmServer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn guess_mime(path: &Path) -> &'static str {
    match path.extension().and_then(|s| s.to_str()).unwrap_or("") {
        "wasm" => "application/wasm",
        "js" | "mjs" => "application/javascript; charset=utf-8",
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "mp3" => "audio/mpeg",
        "mp4" => "video/mp4",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn percent_decode(input: &str) -> String {
    let b = input.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(hex) = std::str::from_utf8(&b[i + 1..i + 3]) {
                if let Ok(v) = u8::from_str_radix(hex, 16) {
                    out.push(v);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn serve_one(stream: &mut TcpStream, root: &Path) -> std::io::Result<()> {
    let mut buf = [0u8; 4096];
    let n = stream.read(&mut buf)?;
    if n == 0 {
        return Ok(());
    }
    let req = String::from_utf8_lossy(&buf[..n]);
    let line = req.lines().next().unwrap_or("");
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or("GET");
    let target = parts.next().unwrap_or("/");

    let sec_headers = "Access-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: GET, HEAD, OPTIONS\r\nAccess-Control-Allow-Headers: *\r\nCross-Origin-Opener-Policy: same-origin\r\nCross-Origin-Embedder-Policy: require-corp\r\nCross-Origin-Resource-Policy: cross-origin\r\n";

    if method.eq_ignore_ascii_case("OPTIONS") {
        let resp = format!("HTTP/1.1 204 No Content\r\n{}Connection: close\r\n\r\n", sec_headers);
        stream.write_all(resp.as_bytes())?;
        return Ok(());
    }

    let decoded = percent_decode(target.split('?').next().unwrap_or("/"));
    let rel = decoded.trim_start_matches('/');
    let rel = if rel.is_empty() { "index.html" } else { rel };

    let cand = root.join(rel);
    let can_root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let can_target = match std::fs::canonicalize(&cand) {
        Ok(p) => p,
        Err(_) => {
            let body = b"404 Not Found (TGB WASM Server)";
            let resp = format!(
                "HTTP/1.1 404 Not Found\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            stream.write_all(resp.as_bytes())?;
            stream.write_all(body)?;
            return Ok(());
        }
    };

    if !can_target.starts_with(&can_root) || !can_target.is_file() {
        let body = b"403 Forbidden";
        let resp = format!(
            "HTTP/1.1 403 Forbidden\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        stream.write_all(resp.as_bytes())?;
        stream.write_all(body)?;
        return Ok(());
    }

    let data = std::fs::read(&can_target)?;
    let mime = guess_mime(&can_target);
    let hdr = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {}\r\n{}Content-Length: {}\r\nConnection: close\r\n\r\n",
        mime,
        sec_headers,
        data.len()
    );
    stream.write_all(hdr.as_bytes())?;
    if !method.eq_ignore_ascii_case("HEAD") {
        stream.write_all(&data)?;
    }
    Ok(())
}
