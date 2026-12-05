mod bidi;
mod compositor;
mod input;
mod keymap;
mod render;
mod text_overlay;

use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use dpi::PhysicalSize;
use euclid::{Point2D, Rect, Size2D};
use servo::{
    JSValue, RenderingContext, ServoBuilder, SoftwareRenderingContext, WebView, WebViewBuilder,
    WebViewDelegate,
};
use url::Url;

use compositor::HybridCompositor;
use input::{poll_event, terminal_size, TermEvent, TermGuard};
use keymap::{map_char, InputLang};
use text_overlay::{build_extract_js, TextOverlay};

static FRAME_READY: AtomicBool = AtomicBool::new(false);
static RESIZED: AtomicBool = AtomicBool::new(false);
static QUIT: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, PartialEq, Eq)]
enum UiMode {
    Nav,
    Input,
    UrlBar,
}

extern "C" fn on_signal(_: libc::c_int) {
    QUIT.store(true, Ordering::SeqCst);
}

extern "C" fn on_winch(_: libc::c_int) {
    RESIZED.store(true, Ordering::SeqCst);
}

struct TgbDelegate;
impl WebViewDelegate for TgbDelegate {
    fn notify_new_frame_ready(&self, webview: WebView) {
        webview.paint();
        FRAME_READY.store(true, Ordering::SeqCst);
    }
}

#[cfg(target_os = "android")]
fn disable_android_heap_tagging() {
    extern "C" {
        fn mallopt(param: libc::c_int, value: libc::c_int) -> libc::c_int;
    }
    unsafe {
        mallopt(-204, 0);
    }
}

fn js_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            _ => out.push(ch),
        }
    }
    out
}

fn request_text_sync(
    webview: &WebView,
    hide_in_page: bool,
    pending_text: &Arc<Mutex<Option<String>>>,
    text_ready: &Arc<AtomicBool>,
) {
    let script = build_extract_js(hide_in_page);
    let slot = Arc::clone(pending_text);
    let flag = Arc::clone(text_ready);
    webview.evaluate_javascript(script, move |res| {
        if let Ok(JSValue::String(payload)) = res {
            if let Ok(mut guard) = slot.lock() {
                *guard = Some(payload);
                flag.store(true, Ordering::SeqCst);
            }
        }
    });
}

fn main() {
    #[cfg(target_os = "android")]
    disable_android_heap_tagging();

    unsafe {
        libc::signal(libc::SIGINT, on_signal as usize);
        libc::signal(libc::SIGTERM, on_signal as usize);
        libc::signal(libc::SIGWINCH, on_winch as usize);
    }

    let mut current_url = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "https://example.com".to_string());
    let url = Url::parse(&current_url).expect("Invalid URL");

    let (mut cols, mut rows) = terminal_size();
    let mut bar_rows = if rows > 4 { 1 } else { 0 };
    let mut view_rows = rows.saturating_sub(bar_rows).max(1);
    let mut width = (cols * 2) as u32;
    let mut height = (view_rows * 4) as u32;

    let rendering_context = Rc::new(
        SoftwareRenderingContext::new(PhysicalSize::new(width, height))
            .expect("Failed to create headless software rendering context"),
    );

    let servo = ServoBuilder::default().build();
    let webview = WebViewBuilder::new(&servo, rendering_context.clone())
        .url(url)
        .delegate(Rc::new(TgbDelegate))
        .build();

    let _guard = TermGuard::enter();
    let mut comp = HybridCompositor::new(cols, rows);
    let mut overlay = TextOverlay::new();

    let mut ui_mode = UiMode::Nav;
    let mut lang = InputLang::En;
    let mut url_buf = String::new();
    let input_focused = Arc::new(AtomicBool::new(false));
    let focus_changed = Arc::new(AtomicBool::new(false));

    let pending_text: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let text_ready = Arc::new(AtomicBool::new(false));
    let mut last_rgba: Vec<u8> = Vec::new();
    let mut last_img_w: usize = 0;
    let mut last_img_h: usize = 0;
    let mut need_text_sync = true;
    let mut last_sync = Instant::now() - Duration::from_secs(2);

    let mut rect = Rect::new(
        Point2D::new(0, 0),
        Size2D::new(width as i32, height as i32),
    );

    let mut frame_count: u32 = 0;
    let mut fps: u32 = 0;
    let mut fps_timer = Instant::now();
    let mut bar_dirty = true;

    while !QUIT.load(Ordering::SeqCst) {
        // Dynamic resize (Termux keyboard/rotation & PC window resize)
        let _ = RESIZED.swap(false, Ordering::SeqCst);
        let (new_cols, new_rows) = terminal_size();
        if (new_cols != cols || new_rows != rows) && new_cols >= 4 && new_rows >= 2 {
            cols = new_cols;
            rows = new_rows;
            bar_rows = if rows > 4 { 1 } else { 0 };
            view_rows = rows.saturating_sub(bar_rows).max(1);
            width = (cols * 2) as u32;
            height = (view_rows * 4) as u32;
            rect = Rect::new(
                Point2D::new(0, 0),
                Size2D::new(width as i32, height as i32),
            );
            let new_size = PhysicalSize::new(width, height);
            rendering_context.resize(new_size);
            webview.resize(new_size);
            comp.resize(cols, rows);
            last_rgba.clear();
            last_img_w = 0;
            last_img_h = 0;
            need_text_sync = true;
            bar_dirty = true;
            FRAME_READY.store(true, Ordering::SeqCst);
        }

        if focus_changed.swap(false, Ordering::SeqCst) && ui_mode != UiMode::UrlBar {
            ui_mode = if input_focused.load(Ordering::SeqCst) {
                UiMode::Input
            } else {
                UiMode::Nav
            };
            bar_dirty = true;
        }

        while let Some(ev) = poll_event() {
            match ev {
                TermEvent::Quit => QUIT.store(true, Ordering::SeqCst),
                TermEvent::ToggleLang => {
                    lang.toggle();
                    bar_dirty = true;
                }
                TermEvent::OpenUrlBar => {
                    ui_mode = UiMode::UrlBar;
                    url_buf = current_url.clone();
                    bar_dirty = true;
                }
                TermEvent::Escape => {
                    ui_mode = UiMode::Nav;
                    webview.evaluate_javascript(
                        "if(document.activeElement) document.activeElement.blur();".to_string(),
                        |_| {},
                    );
                    need_text_sync = true;
                    bar_dirty = true;
                }
                TermEvent::Scroll(dy) => {
                    let js = format!("window.scrollBy(0, {});", dy);
                    webview.evaluate_javascript(js, |_| {});
                    // Force clean full repaint after scroll to eliminate horizontal artifact lines
                    comp.invalidate();
                    FRAME_READY.store(true, Ordering::SeqCst);
                    need_text_sync = true;
                }
                TermEvent::Click(col, row) => {
                    if row == 0 && bar_rows > 0 {
                        ui_mode = UiMode::UrlBar;
                        url_buf = current_url.clone();
                        bar_dirty = true;
                    } else if row >= bar_rows {
                        let px = col * 2;
                        let py = (row - bar_rows) * 4;
                        let js = format!(
                            r#"(() => {{
                                const el = document.elementFromPoint({}, {});
                                if (!el) return 'NAV';
                                const inp = el.closest('input, textarea, [contenteditable="true"]');
                                if (inp) {{ inp.focus(); inp.click(); return 'INPUT'; }}
                                el.click();
                                return 'NAV';
                            }})()"#,
                            px, py
                        );
                        let f_slot = Arc::clone(&input_focused);
                        let f_chg = Arc::clone(&focus_changed);
                        webview.evaluate_javascript(js, move |res| {
                            let is_inp = matches!(res, Ok(JSValue::String(ref s)) if s == "INPUT");
                            f_slot.store(is_inp, Ordering::SeqCst);
                            f_chg.store(true, Ordering::SeqCst);
                        });
                        comp.invalidate();
                        FRAME_READY.store(true, Ordering::SeqCst);
                        need_text_sync = true;
                    }
                }
                TermEvent::Enter => match ui_mode {
                    UiMode::UrlBar => {
                        let mut target = url_buf.trim().to_string();
                        if !target.is_empty() {
                            if !target.contains("://") {
                                target = format!("https://{}", target);
                            }
                            current_url = target.clone();
                            let js = format!("window.location.href = '{}';", js_escape(&target));
                            webview.evaluate_javascript(js, |_| {});
                            comp.invalidate_full_clear();
                            FRAME_READY.store(true, Ordering::SeqCst);
                            need_text_sync = true;
                        }
                        ui_mode = UiMode::Nav;
                        bar_dirty = true;
                    }
                    UiMode::Input => {
                        let js = r#"(() => {
                            const el = document.activeElement;
                            if (!el) return;
                            el.dispatchEvent(new KeyboardEvent('keydown', {key:'Enter', keyCode:13, bubbles:true}));
                            if (el.form) {
                                if (el.form.requestSubmit) el.form.requestSubmit();
                                else el.form.submit();
                            }
                        })()"#.to_string();
                        webview.evaluate_javascript(js, |_| {});
                        comp.invalidate();
                        FRAME_READY.store(true, Ordering::SeqCst);
                        need_text_sync = true;
                    }
                    UiMode::Nav => {}
                },
                TermEvent::Backspace => match ui_mode {
                    UiMode::UrlBar => {
                        url_buf.pop();
                        bar_dirty = true;
                    }
                    UiMode::Input => {
                        let js = r#"(() => {
                            const el = document.activeElement;
                            if (!el) return;
                            if (typeof el.value === 'string' && el.value.length > 0) {
                                el.value = el.value.slice(0, -1);
                                el.dispatchEvent(new Event('input', {bubbles:true}));
                            }
                        })()"#.to_string();
                        webview.evaluate_javascript(js, |_| {});
                        need_text_sync = true;
                    }
                    UiMode::Nav => {}
                },
                TermEvent::Char(raw_ch) => match ui_mode {
                    UiMode::UrlBar => {
                        let ch = map_char(raw_ch, lang);
                        url_buf.push(ch);
                        bar_dirty = true;
                    }
                    UiMode::Input => {
                        let ch = map_char(raw_ch, lang);
                        let mut s = String::new();
                        s.push(ch);
                        let js = format!(
                            r#"(() => {{
                                const el = document.activeElement;
                                if (!el) return;
                                if (typeof el.value === 'string') {{
                                    el.value += '{}';
                                    el.dispatchEvent(new Event('input', {{bubbles:true}}));
                                }} else if (el.isContentEditable) {{
                                    el.textContent += '{}';
                                }}
                            }})()"#,
                            js_escape(&s),
                            js_escape(&s)
                        );
                        webview.evaluate_javascript(js, |_| {});
                        need_text_sync = true;
                    }
                    UiMode::Nav => match raw_ch {
                        'q' | 'Q' => QUIT.store(true, Ordering::SeqCst),
                        't' | 'T' => {
                            overlay.toggle();
                            need_text_sync = true;
                            comp.invalidate_full_clear();
                            FRAME_READY.store(true, Ordering::SeqCst);
                            bar_dirty = true;
                        }
                        'r' | 'R' => {
                            need_text_sync = true;
                            comp.invalidate_full_clear();
                            FRAME_READY.store(true, Ordering::SeqCst);
                            bar_dirty = true;
                        }
                        'j' => {
                            webview.evaluate_javascript("window.scrollBy(0, 48);".to_string(), |_| {});
                            comp.invalidate();
                            FRAME_READY.store(true, Ordering::SeqCst);
                            need_text_sync = true;
                        }
                        'k' => {
                            webview.evaluate_javascript("window.scrollBy(0, -48);".to_string(), |_| {});
                            comp.invalidate();
                            FRAME_READY.store(true, Ordering::SeqCst);
                            need_text_sync = true;
                        }
                        'g' | 'G' => {
                            ui_mode = UiMode::UrlBar;
                            url_buf = current_url.clone();
                            bar_dirty = true;
                        }
                        'i' | 'I' => {
                            ui_mode = UiMode::Input;
                            webview.evaluate_javascript(
                                "const i=document.querySelector('input:not([type=hidden]),textarea'); if(i) i.focus();".to_string(),
                                |_| {},
                            );
                            need_text_sync = true;
                            bar_dirty = true;
                        }
                        _ => {}
                    },
                },
            }
        }

        servo.spin_event_loop();

        let has_frame = FRAME_READY.swap(false, Ordering::SeqCst);
        let mut should_flush = false;

        if has_frame {
            webview.paint();
            if let Some(img) = rendering_context.read_to_image(rect.into()) {
                last_img_w = img.width() as usize;
                last_img_h = img.height() as usize;
                last_rgba.clear();
                last_rgba.extend_from_slice(img.as_raw());
                comp.draw_rgba_octant(&last_rgba, last_img_w, last_img_h, bar_rows);
                if overlay.enabled {
                    comp.overlay_text(&overlay.spans);
                }
                frame_count += 1;
                should_flush = true;
            }
            if last_sync.elapsed() >= Duration::from_millis(300) {
                need_text_sync = true;
            }
        }

        if need_text_sync && last_sync.elapsed() >= Duration::from_millis(80) {
            request_text_sync(&webview, overlay.enabled, &pending_text, &text_ready);
            need_text_sync = false;
            last_sync = Instant::now();
        }

        if text_ready.swap(false, Ordering::SeqCst) {
            if let Ok(mut guard) = pending_text.lock() {
                if let Some(payload) = guard.take() {
                    overlay.load_from_wire(&payload, bar_rows);
                    if !last_rgba.is_empty() {
                        comp.draw_rgba_octant(&last_rgba, last_img_w, last_img_h, bar_rows);
                        if overlay.enabled {
                            comp.overlay_text(&overlay.spans);
                        }
                        should_flush = true;
                    }
                }
            }
        }

        if fps_timer.elapsed() >= Duration::from_secs(1) {
            fps = frame_count;
            frame_count = 0;
            fps_timer = Instant::now();
            bar_dirty = true;
        }

        if bar_rows > 0 && (bar_dirty || should_flush) {
            let lang_tag = lang.label();
            let status = match ui_mode {
                UiMode::UrlBar => format!(" URL [{lang_tag}]: {url_buf}|  (Enter:go Esc:cancel ^Space:lang)"),
                UiMode::Input => format!(" INPUT [{lang_tag}] {fps}fps | {current_url}  (Esc:nav ^Space:lang ^Q:quit)"),
                UiMode::Nav => {
                    let mode = if overlay.enabled { "HYBRID" } else { "OCTANT" };
                    format!(" TGB [{mode}|{lang_tag}] {fps}fps | {current_url}  (i:type g:url t:mode q:quit)")
                }
            };
            let bg = match ui_mode {
                UiMode::UrlBar => (22, 64, 48),
                UiMode::Input => (68, 34, 96),
                UiMode::Nav => (24, 30, 44),
            };
            comp.draw_bar(0, &status, (235, 240, 255), bg);
            bar_dirty = false;
            should_flush = true;
        }

        if should_flush {
            let _ = comp.flush();
        }

        std::thread::sleep(Duration::from_millis(16));
    }
}
