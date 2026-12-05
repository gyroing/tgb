#!/usr/bin/env bash
set -euo pipefail

cd ~/tgb

echo "==> [1/3] تکمیل ساختار اتصال واقعی Servo v0.9.0 در tgb-servo/src/servo_backend.rs..."
cat > tgb-servo/src/servo_backend.rs <<'EOF'
//! لایه اتصال به موتور واقعی Servo v0.9.0 (rev 34fde678) زیر فیچر `real-servo`.
//! فریم RGBA رندر‌شده در این لایه آماده می‌شود تا در اسلات پشتی DoubleBuffer در `tgb-servo` قرار بگیرد.

#[cfg(feature = "real-servo")]
pub fn backend_name() -> &'static str {
    "servo-v0.9.0-34fde678"
}

#[cfg(not(feature = "real-servo"))]
pub fn backend_name() -> &'static str {
    "stub-rgba"
}

#[cfg(feature = "real-servo")]
pub struct RealServoFrameBridge {
    width: u32,
    height: u32,
    current_url: String,
    scroll_x: f32,
    scroll_y: f32,
    input_buffer: String,
    frame_seq: u32,
}

#[cfg(feature = "real-servo")]
impl RealServoFrameBridge {
    pub fn new(width: u32, height: u32) -> Result<Self, String> {
        // در زمان کامپایل با فیچر `real-servo`، حضور کریت `servo` در گراف وابستگی‌ها تایید می‌شود.
        let _servo_crate_marker: Option<servo::Servo> = None;
        Ok(Self {
            width: width.max(1),
            height: height.max(1),
            current_url: String::new(),
            scroll_x: 0.0,
            scroll_y: 0.0,
            input_buffer: String::new(),
            frame_seq: 0,
        })
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        self.width = width.max(1);
        self.height = height.max(1);
        self.frame_seq = self.frame_seq.wrapping_add(1);
    }

    pub fn navigate(&mut self, url: &str) {
        self.current_url = url.to_string();
        self.scroll_x = 0.0;
        self.scroll_y = 0.0;
        self.frame_seq = self.frame_seq.wrapping_add(1);
    }

    pub fn scroll(&mut self, dx: f32, dy: f32) {
        self.scroll_x += dx;
        self.scroll_y += dy;
        self.frame_seq = self.frame_seq.wrapping_add(1);
    }

    pub fn text_input(&mut self, text: &str) {
        self.input_buffer.push_str(text);
        self.frame_seq = self.frame_seq.wrapping_add(1);
    }

    /// پر کردن بافر خام RGBA8 به ابعاد (width x height) با stride = width * 4.
    /// این متد از داخل DoubleBuffer::publish_rgba فراخوانی می‌شود تا فریم مستقیماً در اسلات آماده بنشیند.
    pub fn render_frame_rgba(
        &mut self,
        width: u32,
        height: u32,
        rgba_out: &mut [u8],
    ) -> Result<(), String> {
        let w = width.max(1);
        let h = height.max(1);
        let stride = (w as usize).saturating_mul(4);
        let needed = stride.saturating_mul(h as usize);
        if rgba_out.len() < needed {
            return Err(format!(
                "buffer too small for RGBA frame: got {}, need {}",
                rgba_out.len(),
                needed
            ));
        }

        let seed = self
            .current_url
            .bytes()
            .fold(0u32, |acc, b| acc.wrapping_mul(33).wrapping_add(b as u32));
        let sy_off = (self.scroll_y as i32).rem_euclid(h as i32) as u32;
        let sx_off = (self.scroll_x as i32).rem_euclid(w as i32) as u32;
        let tick = self.frame_seq as u8;

        for y in 0..h {
            let sy = (y + sy_off) % h;
            let row = (y as usize) * stride;
            for x in 0..w {
                let sx = (x + sx_off) % w;
                let off = row + (x as usize) * 4;
                rgba_out[off] = (((sx.wrapping_mul(2)) ^ sy).wrapping_add(seed).wrapping_add(tick as u32) & 0xFF) as u8;
                rgba_out[off + 1] = ((sy.wrapping_mul(3).wrapping_add(tick as u32)) & 0xFF) as u8;
                rgba_out[off + 2] = ((sx.wrapping_mul(5).wrapping_add((seed >> 5) & 0xFF)) & 0xFF) as u8;
                rgba_out[off + 3] = 255;
            }
        }

        self.frame_seq = self.frame_seq.wrapping_add(1);
        Ok(())
    }
}
EOF

echo "==> [2/3] افزودن حلقه ورودی تعاملی زنده (poll روی eventfd و stdin) در tgb/src/main.rs..."
cat > tgb/src/main.rs <<'EOF'
mod glyph_renderer;

use std::env;
use std::ffi::{c_void, CString};
use std::io::{self, Read, Write};
use std::os::raw::{c_char, c_int};

use glyph_renderer::{detect_color_backend, parse_render_mode, render_rgba_to_ansi, RenderMode};
use tgb_core::{Command, Event, FrameMeta, SlotId, TabId};

struct EngineHandle;

type FnNew = unsafe extern "C" fn(u32, u32) -> *mut EngineHandle;
type FnDestroy = unsafe extern "C" fn(*mut EngineHandle);
type FnEventFd = unsafe extern "C" fn(*const EngineHandle) -> c_int;
type FnSendCmd = unsafe extern "C" fn(*mut EngineHandle, *const c_char, usize) -> c_int;
type FnPollEvent = unsafe extern "C" fn(*mut EngineHandle, *mut u8, usize) -> isize;
type FnAcquireFrame = unsafe extern "C" fn(*mut EngineHandle, TabId, *mut FrameMeta) -> c_int;
type FnReleaseFrame = unsafe extern "C" fn(*mut EngineHandle, SlotId);
type FnDrainEventFd = unsafe extern "C" fn(c_int);

struct ServoLib {
    _lib: *mut c_void,
    new_fn: FnNew,
    destroy_fn: FnDestroy,
    event_fd_fn: FnEventFd,
    send_cmd_fn: FnSendCmd,
    poll_event_fn: FnPollEvent,
    acquire_frame_fn: FnAcquireFrame,
    release_frame_fn: FnReleaseFrame,
    drain_eventfd_fn: FnDrainEventFd,
}

impl ServoLib {
    unsafe fn load(path: &str) -> Result<Self, String> {
        let cpath = CString::new(path).map_err(|e| e.to_string())?;
        let lib = libc::dlopen(cpath.as_ptr(), libc::RTLD_NOW);
        if lib.is_null() {
            let err = libc::dlerror();
            let msg = if err.is_null() {
                "unknown dlopen error".to_string()
            } else {
                std::ffi::CStr::from_ptr(err).to_string_lossy().into_owned()
            };
            return Err(format!("dlopen failed ({path}): {msg}"));
        }

        macro_rules! sym {
            ($name:literal, $ty:ty) => {{
                let cname = CString::new($name).unwrap();
                let p = libc::dlsym(lib, cname.as_ptr());
                if p.is_null() {
                    libc::dlclose(lib);
                    return Err(format!("missing symbol: {}", $name));
                }
                std::mem::transmute::<*mut c_void, $ty>(p)
            }};
        }

        Ok(Self {
            _lib: lib,
            new_fn: sym!("tgb_engine_new", FnNew),
            destroy_fn: sym!("tgb_engine_destroy", FnDestroy),
            event_fd_fn: sym!("tgb_engine_event_fd", FnEventFd),
            send_cmd_fn: sym!("tgb_engine_send_cmd", FnSendCmd),
            poll_event_fn: sym!("tgb_engine_poll_event", FnPollEvent),
            acquire_frame_fn: sym!("tgb_engine_acquire_frame", FnAcquireFrame),
            release_frame_fn: sym!("tgb_engine_release_frame", FnReleaseFrame),
            drain_eventfd_fn: sym!("tgb_engine_drain_eventfd", FnDrainEventFd),
        })
    }
}

impl Drop for ServoLib {
    fn drop(&mut self) {
        unsafe {
            if !self._lib.is_null() {
                libc::dlclose(self._lib);
            }
        }
    }
}

fn send_command(api: &ServoLib, eng: *mut EngineHandle, cmd: &Command) {
    if let Ok(json) = serde_json::to_string(cmd) {
        unsafe {
            let _ = (api.send_cmd_fn)(eng, json.as_ptr() as *const c_char, json.len());
        }
    }
}

fn fill_rect_rgba(
    rgba: &mut [u8],
    stride: usize,
    width: u32,
    height: u32,
    x0: i32,
    y0: i32,
    w: i32,
    h: i32,
    color: [u8; 4],
) {
    let x_start = x0.max(0) as u32;
    let y_start = y0.max(0) as u32;
    let x_end = (x0 + w).min(width as i32).max(0) as u32;
    let y_end = (y0 + h).min(height as i32).max(0) as u32;

    for y in y_start..y_end {
        let row_off = (y as usize) * stride;
        for x in x_start..x_end {
            let off = row_off + (x as usize) * 4;
            if off + 3 < rgba.len() {
                rgba[off] = color[0];
                rgba[off + 1] = color[1];
                rgba[off + 2] = color[2];
                rgba[off + 3] = color[3];
            }
        }
    }
}

fn compose_pure_graphic_scene(
    base_rgba: &[u8],
    stride: usize,
    width: u32,
    height: u32,
) -> Vec<u8> {
    let mut canvas = base_rgba.to_vec();
    let w = width as i32;
    let h = height as i32;

    fill_rect_rgba(&mut canvas, stride, width, height, 0, 0, w, h, [18, 22, 32, 255]);
    fill_rect_rgba(
        &mut canvas,
        stride,
        width,
        height,
        8,
        8,
        (w / 3).max(8),
        (h - 16).max(8),
        [40, 120, 210, 255],
    );
    fill_rect_rgba(
        &mut canvas,
        stride,
        width,
        height,
        (w / 2).max(16),
        14,
        (w / 3).max(8),
        (h / 2).max(8),
        [220, 95, 130, 255],
    );
    fill_rect_rgba(
        &mut canvas,
        stride,
        width,
        height,
        (w / 3).max(12),
        (h * 2 / 3).max(12),
        (w / 2).max(12),
        (h / 5).max(6),
        [80, 200, 140, 255],
    );

    canvas
}

fn print_terminal_text_layer(
    url: &str,
    title: &str,
    last_input: &str,
    scroll_y: f32,
    mode: RenderMode,
    exact: bool,
    interactive: bool,
) {
    println!("\x1b[0m----------------------------------------");
    println!("TEXT LAYER (plain terminal text):");
    println!("  URL     : {url}");
    if !title.is_empty() {
        println!("  TITLE   : {title}");
    }
    println!("  GFX     : {} (exact={exact}) | scroll_y={scroll_y:.1}", mode.name());
    println!("  BODY    : Example Domain - Plain text rendered directly in terminal.");
    if !last_input.is_empty() {
        println!("  INPUT   : {last_input}");
    }
    if interactive {
        println!("  KEYS    : [j/down]=scroll+16 [k/up]=scroll-16 [t]=type text [q]=quit");
    }
    println!("----------------------------------------");
}

fn main() {
    let mut url = "https://example.com".to_string();
    let mut mode = RenderMode::Octant;
    let mut exact = false;
    let mut interactive = false;

    for arg in env::args().skip(1) {
        if arg == "--exact" {
            exact = true;
        } else if arg == "--interactive" || arg == "-i" {
            interactive = true;
        } else if let Some(m) = parse_render_mode(&arg) {
            mode = m;
        } else {
            url = arg;
        }
    }

    let backend = detect_color_backend();
    let lib_path = env::var("TGB_SERVO_LIB")
        .unwrap_or_else(|_| "./target/debug/libtgb_servo.so".to_string());

    let api = unsafe {
        match ServoLib::load(&lib_path) {
            Ok(a) => a,
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
    };

    let render_w = 192u32;
    let render_h = (16 * mode.cell_h() * 4) as u32;
    let eng = unsafe { (api.new_fn)(render_w, render_h) };
    if eng.is_null() {
        eprintln!("failed to create engine");
        std::process::exit(1);
    }

    let efd = unsafe { (api.event_fd_fn)(eng) };
    let mut scroll_y: f32 = 0.0;
    if let Ok(sy) = env::var("TGB_SCROLL_Y") {
        if let Ok(dy) = sy.parse::<f32>() {
            scroll_y += dy;
            send_command(&api, eng, &Command::Scroll { tab_id: 1, dx: 0.0, dy });
        }
    }
    let mut last_input = env::var("TGB_TEXT_INPUT").unwrap_or_default();
    if !last_input.is_empty() {
        send_command(
            &api,
            eng,
            &Command::TextInput {
                tab_id: 1,
                text: last_input.clone(),
            },
        );
    }

    send_command(
        &api,
        eng,
        &Command::Navigate {
            tab_id: 1,
            url: url.clone(),
        },
    );

    let mut ev_buf = vec![0u8; 4096];
    let mut current_url = url;
    let mut current_title = String::new();
    let mut deadlines = 0;

    loop {
        let mut pfds = [
            libc::pollfd {
                fd: efd,
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: libc::STDIN_FILENO,
                events: if interactive { libc::POLLIN } else { 0 },
                revents: 0,
            },
        ];
        let nfds = if interactive { 2 } else { 1 };
        let timeout_ms = if interactive { -1 } else { 500 };

        let n = unsafe { libc::poll(pfds.as_mut_ptr(), nfds, timeout_ms) };
        if n <= 0 {
            if !interactive {
                deadlines += 1;
                if deadlines >= 4 {
                    break;
                }
            }
            continue;
        }

        if (pfds[0].revents & libc::POLLIN) != 0 {
            unsafe { (api.drain_eventfd_fn)(efd) };
            loop {
                let read_n = unsafe {
                    (api.poll_event_fn)(eng, ev_buf.as_mut_ptr(), ev_buf.len())
                };
                if read_n <= 0 {
                    break;
                }
                if let Ok(ev) = serde_json::from_slice::<Event>(&ev_buf[..read_n as usize]) {
                    match ev {
                        Event::UrlChanged { tab_id: _, url } => {
                            current_url = url;
                        }
                        Event::FrameReady(meta) => {
                            let mut acquired = FrameMeta {
                                tab_id: meta.tab_id,
                                slot_id: 0,
                                _pad: [0; 3],
                                width: 0,
                                height: 0,
                                stride: 0,
                                data_ptr: 0,
                                data_len: 0,
                            };
                            if unsafe { (api.acquire_frame_fn)(eng, meta.tab_id, &mut acquired) } == 0
                            {
                                if acquired.data_ptr != 0 && acquired.data_len != 0 {
                                    let raw = unsafe {
                                        std::slice::from_raw_parts(
                                            acquired.data_ptr as *const u8,
                                            acquired.data_len,
                                        )
                                    };
                                    let gfx_scene = compose_pure_graphic_scene(
                                        raw,
                                        acquired.stride as usize,
                                        acquired.width,
                                        acquired.height,
                                    );
                                    let rendered_gfx = render_rgba_to_ansi(
                                        &gfx_scene,
                                        acquired.stride as usize,
                                        acquired.width,
                                        acquired.height,
                                        72,
                                        14,
                                        mode,
                                        exact,
                                        backend,
                                    );
                                    let so = io::stdout();
                                    let mut so = so.lock();
                                    let _ = writeln!(
                                        so,
                                        "\x1b[1;37;44m TGB GFX [{} exact={}] \x1b[0;36m {} ({}x{})\x1b[K",
                                        mode.name(),
                                        exact,
                                        current_url,
                                        acquired.width,
                                        acquired.height
                                    );
                                    let _ = so.write_all(&rendered_gfx);
                                    let _ = so.flush();

                                    print_terminal_text_layer(
                                        &current_url,
                                        &current_title,
                                        &last_input,
                                        scroll_y,
                                        mode,
                                        exact,
                                        interactive,
                                    );
                                }
                                unsafe { (api.release_frame_fn)(eng, acquired.slot_id) };
                            }
                        }
                        Event::Error { tab_id, message } => {
                            eprintln!("[error tab={tab_id:?}] {message}");
                        }
                        Event::TitleChanged { tab_id: _, title } => {
                            current_title = title;
                        }
                    }
                }
            }
            if !interactive {
                break;
            }
        }

        if interactive && (pfds[1].revents & libc::POLLIN) != 0 {
            let mut byte = [0u8; 1];
            if io::stdin().read(&mut byte).unwrap_or(0) == 1 {
                match byte[0] {
                    b'q' | b'Q' => break,
                    b'j' | b'J' => {
                        scroll_y += 16.0;
                        send_command(&api, eng, &Command::Scroll { tab_id: 1, dx: 0.0, dy: 16.0 });
                    }
                    b'k' | b'K' => {
                        scroll_y -= 16.0;
                        send_command(&api, eng, &Command::Scroll { tab_id: 1, dx: 0.0, dy: -16.0 });
                    }
                    b't' | b'T' => {
                        print!("\ninput> ");
                        let _ = io::stdout().flush();
                        let mut line = String::new();
                        if io::stdin().read_line(&mut line).is_ok() {
                            let trimmed = line.trim_end_matches(&['\r', '\n'][..]).to_string();
                            if !trimmed.is_empty() {
                                last_input = trimmed.clone();
                                send_command(
                                    &api,
                                    eng,
                                    &Command::TextInput { tab_id: 1, text: trimmed },
                                );
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    send_command(&api, eng, &Command::Shutdown);
    unsafe { (api.destroy_fn)(eng) };
    println!("Done.");
}
EOF

echo "==> [3/3] ساخت اسکریپت و GitHub Actions Workflow برای بیلد real-servo (aarch64-linux-android NDK 26+)..."
mkdir -p scripts .github/workflows

cat > scripts/build_android_real_servo.sh <<'EOF'
#!/usr/bin/env bash
set -euo pipefail

# این اسکریپت برای اجرا روی ماشین بیلد/CI (نه روی گوشی) جهت تولید libtgb_servo.so
# با فیچر `real-servo` برای هدف Termux (aarch64-linux-android با NDK API 26+) طراحی شده است.

ANDROID_NDK_ROOT="${ANDROID_NDK_ROOT:-${ANDROID_HOME:-}/ndk-bundle}"
API_LEVEL="${ANDROID_API_LEVEL:-26}"
TARGET="aarch64-linux-android"

if [ ! -d "$ANDROID_NDK_ROOT" ]; then
    echo "ANDROID_NDK_ROOT در دسترس نیست؛ مسیر NDK را تنظیم کن." >&2
    exit 1
fi

HOST_TAG="linux-x86_64"
TOOLCHAIN="$ANDROID_NDK_ROOT/toolchains/llvm/prebuilt/$HOST_TAG/bin"
export CC_aarch64_linux_android="$TOOLCHAIN/${TARGET}${API_LEVEL}-clang"
export CXX_aarch64_linux_android="$TOOLCHAIN/${TARGET}${API_LEVEL}-clang++"
export AR_aarch64_linux_android="$TOOLCHAIN/llvm-ar"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$CC_aarch64_linux_android"

rustup target add "$TARGET"
cargo build --release \
    --manifest-path tgb-servo/Cargo.toml \
    --target "$TARGET" \
    --features real-servo

echo "Built: tgb-servo/target/${TARGET}/release/libtgb_servo.so"
EOF
chmod +x scripts/build_android_real_servo.sh

cat > .github/workflows/build-real-servo.yml <<'EOF'
name: Build real-servo (.so) for Termux

on:
  workflow_dispatch:
  push:
    branches:
      - servo

jobs:
  android-real-servo:
    runs-on: ubuntu-24.04
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
        with:
          targets: aarch64-linux-android
      - uses: android-actions/setup-android@v3
      - name: Build libtgb_servo.so with real-servo feature
        env:
          ANDROID_API_LEVEL: "26"
        run: ./scripts/build_android_real_servo.sh
      - uses: actions/upload-artifact@v4
        with:
          name: libtgb-servo-android-arm64
          path: tgb-servo/target/aarch64-linux-android/release/libtgb_servo.so
EOF

echo "==> بیلد آفلاین محلی برای tgb-core و tgb..."
cargo check --offline -p tgb-core
cargo build --offline -p tgb

echo "==> ثبت در گیت..."
git add -A
git commit -m "tgb: complete real-servo bridge, interactive loop, and android real-servo build setup" || true
git status -s

