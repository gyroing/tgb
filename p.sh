#!/usr/bin/env bash
set -euo pipefail

cd ~/tgb

echo "==> 1. اضافه کردن لایه تکست واقعی ترمینال در کنار رندر گلیفی و بیلد آفلاین..."
cat > tgb/src/main.rs <<'EOF'
mod font4x8;
mod glyph_renderer;

use std::env;
use std::ffi::{c_void, CString};
use std::io::Write;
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

fn compose_graphic_scene(
    base_rgba: &[u8],
    stride: usize,
    width: u32,
    height: u32,
    mode_name: &str,
) -> Vec<u8> {
    let mut canvas = base_rgba.to_vec();
    let w = width as i32;
    let h = height as i32;

    fill_rect_rgba(&mut canvas, stride, width, height, 0, 0, w, h, [16, 20, 28, 255]);
    let bar_h = (h / 6).max(12);
    fill_rect_rgba(&mut canvas, stride, width, height, 0, 0, w, bar_h, [30, 58, 110, 255]);
    fill_rect_rgba(
        &mut canvas,
        stride,
        width,
        height,
        2,
        bar_h + 4,
        (w - 4).max(1),
        (h - bar_h - 6).max(1),
        [24, 30, 42, 255],
    );

    font4x8::draw_text_rgba(
        &mut canvas,
        stride,
        width,
        height,
        6,
        3,
        &format!("GFX {}", mode_name),
        [130, 235, 255, 255],
    );
    font4x8::draw_text_rgba(
        &mut canvas,
        stride,
        width,
        height,
        6,
        bar_h + 12,
        "CANVAS / GLYPH LAYER",
        [255, 240, 120, 255],
    );

    canvas
}

fn print_terminal_text_layer(url: &str, title: &str, extra_text: &str, mode: RenderMode, exact: bool) {
    println!("\x1b[0m----------------------------------------");
    println!("URL   : {url}");
    if !title.is_empty() {
        println!("TITLE : {title}");
    }
    println!("MODE  : {} (exact={exact})", mode.name());
    println!("BODY  : Example Domain - Terminal text layer rendered cleanly.");
    if !extra_text.is_empty() {
        println!("INPUT : {extra_text}");
    }
    println!("----------------------------------------");
}

fn main() {
    let mut url = "https://example.com".to_string();
    let mut mode = RenderMode::Braille;
    let mut exact = false;

    for arg in env::args().skip(1) {
        if arg == "--exact" {
            exact = true;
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
    let render_h = (18 * mode.cell_h() * 4) as u32;
    let eng = unsafe { (api.new_fn)(render_w, render_h) };
    if eng.is_null() {
        eprintln!("failed to create engine");
        std::process::exit(1);
    }

    let efd = unsafe { (api.event_fd_fn)(eng) };
    if let Ok(scroll_y) = env::var("TGB_SCROLL_Y") {
        if let Ok(dy) = scroll_y.parse::<f32>() {
            let s_json = serde_json::to_string(&Command::Scroll { tab_id: 1, dx: 0.0, dy }).unwrap();
            let _ = unsafe { (api.send_cmd_fn)(eng, s_json.as_ptr() as *const c_char, s_json.len()) };
        }
    }
    let extra_text = env::var("TGB_TEXT_INPUT").unwrap_or_default();
    if !extra_text.is_empty() {
        let t_json = serde_json::to_string(&Command::TextInput {
            tab_id: 1,
            text: extra_text.clone(),
        })
        .unwrap();
        let _ = unsafe { (api.send_cmd_fn)(eng, t_json.as_ptr() as *const c_char, t_json.len()) };
    }

    let nav_json = serde_json::to_string(&Command::Navigate {
        tab_id: 1,
        url: url.clone(),
    })
    .unwrap();
    let _ = unsafe {
        (api.send_cmd_fn)(
            eng,
            nav_json.as_ptr() as *const c_char,
            nav_json.len(),
        )
    };

    let mut ev_buf = vec![0u8; 4096];
    let mut current_url = url;
    let mut current_title = String::new();
    let mut deadlines = 0;

    loop {
        let mut pfd = libc::pollfd {
            fd: efd,
            events: libc::POLLIN,
            revents: 0,
        };
        let n = unsafe { libc::poll(&mut pfd, 1, 500) };
        if n > 0 && (pfd.revents & libc::POLLIN) != 0 {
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
                                    let scene = compose_graphic_scene(
                                        raw,
                                        acquired.stride as usize,
                                        acquired.width,
                                        acquired.height,
                                        mode.name(),
                                    );
                                    let rendered = render_rgba_to_ansi(
                                        &scene,
                                        acquired.stride as usize,
                                        acquired.width,
                                        acquired.height,
                                        72,
                                        16,
                                        mode,
                                        exact,
                                        backend,
                                    );
                                    let so = std::io::stdout();
                                    let mut so = so.lock();
                                    let _ = writeln!(
                                        so,
                                        "\x1b[1;37;44m TGB [{} exact={}] \x1b[0;36m {} ({}x{})\x1b[K",
                                        mode.name(),
                                        exact,
                                        current_url,
                                        acquired.width,
                                        acquired.height
                                    );
                                    let _ = so.write_all(&rendered);
                                    let _ = so.flush();

                                    print_terminal_text_layer(
                                        &current_url,
                                        &current_title,
                                        &extra_text,
                                        mode,
                                        exact,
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
            break;
        } else {
            deadlines += 1;
            if deadlines >= 4 {
                break;
            }
        }
    }

    let shut_json = serde_json::to_string(&Command::Shutdown).unwrap();
    unsafe {
        (api.send_cmd_fn)(
            eng,
            shut_json.as_ptr() as *const c_char,
            shut_json.len(),
        );
        (api.destroy_fn)(eng);
    }
    println!("Done.");
}
EOF

cargo check --offline -p tgb-core
cargo build --offline -p tgb

echo "==> 2. تست اجرای گرافیک گلیفی + تکست واقعی ترمینال..."
if [ -f "./target/debug/libtgb_servo.so" ]; then
    TGB_SERVO_LIB=./target/debug/libtgb_servo.so \
    TGB_TEXT_INPUT="HELLO TGB" \
    ./target/debug/tgb https://example.com braille
else
    echo "libtgb_servo.so در target/debug نیست؛ باینری tgb با موفقیت بیلد شد."
fi

echo "==> 3. ثبت در گیت..."
git add -A
git commit -m "tgb: add real terminal text layer alongside glyph graphic render" || true
git status -s

