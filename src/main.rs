mod b64;
mod bidi;
mod clipboard;
mod compositor;
mod input;
mod keymap;
mod profile;
mod render;
mod tabs;
mod text_edit;
mod text_overlay;
mod wasm_server;

#[cfg(feature = "c-abi-so")]
pub mod c_abi;

use std::path::Path;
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
use profile::{local_path_to_file_url, ProfileStore};
use tabs::{BrowserTab, TabManager};
use text_edit::TextBuffer;
use text_overlay::{build_extract_js, TextOverlay};
use wasm_server::LocalWasmServer;

static FRAME_READY: AtomicBool = AtomicBool::new(false);
static RESIZED: AtomicBool = AtomicBool::new(false);
static QUIT: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, PartialEq, Eq)]
enum UiMode {
    Nav,
    Input,
    UrlBar,
    FindBar,
    ModalHistory,
    ModalBookmarks,
    ModalDownloads,
    ModalUpload,
    ModalJsDialog,
}

#[derive(Clone, Debug)]
struct PendingDialog {
    kind: String,    // ALERT | CONFIRM | PROMPT | BEFOREUNLOAD
    message: String,
    input: TextBuffer,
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

fn normalize_url_input(raw: &str) -> String {
    let t = raw.trim();
    if t.is_empty() {
        return String::new();
    }
    if t.starts_with('/') || t.starts_with("./") || t.starts_with("../") {
        return local_path_to_file_url(Path::new(t));
    }
    if t.contains("://")
        || t.starts_with("about:")
        || t.starts_with("file:")
        || t.starts_with("mailto:")
        || t.starts_with("tel:")
    {
        t.to_string()
    } else {
        format!("https://{}", t)
    }
}

fn guess_mime_from_path(path: &Path) -> &'static str {
    match path.extension().and_then(|s| s.to_str()).unwrap_or("") {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        "json" => "application/json",
        "txt" => "text/plain",
        "html" | "htm" => "text/html",
        "js" => "application/javascript",
        "wasm" => "application/wasm",
        _ => "application/octet-stream",
    }
}

/// Installs non-destructive page bridge:
/// - Pure Black (#000000) stylesheet + MutationObserver persistence
/// - Real User-Agent identity override (Desktop / Mobile)
/// - Non-blocking JS dialogs (alert/confirm/prompt/beforeunload) & window.open() popup queue
fn install_page_bridge(webview: &WebView, pure_black: bool, mobile_ua: bool) {
    let blk_disabled = if pure_black { "false" } else { "true" };
    let ua_str = if mobile_ua {
        "Mozilla/5.0 (Linux; Android 14; Mobile) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Mobile Safari/537.36"
    } else {
        "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36"
    };
    let js = format!(
        r#"(() => {{
            let st = document.getElementById('__tgb_pure_black');
            if (!st && document.head) {{
                st = document.createElement('style');
                st.id = '__tgb_pure_black';
                st.textContent = 'html, body, main, article, section, aside, nav, header, footer, [data-theme], [class*="surface"], [class*="bg-"] {{ background-color: #000000 !important; }}';
                document.head.appendChild(st);
            }}
            if (st) st.disabled = {blk_disabled};

            try {{
                Object.defineProperty(navigator, 'userAgent', {{ get: () => '{ua_str}', configurable: true }});
            }} catch (_) {{}}

            if (!window.__tgb_bridge_installed) {{
                window.__tgb_bridge_installed = true;
                window.__tgb_queue = [];
                window.__tgb_last_dialog_res = null;
                window.alert = (msg) => {{
                    window.__tgb_queue.push('DIALOG|ALERT|' + String(msg || '').replace(/[\r\n|]/g, ' '));
                }};
                window.confirm = (msg) => {{
                    window.__tgb_queue.push('DIALOG|CONFIRM|' + String(msg || '').replace(/[\r\n|]/g, ' '));
                    return true;
                }};
                window.prompt = (msg, defVal) => {{
                    window.__tgb_queue.push('DIALOG|PROMPT|' + String(msg || '').replace(/[\r\n|]/g, ' ') + '|' + String(defVal || '').replace(/[\r\n|]/g, ' '));
                    return defVal || '';
                }};
                window.open = (url) => {{
                    if (url) {{
                        try {{
                            const abs = new URL(url, window.location.href).href;
                            window.__tgb_queue.push('POPUP|' + abs);
                        }} catch (_) {{
                            window.__tgb_queue.push('POPUP|' + String(url));
                        }}
                    }}
                    return null;
                }};
            }}
        }})()"#
    );
    webview.evaluate_javascript(js, |_| {});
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

    let raw_arg = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "https://example.com".to_string());
    let initial_url = normalize_url_input(&raw_arg);
    let parsed_url =
        Url::parse(&initial_url).unwrap_or_else(|_| Url::parse("https://example.com").unwrap());

    let (mut cols, mut rows) = terminal_size();
    let mut bar_rows = if rows > 4 { 1 } else { 0 };
    let mut view_rows = rows.saturating_sub(bar_rows).max(1);
    let mut width = (cols * 2) as u32;
    let mut height = (view_rows * 4) as u32;
    let mut view_size = PhysicalSize::new(width, height);

    let rendering_context = Rc::new(
        SoftwareRenderingContext::new(view_size)
            .expect("Failed to create headless software rendering context"),
    );

    let servo = ServoBuilder::default().build();
    let first_wv = WebViewBuilder::new(&servo, rendering_context.clone())
        .url(parsed_url)
        .delegate(Rc::new(TgbDelegate))
        .build();

    let mut tab_mgr = TabManager::new(BrowserTab {
        webview: first_wv,
        url: initial_url.clone(),
        muted: false,
        zoom: 100,
    });

    let mut store = ProfileStore::load();
    store.record_history(&initial_url);

    let mut wasm_srv = LocalWasmServer::new();
    let _guard = TermGuard::enter();
    let mut comp = HybridCompositor::new(cols, rows);
    let mut overlay = TextOverlay::new();

    let mut ui_mode = UiMode::Nav;
    let mut lang = InputLang::En;
    let mut pure_black = true;
    let mut mobile_ua = false;

    let mut url_buf = TextBuffer::from_str(&initial_url);
    let mut find_buf = TextBuffer::default();
    let mut upload_buf = TextBuffer::default();
    let mut active_dialog: Option<PendingDialog> = None;
    let mut modal_sel: usize = 0;
    let mut toast_msg = String::new();
    let mut last_cursor_px: (usize, usize) = (20, 20);

    let input_focused = Arc::new(AtomicBool::new(false));
    let focus_changed = Arc::new(AtomicBool::new(false));
    let open_upload_req = Arc::new(AtomicBool::new(false));
    let pending_text: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let text_ready = Arc::new(AtomicBool::new(false));
    let pending_copy: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let pending_save_html: Arc<Mutex<Option<(String, String)>>> = Arc::new(Mutex::new(None));
    let pending_save_res: Arc<Mutex<Option<(String, String, bool)>>> = Arc::new(Mutex::new(None));
    let pending_bridge_events: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));

    let mut last_rgba: Vec<u8> = Vec::new();
    let mut last_img_w: usize = 0;
    let mut last_img_h: usize = 0;
    let mut need_text_sync = false;
    let mut need_bridge_apply = true;
    let mut last_sync = Instant::now() - Duration::from_secs(2);
    let mut last_bridge_poll = Instant::now();

    let mut rect = Rect::new(
        Point2D::new(0, 0),
        Size2D::new(width as i32, height as i32),
    );

    let mut frame_count: u32 = 0;
    let mut fps: u32 = 0;
    let mut fps_timer = Instant::now();
    let mut bar_dirty = true;

    while !QUIT.load(Ordering::SeqCst) {
        // 1. Dynamic resize (Termux keyboard show/hide, rotation, PC terminal resize)
        let _ = RESIZED.swap(false, Ordering::SeqCst);
        let (new_cols, new_rows) = terminal_size();
        if (new_cols != cols || new_rows != rows) && new_cols >= 4 && new_rows >= 2 {
            cols = new_cols;
            rows = new_rows;
            bar_rows = if rows > 4 { 1 } else { 0 };
            view_rows = rows.saturating_sub(bar_rows).max(1);
            width = (cols * 2) as u32;
            height = (view_rows * 4) as u32;
            view_size = PhysicalSize::new(width, height);
            rect = Rect::new(
                Point2D::new(0, 0),
                Size2D::new(width as i32, height as i32),
            );
            rendering_context.resize(view_size);
            tab_mgr.active_tab().webview.resize(view_size);
            comp.resize(cols, rows);
            last_rgba.clear();
            last_img_w = 0;
            last_img_h = 0;
            need_text_sync = overlay.enabled;
            bar_dirty = true;
            FRAME_READY.store(true, Ordering::SeqCst);
        }

        // 2. Drain async results (Clipboard, HTML Save, Image/Script Save, Upload trigger, Popups, JS Dialogs)
        if open_upload_req.swap(false, Ordering::SeqCst) {
            ui_mode = UiMode::ModalUpload;
            upload_buf.clear();
            bar_dirty = true;
        }

        if let Ok(mut g) = pending_copy.lock() {
            if let Some(txt) = g.take() {
                let _ = clipboard::write_system_clipboard(&txt);
                toast_msg = format!("COPIED {}ch", txt.chars().count());
                bar_dirty = true;
            }
        }

        if let Ok(mut g) = pending_save_html.lock() {
            if let Some((fname, html)) = g.take() {
                match store.save_standard_file(&fname, html.as_bytes()) {
                    Ok(p) => toast_msg = format!("SAVED {}", p.display()),
                    Err(e) => toast_msg = format!("SAVE ERR: {}", e),
                }
                bar_dirty = true;
            }
        }

        if let Ok(mut g) = pending_save_res.lock() {
            if let Some((fname, data, is_b64)) = g.take() {
                let bytes_res = if is_b64 {
                    b64::decode(&data)
                } else {
                    Ok(data.into_bytes())
                };
                match bytes_res.and_then(|b| store.save_standard_file(&fname, &b)) {
                    Ok(p) => toast_msg = format!("SAVED {}", p.display()),
                    Err(e) => toast_msg = format!("RES ERR: {}", e),
                }
                bar_dirty = true;
            }
        }

        if let Ok(mut evs) = pending_bridge_events.lock() {
            for item in evs.drain(..) {
                if let Some(pop_url) = item.strip_prefix("POPUP|") {
                    tab_mgr.new_tab(
                        &servo,
                        &rendering_context,
                        Rc::new(TgbDelegate),
                        pop_url,
                        view_size,
                    );
                    store.record_history(pop_url);
                    comp.invalidate_full_clear();
                    need_bridge_apply = true;
                    FRAME_READY.store(true, Ordering::SeqCst);
                    bar_dirty = true;
                } else if let Some(rest) = item.strip_prefix("DIALOG|") {
                    let mut p = rest.splitn(3, '|');
                    let kind = p.next().unwrap_or("ALERT").to_string();
                    let message = p.next().unwrap_or("").to_string();
                    let default_val = p.next().unwrap_or("");
                    active_dialog = Some(PendingDialog {
                        kind,
                        message,
                        input: TextBuffer::from_str(default_val),
                    });
                    ui_mode = UiMode::ModalJsDialog;
                    bar_dirty = true;
                } else if let Some(proto) = item.strip_prefix("PROTO|") {
                    toast_msg = format!("LINK: {}", proto);
                    bar_dirty = true;
                }
            }
        }

        if focus_changed.swap(false, Ordering::SeqCst) && ui_mode == UiMode::Nav {
            if input_focused.load(Ordering::SeqCst) {
                ui_mode = UiMode::Input;
                bar_dirty = true;
            }
        }

        // 3. Process terminal input events
        while let Some(ev) = poll_event() {
            match ev {
                TermEvent::ToggleLang => {
                    lang.toggle();
                    bar_dirty = true;
                }
                TermEvent::TabNew => {
                    tab_mgr.new_tab(
                        &servo,
                        &rendering_context,
                        Rc::new(TgbDelegate),
                        "about:blank",
                        view_size,
                    );
                    ui_mode = UiMode::UrlBar;
                    url_buf.clear();
                    comp.invalidate_full_clear();
                    need_bridge_apply = true;
                    FRAME_READY.store(true, Ordering::SeqCst);
                    bar_dirty = true;
                }
                TermEvent::TabClose => {
                    if tab_mgr.close_active() {
                        tab_mgr.active_tab().webview.resize(view_size);
                        comp.invalidate_full_clear();
                        FRAME_READY.store(true, Ordering::SeqCst);
                        bar_dirty = true;
                    } else {
                        let urls: Vec<String> = tab_mgr.tabs.iter().map(|t| t.url.clone()).collect();
                        store.save_session(&urls);
                        wasm_srv.stop();
                        QUIT.store(true, Ordering::SeqCst);
                    }
                }
                TermEvent::TabNext => {
                    tab_mgr.next();
                    tab_mgr.active_tab().webview.resize(view_size);
                    comp.invalidate_full_clear();
                    FRAME_READY.store(true, Ordering::SeqCst);
                    bar_dirty = true;
                }
                TermEvent::TabPrev => {
                    tab_mgr.prev();
                    tab_mgr.active_tab().webview.resize(view_size);
                    comp.invalidate_full_clear();
                    FRAME_READY.store(true, Ordering::SeqCst);
                    bar_dirty = true;
                }
                TermEvent::TabSelect(n) => {
                    tab_mgr.select_one_based(n);
                    tab_mgr.active_tab().webview.resize(view_size);
                    comp.invalidate_full_clear();
                    FRAME_READY.store(true, Ordering::SeqCst);
                    bar_dirty = true;
                }
                TermEvent::TabSelectLast => {
                    tab_mgr.select_last();
                    tab_mgr.active_tab().webview.resize(view_size);
                    comp.invalidate_full_clear();
                    FRAME_READY.store(true, Ordering::SeqCst);
                    bar_dirty = true;
                }
                TermEvent::TabDuplicate => {
                    let cur_url = tab_mgr.active_tab().url.clone();
                    tab_mgr.new_tab(
                        &servo,
                        &rendering_context,
                        Rc::new(TgbDelegate),
                        &cur_url,
                        view_size,
                    );
                    comp.invalidate_full_clear();
                    need_bridge_apply = true;
                    FRAME_READY.store(true, Ordering::SeqCst);
                    bar_dirty = true;
                }
                TermEvent::TabMute => {
                    let tab = tab_mgr.active_tab_mut();
                    tab.muted = !tab.muted;
                    let m = if tab.muted { "true" } else { "false" };
                    tab.webview.evaluate_javascript(
                        format!("document.querySelectorAll('video,audio').forEach(e=>e.muted={});", m),
                        |_| {},
                    );
                    bar_dirty = true;
                }
                TermEvent::ToggleWasmServer => {
                    match wasm_srv.toggle(&store.downloads_dir) {
                        Ok(true) => {
                            if let Some(addr) = wasm_srv.bound_addr() {
                                toast_msg = format!("WASM http://{}", addr);
                            }
                        }
                        Ok(false) => toast_msg = "WASM OFF".to_string(),
                        Err(e) => toast_msg = format!("WASM ERR: {}", e),
                    }
                    bar_dirty = true;
                }
                TermEvent::OpenHelpHtml => {
                    let help_url = store.ensure_help_html_url();
                    tab_mgr.new_tab(
                        &servo,
                        &rendering_context,
                        Rc::new(TgbDelegate),
                        &help_url,
                        view_size,
                    );
                    comp.invalidate_full_clear();
                    need_bridge_apply = true;
                    FRAME_READY.store(true, Ordering::SeqCst);
                    bar_dirty = true;
                }
                TermEvent::OpenUrlBar => {
                    ui_mode = UiMode::UrlBar;
                    url_buf.set(&tab_mgr.active_tab().url);
                    bar_dirty = true;
                }
                TermEvent::OpenHistory => {
                    ui_mode = UiMode::ModalHistory;
                    modal_sel = 0;
                    bar_dirty = true;
                }
                TermEvent::OpenBookmarks => {
                    ui_mode = UiMode::ModalBookmarks;
                    modal_sel = 0;
                    bar_dirty = true;
                }
                TermEvent::AddBookmark => {
                    let u = tab_mgr.active_tab().url.clone();
                    store.add_bookmark(&u);
                    toast_msg = "BOOKMARKED".to_string();
                    bar_dirty = true;
                }
                TermEvent::OpenDownloads => {
                    ui_mode = UiMode::ModalDownloads;
                    modal_sel = 0;
                    bar_dirty = true;
                }
                TermEvent::OpenUpload => {
                    ui_mode = UiMode::ModalUpload;
                    upload_buf.clear();
                    bar_dirty = true;
                }
                TermEvent::FindInPage => {
                    ui_mode = UiMode::FindBar;
                    bar_dirty = true;
                }
                TermEvent::FindNext => {
                    let q = find_buf.as_string();
                    if !q.is_empty() {
                        let js = format!("window.find('{}');", js_escape(&q));
                        tab_mgr.active_tab().webview.evaluate_javascript(js, |_| {});
                        FRAME_READY.store(true, Ordering::SeqCst);
                    }
                }
                TermEvent::NavBack => {
                    tab_mgr.active_tab().webview.evaluate_javascript("history.back();".to_string(), |_| {});
                    comp.invalidate_full_clear();
                    need_bridge_apply = true;
                    FRAME_READY.store(true, Ordering::SeqCst);
                }
                TermEvent::NavForward => {
                    tab_mgr.active_tab().webview.evaluate_javascript("history.forward();".to_string(), |_| {});
                    comp.invalidate_full_clear();
                    need_bridge_apply = true;
                    FRAME_READY.store(true, Ordering::SeqCst);
                }
                TermEvent::NavReload => {
                    tab_mgr.active_tab().webview.evaluate_javascript("location.reload();".to_string(), |_| {});
                    comp.invalidate_full_clear();
                    need_bridge_apply = true;
                    FRAME_READY.store(true, Ordering::SeqCst);
                }
                TermEvent::NavStop => {
                    tab_mgr.active_tab().webview.evaluate_javascript("window.stop();".to_string(), |_| {});
                    toast_msg = "STOPPED".to_string();
                    bar_dirty = true;
                }
                TermEvent::ZoomIn => {
                    let tab = tab_mgr.active_tab_mut();
                    tab.zoom = (tab.zoom + 10).min(250);
                    let z = tab.zoom;
                    tab.webview.evaluate_javascript(
                        format!("document.documentElement.style.zoom='{}%';", z),
                        |_| {},
                    );
                    FRAME_READY.store(true, Ordering::SeqCst);
                    bar_dirty = true;
                }
                TermEvent::ZoomOut => {
                    let tab = tab_mgr.active_tab_mut();
                    tab.zoom = tab.zoom.saturating_sub(10).max(50);
                    let z = tab.zoom;
                    tab.webview.evaluate_javascript(
                        format!("document.documentElement.style.zoom='{}%';", z),
                        |_| {},
                    );
                    FRAME_READY.store(true, Ordering::SeqCst);
                    bar_dirty = true;
                }
                TermEvent::ZoomReset => {
                    let tab = tab_mgr.active_tab_mut();
                    tab.zoom = 100;
                    tab.webview.evaluate_javascript(
                        "document.documentElement.style.zoom='100%';".to_string(),
                        |_| {},
                    );
                    FRAME_READY.store(true, Ordering::SeqCst);
                    bar_dirty = true;
                }
                TermEvent::TogglePureBlack => {
                    pure_black = !pure_black;
                    install_page_bridge(&tab_mgr.active_tab().webview, pure_black, mobile_ua);
                    comp.invalidate_full_clear();
                    FRAME_READY.store(true, Ordering::SeqCst);
                    bar_dirty = true;
                }
                TermEvent::ToggleUserAgent => {
                    mobile_ua = !mobile_ua;
                    install_page_bridge(&tab_mgr.active_tab().webview, pure_black, mobile_ua);
                    toast_msg = if mobile_ua { "UA:MOB".to_string() } else { "UA:DSK".to_string() };
                    bar_dirty = true;
                }
                TermEvent::CopyRealText => {
                    let slot = Arc::clone(&pending_copy);
                    let (px, py) = last_cursor_px;
                    let js = format!(
                        r#"(() => {{
                            const sel = window.getSelection ? window.getSelection().toString() : '';
                            if (sel) return sel;
                            const ae = document.activeElement;
                            if (ae && typeof ae.value === 'string' && ae.value) return ae.value;
                            const el = document.elementFromPoint({}, {});
                            if (el && el.innerText && el.innerText.trim()) return el.innerText.trim();
                            return document.title || '';
                        }})()"#,
                        px, py
                    );
                    tab_mgr.active_tab().webview.evaluate_javascript(js, move |res| {
                        if let Ok(JSValue::String(s)) = res {
                            if let Ok(mut g) = slot.lock() {
                                *g = Some(s);
                            }
                        }
                    });
                }
                TermEvent::CutRealText => {
                    let slot = Arc::clone(&pending_copy);
                    let js = r#"(() => {
                        const ae = document.activeElement;
                        if (ae && typeof ae.value === 'string') {
                            const v = ae.value;
                            const proto = Object.getPrototypeOf(ae);
                            const desc = Object.getOwnPropertyDescriptor(proto, 'value');
                            if (desc && desc.set) desc.set.call(ae, '');
                            else ae.value = '';
                            ae.dispatchEvent(new Event('input', {bubbles:true}));
                            return v;
                        }
                        return '';
                    })()"#.to_string();
                    tab_mgr.active_tab().webview.evaluate_javascript(js, move |res| {
                        if let Ok(JSValue::String(s)) = res {
                            if let Ok(mut g) = slot.lock() {
                                *g = Some(s);
                            }
                        }
                    });
                }
                TermEvent::PasteSafe => {
                    if let Some(raw) = clipboard::read_system_clipboard() {
                        let safe = clipboard::sanitize_paste_for_single_line(&raw);
                        match ui_mode {
                            UiMode::UrlBar => { url_buf.insert_str(&safe); bar_dirty = true; }
                            UiMode::FindBar => { find_buf.insert_str(&safe); bar_dirty = true; }
                            UiMode::ModalUpload => { upload_buf.insert_str(&safe); bar_dirty = true; }
                            UiMode::ModalJsDialog => {
                                if let Some(ref mut d) = active_dialog {
                                    d.input.insert_str(&safe);
                                    bar_dirty = true;
                                }
                            }
                            _ => {
                                let esc = js_escape(&safe);
                                let js = format!(
                                    r#"(() => {{
                                        const el = document.activeElement;
                                        if (!el) return;
                                        if (typeof el.value === 'string') {{
                                            const s = el.selectionStart ?? el.value.length;
                                            const e = el.selectionEnd ?? el.value.length;
                                            const next = el.value.slice(0, s) + '{0}' + el.value.slice(e);
                                            const proto = Object.getPrototypeOf(el);
                                            const desc = Object.getOwnPropertyDescriptor(proto, 'value');
                                            if (desc && desc.set) desc.set.call(el, next);
                                            else el.value = next;
                                            try {{ el.setSelectionRange(s + '{0}'.length, s + '{0}'.length); }} catch(_) {{}}
                                            el.dispatchEvent(new Event('input', {{bubbles:true}}));
                                        }} else if (el.isContentEditable) {{
                                            el.textContent += '{0}';
                                        }}
                                    }})()"#,
                                    esc
                                );
                                tab_mgr.active_tab().webview.evaluate_javascript(js, |_| {});
                                FRAME_READY.store(true, Ordering::SeqCst);
                            }
                        }
                    }
                }
                TermEvent::BracketedPaste(raw) => {
                    let safe = clipboard::sanitize_paste_for_single_line(&raw);
                    match ui_mode {
                        UiMode::UrlBar => { url_buf.insert_str(&safe); bar_dirty = true; }
                        UiMode::FindBar => { find_buf.insert_str(&safe); bar_dirty = true; }
                        UiMode::ModalUpload => { upload_buf.insert_str(&safe); bar_dirty = true; }
                        UiMode::ModalJsDialog => {
                            if let Some(ref mut d) = active_dialog {
                                d.input.insert_str(&safe);
                                bar_dirty = true;
                            }
                        }
                        _ => {
                            let esc = js_escape(&safe);
                            let js = format!(
                                r#"(() => {{
                                    const el = document.activeElement;
                                    if (!el) return;
                                    if (typeof el.value === 'string') {{
                                        const s = el.selectionStart ?? el.value.length;
                                        const e = el.selectionEnd ?? el.value.length;
                                        const next = el.value.slice(0, s) + '{0}' + el.value.slice(e);
                                        const proto = Object.getPrototypeOf(el);
                                        const desc = Object.getOwnPropertyDescriptor(proto, 'value');
                                        if (desc && desc.set) desc.set.call(el, next);
                                        else el.value = next;
                                        try {{ el.setSelectionRange(s + '{0}'.length, s + '{0}'.length); }} catch(_) {{}}
                                        el.dispatchEvent(new Event('input', {{bubbles:true}}));
                                    }}
                                }})()"#,
                                esc
                            );
                            tab_mgr.active_tab().webview.evaluate_javascript(js, |_| {});
                            FRAME_READY.store(true, Ordering::SeqCst);
                        }
                    }
                }
                TermEvent::SaveHtml => {
                    let slot = Arc::clone(&pending_save_html);
                    let js = r#"(() => {
                        const t = (document.title || 'page').replace(/[^a-zA-Z0-9._-]/g, '_').slice(0, 40) || 'page';
                        const html = document.documentElement ? document.documentElement.outerHTML : '';
                        return t + '.html|' + html;
                    })()"#.to_string();
                    tab_mgr.active_tab().webview.evaluate_javascript(js, move |res| {
                        if let Ok(JSValue::String(s)) = res {
                            if let Some((name, body)) = s.split_once('|') {
                                if let Ok(mut g) = slot.lock() {
                                    *g = Some((name.to_string(), body.to_string()));
                                }
                            }
                        }
                    });
                }
                TermEvent::SaveResource => {
                    // Extracts real image (via canvas/dataURL) or real script source from element under cursor or page
                    let slot = Arc::clone(&pending_save_res);
                    let (px, py) = last_cursor_px;
                    let js = format!(
                        r#"(() => {{
                            const hit = document.elementFromPoint({}, {});
                            const img = (hit && hit.closest && hit.closest('img')) || document.querySelector('img');
                            if (img && img.complete && img.naturalWidth > 0) {{
                                try {{
                                    const cv = document.createElement('canvas');
                                    cv.width = img.naturalWidth;
                                    cv.height = img.naturalHeight;
                                    cv.getContext('2d').drawImage(img, 0, 0);
                                    const b64 = cv.toDataURL('image/png').split(',')[1] || '';
                                    if (b64) return 'B64|saved_image.png|' + b64;
                                }} catch (_) {{}}
                            }}
                            const sc = document.querySelector('script:not([src])') || document.querySelector('script[src]');
                            if (sc) {{
                                const code = sc.textContent && sc.textContent.trim() ? sc.textContent : ('// external script: ' + (sc.src || ''));
                                return 'TXT|saved_script.js|' + code;
                            }}
                            return '';
                        }})()"#,
                        px, py
                    );
                    tab_mgr.active_tab().webview.evaluate_javascript(js, move |res| {
                        if let Ok(JSValue::String(s)) = res {
                            let mut parts = s.splitn(3, '|');
                            if let (Some(kind), Some(name), Some(data)) =
                                (parts.next(), parts.next(), parts.next())
                            {
                                if !data.is_empty() {
                                    if let Ok(mut g) = slot.lock() {
                                        *g = Some((name.to_string(), data.to_string(), kind == "B64"));
                                    }
                                }
                            }
                        }
                    });
                }
                TermEvent::ContextMenu => {
                    let (px, py) = last_cursor_px;
                    let js = format!(
                        r#"(() => {{
                            const el = document.elementFromPoint({0}, {1});
                            if (el) el.dispatchEvent(new MouseEvent('contextmenu', {{bubbles:true, cancelable:true, button:2, clientX:{0}, clientY:{1}}}));
                        }})()"#,
                        px, py
                    );
                    tab_mgr.active_tab().webview.evaluate_javascript(js, |_| {});
                    FRAME_READY.store(true, Ordering::SeqCst);
                }
                TermEvent::Escape => {
                    ui_mode = UiMode::Nav;
                    active_dialog = None;
                    tab_mgr.active_tab().webview.evaluate_javascript(
                        "if(document.activeElement) document.activeElement.blur();".to_string(),
                        |_| {},
                    );
                    comp.invalidate();
                    FRAME_READY.store(true, Ordering::SeqCst);
                    bar_dirty = true;
                }
                TermEvent::TabKey => {
                    // Cycles real focusable DOM elements (React buttons, links, inputs, checkboxes, radios)
                    let f_slot = Arc::clone(&input_focused);
                    let f_chg = Arc::clone(&focus_changed);
                    let js = r#"(() => {
                        const list = Array.from(document.querySelectorAll('a[href], button:not([disabled]), input:not([type="hidden"]):not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"]), [role="button"]'))
                            .filter(e => e.offsetParent !== null);
                        if (!list.length) return 'NAV';
                        const idx = list.indexOf(document.activeElement);
                        const next = list[(idx + 1) % list.length];
                        next.focus();
                        if (next.scrollIntoView) next.scrollIntoView({block:'nearest'});
                        const tag = next.tagName;
                        const isText = tag === 'TEXTAREA' || (tag === 'INPUT' && !['checkbox','radio','submit','button'].includes((next.type||'text').toLowerCase()));
                        return isText ? 'INPUT' : 'NAV';
                    })()"#.to_string();
                    tab_mgr.active_tab().webview.evaluate_javascript(js, move |res| {
                        if let Ok(JSValue::String(ref s)) = res {
                            f_slot.store(s == "INPUT", Ordering::SeqCst);
                            f_chg.store(true, Ordering::SeqCst);
                        }
                    });
                    FRAME_READY.store(true, Ordering::SeqCst);
                }
                TermEvent::PageUp => {
                    tab_mgr.active_tab().webview.evaluate_javascript(
                        "window.scrollBy(0, -Math.max(160, window.innerHeight * 0.85));".to_string(),
                        |_| {},
                    );
                    comp.invalidate();
                    FRAME_READY.store(true, Ordering::SeqCst);
                }
                TermEvent::PageDown => {
                    tab_mgr.active_tab().webview.evaluate_javascript(
                        "window.scrollBy(0, Math.max(160, window.innerHeight * 0.85));".to_string(),
                        |_| {},
                    );
                    comp.invalidate();
                    FRAME_READY.store(true, Ordering::SeqCst);
                }
                TermEvent::Home => match ui_mode {
                    UiMode::UrlBar => { url_buf.move_home(); bar_dirty = true; }
                    UiMode::FindBar => { find_buf.move_home(); bar_dirty = true; }
                    UiMode::ModalUpload => { upload_buf.move_home(); bar_dirty = true; }
                    UiMode::ModalJsDialog => {
                        if let Some(ref mut d) = active_dialog { d.input.move_home(); bar_dirty = true; }
                    }
                    UiMode::Input => {
                        tab_mgr.active_tab().webview.evaluate_javascript(
                            "const e=document.activeElement; if(e && e.setSelectionRange) e.setSelectionRange(0,0);".to_string(),
                            |_| {},
                        );
                    }
                    _ => {
                        tab_mgr.active_tab().webview.evaluate_javascript("window.scrollTo(0, 0);".to_string(), |_| {});
                        comp.invalidate();
                        FRAME_READY.store(true, Ordering::SeqCst);
                    }
                },
                TermEvent::End => match ui_mode {
                    UiMode::UrlBar => { url_buf.move_end(); bar_dirty = true; }
                    UiMode::FindBar => { find_buf.move_end(); bar_dirty = true; }
                    UiMode::ModalUpload => { upload_buf.move_end(); bar_dirty = true; }
                    UiMode::ModalJsDialog => {
                        if let Some(ref mut d) = active_dialog { d.input.move_end(); bar_dirty = true; }
                    }
                    UiMode::Input => {
                        tab_mgr.active_tab().webview.evaluate_javascript(
                            "const e=document.activeElement; if(e && e.setSelectionRange && typeof e.value==='string') e.setSelectionRange(e.value.length,e.value.length);".to_string(),
                            |_| {},
                        );
                    }
                    _ => {
                        tab_mgr.active_tab().webview.evaluate_javascript("window.scrollTo(0, document.body.scrollHeight);".to_string(), |_| {});
                        comp.invalidate();
                        FRAME_READY.store(true, Ordering::SeqCst);
                    }
                },
                TermEvent::ArrowLeft => match ui_mode {
                    UiMode::UrlBar => { url_buf.move_left(); bar_dirty = true; }
                    UiMode::FindBar => { find_buf.move_left(); bar_dirty = true; }
                    UiMode::ModalUpload => { upload_buf.move_left(); bar_dirty = true; }
                    UiMode::ModalJsDialog => {
                        if let Some(ref mut d) = active_dialog { d.input.move_left(); bar_dirty = true; }
                    }
                    UiMode::Input => {
                        tab_mgr.active_tab().webview.evaluate_javascript(
                            "const e=document.activeElement; if(e && e.setSelectionRange){const p=Math.max(0,(e.selectionStart||0)-1); e.setSelectionRange(p,p);}".to_string(),
                            |_| {},
                        );
                    }
                    _ => {
                        tab_mgr.active_tab().webview.evaluate_javascript("window.scrollBy(-40, 0);".to_string(), |_| {});
                        comp.invalidate();
                        FRAME_READY.store(true, Ordering::SeqCst);
                    }
                },
                TermEvent::ArrowRight => match ui_mode {
                    UiMode::UrlBar => { url_buf.move_right(); bar_dirty = true; }
                    UiMode::FindBar => { find_buf.move_right(); bar_dirty = true; }
                    UiMode::ModalUpload => { upload_buf.move_right(); bar_dirty = true; }
                    UiMode::ModalJsDialog => {
                        if let Some(ref mut d) = active_dialog { d.input.move_right(); bar_dirty = true; }
                    }
                    UiMode::Input => {
                        tab_mgr.active_tab().webview.evaluate_javascript(
                            "const e=document.activeElement; if(e && e.setSelectionRange && typeof e.value==='string'){const p=Math.min(e.value.length,(e.selectionStart||0)+1); e.setSelectionRange(p,p);}".to_string(),
                            |_| {},
                        );
                    }
                    _ => {
                        tab_mgr.active_tab().webview.evaluate_javascript("window.scrollBy(40, 0);".to_string(), |_| {});
                        comp.invalidate();
                        FRAME_READY.store(true, Ordering::SeqCst);
                    }
                },
                TermEvent::Delete => match ui_mode {
                    UiMode::UrlBar => { url_buf.delete(); bar_dirty = true; }
                    UiMode::FindBar => { find_buf.delete(); bar_dirty = true; }
                    UiMode::ModalUpload => { upload_buf.delete(); bar_dirty = true; }
                    UiMode::ModalJsDialog => {
                        if let Some(ref mut d) = active_dialog { d.input.delete(); bar_dirty = true; }
                    }
                    UiMode::Input => {
                        let js = r#"(() => {
                            const el = document.activeElement;
                            if (!el || typeof el.value !== 'string') return;
                            const s = el.selectionStart ?? el.value.length;
                            const e = el.selectionEnd ?? s;
                            const next = (e > s)
                                ? el.value.slice(0, s) + el.value.slice(e)
                                : el.value.slice(0, s) + el.value.slice(s + 1);
                            const proto = Object.getPrototypeOf(el);
                            const desc = Object.getOwnPropertyDescriptor(proto, 'value');
                            if (desc && desc.set) desc.set.call(el, next);
                            else el.value = next;
                            try { el.setSelectionRange(s, s); } catch(_) {}
                            el.dispatchEvent(new Event('input', {bubbles:true}));
                        })()"#.to_string();
                        tab_mgr.active_tab().webview.evaluate_javascript(js, |_| {});
                        FRAME_READY.store(true, Ordering::SeqCst);
                    }
                    _ => {}
                },
                TermEvent::Scroll(dy) => {
                    let (px, py) = last_cursor_px;
                    let js = format!(
                        r#"(() => {{
                            let el = document.elementFromPoint({}, {});
                            while (el && el !== document.body && el !== document.documentElement) {{
                                const st = getComputedStyle(el);
                                if ((st.overflowY === 'auto' || st.overflowY === 'scroll') && el.scrollHeight > el.clientHeight) {{
                                    el.scrollTop += {};
                                    return;
                                }}
                                el = el.parentElement;
                            }}
                            window.scrollBy(0, {});
                        }})()"#,
                        px, py, dy, dy
                    );
                    tab_mgr.active_tab().webview.evaluate_javascript(js, |_| {});
                    comp.invalidate();
                    FRAME_READY.store(true, Ordering::SeqCst);
                }
                TermEvent::ArrowUp => match ui_mode {
                    UiMode::ModalHistory | UiMode::ModalBookmarks | UiMode::ModalDownloads => {
                        modal_sel = modal_sel.saturating_sub(1);
                        bar_dirty = true;
                    }
                    _ => {
                        tab_mgr.active_tab().webview.evaluate_javascript("window.scrollBy(0, -48);".to_string(), |_| {});
                        comp.invalidate();
                        FRAME_READY.store(true, Ordering::SeqCst);
                    }
                },
                TermEvent::ArrowDown => match ui_mode {
                    UiMode::ModalHistory => {
                        if modal_sel + 1 < store.history.len() { modal_sel += 1; }
                        bar_dirty = true;
                    }
                    UiMode::ModalBookmarks => {
                        if modal_sel + 1 < store.bookmarks.len() { modal_sel += 1; }
                        bar_dirty = true;
                    }
                    UiMode::ModalDownloads => {
                        if modal_sel + 1 < store.downloads.len() { modal_sel += 1; }
                        bar_dirty = true;
                    }
                    _ => {
                        tab_mgr.active_tab().webview.evaluate_javascript("window.scrollBy(0, 48);".to_string(), |_| {});
                        comp.invalidate();
                        FRAME_READY.store(true, Ordering::SeqCst);
                    }
                },
                TermEvent::RightClick(col, row) => {
                    if row >= bar_rows {
                        let px = col * 2;
                        let py = (row - bar_rows) * 4;
                        last_cursor_px = (px, py);
                        let js = format!(
                            "const el=document.elementFromPoint({0},{1}); if(el) el.dispatchEvent(new MouseEvent('contextmenu',{{bubbles:true,cancelable:true,button:2,clientX:{0},clientY:{1}}}));",
                            px, py
                        );
                        tab_mgr.active_tab().webview.evaluate_javascript(js, |_| {});
                        FRAME_READY.store(true, Ordering::SeqCst);
                    }
                }
                TermEvent::Click(col, row) => {
                    if row == 0 && bar_rows > 0 {
                        ui_mode = UiMode::UrlBar;
                        url_buf.set(&tab_mgr.active_tab().url);
                        bar_dirty = true;
                    } else if row >= bar_rows {
                        let px = col * 2;
                        let py = (row - bar_rows) * 4;
                        last_cursor_px = (px, py);
                        let js = format!(
                            r#"(() => {{
                                const el = document.elementFromPoint({0}, {1});
                                if (!el) return 'NAV';
                                const protoA = el.closest('a[href^="mailto:"], a[href^="tel:"]');
                                if (protoA) return 'PROTO:' + protoA.getAttribute('href');
                                const blankA = el.closest('a[target="_blank"][href]');
                                if (blankA) return 'BLANK:' + blankA.href;
                                const fileInp = el.closest('input[type="file"]');
                                if (fileInp) {{ window.__tgb_file_input = fileInp; return 'UPLOAD'; }}
                                const opts = {{bubbles:true, cancelable:true, composed:true, clientX:{0}, clientY:{1}, button:0}};
                                el.dispatchEvent(new PointerEvent('pointerdown', opts));
                                el.dispatchEvent(new MouseEvent('mousedown', opts));
                                const inp = el.closest('input, textarea, [contenteditable="true"]');
                                if (inp && !['checkbox','radio','submit','button','file'].includes((inp.type||'text').toLowerCase())) {{
                                    inp.focus();
                                    el.dispatchEvent(new PointerEvent('pointerup', opts));
                                    el.dispatchEvent(new MouseEvent('mouseup', opts));
                                    el.click();
                                    return 'INPUT';
                                }}
                                el.dispatchEvent(new PointerEvent('pointerup', opts));
                                el.dispatchEvent(new MouseEvent('mouseup', opts));
                                const target = el.closest('label, button, a, [role="button"], input') || el;
                                target.click();
                                return 'NAV';
                            }})()"#,
                            px, py
                        );
                        let f_slot = Arc::clone(&input_focused);
                        let f_chg = Arc::clone(&focus_changed);
                        let u_req = Arc::clone(&open_upload_req);
                        let ev_slot = Arc::clone(&pending_bridge_events);
                        tab_mgr.active_tab().webview.evaluate_javascript(js, move |res| {
                            if let Ok(JSValue::String(ref s)) = res {
                                if s == "UPLOAD" {
                                    u_req.store(true, Ordering::SeqCst);
                                    return;
                                }
                                if let Some(u) = s.strip_prefix("BLANK:") {
                                    if let Ok(mut g) = ev_slot.lock() {
                                        g.push(format!("POPUP|{}", u));
                                    }
                                    return;
                                }
                                if let Some(pr) = s.strip_prefix("PROTO:") {
                                    if let Ok(mut g) = ev_slot.lock() {
                                        g.push(format!("PROTO|{}", pr));
                                    }
                                    return;
                                }
                                f_slot.store(s == "INPUT", Ordering::SeqCst);
                                f_chg.store(true, Ordering::SeqCst);
                            }
                        });
                        comp.invalidate();
                        FRAME_READY.store(true, Ordering::SeqCst);
                    }
                }
                TermEvent::Enter => match ui_mode {
                    UiMode::UrlBar => {
                        let target = normalize_url_input(&url_buf.as_string());
                        if target.starts_with("mailto:") || target.starts_with("tel:") {
                            toast_msg = format!("LINK: {}", target);
                        } else if !target.is_empty() {
                            tab_mgr.active_tab_mut().url = target.clone();
                            store.record_history(&target);
                            let js = format!("window.location.href = '{}';", js_escape(&target));
                            tab_mgr.active_tab().webview.evaluate_javascript(js, |_| {});
                            comp.invalidate_full_clear();
                            need_bridge_apply = true;
                            FRAME_READY.store(true, Ordering::SeqCst);
                        }
                        ui_mode = UiMode::Nav;
                        bar_dirty = true;
                    }
                    UiMode::FindBar => {
                        let q = find_buf.as_string();
                        if !q.is_empty() {
                            let js = format!("window.find('{}');", js_escape(&q));
                            tab_mgr.active_tab().webview.evaluate_javascript(js, |_| {});
                            FRAME_READY.store(true, Ordering::SeqCst);
                        }
                        ui_mode = UiMode::Nav;
                        bar_dirty = true;
                    }
                    UiMode::ModalHistory => {
                        if let Some(u) = store.history.get(modal_sel).cloned() {
                            tab_mgr.active_tab_mut().url = u.clone();
                            let js = format!("window.location.href = '{}';", js_escape(&u));
                            tab_mgr.active_tab().webview.evaluate_javascript(js, |_| {});
                            comp.invalidate_full_clear();
                            need_bridge_apply = true;
                            FRAME_READY.store(true, Ordering::SeqCst);
                        }
                        ui_mode = UiMode::Nav;
                        bar_dirty = true;
                    }
                    UiMode::ModalBookmarks => {
                        if let Some(u) = store.bookmarks.get(modal_sel).cloned() {
                            tab_mgr.active_tab_mut().url = u.clone();
                            let js = format!("window.location.href = '{}';", js_escape(&u));
                            tab_mgr.active_tab().webview.evaluate_javascript(js, |_| {});
                            comp.invalidate_full_clear();
                            need_bridge_apply = true;
                            FRAME_READY.store(true, Ordering::SeqCst);
                        }
                        ui_mode = UiMode::Nav;
                        bar_dirty = true;
                    }
                    UiMode::ModalUpload => {
                        let raw_p = upload_buf.as_string();
                        let p = Path::new(raw_p.trim());
                        match std::fs::read(p) {
                            Ok(bytes) => {
                                let fname = p
                                    .file_name()
                                    .and_then(|s| s.to_str())
                                    .unwrap_or("upload.bin");
                                let mime = guess_mime_from_path(p);
                                let encoded = b64::encode(&bytes);
                                // Inject real File into active/first <input type="file"> via DataTransfer
                                let js = format!(
                                    r#"(() => {{
                                        const inp = window.__tgb_file_input || document.querySelector('input[type="file"]');
                                        if (!inp) return;
                                        const bin = atob('{}');
                                        const arr = new Uint8Array(bin.length);
                                        for (let i = 0; i < bin.length; i++) arr[i] = bin.charCodeAt(i);
                                        const f = new File([arr], '{}', {{ type: '{}' }});
                                        const dt = new DataTransfer();
                                        dt.items.add(f);
                                        inp.files = dt.files;
                                        inp.dispatchEvent(new Event('input', {{bubbles:true}}));
                                        inp.dispatchEvent(new Event('change', {{bubbles:true}}));
                                    }})()"#,
                                    encoded,
                                    js_escape(fname),
                                    mime
                                );
                                tab_mgr.active_tab().webview.evaluate_javascript(js, |_| {});
                                toast_msg = format!("UPLOADED {} ({} B)", fname, bytes.len());
                                FRAME_READY.store(true, Ordering::SeqCst);
                            }
                            Err(e) => {
                                toast_msg = format!("UPLOAD ERR: {}", e);
                            }
                        }
                        ui_mode = UiMode::Nav;
                        bar_dirty = true;
                    }
                    UiMode::ModalJsDialog => {
                        if let Some(d) = active_dialog.take() {
                            toast_msg = format!("{} OK", d.kind);
                        }
                        ui_mode = UiMode::Nav;
                        bar_dirty = true;
                    }
                    UiMode::ModalDownloads => {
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
                        tab_mgr.active_tab().webview.evaluate_javascript(js, |_| {});
                        comp.invalidate();
                        FRAME_READY.store(true, Ordering::SeqCst);
                    }
                    UiMode::Nav => {
                        // Activate currently focused element (e.g. after Tab navigation)
                        tab_mgr.active_tab().webview.evaluate_javascript(
                            "if(document.activeElement && document.activeElement.click) document.activeElement.click();".to_string(),
                            |_| {},
                        );
                        FRAME_READY.store(true, Ordering::SeqCst);
                    }
                },
                TermEvent::Backspace => match ui_mode {
                    UiMode::UrlBar => { url_buf.backspace(); bar_dirty = true; }
                    UiMode::FindBar => { find_buf.backspace(); bar_dirty = true; }
                    UiMode::ModalUpload => { upload_buf.backspace(); bar_dirty = true; }
                    UiMode::ModalJsDialog => {
                        if let Some(ref mut d) = active_dialog { d.input.backspace(); bar_dirty = true; }
                    }
                    UiMode::Input => {
                        let js = r#"(() => {
                            const el = document.activeElement;
                            if (!el || typeof el.value !== 'string') return;
                            const s = el.selectionStart ?? el.value.length;
                            const e = el.selectionEnd ?? s;
                            if (s === 0 && e === 0) return;
                            const next = (e > s)
                                ? el.value.slice(0, s) + el.value.slice(e)
                                : el.value.slice(0, s - 1) + el.value.slice(s);
                            const np = (e > s) ? s : s - 1;
                            const proto = Object.getPrototypeOf(el);
                            const desc = Object.getOwnPropertyDescriptor(proto, 'value');
                            if (desc && desc.set) desc.set.call(el, next);
                            else el.value = next;
                            try { el.setSelectionRange(np, np); } catch(_) {}
                            el.dispatchEvent(new Event('input', {bubbles:true}));
                        })()"#.to_string();
                        tab_mgr.active_tab().webview.evaluate_javascript(js, |_| {});
                        FRAME_READY.store(true, Ordering::SeqCst);
                    }
                    _ => {}
                },
                TermEvent::Char(raw_ch) => match ui_mode {
                    UiMode::UrlBar => {
                        url_buf.insert_char(map_char(raw_ch, lang));
                        bar_dirty = true;
                    }
                    UiMode::FindBar => {
                        find_buf.insert_char(map_char(raw_ch, lang));
                        bar_dirty = true;
                    }
                    UiMode::ModalUpload => {
                        upload_buf.insert_char(map_char(raw_ch, lang));
                        bar_dirty = true;
                    }
                    UiMode::ModalJsDialog => {
                        if let Some(ref mut d) = active_dialog {
                            d.input.insert_char(map_char(raw_ch, lang));
                            bar_dirty = true;
                        }
                    }
                    UiMode::Input => {
                        let ch = map_char(raw_ch, lang);
                        let mut s = String::new();
                        s.push(ch);
                        let esc = js_escape(&s);
                        let js = format!(
                            r#"(() => {{
                                const el = document.activeElement;
                                if (!el) return;
                                if (typeof el.value === 'string') {{
                                    const s = el.selectionStart ?? el.value.length;
                                    const e = el.selectionEnd ?? el.value.length;
                                    const next = el.value.slice(0, s) + '{0}' + el.value.slice(e);
                                    const proto = Object.getPrototypeOf(el);
                                    const desc = Object.getOwnPropertyDescriptor(proto, 'value');
                                    if (desc && desc.set) desc.set.call(el, next);
                                    else el.value = next;
                                    try {{ el.setSelectionRange(s + '{0}'.length, s + '{0}'.length); }} catch(_) {{}}
                                    el.dispatchEvent(new Event('input', {{bubbles:true}}));
                                }} else if (el.isContentEditable) {{
                                    el.textContent += '{0}';
                                }}
                            }})()"#,
                            esc
                        );
                        tab_mgr.active_tab().webview.evaluate_javascript(js, |_| {});
                        FRAME_READY.store(true, Ordering::SeqCst);
                    }
                    UiMode::Nav => match raw_ch {
                        'j' => {
                            tab_mgr.active_tab().webview.evaluate_javascript("window.scrollBy(0, 48);".to_string(), |_| {});
                            comp.invalidate();
                            FRAME_READY.store(true, Ordering::SeqCst);
                        }
                        'k' => {
                            tab_mgr.active_tab().webview.evaluate_javascript("window.scrollBy(0, -48);".to_string(), |_| {});
                            comp.invalidate();
                            FRAME_READY.store(true, Ordering::SeqCst);
                        }
                        ' ' => {
                            tab_mgr.active_tab().webview.evaluate_javascript(
                                "const ae=document.activeElement; if(ae && (ae.tagName==='BUTTON'||ae.type==='checkbox'||ae.type==='radio')) ae.click(); else window.scrollBy(0, 180);".to_string(),
                                |_| {},
                            );
                            comp.invalidate();
                            FRAME_READY.store(true, Ordering::SeqCst);
                        }
                        'i' | 'I' => {
                            ui_mode = UiMode::Input;
                            tab_mgr.active_tab().webview.evaluate_javascript(
                                "const i=document.querySelector('input:not([type=hidden]):not([type=checkbox]):not([type=radio]),textarea'); if(i) i.focus();".to_string(),
                                |_| {},
                            );
                            bar_dirty = true;
                        }
                        't' | 'T' => {
                            overlay.toggle();
                            need_text_sync = overlay.enabled;
                            comp.invalidate_full_clear();
                            FRAME_READY.store(true, Ordering::SeqCst);
                            bar_dirty = true;
                        }
                        _ => {}
                    },
                    _ => {}
                },
            }
        }

        // 4. Poll page bridge queue (popups + JS dialogs) every 250ms
        if last_bridge_poll.elapsed() >= Duration::from_millis(250) {
            last_bridge_poll = Instant::now();
            let ev_slot = Arc::clone(&pending_bridge_events);
            tab_mgr.active_tab().webview.evaluate_javascript(
                "window.__tgb_queue && window.__tgb_queue.length ? window.__tgb_queue.splice(0).join('\\n') : ''".to_string(),
                move |res| {
                    if let Ok(JSValue::String(s)) = res {
                        if !s.is_empty() {
                            if let Ok(mut g) = ev_slot.lock() {
                                for line in s.lines() {
                                    g.push(line.to_string());
                                }
                            }
                        }
                    }
                },
            );
        }

        servo.spin_event_loop();

        let has_frame = FRAME_READY.swap(false, Ordering::SeqCst);
        let mut should_flush = false;

        if has_frame {
            if need_bridge_apply {
                install_page_bridge(&tab_mgr.active_tab().webview, pure_black, mobile_ua);
                need_bridge_apply = false;
            }
            tab_mgr.active_tab().webview.paint();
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
            if overlay.enabled && last_sync.elapsed() >= Duration::from_millis(300) {
                need_text_sync = true;
            }
        }

        if overlay.enabled && need_text_sync && last_sync.elapsed() >= Duration::from_millis(80) {
            request_text_sync(
                &tab_mgr.active_tab().webview,
                overlay.enabled,
                &pending_text,
                &text_ready,
            );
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

        match ui_mode {
            UiMode::ModalHistory => {
                comp.draw_modal_panel("HISTORY (Alt+Shift+H)", &store.history, Some(modal_sel));
                should_flush = true;
            }
            UiMode::ModalBookmarks => {
                comp.draw_modal_panel("BOOKMARKS (Alt+Shift+B)", &store.bookmarks, Some(modal_sel));
                should_flush = true;
            }
            UiMode::ModalDownloads => {
                comp.draw_modal_panel("DOWNLOADS (Alt+Shift+J)", &store.downloads, Some(modal_sel));
                should_flush = true;
            }
            UiMode::ModalUpload => {
                let lines = vec![format!("Path: {}", upload_buf.with_cursor_bar())];
                comp.draw_modal_panel("UPLOAD FILE (Alt+Shift+U)", &lines, None);
                should_flush = true;
            }
            UiMode::ModalJsDialog => {
                if let Some(ref d) = active_dialog {
                    let mut lines = vec![d.message.clone()];
                    if d.kind == "PROMPT" {
                        lines.push(format!("Input: {}", d.input.with_cursor_bar()));
                    }
                    comp.draw_modal_panel(&format!("JS {}", d.kind), &lines, None);
                    should_flush = true;
                }
            }
            _ => {}
        }

        if bar_rows > 0 && (bar_dirty || should_flush) {
            let lang_tag = lang.label();
            let cur_url = &tab_mgr.active_tab().url;
            let tab_tag = format!("T{}/{}", tab_mgr.active + 1, tab_mgr.len());
            let wasm_tag = if wasm_srv.is_running() { "WASM:ON" } else { "WASM:OFF" };
            let blk_tag = if pure_black { "BLK" } else { "STD" };
            let ua_tag = if mobile_ua { "MOB" } else { "DSK" };
            let extra = if toast_msg.is_empty() {
                String::new()
            } else {
                format!(" | {}", toast_msg)
            };

            let status = match ui_mode {
                UiMode::UrlBar => format!(" URL [{lang_tag}]: {}  (Enter:Go Esc:Nav ^Space:Lang)", url_buf.with_cursor_bar()),
                UiMode::FindBar => format!(" FIND [{lang_tag}]: {}  (Enter:Find Esc:Nav)", find_buf.with_cursor_bar()),
                UiMode::Input => format!(" INPUT [{tab_tag}|{lang_tag}|{ua_tag}|{wasm_tag}] {fps}fps | {cur_url}{extra}"),
                _ => format!(" TGB [{tab_tag}|{lang_tag}|{blk_tag}|{ua_tag}|{wasm_tag}] {fps}fps | {cur_url}{extra}"),
            };
            let bg = match ui_mode {
                UiMode::UrlBar | UiMode::FindBar => (18, 52, 40),
                UiMode::Input => (56, 28, 82),
                _ => (14, 18, 26),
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
