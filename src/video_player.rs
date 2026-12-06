//! Native Terminal Octant Video Player powered by system `ffmpeg` (zero extra Rust crates).
//! Streams decoded RGBA frames at exact terminal resolution (`cols*2 x view_rows*4`) into HybridCompositor.

use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

pub struct TerminalVideoPlayer {
    pub url: String,
    pub width: usize,
    pub height: usize,
    pub buffering: Arc<AtomicBool>,
    pub paused: Arc<AtomicBool>,
    pub stop_flag: Arc<AtomicBool>,
    pub ended: Arc<AtomicBool>,
    pub error_msg: Arc<Mutex<Option<String>>>,
    pub latest_frame: Arc<Mutex<Option<Vec<u8>>>>,
    pub frame_ready: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
    worker: Option<JoinHandle<()>>,
}

impl TerminalVideoPlayer {
    pub fn start(
        url: &str,
        cols: usize,
        view_rows: usize,
        frame_ready: Arc<AtomicBool>,
    ) -> Result<Self, String> {
        let width = (cols * 2).max(16);
        let height = (view_rows * 4).max(16);
        let vf = format!(
            "scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2:black",
            w = width,
            h = height
        );

        let mut child_proc = Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-reconnect",
                "1",
                "-reconnect_streamed",
                "1",
                "-reconnect_delay_max",
                "2",
                "-re",
                "-i",
                url,
                "-an",
                "-vf",
                &vf,
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgba",
                "-r",
                "18",
                "-",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    "Install ffmpeg: pkg install ffmpeg".to_string()
                } else {
                    format!("ffmpeg err: {}", e)
                }
            })?;

        let mut stdout = child_proc
            .stdout
            .take()
            .ok_or_else(|| "ffmpeg stdout unavailable".to_string())?;
        let stderr_pipe = child_proc.stderr.take();

        let buffering = Arc::new(AtomicBool::new(true));
        let paused = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::new(AtomicBool::new(false));
        let ended = Arc::new(AtomicBool::new(false));
        let error_msg: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let latest_frame: Arc<Mutex<Option<Vec<u8>>>> = Arc::new(Mutex::new(None));
        let child = Arc::new(Mutex::new(Some(child_proc)));

        let b_flag = Arc::clone(&buffering);
        let p_flag = Arc::clone(&paused);
        let s_flag = Arc::clone(&stop_flag);
        let e_flag = Arc::clone(&ended);
        let err_slot = Arc::clone(&error_msg);
        let f_slot = Arc::clone(&latest_frame);
        let fr = Arc::clone(&frame_ready);
        let frame_bytes = width * height * 4;

        let worker = thread::spawn(move || {
            let mut buf = vec![0u8; frame_bytes];
            while !s_flag.load(Ordering::SeqCst) {
                while p_flag.load(Ordering::SeqCst) && !s_flag.load(Ordering::SeqCst) {
                    thread::sleep(Duration::from_millis(30));
                }
                if s_flag.load(Ordering::SeqCst) {
                    break;
                }
                match stdout.read_exact(&mut buf) {
                    Ok(()) => {
                        b_flag.store(false, Ordering::SeqCst);
                        if let Ok(mut g) = f_slot.lock() {
                            *g = Some(buf.clone());
                        }
                        fr.store(true, Ordering::SeqCst);
                    }
                    Err(_) => {
                        if let Some(mut se) = stderr_pipe {
                            let mut err_txt = String::new();
                            let _ = se.read_to_string(&mut err_txt);
                            let line = err_txt.lines().next().unwrap_or("").trim().to_string();
                            if !line.is_empty() {
                                if let Ok(mut g) = err_slot.lock() {
                                    *g = Some(line);
                                }
                            }
                        }
                        break;
                    }
                }
            }
            b_flag.store(false, Ordering::SeqCst);
            e_flag.store(true, Ordering::SeqCst);
            fr.store(true, Ordering::SeqCst);
        });

        Ok(Self {
            url: url.to_string(),
            width,
            height,
            buffering,
            paused,
            stop_flag,
            ended,
            error_msg,
            latest_frame,
            frame_ready,
            child,
            worker: Some(worker),
        })
    }

    pub fn toggle_pause(&self) -> bool {
        let next = !self.paused.load(Ordering::SeqCst);
        self.paused.store(next, Ordering::SeqCst);
        next
    }

    pub fn take_frame(&self) -> Option<Vec<u8>> {
        self.latest_frame.lock().ok().and_then(|mut g| g.take())
    }

    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        if let Ok(mut g) = self.child.lock() {
            if let Some(mut ch) = g.take() {
                let _ = ch.kill();
                let _ = ch.wait();
            }
        }
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
    }
}

impl Drop for TerminalVideoPlayer {
    fn drop(&mut self) {
        self.stop();
    }
}
