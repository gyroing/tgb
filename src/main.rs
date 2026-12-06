mod b64;
mod bidi;
mod clipboard;
mod compositor;
mod dom_bridge;
mod engine;
mod input;
mod keymap;
mod profile;
mod render;
mod text_edit;
mod text_overlay;
mod wasm_server;

#[cfg(feature = "c-abi-so")]
pub mod c_abi;

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use servo::{JSValue, ServoBuilder};

use compositor::HybridCompositor;
use dom_bridge::{
    build_album_collect_js, build_album_show_js, build_close_lightbox_js, build_deep_click_js,
    build_media_lightbox_js, install_page_bridge, js_escape, smart_scroll_edge_js, smart_scroll_js,
};
use engine::{cell_to_viewport_px, viewport_for_term, BrowserEngine};
use input::{terminal_size, InputReader, TermEvent, TermGuard};
use keymap::{map_char, InputLang};
use profile::{local_path_to_file_url, ProfileStore};
use text_edit::TextBuffer;
use text_overlay::{build_extract_js, build_restore_pixel_mode_js, TextOverlay};
use wasm_server::LocalWasmServer;

static RESIZED: AtomicBool = AtomicBool::new(false);
static QUIT: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, PartialEq, Eq)]
enum UiMode {
    Nav,
    Input,
    UrlBar,
    FindBar,
    MediaPreview,
    ImageAlbum,
    ModalHistory,
    ModalBookmarks,
    ModalDownloads,
    ModalUpload,
    ModalJsDialog,
}

#[derive(Clone, Debug)]
struct PendingDialog {
    kind: String,
    message: String,
    input: TextBuffer,
}

extern "C" fn on_signal(_: libc::c_int) {
    QUIT.store(true, Ordering::SeqCst);
}

extern "C" fn on_winch(_: libc::c_int) {
    RESIZED.store(true, Ordering::SeqCst);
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

fn request_text_sync(
    engine: &BrowserEngine,
    txt_mode: bool,
    pending_text: &Arc<Mutex<Option<String>>>,
    text_ready: &Arc<AtomicBool>,
    text_in_flight: &Arc<AtomicBool>,
) {
    if text_in_flight.swap(true, Ordering::SeqCst) {
        return;
    }
    let script = build_extract_js(txt_mode);
    let slot = Arc::clone(pending_text);
    let flag = Arc::clone(text_ready);
    let inflight = Arc::clone(text_in_flight);
    engine.active_tab().webview.evaluate_javascript(script, move |res| {
        if let Ok(JSValue::String(payload)) = res {
            if let Ok(mut guard) = slot.lock() {
                *guard = Some(payload);
                flag.store(true, Ordering::SeqCst);
            }
        }
        inflight.store(false, Ordering::SeqCst);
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

    let (mut cols, mut rows) = terminal_size();
    let mut bar_rows = if rows > 4 { 1 } else { 0 };
    let mut view_rows = rows.saturating_sub(bar_rows).max(1);
    let mut mobile_ua = true; // Mobile-first default mode
    let mut view_size = viewport_for_term(cols, view_rows, mobile_ua, 100);

    let frame_ready = Arc::new(AtomicBool::new(true));
    let servo = ServoBuilder::default().build();
    let mut engine = BrowserEngine::new(&servo, &initial_url, view_size, Arc::clone(&frame_ready));

    let mut store = ProfileStore::load();
    store.record_history(&initial_url);

    // Local WASM server starts ON by default
    let mut wasm_srv = LocalWasmServer::new();
    let _ = wasm_srv.start(&store.downloads_dir);

    let _guard = TermGuard::enter();
    let mut reader = InputReader::new();
    let mut comp = HybridCompositor::new(cols, rows);
    let mut overlay = TextOverlay::new();

    let mut ui_mode = UiMode::Nav;
    let mut lang = InputLang::En;

    let mut url_buf = TextBuffer::from_str(&initial_url);
    let mut find_buf = TextBuffer::default();
    let mut upload_buf = TextBuffer::default();
    let mut active_dialog: Option<PendingDialog> = None;
    let mut modal_sel: usize = 0;
    let mut toast_msg = String::new();
    let mut last_cursor_px: (usize, usize) = (20, 20);
    let mut album_urls: Vec<String> = Vec::new();
    let mut album_idx: usize = 0;

    let saved_scroll_y = Arc::new(AtomicI32::new(0));
    let input_focused = Arc::new(AtomicBool::new(false));
    let focus_changed = Arc::new(AtomicBool::new(false));
    let open_upload_req = Arc::new(AtomicBool::new(false));
    let media_preview_opened = Arc::new(AtomicBool::new(false));
    let pending_album_list: Arc<Mutex<Option<Vec<String>>>> = Arc::new(Mutex::new(None));
    let pending_text: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let text_ready = Arc::new(AtomicBool::new(false));
    let text_in_flight = Arc::new(AtomicBool::new(false));
    let bridge_in_flight = Arc::new(AtomicBool::new(false));
    let pending_copy: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let pending_save_html: Arc<Mutex<Option<(String, String)>>> = Arc::new(Mutex::new(None));
    let pending_save_res: Arc<Mutex<Option<(String, String, bool)>>> = Arc::new(Mutex::new(None));
    let pending_bridge_events: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let pending_nav_url: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));

    let mut last_rgba: Vec<u8> = Vec::new();
    let mut last_img_w: usize = 0;
    let mut last_img_h: usize = 0;
    let mut need_text_sync = true;
    let mut need_bridge_apply = true;
    let mut need_redraw_cached = false;
    let mut delayed_repaint_at: Option<Instant> = None;

    let mut last_sync = Instant::now() - Duration::from_secs(2);
    let mut last_bridge_poll = Instant::now();
    let mut last_render_flush = Instant::now() - Duration::from_secs(1);
    let mut last_periodic_paint = Instant::now();
    let mut frame_count: u32 = 0;
    let mut fps: u32 = 0;
    let mut fps_timer = Instant::now();
    let mut bar_dirty = true;

    while !QUIT.load(Ordering::SeqCst) {
        // 1. Dynamic Resize Detection (Termux keyboard show/hide, rotation, PC resize)
        let winch_hit = RESIZED.swap(false, Ordering::SeqCst);
        let (new_cols, new_rows) = terminal_size();
        if (winch_hit || new_cols != cols || new_rows != rows) && new_cols >= 4 && new_rows >= 2 {
            if new_cols != cols || new_rows != rows {
                engine.query_scroll_y(&saved_scroll_y);
                cols = new_cols;
                rows = new_rows;
                bar_rows = if rows > 4 { 1 } else { 0 };
                view_rows = rows.saturating_sub(bar_rows).max(1);
                view_size = viewport_for_term(cols, view_rows, mobile_ua, engine.active_tab().zoom);

                comp.resize(cols, rows);
                comp.invalidate_full_clear();
                comp.clear_viewport(bar_rows);
                last_rgba.clear();
                last_img_w = 0;
                last_img_h = 0;
                overlay.spans.clear();
                overlay.links.clear();
                need_redraw_cached = false;

                engine.request_resize(view_size);
                need_bridge_apply = true;
                need_text_sync = overlay.enabled
                    && ui_mode != UiMode::MediaPreview
                    && ui_mode != UiMode::ImageAlbum;
                bar_dirty = true;
            }
        }

        // Self-healing resize supervisor: if Android SWGL surface refused to grow after 350ms, recreate cleanly
        if engine.heal_resize_if_stalled(&servo, view_size, saved_scroll_y.load(Ordering::SeqCst)) {
            comp.invalidate_full_clear();
            need_bridge_apply = true;
            need_text_sync = overlay.enabled
                && ui_mode != UiMode::MediaPreview
                && ui_mode != UiMode::ImageAlbum;
            bar_dirty = true;
        }

        // 2. Drain Async Results
        if media_preview_opened.swap(false, Ordering::SeqCst) {
            ui_mode = UiMode::MediaPreview;
            comp.invalidate_full_clear();
            frame_ready.store(true, Ordering::SeqCst);
            bar_dirty = true;
        }

        if let Ok(mut g) = pending_album_list.lock() {
            if let Some(list) = g.take() {
                if list.is_empty() {
                    toast_msg = "NO IMAGES FOUND".to_string();
                    bar_dirty = true;
                } else {
                    album_urls = list;
                    album_idx = 0;
                    ui_mode = UiMode::ImageAlbum;
                    let fr = Arc::clone(&frame_ready);
                    engine
                        .active_tab()
                        .webview
                        .evaluate_javascript(build_album_show_js(&album_urls[0]), move |_| {
                            fr.store(true, Ordering::SeqCst);
                        });
                    comp.invalidate_full_clear();
                    bar_dirty = true;
                }
            }
        }

        if open_upload_req.swap(false, Ordering::SeqCst) {
            ui_mode = UiMode::ModalUpload;
            upload_buf.clear();
            bar_dirty = true;
        }

        if let Ok(mut g) = pending_nav_url.lock() {
            if let Some(target_url) = g.take() {
                engine.navigate_active(&servo, &target_url, view_size, true);
                store.record_history(&target_url);
                last_rgba.clear();
                overlay.spans.clear();
                overlay.links.clear();
                comp.invalidate_full_clear();
                need_bridge_apply = true;
                need_text_sync = overlay.enabled;
                frame_ready.store(true, Ordering::SeqCst);
                bar_dirty = true;
            }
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
                if let Some(cur_href) = item.strip_prefix("HREF|") {
                    if engine.sync_observed_url(cur_href) {
                        store.record_history(cur_href);
                        need_bridge_apply = true;
                        need_text_sync = overlay.enabled;
                        bar_dirty = true;
                    }
                } else if let Some(pop_url) = item.strip_prefix("POPUP|") {
                    engine.new_tab(&servo, pop_url, view_size);
                    store.record_history(pop_url);
                    last_rgba.clear();
                    overlay.spans.clear();
                    overlay.links.clear();
                    comp.invalidate_full_clear();
                    need_bridge_apply = true;
                    need_text_sync = overlay.enabled;
                    frame_ready.store(true, Ordering::SeqCst);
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

        // 3. Process ALL Queued Input Events
        while let Some(ev) = reader.poll_event() {
            match ev {
                TermEvent::ToggleLang => {
                    lang.toggle();
                    toast_msg = format!("LANG:{}", lang.label());
                    bar_dirty = true;
                }
                TermEvent::TabNew => {
                    engine.new_tab(&servo, "about:blank", view_size);
                    ui_mode = UiMode::UrlBar;
                    url_buf.clear();
                    last_rgba.clear();
                    overlay.spans.clear();
                    overlay.links.clear();
                    comp.invalidate_full_clear();
                    need_bridge_apply = true;
                    toast_msg = format!("TAB {}/{}", engine.active + 1, engine.len());
                    frame_ready.store(true, Ordering::SeqCst);
                    bar_dirty = true;
                }
                TermEvent::TabClose => {
                    if engine.close_active() {
                        engine.request_resize(view_size);
                        last_rgba.clear();
                        overlay.spans.clear();
                        overlay.links.clear();
                        comp.invalidate_full_clear();
                        need_text_sync = overlay.enabled;
                        bar_dirty = true;
                    } else {
                        let urls: Vec<String> = engine.tabs.iter().map(|t| t.url.clone()).collect();
                        store.save_session(&urls);
                        wasm_srv.stop();
                        QUIT.store(true, Ordering::SeqCst);
                    }
                }
                TermEvent::TabNext => {
                    engine.next();
                    engine.request_resize(view_size);
                    last_rgba.clear();
                    overlay.spans.clear();
                    overlay.links.clear();
                    comp.invalidate_full_clear();
                    need_text_sync = overlay.enabled;
                    bar_dirty = true;
                }
                TermEvent::TabPrev => {
                    engine.prev();
                    engine.request_resize(view_size);
                    last_rgba.clear();
                    overlay.spans.clear();
                    overlay.links.clear();
                    comp.invalidate_full_clear();
                    need_text_sync = overlay.enabled;
                    bar_dirty = true;
                }
                TermEvent::TabSelect(n) => {
                    engine.select_one_based(n);
                    engine.request_resize(view_size);
                    last_rgba.clear();
                    overlay.spans.clear();
                    overlay.links.clear();
                    comp.invalidate_full_clear();
                    need_text_sync = overlay.enabled;
                    bar_dirty = true;
                }
                TermEvent::TabSelectLast => {
                    engine.select_last();
                    engine.request_resize(view_size);
                    last_rgba.clear();
                    overlay.spans.clear();
                    overlay.links.clear();
                    comp.invalidate_full_clear();
                    need_text_sync = overlay.enabled;
                    bar_dirty = true;
                }
                TermEvent::TabDuplicate => {
                    let cur_url = engine.active_tab().url.clone();
                    engine.new_tab(&servo, &cur_url, view_size);
                    last_rgba.clear();
                    overlay.spans.clear();
                    overlay.links.clear();
                    comp.invalidate_full_clear();
                    need_bridge_apply = true;
                    need_text_sync = overlay.enabled;
                    frame_ready.store(true, Ordering::SeqCst);
                    bar_dirty = true;
                }
                TermEvent::TabMute => {
                    let tab = engine.active_tab_mut();
                    tab.muted = !tab.muted;
                    let m = if tab.muted { "true" } else { "false" };
                    tab.webview.evaluate_javascript(
                        format!("document.querySelectorAll('video,audio').forEach(e=>e.muted={});", m),
                        |_| {},
                    );
                    toast_msg = if tab.muted { "MUTED".to_string() } else { "UNMUTED".to_string() };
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
                TermEvent::OpenImageAlbum => {
                    let slot = Arc::clone(&pending_album_list);
                    engine.active_tab().webview.evaluate_javascript(
                        build_album_collect_js(),
                        move |res| {
                            if let Ok(JSValue::String(s)) = res {
                                let list: Vec<String> = s
                                    .lines()
                                    .filter(|l| !l.trim().is_empty())
                                    .map(|l| l.to_string())
                                    .collect();
                                if let Ok(mut g) = slot.lock() {
                                    *g = Some(list);
                                }
                            }
                        },
                    );
                }
                TermEvent::OpenHelpHtml => {
                    let help_url = store.ensure_help_html_url();
                    engine.new_tab(&servo, &help_url, view_size);
                    last_rgba.clear();
                    overlay.spans.clear();
                    overlay.links.clear();
                    comp.invalidate_full_clear();
                    need_bridge_apply = true;
                    need_text_sync = overlay.enabled;
                    frame_ready.store(true, Ordering::SeqCst);
                    bar_dirty = true;
                }
                TermEvent::OpenUrlBar => {
                    ui_mode = UiMode::UrlBar;
                    url_buf.set(&engine.active_tab().url);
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
                    let u = engine.active_tab().url.clone();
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
                        engine.active_tab().webview.evaluate_javascript(js, |_| {});
                        frame_ready.store(true, Ordering::SeqCst);
                    }
                }
                TermEvent::NavBack => {
                    engine.go_back(&servo, view_size);
                    last_rgba.clear();
                    overlay.spans.clear();
                    overlay.links.clear();
                    comp.invalidate_full_clear();
                    need_bridge_apply = true;
                    need_text_sync = overlay.enabled;
                    toast_msg = "BACK".to_string();
                    frame_ready.store(true, Ordering::SeqCst);
                    bar_dirty = true;
                }
                TermEvent::NavForward => {
                    engine.go_forward(&servo, view_size);
                    last_rgba.clear();
                    overlay.spans.clear();
                    overlay.links.clear();
                    comp.invalidate_full_clear();
                    need_bridge_apply = true;
                    need_text_sync = overlay.enabled;
                    toast_msg = "FWD".to_string();
                    frame_ready.store(true, Ordering::SeqCst);
                    bar_dirty = true;
                }
                TermEvent::NavReload => {
                    engine.reload_active();
                    last_rgba.clear();
                    overlay.spans.clear();
                    overlay.links.clear();
                    comp.invalidate_full_clear();
                    need_bridge_apply = true;
                    need_text_sync = overlay.enabled;
                    toast_msg = "RELOAD".to_string();
                    frame_ready.store(true, Ordering::SeqCst);
                    bar_dirty = true;
                }
                TermEvent::NavStop => {
                    engine.active_tab().webview.evaluate_javascript("window.stop();".to_string(), |_| {});
                    toast_msg = "STOPPED".to_string();
                    bar_dirty = true;
                }
                TermEvent::ZoomIn => {
                    engine.query_scroll_y(&saved_scroll_y);
                    let z = {
                        let tab = engine.active_tab_mut();
                        tab.zoom = (tab.zoom + 15).min(220);
                        tab.zoom
                    };
                    view_size = viewport_for_term(cols, view_rows, mobile_ua, z);
                    last_rgba.clear();
                    overlay.spans.clear();
                    overlay.links.clear();
                    comp.invalidate_full_clear();
                    engine.request_resize(view_size);
                    toast_msg = format!("ZOOM {}%", z);
                    need_text_sync = overlay.enabled;
                    bar_dirty = true;
                }
                TermEvent::ZoomOut => {
                    engine.query_scroll_y(&saved_scroll_y);
                    let z = {
                        let tab = engine.active_tab_mut();
                        tab.zoom = tab.zoom.saturating_sub(15).max(55);
                        tab.zoom
                    };
                    view_size = viewport_for_term(cols, view_rows, mobile_ua, z);
                    last_rgba.clear();
                    overlay.spans.clear();
                    overlay.links.clear();
                    comp.invalidate_full_clear();
                    engine.request_resize(view_size);
                    toast_msg = format!("ZOOM {}%", z);
                    need_text_sync = overlay.enabled;
                    bar_dirty = true;
                }
                TermEvent::ZoomReset => {
                    engine.query_scroll_y(&saved_scroll_y);
                    engine.active_tab_mut().zoom = 100;
                    view_size = viewport_for_term(cols, view_rows, mobile_ua, 100);
                    last_rgba.clear();
                    overlay.spans.clear();
                    overlay.links.clear();
                    comp.invalidate_full_clear();
                    engine.request_resize(view_size);
                    toast_msg = "ZOOM 100%".to_string();
                    need_text_sync = overlay.enabled;
                    bar_dirty = true;
                }
                TermEvent::TogglePureBlack => {
                    toast_msg = "ORIG COLORS".to_string();
                    bar_dirty = true;
                }
                TermEvent::ToggleUserAgent => {
                    engine.query_scroll_y(&saved_scroll_y);
                    mobile_ua = !mobile_ua;
                    view_size = viewport_for_term(cols, view_rows, mobile_ua, engine.active_tab().zoom);
                    install_page_bridge(&engine.active_tab().webview, mobile_ua);
                    last_rgba.clear();
                    overlay.spans.clear();
                    overlay.links.clear();
                    comp.invalidate_full_clear();
                    engine.request_resize(view_size);
                    toast_msg = if mobile_ua { "MODE:MOB".to_string() } else { "MODE:DSK".to_string() };
                    need_text_sync = overlay.enabled;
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
                    engine.active_tab().webview.evaluate_javascript(js, move |res| {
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
                    engine.active_tab().webview.evaluate_javascript(js, move |res| {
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
                                engine.active_tab().webview.evaluate_javascript(js, |_| {});
                                need_text_sync = overlay.enabled;
                                frame_ready.store(true, Ordering::SeqCst);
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
                            engine.active_tab().webview.evaluate_javascript(js, |_| {});
                            need_text_sync = overlay.enabled;
                            frame_ready.store(true, Ordering::SeqCst);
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
                    engine.active_tab().webview.evaluate_javascript(js, move |res| {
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
                    engine.active_tab().webview.evaluate_javascript(js, move |res| {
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
                    let mp = Arc::clone(&media_preview_opened);
                    let fr = Arc::clone(&frame_ready);
                    engine.active_tab().webview.evaluate_javascript(
                        build_media_lightbox_js(px, py),
                        move |res| {
                            if let Ok(JSValue::String(ref s)) = res {
                                if s == "MEDIA" {
                                    mp.store(true, Ordering::SeqCst);
                                }
                            }
                            fr.store(true, Ordering::SeqCst);
                        },
                    );
                }
                TermEvent::Escape => {
                    let was_media = ui_mode == UiMode::MediaPreview || ui_mode == UiMode::ImageAlbum;
                    ui_mode = UiMode::Nav;
                    active_dialog = None;
                    if was_media {
                        let fr = Arc::clone(&frame_ready);
                        engine.active_tab().webview.evaluate_javascript(
                            build_close_lightbox_js(),
                            move |_| {
                                fr.store(true, Ordering::SeqCst);
                            },
                        );
                        toast_msg.clear();
                        comp.invalidate_full_clear();
                        need_text_sync = overlay.enabled;
                    } else {
                        engine.active_tab().webview.evaluate_javascript(
                            "if(document.activeElement) document.activeElement.blur();".to_string(),
                            |_| {},
                        );
                        need_redraw_cached = true;
                        comp.invalidate();
                    }
                    bar_dirty = true;
                }
                TermEvent::TabKey => {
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
                    engine.active_tab().webview.evaluate_javascript(js, move |res| {
                        if let Ok(JSValue::String(ref s)) = res {
                            f_slot.store(s == "INPUT", Ordering::SeqCst);
                            f_chg.store(true, Ordering::SeqCst);
                        }
                    });
                    need_text_sync = overlay.enabled;
                    frame_ready.store(true, Ordering::SeqCst);
                }
                TermEvent::PageUp => {
                    let step = -((view_size.height as i32) * 85 / 100).max(120);
                    engine.active_tab().webview.evaluate_javascript(smart_scroll_js(step, 0), |_| {});
                    need_text_sync = overlay.enabled;
                    frame_ready.store(true, Ordering::SeqCst);
                }
                TermEvent::PageDown => {
                    let step = ((view_size.height as i32) * 85 / 100).max(120);
                    engine.active_tab().webview.evaluate_javascript(smart_scroll_js(step, 0), |_| {});
                    need_text_sync = overlay.enabled;
                    frame_ready.store(true, Ordering::SeqCst);
                }
                TermEvent::Home => match ui_mode {
                    UiMode::UrlBar => { url_buf.move_home(); bar_dirty = true; }
                    UiMode::FindBar => { find_buf.move_home(); bar_dirty = true; }
                    UiMode::ModalUpload => { upload_buf.move_home(); bar_dirty = true; }
                    UiMode::ModalJsDialog => {
                        if let Some(ref mut d) = active_dialog { d.input.move_home(); bar_dirty = true; }
                    }
                    UiMode::Input => {
                        engine.active_tab().webview.evaluate_javascript(
                            "const e=document.activeElement; if(e && e.setSelectionRange) e.setSelectionRange(0,0);".to_string(),
                            |_| {},
                        );
                    }
                    _ => {
                        engine.active_tab().webview.evaluate_javascript(smart_scroll_edge_js(false), |_| {});
                        need_text_sync = overlay.enabled;
                        frame_ready.store(true, Ordering::SeqCst);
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
                        engine.active_tab().webview.evaluate_javascript(
                            "const e=document.activeElement; if(e && e.setSelectionRange && typeof e.value==='string') e.setSelectionRange(e.value.length,e.value.length);".to_string(),
                            |_| {},
                        );
                    }
                    _ => {
                        engine.active_tab().webview.evaluate_javascript(smart_scroll_edge_js(true), |_| {});
                        need_text_sync = overlay.enabled;
                        frame_ready.store(true, Ordering::SeqCst);
                    }
                },
                TermEvent::ArrowLeft => match ui_mode {
                    UiMode::ImageAlbum => {
                        if !album_urls.is_empty() {
                            album_idx = if album_idx == 0 { album_urls.len() - 1 } else { album_idx - 1 };
                            let fr = Arc::clone(&frame_ready);
                            engine.active_tab().webview.evaluate_javascript(
                                build_album_show_js(&album_urls[album_idx]),
                                move |_| {
                                    fr.store(true, Ordering::SeqCst);
                                },
                            );
                            comp.invalidate_full_clear();
                            bar_dirty = true;
                        }
                    }
                    UiMode::UrlBar => { url_buf.move_left(); bar_dirty = true; }
                    UiMode::FindBar => { find_buf.move_left(); bar_dirty = true; }
                    UiMode::ModalUpload => { upload_buf.move_left(); bar_dirty = true; }
                    UiMode::ModalJsDialog => {
                        if let Some(ref mut d) = active_dialog { d.input.move_left(); bar_dirty = true; }
                    }
                    UiMode::Input => {
                        engine.active_tab().webview.evaluate_javascript(
                            "const e=document.activeElement; if(e && e.setSelectionRange){const p=Math.max(0,(e.selectionStart||0)-1); e.setSelectionRange(p,p);}".to_string(),
                            |_| {},
                        );
                    }
                    _ => {
                        engine.active_tab().webview.evaluate_javascript(smart_scroll_js(0, -40), |_| {});
                        need_text_sync = overlay.enabled;
                        frame_ready.store(true, Ordering::SeqCst);
                    }
                },
                TermEvent::ArrowRight => match ui_mode {
                    UiMode::ImageAlbum => {
                        if !album_urls.is_empty() {
                            album_idx = (album_idx + 1) % album_urls.len();
                            let fr = Arc::clone(&frame_ready);
                            engine.active_tab().webview.evaluate_javascript(
                                build_album_show_js(&album_urls[album_idx]),
                                move |_| {
                                    fr.store(true, Ordering::SeqCst);
                                },
                            );
                            comp.invalidate_full_clear();
                            bar_dirty = true;
                        }
                    }
                    UiMode::UrlBar => { url_buf.move_right(); bar_dirty = true; }
                    UiMode::FindBar => { find_buf.move_right(); bar_dirty = true; }
                    UiMode::ModalUpload => { upload_buf.move_right(); bar_dirty = true; }
                    UiMode::ModalJsDialog => {
                        if let Some(ref mut d) = active_dialog { d.input.move_right(); bar_dirty = true; }
                    }
                    UiMode::Input => {
                        engine.active_tab().webview.evaluate_javascript(
                            "const e=document.activeElement; if(e && e.setSelectionRange && typeof e.value==='string'){const p=Math.min(e.value.length,(e.selectionStart||0)+1); e.setSelectionRange(p,p);}".to_string(),
                            |_| {},
                        );
                    }
                    _ => {
                        engine.active_tab().webview.evaluate_javascript(smart_scroll_js(0, 40), |_| {});
                        need_text_sync = overlay.enabled;
                        frame_ready.store(true, Ordering::SeqCst);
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
                        engine.active_tab().webview.evaluate_javascript(js, |_| {});
                        need_text_sync = overlay.enabled;
                        frame_ready.store(true, Ordering::SeqCst);
                    }
                    _ => {}
                },
                TermEvent::Scroll(dy) => {
                    engine.active_tab().webview.evaluate_javascript(smart_scroll_js(dy, 0), |_| {});
                    need_text_sync = overlay.enabled;
                    frame_ready.store(true, Ordering::SeqCst);
                }
                TermEvent::ArrowUp => match ui_mode {
                    UiMode::ModalHistory | UiMode::ModalBookmarks | UiMode::ModalDownloads => {
                        modal_sel = modal_sel.saturating_sub(1);
                        bar_dirty = true;
                    }
                    _ => {
                        engine.active_tab().webview.evaluate_javascript(smart_scroll_js(-48, 0), |_| {});
                        need_text_sync = overlay.enabled;
                        frame_ready.store(true, Ordering::SeqCst);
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
                        engine.active_tab().webview.evaluate_javascript(smart_scroll_js(48, 0), |_| {});
                        need_text_sync = overlay.enabled;
                        frame_ready.store(true, Ordering::SeqCst);
                    }
                },
                TermEvent::RightClick(col, row) => {
                    if row >= bar_rows {
                        let (px, py) = cell_to_viewport_px(col, row, bar_rows, cols, view_rows, view_size);
                        last_cursor_px = (px, py);
                        let mp = Arc::clone(&media_preview_opened);
                        let fr = Arc::clone(&frame_ready);
                        engine.active_tab().webview.evaluate_javascript(
                            build_media_lightbox_js(px, py),
                            move |res| {
                                if let Ok(JSValue::String(ref s)) = res {
                                    if s == "MEDIA" {
                                        mp.store(true, Ordering::SeqCst);
                                    }
                                }
                                fr.store(true, Ordering::SeqCst);
                            },
                        );
                    }
                }
                TermEvent::Click(col, row) => {
                    if row == 0 && bar_rows > 0 {
                        if ui_mode == UiMode::MediaPreview || ui_mode == UiMode::ImageAlbum {
                            let fr = Arc::clone(&frame_ready);
                            engine.active_tab().webview.evaluate_javascript(build_close_lightbox_js(), move |_| {
                                fr.store(true, Ordering::SeqCst);
                            });
                            ui_mode = UiMode::Nav;
                            comp.invalidate_full_clear();
                            delayed_repaint_at = Some(Instant::now() + Duration::from_millis(160));
                            bar_dirty = true;
                            continue;
                        }
                        ui_mode = UiMode::UrlBar;
                        url_buf.set(&engine.active_tab().url);
                        bar_dirty = true;
                    } else if ui_mode == UiMode::ImageAlbum {
                        if !album_urls.is_empty() {
                            if col < cols / 2 {
                                album_idx = if album_idx == 0 { album_urls.len() - 1 } else { album_idx - 1 };
                            } else {
                                album_idx = (album_idx + 1) % album_urls.len();
                            }
                            let fr = Arc::clone(&frame_ready);
                            engine.active_tab().webview.evaluate_javascript(
                                build_album_show_js(&album_urls[album_idx]),
                                move |_| { fr.store(true, Ordering::SeqCst); },
                            );
                            delayed_repaint_at = Some(Instant::now() + Duration::from_millis(160));
                            comp.invalidate_full_clear();
                            bar_dirty = true;
                        }
                    } else if matches!(
                        ui_mode,
                        UiMode::ModalHistory
                            | UiMode::ModalBookmarks
                            | UiMode::ModalDownloads
                            | UiMode::ModalUpload
                            | UiMode::ModalJsDialog
                    ) {
                        ui_mode = UiMode::Nav;
                        active_dialog = None;
                        need_redraw_cached = true;
                        comp.invalidate();
                        bar_dirty = true;
                    } else if row >= bar_rows {
                        if ui_mode == UiMode::UrlBar || ui_mode == UiMode::FindBar {
                            ui_mode = UiMode::Nav;
                            bar_dirty = true;
                        }
                        if overlay.enabled && ui_mode != UiMode::MediaPreview && ui_mode != UiMode::ImageAlbum {
                            if let Some(href) = overlay.link_at(col, row).map(|s| s.to_string()) {
                                engine.navigate_active(&servo, &href, view_size, true);
                                store.record_history(&href);
                                last_rgba.clear();
                                overlay.spans.clear();
                                overlay.links.clear();
                                comp.invalidate_full_clear();
                                need_bridge_apply = true;
                                need_text_sync = overlay.enabled;
                                frame_ready.store(true, Ordering::SeqCst);
                                bar_dirty = true;
                                continue;
                            }
                        }
                        let (px, py) = cell_to_viewport_px(col, row, bar_rows, cols, view_rows, view_size);
                        last_cursor_px = (px, py);
                        let f_slot = Arc::clone(&input_focused);
                        let f_chg = Arc::clone(&focus_changed);
                        let u_req = Arc::clone(&open_upload_req);
                        let ev_slot = Arc::clone(&pending_bridge_events);
                        let nav_slot = Arc::clone(&pending_nav_url);
                        let fr = Arc::clone(&frame_ready);
                        engine.active_tab().webview.evaluate_javascript(
                            build_deep_click_js(px, py),
                            move |res| {
                                if let Ok(JSValue::String(ref s)) = res {
                                    if s == "UPLOAD" {
                                        u_req.store(true, Ordering::SeqCst);
                                    } else if let Some(u) = s.strip_prefix("BLANK:") {
                                        if let Ok(mut g) = ev_slot.lock() {
                                            g.push(format!("POPUP|{}", u));
                                        }
                                    } else if let Some(nu) = s.strip_prefix("NAVURL:") {
                                        if let Ok(mut g) = nav_slot.lock() {
                                            *g = Some(nu.to_string());
                                        }
                                    } else if let Some(pr) = s.strip_prefix("PROTO:") {
                                        if let Ok(mut g) = ev_slot.lock() {
                                            g.push(format!("PROTO|{}", pr));
                                        }
                                    } else {
                                        f_slot.store(s == "INPUT", Ordering::SeqCst);
                                        f_chg.store(true, Ordering::SeqCst);
                                    }
                                }
                                fr.store(true, Ordering::SeqCst);
                            },
                        );
                        need_text_sync = overlay.enabled;
                        delayed_repaint_at = Some(Instant::now() + Duration::from_millis(180));
                    }
                }
                TermEvent::Enter => match ui_mode {
                    UiMode::MediaPreview | UiMode::ImageAlbum => {}
                    UiMode::UrlBar => {
                        let target = normalize_url_input(&url_buf.as_string());
                        if target.starts_with("mailto:") || target.starts_with("tel:") {
                            toast_msg = format!("LINK: {}", target);
                        } else if !target.is_empty() {
                            engine.navigate_active(&servo, &target, view_size, true);
                            store.record_history(&target);
                            last_rgba.clear();
                            overlay.spans.clear();
                            overlay.links.clear();
                            comp.invalidate_full_clear();
                            need_bridge_apply = true;
                            need_text_sync = overlay.enabled;
                            frame_ready.store(true, Ordering::SeqCst);
                        }
                        ui_mode = UiMode::Nav;
                        bar_dirty = true;
                    }
                    UiMode::FindBar => {
                        let q = find_buf.as_string();
                        if !q.is_empty() {
                            let js = format!("window.find('{}');", js_escape(&q));
                            engine.active_tab().webview.evaluate_javascript(js, |_| {});
                            frame_ready.store(true, Ordering::SeqCst);
                        }
                        ui_mode = UiMode::Nav;
                        bar_dirty = true;
                    }
                    UiMode::ModalHistory => {
                        if let Some(u) = store.history.get(modal_sel).cloned() {
                            engine.navigate_active(&servo, &u, view_size, true);
                            last_rgba.clear();
                            overlay.spans.clear();
                            overlay.links.clear();
                            comp.invalidate_full_clear();
                            need_bridge_apply = true;
                            need_text_sync = overlay.enabled;
                            frame_ready.store(true, Ordering::SeqCst);
                        } else {
                            need_redraw_cached = true;
                        }
                        ui_mode = UiMode::Nav;
                        bar_dirty = true;
                    }
                    UiMode::ModalBookmarks => {
                        if let Some(u) = store.bookmarks.get(modal_sel).cloned() {
                            engine.navigate_active(&servo, &u, view_size, true);
                            last_rgba.clear();
                            overlay.spans.clear();
                            overlay.links.clear();
                            comp.invalidate_full_clear();
                            need_bridge_apply = true;
                            need_text_sync = overlay.enabled;
                            frame_ready.store(true, Ordering::SeqCst);
                        } else {
                            need_redraw_cached = true;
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
                                engine.active_tab().webview.evaluate_javascript(js, |_| {});
                                toast_msg = format!("UPLOADED {} ({} B)", fname, bytes.len());
                                frame_ready.store(true, Ordering::SeqCst);
                            }
                            Err(e) => toast_msg = format!("UPLOAD ERR: {}", e),
                        }
                        need_redraw_cached = true;
                        ui_mode = UiMode::Nav;
                        bar_dirty = true;
                    }
                    UiMode::ModalJsDialog => {
                        if let Some(d) = active_dialog.take() {
                            toast_msg = format!("{} OK", d.kind);
                        }
                        need_redraw_cached = true;
                        ui_mode = UiMode::Nav;
                        bar_dirty = true;
                    }
                    UiMode::ModalDownloads => {
                        need_redraw_cached = true;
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
                        engine.active_tab().webview.evaluate_javascript(js, |_| {});
                        need_text_sync = overlay.enabled;
                        frame_ready.store(true, Ordering::SeqCst);
                    }
                    UiMode::Nav => {
                        engine.active_tab().webview.evaluate_javascript(
                            "if(document.activeElement && document.activeElement.click) document.activeElement.click();".to_string(),
                            |_| {},
                        );
                        need_text_sync = overlay.enabled;
                        frame_ready.store(true, Ordering::SeqCst);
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
                        engine.active_tab().webview.evaluate_javascript(js, |_| {});
                        need_text_sync = overlay.enabled;
                        frame_ready.store(true, Ordering::SeqCst);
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
                        engine.active_tab().webview.evaluate_javascript(js, |_| {});
                        need_text_sync = overlay.enabled;
                        frame_ready.store(true, Ordering::SeqCst);
                    }
                    UiMode::Nav => match raw_ch {
                        'j' => {
                            engine.active_tab().webview.evaluate_javascript(smart_scroll_js(48, 0), |_| {});
                            need_text_sync = overlay.enabled;
                            frame_ready.store(true, Ordering::SeqCst);
                        }
                        'k' => {
                            engine.active_tab().webview.evaluate_javascript(smart_scroll_js(-48, 0), |_| {});
                            need_text_sync = overlay.enabled;
                            frame_ready.store(true, Ordering::SeqCst);
                        }
                        ' ' => {
                            let step = ((view_size.height as i32) * 65 / 100).max(100);
                            engine.active_tab().webview.evaluate_javascript(smart_scroll_js(step, 0), |_| {});
                            need_text_sync = overlay.enabled;
                            frame_ready.store(true, Ordering::SeqCst);
                        }
                        'i' | 'I' => {
                            ui_mode = UiMode::Input;
                            engine.active_tab().webview.evaluate_javascript(
                                "const i=document.querySelector('input:not([type=hidden]):not([type=checkbox]):not([type=radio]),textarea'); if(i) i.focus();".to_string(),
                                |_| {},
                            );
                            bar_dirty = true;
                        }
                        't' | 'T' => {
                            let is_txt = overlay.toggle();
                            if !is_txt {
                                let fr = Arc::clone(&frame_ready);
                                engine.active_tab().webview.evaluate_javascript(
                                    build_restore_pixel_mode_js(),
                                    move |_| {
                                        fr.store(true, Ordering::SeqCst);
                                    },
                                );
                                delayed_repaint_at = Some(Instant::now() + Duration::from_millis(180));
                            }
                            need_text_sync = is_txt;
                            comp.invalidate_full_clear();
                            frame_ready.store(true, Ordering::SeqCst);
                            bar_dirty = true;
                        }
                        _ => {}
                    },
                    _ => {}
                },
            }
        }

        // 4. Lightweight Non-Blocking Bridge Poll (600ms, guarded by in_flight)
        if last_bridge_poll.elapsed() >= Duration::from_millis(600)
            && !bridge_in_flight.swap(true, Ordering::SeqCst)
        {
            last_bridge_poll = Instant::now();
            let ev_slot = Arc::clone(&pending_bridge_events);
            let inflight = Arc::clone(&bridge_in_flight);
            engine.active_tab().webview.evaluate_javascript(
                "(() => { const q = (window.__tgb_queue && window.__tgb_queue.length) ? window.__tgb_queue.splice(0) : []; q.push('HREF|' + (window.location.href || '')); return q.join('\\n'); })()".to_string(),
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
                    inflight.store(false, Ordering::SeqCst);
                },
            );
        }

        servo.spin_event_loop();

        if let Some(t) = delayed_repaint_at {
            if Instant::now() >= t {
                delayed_repaint_at = None;
                frame_ready.store(true, Ordering::SeqCst);
                need_text_sync = overlay.enabled
                    && ui_mode != UiMode::MediaPreview
                    && ui_mode != UiMode::ImageAlbum;
            }
        }

        if last_rgba.is_empty() && last_periodic_paint.elapsed() >= Duration::from_millis(140) {
            last_periodic_paint = Instant::now();
            frame_ready.store(true, Ordering::SeqCst);
        }

        let mut should_flush = false;

        // Throttled render & PTY flush (~22 FPS max)
        if frame_ready.load(Ordering::SeqCst)
            && last_render_flush.elapsed() >= Duration::from_millis(45)
        {
            frame_ready.store(false, Ordering::SeqCst);
            last_render_flush = Instant::now();

            if need_bridge_apply {
                install_page_bridge(&engine.active_tab().webview, mobile_ua);
                need_bridge_apply = false;
            }

            if let Some((rgba, iw, ih, exact)) = engine.read_frame(view_size) {
                last_img_w = iw;
                last_img_h = ih;
                last_rgba = rgba;
                comp.draw_rgba_octant(&last_rgba, last_img_w, last_img_h, bar_rows);
                if overlay.enabled
                    && ui_mode != UiMode::MediaPreview
                    && ui_mode != UiMode::ImageAlbum
                {
                    comp.overlay_text(&overlay.spans);
                }
                frame_count += 1;
                should_flush = true;
                if !exact {
                    // Surface painted at old dimensions; keep polling so supervisor heals at 350ms
                    frame_ready.store(true, Ordering::SeqCst);
                }
            } else {
                frame_ready.store(true, Ordering::SeqCst);
            }

            if overlay.enabled && last_sync.elapsed() >= Duration::from_millis(350) {
                need_text_sync = true;
            }
        } else if need_redraw_cached && !last_rgba.is_empty() {
            need_redraw_cached = false;
            comp.draw_rgba_octant(&last_rgba, last_img_w, last_img_h, bar_rows);
            if overlay.enabled
                && ui_mode != UiMode::MediaPreview
                && ui_mode != UiMode::ImageAlbum
            {
                comp.overlay_text(&overlay.spans);
            }
            should_flush = true;
        }

        if overlay.enabled && need_text_sync && last_sync.elapsed() >= Duration::from_millis(120) {
            request_text_sync(
                &engine,
                overlay.enabled,
                &pending_text,
                &text_ready,
                &text_in_flight,
            );
            need_text_sync = false;
            last_sync = Instant::now();
        }

        if text_ready.swap(false, Ordering::SeqCst) {
            if let Ok(mut guard) = pending_text.lock() {
                if let Some(payload) = guard.take() {
                    overlay.load_from_wire(&payload, cols, view_rows, bar_rows);
                    if !last_rgba.is_empty() {
                        comp.draw_rgba_octant(&last_rgba, last_img_w, last_img_h, bar_rows);
                        if overlay.enabled
                            && ui_mode != UiMode::MediaPreview
                            && ui_mode != UiMode::ImageAlbum
                        {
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
            let cur_url = &engine.active_tab().url;
            let tab_tag = format!("T{}/{}", engine.active + 1, engine.len());
            let wasm_tag = if wasm_srv.is_running() { "WASM:ON" } else { "WASM:OFF" };
            let mode_tag = if overlay.enabled { "V40-TXT" } else { "V40-PIX" };
            let ua_tag = if mobile_ua { "MOB" } else { "DSK" };
            let extra = if toast_msg.is_empty() {
                String::new()
            } else {
                format!(" | {}", toast_msg)
            };

            let status = match ui_mode {
                UiMode::UrlBar => format!(" URL [{lang_tag}]: {}  (Enter:Go Esc:Nav ^Space:Lang)", url_buf.with_cursor_bar()),
                UiMode::FindBar => format!(" FIND [{lang_tag}]: {}  (Enter:Find Esc:Nav)", find_buf.with_cursor_bar()),
                UiMode::MediaPreview => format!(" MEDIA FIT-TERMINAL [{cols}x{rows}]  (Esc:Return)"),
                UiMode::ImageAlbum => format!(" ALBUM [{}/{}]  (Left/Right:Next/Prev  Esc:Return)", album_idx + 1, album_urls.len().max(1)),
                UiMode::Input => format!(" INPUT [{tab_tag}|{lang_tag}|{mode_tag}|{ua_tag}|{wasm_tag}] {fps}fps | {cur_url}{extra}"),
                _ => format!(" TGB [{tab_tag}|{lang_tag}|{mode_tag}|{ua_tag}|{wasm_tag}] {fps}fps | {cur_url}{extra}"),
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
