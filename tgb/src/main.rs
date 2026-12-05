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

    let eng = unsafe { (api.new_fn)(128, (18 * mode.cell_h()) as u32) };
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
    if let Ok(txt) = env::var("TGB_TEXT_INPUT") {
        if !txt.is_empty() {
            let t_json = serde_json::to_string(&Command::TextInput { tab_id: 1, text: txt }).unwrap();
            let _ = unsafe { (api.send_cmd_fn)(eng, t_json.as_ptr() as *const c_char, t_json.len()) };
        }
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
                                    let mut owned_rgba = unsafe {
                                        std::slice::from_raw_parts(
                                            acquired.data_ptr as *const u8,
                                            acquired.data_len,
                                        )
                                    }.to_vec();
                                    let hud_label = format!("TGB {}", mode.name());
                                    font4x8::draw_text_rgba(
                                        &mut owned_rgba,
                                        acquired.stride as usize,
                                        acquired.width,
                                        acquired.height,
                                        2,
                                        2,
                                        &hud_label,
                                        [255, 255, 255, 255],
                                    );
                                    let rgba = owned_rgba.as_slice();
                                    let rendered = render_rgba_to_ansi(
                                        rgba,
                                        acquired.stride as usize,
                                        acquired.width,
                                        acquired.height,
                                        64,
                                        18,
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
                                }
                                unsafe { (api.release_frame_fn)(eng, acquired.slot_id) };
                            }
                        }
                        Event::Error { tab_id, message } => {
                            eprintln!("[error tab={tab_id:?}] {message}");
                        }
                        Event::TitleChanged { tab_id, title } => {
                            eprintln!("[tab {tab_id}] title: {title}");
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
    println!("\x1b[0m\nDone.");
}
