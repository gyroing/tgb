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
mod video_player;
mod wasm_server;

#[cfg(feature = "c-abi-so")]
pub mod c_abi;

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use servo::{JSValue, ServoBuilder};

use compositor::HybridCompositor;
use dom_bridge::{
    build_album_collect_js, build_album_show_js, build_close_lightbox_js, build_deep_click_js,
    build_media_lightbox_js, build_video_find_js, install_page_bridge, js_escape,
    smart_scroll_edge_js, smart_scroll_js,
};
use engine::{cell_to_viewport_px, fast_frame_hash, viewport_for_term, BrowserEngine};
use input::{terminal_size, InputReader, TermEvent, TermGuard};
use keymap::{map_char, InputLang};
use profile::{local_path_to_file_url, ProfileStore};
use text_edit::TextBuffer;
use text_overlay::{build_extract_js, build_restore_pixel_mode_js, TextOverlay};
use video_player::TerminalVideoPlayer;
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
    VideoPlayer,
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
    tui_widgets: bool,
    cols: usize,
    view_rows: usize,
    epoch: u64,
    current_epoch: &Arc<AtomicU64>,
    pending_text: &Arc<Mutex<Option<(u64, String)>>>,
    text_ready: &Arc<AtomicBool>,
    text_in_flight: &Arc<AtomicBool>,
    text_in_flight_since: &mut Option<Instant>,
    frame_ready: &Arc<AtomicBool>,
) {
    if text_in_flight.load(Ordering::SeqCst) {
        // Watchdog: recover automatically if Servo dropped a callback during navigation/resize
        if text_in_flight_since
            .map(|t| t.elapsed() < Duration::from_millis(5000))
            .unwrap_or(false)
        {
            return;
        }
        text_in_flight.store(false, Ordering::SeqCst);
    }
    text_in_flight.store(true, Ordering::SeqCst);
    *text_in_flight_since = Some(Instant::now());

    let script = build_extract_js(txt_mode, tui_widgets, cols, view_rows);
    let slot = Arc::clone(pending_text);
    let flag = Arc::clone(text_ready);
    let inflight = Arc::clone(text_in_flight);
    let cur_ep = Arc::clone(current_epoch);
    let fr = Arc::clone(frame_ready);
    engine.active_tab().webview.evaluate_javascript(script, move |res| {
        if cur_ep.load(Ordering::SeqCst) == epoch {
            if let Ok(JSValue::String(payload)) = res {
                if let Ok(mut guard) = slot.lock() {
                    *guard = Some((epoch, payload));
                    flag.store(true, Ordering::SeqCst);
                    fr.store(true, Ordering::SeqCst);
                }
            }
        }
        inflight.store(false, Ordering::SeqCst);
    });
}

fn scroll_page(
    engine: &BrowserEngine,
    overlay: &mut TextOverlay,
    dy: i32,
    dx: i32,
    view_h: u32,
    view_rows: usize,
    bar_rows: usize,
    total_rows: usize,
    frame_ready: &Arc<AtomicBool>,
    need_text_sync: &mut bool,
    scroll_sync_at: &mut Option<Instant>,
) {
    engine
        .active_tab()
        .webview
        .evaluate_javascript(smart_scroll_js(dy, dx), |_| {});
    if overlay.enabled && dy != 0 && view_h > 0 {
        // Immediate lockstep vertical shift so text moves WITH pixels on frame 0
        let delta_rows = -(((dy as i64) * (view_rows as i64)) / (view_h as i64)) as isize;
        overlay.shift_vertical(delta_rows, bar_rows, total_rows);
    }
    let _ = need_text_sync;
    if overlay.enabled {
        *scroll_sync_at = Some(Instant::now() + Duration::from_millis(150));
    }
    frame_ready.store(true, Ordering::SeqCst);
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
    let mut mobile_ua = true; // Mobile-first default
    let mut view_size = viewport_for_term(cols, view_rows, mobile_ua, 100);

    let frame_ready = Arc::new(AtomicBool::new(true));
    let servo = ServoBuilder::default().build();
    let mut engine = BrowserEngine::new(&servo, &initial_url, view_size, Arc::clone(&frame_ready));

    let mut store = ProfileStore::load();
    store.record_history(&initial_url);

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
    let mut active_video: Option<TerminalVideoPlayer> = None;
    let mut inline_video_active_until: Option<Instant> = None;

    let layout_epoch = Arc::new(AtomicU64::new(1));
    let saved_scroll_y = Arc::new(AtomicI32::new(0));
    let input_focused = Arc::new(AtomicBool::new(false));
    let focus_changed = Arc::new(AtomicBool::new(false));
    let open_upload_req = Arc::new(AtomicBool::new(false));
    let media_preview_opened = Arc::new(AtomicBool::new(false));
    let pending_video_url: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let pending_fallback_click: Arc<Mutex<Option<(usize, usize)>>> = Arc::new(Mutex::new(None));
    let pending_album_list: Arc<Mutex<Option<Vec<String>>>> = Arc::new(Mutex::new(None));
    let pending_text: Arc<Mutex<Option<(u64, String)>>> = Arc::new(Mutex::new(None));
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
    let mut last_frame_hash: u64 = 0;
    let mut force_next_draw = true;
    let mut need_text_sync = false;
    let mut need_bridge_apply = true;
    let mut need_redraw_cached = false;
    let mut delayed_repaint_at: Option<Instant> = None;
    let mut scroll_sync_at: Option<Instant> = None;
    let mut pending_resize_rebuild_at: Option<Instant> = None;
    let mut active_input_until = Instant::now() + Duration::from_secs(3);
    let mut text_in_flight_since: Option<Instant> = None;
    let mut bridge_in_flight_since: Option<Instant> = None;

    let mut last_sync = Instant::now() - Duration::from_secs(2);
    let mut last_bridge_poll = Instant::now();
    let mut last_render_flush = Instant::now() - Duration::from_secs(1);
    let mut last_periodic_paint = Instant::now();
    let mut frame_count: u32 = 0;
    let mut fps: u32 = 0;
    let mut fps_timer = Instant::now();
    let mut bar_dirty = true;

    while !QUIT.load(Ordering::SeqCst) {
        // 1. Dynamic Resize Detection (Termux keyboard hide/show, font pinch-zoom, rotation, PC resize)
        let winch_hit = RESIZED.swap(false, Ordering::SeqCst);
        let (new_cols, new_rows) = terminal_size();
        if (winch_hit || new_cols != cols || new_rows != rows) && new_cols >= 4 && new_rows >= 2 {
            if new_cols != cols || new_rows != rows {
                if pending_resize_rebuild_at.is_none() {
                    engine.query_scroll_y(&saved_scroll_y);
                }
                cols = new_cols;
                rows = new_rows;
                bar_rows = if rows > 4 { 1 } else { 0 };
                view_rows = rows.saturating_sub(bar_rows).max(1);
                view_size = viewport_for_term(cols, view_rows, mobile_ua, engine.active_tab().zoom);
                layout_epoch.fetch_add(1, Ordering::SeqCst);

                comp.resize(cols, rows);
                comp.invalidate_full_clear();
                comp.clear_viewport(bar_rows);
                last_rgba.clear();
                last_img_w = 0;
                last_img_h = 0;
                last_frame_hash = 0;
                force_next_draw = true;
                overlay.spans.clear();
                overlay.widgets.clear();
                overlay.links.clear();
                need_redraw_cached = false;
                text_in_flight.store(false, Ordering::SeqCst);

                if let Some(ref mut vp) = active_video {
                    let vurl = vp.url.clone();
                    vp.stop();
                    active_video = TerminalVideoPlayer::start(&vurl, cols, view_rows, Arc::clone(&frame_ready)).ok();
                } else {
                    // Debounce 180ms so keyboard slide or font pinch settles, then unconditionally rebuild
                    // SoftwareRenderingContext + WebView so WebRender fills 100% of the new dimensions!
                    pending_resize_rebuild_at = Some(Instant::now() + Duration::from_millis(180));
                    toast_msg = format!("RESIZE {}x{}...", cols, rows);
                }
                active_input_until = Instant::now() + Duration::from_secs(3);
                bar_dirty = true;
            }
        }

        if let Some(deadline) = pending_resize_rebuild_at {
            if Instant::now() >= deadline {
                pending_resize_rebuild_at = None;
                let (sc, sr) = terminal_size();
                if sc >= 4 && sr >= 2 {
                    cols = sc;
                    rows = sr;
                    bar_rows = if rows > 4 { 1 } else { 0 };
                    view_rows = rows.saturating_sub(bar_rows).max(1);
                    view_size = viewport_for_term(cols, view_rows, mobile_ua, engine.active_tab().zoom);
                    comp.resize(cols, rows);
                }
                layout_epoch.fetch_add(1, Ordering::SeqCst);
                text_in_flight.store(false, Ordering::SeqCst);
                last_rgba.clear();
                last_frame_hash = 0;
                force_next_draw = true;
                overlay.spans.clear();
                overlay.widgets.clear();
                overlay.links.clear();
                comp.invalidate_full_clear();
                engine.rebuild_surface_for_size(&servo, view_size, saved_scroll_y.load(Ordering::SeqCst));
                toast_msg.clear();
                need_bridge_apply = true;
                need_text_sync = overlay.enabled
                    && ui_mode != UiMode::MediaPreview
                    && ui_mode != UiMode::ImageAlbum
                    && ui_mode != UiMode::VideoPlayer;
                active_input_until = Instant::now() + Duration::from_secs(3);
                bar_dirty = true;
            }
        }

        // 2. Drain Async Results
        if let Ok(mut g) = pending_video_url.lock() {
            if let Some(vurl) = g.take() {
                if vurl == "__INLINE__" {
                    inline_video_active_until = Some(Instant::now() + Duration::from_secs(30));
                    toast_msg = "VIDEO PLAYING".to_string();
                    frame_ready.store(true, Ordering::SeqCst);
                    bar_dirty = true;
                } else if vurl.is_empty() {
                    toast_msg = "NO VIDEO FOUND".to_string();
                    bar_dirty = true;
                } else {
                    if let Some(mut old) = active_video.take() {
                        old.stop();
                    }
                    match TerminalVideoPlayer::start(&vurl, cols, view_rows, Arc::clone(&frame_ready)) {
                        Ok(player) => {
                            active_video = Some(player);
                            ui_mode = UiMode::VideoPlayer;
                            comp.invalidate_full_clear();
                            toast_msg = "BUFFERING VIDEO...".to_string();
                        }
                        Err(err) => {
                            toast_msg = err;
                        }
                    }
                    bar_dirty = true;
                }
            }
        }

        if let Ok(mut g) = pending_fallback_click.lock() {
            if let Some((fc, fr_row)) = g.take() {
                if overlay.enabled {
                    if let Some(href) = overlay.link_at(fc, fr_row).map(|s| s.to_string()) {
                        engine.navigate_active(&servo, &href, view_size, true);
                        store.record_history(&href);
                        layout_epoch.fetch_add(1, Ordering::SeqCst);
                        last_rgba.clear();
                        overlay.spans.clear();
                        overlay.widgets.clear();
                        overlay.links.clear();
                        comp.invalidate_full_clear();
                        need_bridge_apply = true;
                        need_text_sync = overlay.enabled;
                        frame_ready.store(true, Ordering::SeqCst);
                        bar_dirty = true;
                    }
                }
            }
        }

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
                    delayed_repaint_at = Some(Instant::now() + Duration::from_millis(160));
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
                layout_epoch.fetch_add(1, Ordering::SeqCst);
                last_rgba.clear();
                overlay.spans.clear();
                overlay.widgets.clear();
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
                        if ui_mode == UiMode::Input {
                            ui_mode = UiMode::Nav;
                            input_focused.store(false, Ordering::SeqCst);
                        }
                        layout_epoch.fetch_add(1, Ordering::SeqCst);
                        need_bridge_apply = true;
                        need_text_sync = overlay.enabled;
                        bar_dirty = true;
                    }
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
            active_input_until = Instant::now() + Duration::from_secs(2);
            // Simple w3m/elinks single-key shortcuts in Nav mode ('t' is ALWAYS TXT<->PIX, Shift+T is New Tab!)
            let ev = if ui_mode == UiMode::Nav {
                match ev {
                    TermEvent::Char('g') | TermEvent::Char('o') => TermEvent::OpenUrlBar,
                    TermEvent::Char('b') | TermEvent::Backspace => TermEvent::NavBack,
                    TermEvent::Char('f') => TermEvent::NavForward,
                    TermEvent::Char('r') => TermEvent::NavReload,
                    TermEvent::Char('T') => TermEvent::TabNew,
                    TermEvent::Char('W') => TermEvent::TabClose,
                    TermEvent::Char('[') => TermEvent::TabPrev,
                    TermEvent::Char(']') => TermEvent::TabNext,
                    TermEvent::Char('/') => TermEvent::FindInPage,
                    TermEvent::Char('n') => TermEvent::FindNext,
                    TermEvent::Char('+') | TermEvent::Char('=') => TermEvent::ZoomIn,
                    TermEvent::Char('-') => TermEvent::ZoomOut,
                    TermEvent::Char('0') => TermEvent::ZoomReset,
                    TermEvent::Char('i') => TermEvent::OpenImageAlbum,
                    TermEvent::Char('m') => TermEvent::ToggleUserAgent,
                    TermEvent::Char('H') => TermEvent::OpenHistory,
                    TermEvent::Char('B') => TermEvent::OpenBookmarks,
                    TermEvent::Char('a') => TermEvent::AddBookmark,
                    TermEvent::Char('s') => TermEvent::SaveHtml,
                    TermEvent::Char('J') => TermEvent::OpenDownloads,
                    TermEvent::Char('u') => TermEvent::OpenUpload,
                    TermEvent::Char('c') => TermEvent::CopyRealText,
                    TermEvent::Char('?') => TermEvent::OpenHelpHtml,
                    TermEvent::Char(d @ '1'..='8') => TermEvent::TabSelect((d as u8 - b'0') as usize),
                    TermEvent::Char('9') => TermEvent::TabSelectLast,
                    other => other,
                }
            } else {
                ev
            };

            match ev {
                TermEvent::ToggleLang => {
                    lang.toggle();
                    toast_msg = format!("LANG:{}", lang.label());
                    bar_dirty = true;
                }
                TermEvent::ClearLine => match ui_mode {
                    UiMode::UrlBar => { url_buf.clear(); bar_dirty = true; }
                    UiMode::FindBar => { find_buf.clear(); bar_dirty = true; }
                    UiMode::ModalUpload => { upload_buf.clear(); bar_dirty = true; }
                    UiMode::ModalJsDialog => {
                        if let Some(ref mut d) = active_dialog { d.input.clear(); bar_dirty = true; }
                    }
                    _ => {}
                },
                TermEvent::TabNew => {
                    engine.new_tab(&servo, "about:blank", view_size);
                    ui_mode = UiMode::UrlBar;
                    url_buf.clear();
                    layout_epoch.fetch_add(1, Ordering::SeqCst);
                    last_rgba.clear();
                    overlay.spans.clear();
                    overlay.widgets.clear();
                    overlay.links.clear();
                    comp.invalidate_full_clear();
                    need_bridge_apply = true;
                    toast_msg = format!("TAB {}/{}", engine.active + 1, engine.len());
                    frame_ready.store(true, Ordering::SeqCst);
                    bar_dirty = true;
                }
                TermEvent::TabClose => {
                    if engine.close_active() {
                        view_size = viewport_for_term(cols, view_rows, mobile_ua, engine.active_tab().zoom);
                        engine.ensure_active_matches_size(&servo, view_size);
                        layout_epoch.fetch_add(1, Ordering::SeqCst);
                        last_rgba.clear();
                        overlay.spans.clear();
                        overlay.widgets.clear();
                        overlay.links.clear();
                        comp.invalidate_full_clear();
                        need_text_sync = overlay.enabled;
                        bar_dirty = true;
                    } else {
                        let urls: Vec<String> = engine.tabs.iter().map(|t| t.url.clone()).collect();
                        store.save_session(&urls);
                        if let Some(mut vp) = active_video.take() { vp.stop(); }
                        wasm_srv.stop();
                        QUIT.store(true, Ordering::SeqCst);
                    }
                }
                TermEvent::TabNext => {
                    engine.next();
                    view_size = viewport_for_term(cols, view_rows, mobile_ua, engine.active_tab().zoom);
                    engine.ensure_active_matches_size(&servo, view_size);
                    layout_epoch.fetch_add(1, Ordering::SeqCst);
                    last_rgba.clear();
                    overlay.spans.clear();
                    overlay.widgets.clear();
                    overlay.links.clear();
                    comp.invalidate_full_clear();
                    need_text_sync = overlay.enabled;
                    bar_dirty = true;
                }
                TermEvent::TabPrev => {
                    engine.prev();
                    view_size = viewport_for_term(cols, view_rows, mobile_ua, engine.active_tab().zoom);
                    engine.ensure_active_matches_size(&servo, view_size);
                    layout_epoch.fetch_add(1, Ordering::SeqCst);
                    last_rgba.clear();
                    overlay.spans.clear();
                    overlay.widgets.clear();
                    overlay.links.clear();
                    comp.invalidate_full_clear();
                    need_text_sync = overlay.enabled;
                    bar_dirty = true;
                }
                TermEvent::TabSelect(n) => {
                    engine.select_one_based(n);
                    view_size = viewport_for_term(cols, view_rows, mobile_ua, engine.active_tab().zoom);
                    engine.ensure_active_matches_size(&servo, view_size);
                    layout_epoch.fetch_add(1, Ordering::SeqCst);
                    last_rgba.clear();
                    overlay.spans.clear();
                    overlay.widgets.clear();
                    overlay.links.clear();
                    comp.invalidate_full_clear();
                    need_text_sync = overlay.enabled;
                    bar_dirty = true;
                }
                TermEvent::TabSelectLast => {
                    engine.select_last();
                    view_size = viewport_for_term(cols, view_rows, mobile_ua, engine.active_tab().zoom);
                    engine.ensure_active_matches_size(&servo, view_size);
                    layout_epoch.fetch_add(1, Ordering::SeqCst);
                    last_rgba.clear();
                    overlay.spans.clear();
                    overlay.widgets.clear();
                    overlay.links.clear();
                    comp.invalidate_full_clear();
                    need_text_sync = overlay.enabled;
                    bar_dirty = true;
                }
                TermEvent::TabDuplicate => {
                    let cur_url = engine.active_tab().url.clone();
                    engine.new_tab(&servo, &cur_url, view_size);
                    layout_epoch.fetch_add(1, Ordering::SeqCst);
                    last_rgba.clear();
                    overlay.spans.clear();
                    overlay.widgets.clear();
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
                    // Open Help cleanly in the CURRENT tab (zero spurious tabs! Press 'b' to return!)
                    let help_url = store.ensure_help_html_url();
                    engine.navigate_active(&servo, &help_url, view_size, true);
                    layout_epoch.fetch_add(1, Ordering::SeqCst);
                    last_rgba.clear();
                    overlay.spans.clear();
                    overlay.widgets.clear();
                    overlay.links.clear();
                    comp.invalidate_full_clear();
                    need_bridge_apply = true;
                    need_text_sync = overlay.enabled;
                    frame_ready.store(true, Ordering::SeqCst);
                    bar_dirty = true;
                }
                TermEvent::OpenUrlBar => {
                    ui_mode = UiMode::UrlBar;
                    // Pre-select current URL so typing 1 char or Backspace replaces it immediately!
                    url_buf.set_selected(&engine.active_tab().url);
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
                    find_buf.set_selected(&find_buf.as_string());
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
                    layout_epoch.fetch_add(1, Ordering::SeqCst);
                    last_rgba.clear();
                    overlay.spans.clear();
                    overlay.widgets.clear();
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
                    layout_epoch.fetch_add(1, Ordering::SeqCst);
                    last_rgba.clear();
                    overlay.spans.clear();
                    overlay.widgets.clear();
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
                    layout_epoch.fetch_add(1, Ordering::SeqCst);
                    last_rgba.clear();
                    overlay.spans.clear();
                    overlay.widgets.clear();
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
                    layout_epoch.fetch_add(1, Ordering::SeqCst);
                    last_rgba.clear();
                    overlay.spans.clear();
                    overlay.widgets.clear();
                    overlay.links.clear();
                    comp.invalidate_full_clear();
                    last_frame_hash = 0;
                    force_next_draw = true;
                    text_in_flight.store(false, Ordering::SeqCst);
                    engine.rebuild_surface_for_size(&servo, view_size, saved_scroll_y.load(Ordering::SeqCst));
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
                    layout_epoch.fetch_add(1, Ordering::SeqCst);
                    last_rgba.clear();
                    overlay.spans.clear();
                    overlay.widgets.clear();
                    overlay.links.clear();
                    comp.invalidate_full_clear();
                    last_frame_hash = 0;
                    force_next_draw = true;
                    text_in_flight.store(false, Ordering::SeqCst);
                    engine.rebuild_surface_for_size(&servo, view_size, saved_scroll_y.load(Ordering::SeqCst));
                    toast_msg = format!("ZOOM {}%", z);
                    need_text_sync = overlay.enabled;
                    bar_dirty = true;
                }
                TermEvent::ZoomReset => {
                    engine.query_scroll_y(&saved_scroll_y);
                    engine.active_tab_mut().zoom = 100;
                    view_size = viewport_for_term(cols, view_rows, mobile_ua, 100);
                    layout_epoch.fetch_add(1, Ordering::SeqCst);
                    last_rgba.clear();
                    overlay.spans.clear();
                    overlay.widgets.clear();
                    overlay.links.clear();
                    comp.invalidate_full_clear();
                    last_frame_hash = 0;
                    force_next_draw = true;
                    text_in_flight.store(false, Ordering::SeqCst);
                    engine.rebuild_surface_for_size(&servo, view_size, saved_scroll_y.load(Ordering::SeqCst));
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
                    layout_epoch.fetch_add(1, Ordering::SeqCst);
                    install_page_bridge(&engine.active_tab().webview, mobile_ua, overlay.enabled, overlay.tui_widgets, cols, view_rows);
                    last_rgba.clear();
                    overlay.spans.clear();
                    overlay.widgets.clear();
                    overlay.links.clear();
                    comp.invalidate_full_clear();
                    last_frame_hash = 0;
                    force_next_draw = true;
                    text_in_flight.store(false, Ordering::SeqCst);
                    engine.rebuild_surface_for_size(&servo, view_size, saved_scroll_y.load(Ordering::SeqCst));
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
                    let v_slot = Arc::clone(&pending_video_url);
                    let fr = Arc::clone(&frame_ready);
                    engine.active_tab().webview.evaluate_javascript(
                        build_media_lightbox_js(px, py),
                        move |res| {
                            if let Ok(JSValue::String(ref s)) = res {
                                if s == "MEDIA" {
                                    mp.store(true, Ordering::SeqCst);
                                } else if let Some(vu) = s.strip_prefix("VIDEO_EXT:") {
                                    if let Ok(mut g) = v_slot.lock() {
                                        *g = Some(vu.to_string());
                                    }
                                }
                            }
                            fr.store(true, Ordering::SeqCst);
                        },
                    );
                }
                TermEvent::Escape => {
                    if ui_mode == UiMode::VideoPlayer {
                        if let Some(mut vp) = active_video.take() {
                            vp.stop();
                        }
                        ui_mode = UiMode::Nav;
                        toast_msg.clear();
                        comp.invalidate_full_clear();
                        need_redraw_cached = !last_rgba.is_empty();
                        frame_ready.store(true, Ordering::SeqCst);
                        bar_dirty = true;
                        continue;
                    }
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
                        delayed_repaint_at = Some(Instant::now() + Duration::from_millis(160));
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
                    scroll_page(
                        &engine,
                        &mut overlay,
                        step,
                        0,
                        view_size.height,
                        view_rows,
                        bar_rows,
                        rows,
                        &frame_ready,
                        &mut need_text_sync,
                        &mut scroll_sync_at,
                    );
                }
                TermEvent::PageDown => {
                    let step = ((view_size.height as i32) * 85 / 100).max(120);
                    scroll_page(
                        &engine,
                        &mut overlay,
                        step,
                        0,
                        view_size.height,
                        view_rows,
                        bar_rows,
                        rows,
                        &frame_ready,
                        &mut need_text_sync,
                        &mut scroll_sync_at,
                    );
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
                        overlay.spans.clear();
                        overlay.widgets.clear();
                        overlay.links.clear();
                        need_text_sync = overlay.enabled;
                        scroll_sync_at = Some(Instant::now() + Duration::from_millis(65));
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
                        overlay.spans.clear();
                        overlay.widgets.clear();
                        overlay.links.clear();
                        need_text_sync = overlay.enabled;
                        scroll_sync_at = Some(Instant::now() + Duration::from_millis(65));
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
                                move |_| { fr.store(true, Ordering::SeqCst); },
                            );
                            delayed_repaint_at = Some(Instant::now() + Duration::from_millis(160));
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
                        scroll_page(
                            &engine, &mut overlay, 0, -40, view_size.height, view_rows, bar_rows,
                            rows, &frame_ready, &mut need_text_sync, &mut scroll_sync_at,
                        );
                    }
                },
                TermEvent::ArrowRight => match ui_mode {
                    UiMode::ImageAlbum => {
                        if !album_urls.is_empty() {
                            album_idx = (album_idx + 1) % album_urls.len();
                            let fr = Arc::clone(&frame_ready);
                            engine.active_tab().webview.evaluate_javascript(
                                build_album_show_js(&album_urls[album_idx]),
                                move |_| { fr.store(true, Ordering::SeqCst); },
                            );
                            delayed_repaint_at = Some(Instant::now() + Duration::from_millis(160));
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
                        scroll_page(
                            &engine, &mut overlay, 0, 40, view_size.height, view_rows, bar_rows,
                            rows, &frame_ready, &mut need_text_sync, &mut scroll_sync_at,
                        );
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
                    if ui_mode != UiMode::VideoPlayer {
                        scroll_page(
                            &engine, &mut overlay, dy, 0, view_size.height, view_rows, bar_rows,
                            rows, &frame_ready, &mut need_text_sync, &mut scroll_sync_at,
                        );
                    }
                }
                TermEvent::ArrowUp => match ui_mode {
                    UiMode::ModalHistory | UiMode::ModalBookmarks | UiMode::ModalDownloads => {
                        modal_sel = modal_sel.saturating_sub(1);
                        bar_dirty = true;
                    }
                    UiMode::VideoPlayer => {}
                    _ => {
                        scroll_page(
                            &engine, &mut overlay, -48, 0, view_size.height, view_rows, bar_rows,
                            rows, &frame_ready, &mut need_text_sync, &mut scroll_sync_at,
                        );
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
                    UiMode::VideoPlayer => {}
                    _ => {
                        scroll_page(
                            &engine, &mut overlay, 48, 0, view_size.height, view_rows, bar_rows,
                            rows, &frame_ready, &mut need_text_sync, &mut scroll_sync_at,
                        );
                    }
                },
                TermEvent::RightClick(col, row) => {
                    if row >= bar_rows && ui_mode != UiMode::VideoPlayer {
                        let (px, py) = cell_to_viewport_px(col, row, bar_rows, cols, view_rows, view_size);
                        last_cursor_px = (px, py);
                        let mp = Arc::clone(&media_preview_opened);
                        let v_slot = Arc::clone(&pending_video_url);
                        let fr = Arc::clone(&frame_ready);
                        engine.active_tab().webview.evaluate_javascript(
                            build_media_lightbox_js(px, py),
                            move |res| {
                                if let Ok(JSValue::String(ref s)) = res {
                                    if s == "MEDIA" {
                                        mp.store(true, Ordering::SeqCst);
                                    } else if let Some(vu) = s.strip_prefix("VIDEO_EXT:") {
                                        if let Ok(mut g) = v_slot.lock() {
                                            *g = Some(vu.to_string());
                                        }
                                    }
                                }
                                fr.store(true, Ordering::SeqCst);
                            },
                        );
                    }
                }
                TermEvent::Click(col, row) => {
                    if row == 0 && bar_rows > 0 {
                        if ui_mode == UiMode::VideoPlayer {
                            if let Some(mut vp) = active_video.take() { vp.stop(); }
                            ui_mode = UiMode::Nav;
                            comp.invalidate_full_clear();
                            need_redraw_cached = !last_rgba.is_empty();
                            frame_ready.store(true, Ordering::SeqCst);
                            bar_dirty = true;
                            continue;
                        }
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
                        url_buf.set_selected(&engine.active_tab().url);
                        bar_dirty = true;
                    } else if ui_mode == UiMode::VideoPlayer {
                        if let Some(ref vp) = active_video {
                            let p = vp.toggle_pause();
                            toast_msg = if p { "PAUSED".to_string() } else { "PLAYING".to_string() };
                            bar_dirty = true;
                        }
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
                        // Always execute true innermost DOM click FIRST (supports nested buttons/toggles/cards/videos!),
                        // and fall back to TextOverlay link hit-map only if DOM returned NOHIT.
                        let (px, py) = cell_to_viewport_px(col, row, bar_rows, cols, view_rows, view_size);
                        last_cursor_px = (px, py);
                        let f_slot = Arc::clone(&input_focused);
                        let f_chg = Arc::clone(&focus_changed);
                        let u_req = Arc::clone(&open_upload_req);
                        let ev_slot = Arc::clone(&pending_bridge_events);
                        let nav_slot = Arc::clone(&pending_nav_url);
                        let v_slot = Arc::clone(&pending_video_url);
                        let fb_slot = Arc::clone(&pending_fallback_click);
                        let fr = Arc::clone(&frame_ready);
                        engine.active_tab().webview.evaluate_javascript(
                            build_deep_click_js(px, py),
                            move |res| {
                                if let Ok(JSValue::String(ref s)) = res {
                                    if s == "NOHIT" {
                                        if let Ok(mut g) = fb_slot.lock() {
                                            *g = Some((col, row));
                                        }
                                    } else if s == "UPLOAD" {
                                        u_req.store(true, Ordering::SeqCst);
                                    } else if s == "VIDEO_INLINE" {
                                        if let Ok(mut g) = v_slot.lock() {
                                            *g = Some("__INLINE__".to_string());
                                        }
                                    } else if let Some(vu) = s.strip_prefix("VIDEO_EXT:") {
                                        if let Ok(mut g) = v_slot.lock() {
                                            *g = Some(vu.to_string());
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
                    UiMode::MediaPreview | UiMode::ImageAlbum | UiMode::VideoPlayer => {}
                    UiMode::UrlBar => {
                        let target = normalize_url_input(&url_buf.as_string());
                        if target.starts_with("mailto:") || target.starts_with("tel:") {
                            toast_msg = format!("LINK: {}", target);
                        } else if !target.is_empty() {
                            engine.navigate_active(&servo, &target, view_size, true);
                            store.record_history(&target);
                            layout_epoch.fetch_add(1, Ordering::SeqCst);
                            last_rgba.clear();
                            overlay.spans.clear();
                            overlay.widgets.clear();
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
                            layout_epoch.fetch_add(1, Ordering::SeqCst);
                            last_rgba.clear();
                            overlay.spans.clear();
                            overlay.widgets.clear();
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
                            layout_epoch.fetch_add(1, Ordering::SeqCst);
                            last_rgba.clear();
                            overlay.spans.clear();
                            overlay.widgets.clear();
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
                    UiMode::VideoPlayer => {
                        if raw_ch == ' ' {
                            if let Some(ref vp) = active_video {
                                let p = vp.toggle_pause();
                                toast_msg = if p { "PAUSED".to_string() } else { "PLAYING".to_string() };
                                bar_dirty = true;
                            }
                        } else if raw_ch == 'q' {
                            if let Some(mut vp) = active_video.take() { vp.stop(); }
                            ui_mode = UiMode::Nav;
                            comp.invalidate_full_clear();
                            need_redraw_cached = !last_rgba.is_empty();
                            frame_ready.store(true, Ordering::SeqCst);
                            bar_dirty = true;
                        }
                    }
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
                            scroll_page(
                                &engine, &mut overlay, 48, 0, view_size.height, view_rows, bar_rows,
                                rows, &frame_ready, &mut need_text_sync, &mut scroll_sync_at,
                            );
                        }
                        'k' => {
                            scroll_page(
                                &engine, &mut overlay, -48, 0, view_size.height, view_rows, bar_rows,
                                rows, &frame_ready, &mut need_text_sync, &mut scroll_sync_at,
                            );
                        }
                        ' ' => {
                            let step = ((view_size.height as i32) * 65 / 100).max(100);
                            scroll_page(
                                &engine, &mut overlay, step, 0, view_size.height, view_rows, bar_rows,
                                rows, &frame_ready, &mut need_text_sync, &mut scroll_sync_at,
                            );
                        }
                        't' | 'v' | 'V' => {
                            let is_txt = overlay.toggle();
                            layout_epoch.fetch_add(1, Ordering::SeqCst);
                            text_in_flight.store(false, Ordering::SeqCst);
                            last_frame_hash = 0;
                            force_next_draw = true;
                            comp.invalidate_full_clear();
                            if !is_txt {
                                // TXT -> PIX: remove transparent-text CSS, force reflow, repaint immediately & at +140ms
                                let fr = Arc::clone(&frame_ready);
                                engine.active_tab().webview.evaluate_javascript(
                                    build_restore_pixel_mode_js(),
                                    move |_| { fr.store(true, Ordering::SeqCst); },
                                );
                                need_text_sync = false;
                                delayed_repaint_at = Some(Instant::now() + Duration::from_millis(65));
                            } else {
                                // PIX -> TXT: immediately sync DOM text (injecting transparent-text CSS) AND repaint clean bg!
                                let ep = layout_epoch.load(Ordering::SeqCst);
                                request_text_sync(
                                    &engine,
                                    true,
                                    overlay.tui_widgets,
                                    cols,
                                    view_rows,
                                    ep,
                                    &layout_epoch,
                                    &pending_text,
                                    &text_ready,
                                    &text_in_flight,
                                    &mut text_in_flight_since,
                                    &frame_ready,
                                );
                                last_sync = Instant::now();
                                need_text_sync = false;
                                delayed_repaint_at = Some(Instant::now() + Duration::from_millis(160));
                            }
                            last_render_flush = Instant::now() - Duration::from_secs(1);
                            frame_ready.store(true, Ordering::SeqCst);
                            bar_dirty = true;
                        }
                        'w' => {
                            if overlay.enabled {
                                let on = overlay.toggle_widgets();
                                layout_epoch.fetch_add(1, Ordering::SeqCst);
                                text_in_flight.store(false, Ordering::SeqCst);
                                last_frame_hash = 0;
                                force_next_draw = true;
                                comp.invalidate_full_clear();
                                let ep = layout_epoch.load(Ordering::SeqCst);
                                request_text_sync(
                                    &engine,
                                    true,
                                    on,
                                    cols,
                                    view_rows,
                                    ep,
                                    &layout_epoch,
                                    &pending_text,
                                    &text_ready,
                                    &text_in_flight,
                                    &mut text_in_flight_since,
                                    &frame_ready,
                                );
                                last_sync = Instant::now();
                                delayed_repaint_at = Some(Instant::now() + Duration::from_millis(140));
                                toast_msg = if on { "TUI WIDGETS ON".to_string() } else { "TUI WIDGETS OFF".to_string() };
                                bar_dirty = true;
                            }
                        }
                        'p' | 'P' => {
                            let v_slot = Arc::clone(&pending_video_url);
                            engine.active_tab().webview.evaluate_javascript(
                                build_video_find_js(),
                                move |res| {
                                    if let Ok(JSValue::String(u)) = res {
                                        if let Ok(mut g) = v_slot.lock() {
                                            *g = Some(u);
                                        }
                                    }
                                },
                            );
                        }
                        'q' => {
                            let urls: Vec<String> = engine.tabs.iter().map(|t| t.url.clone()).collect();
                            store.save_session(&urls);
                            if let Some(mut vp) = active_video.take() { vp.stop(); }
                            wasm_srv.stop();
                            QUIT.store(true, Ordering::SeqCst);
                        }
                        _ => {}
                    },
                    _ => {}
                },
            }
        }

        // 4. Lightweight Non-Blocking Bridge Poll (800ms, with 2s stuck-callback watchdog)
        if ui_mode != UiMode::VideoPlayer && last_bridge_poll.elapsed() >= Duration::from_millis(800) {
            if bridge_in_flight.load(Ordering::SeqCst) {
                if bridge_in_flight_since
                    .map(|t| t.elapsed() >= Duration::from_millis(2000))
                    .unwrap_or(true)
                {
                    bridge_in_flight.store(false, Ordering::SeqCst);
                }
            }
            if !bridge_in_flight.swap(true, Ordering::SeqCst) {
                last_bridge_poll = Instant::now();
                bridge_in_flight_since = Some(Instant::now());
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
        }

        // Pump Servo rapidly (4x per tick) so page load, DNS, TLS, and JS callbacks finish fast without stalls!
        for _ in 0..4 {
            servo.spin_event_loop();
        }

        if let Some(until) = inline_video_active_until {
            if Instant::now() < until {
                frame_ready.store(true, Ordering::SeqCst);
            } else {
                inline_video_active_until = None;
            }
        }

        if let Some(t) = delayed_repaint_at {
            if Instant::now() >= t {
                delayed_repaint_at = None;
                force_next_draw = true;
                frame_ready.store(true, Ordering::SeqCst);
                need_text_sync = overlay.enabled
                    && ui_mode != UiMode::MediaPreview
                    && ui_mode != UiMode::ImageAlbum
                    && ui_mode != UiMode::VideoPlayer;
            }
        }

        if let Some(t) = scroll_sync_at {
            if Instant::now() >= t {
                scroll_sync_at = None;
                if overlay.enabled
                    && ui_mode != UiMode::MediaPreview
                    && ui_mode != UiMode::ImageAlbum
                    && ui_mode != UiMode::VideoPlayer
                {
                    let ep = layout_epoch.load(Ordering::SeqCst);
                    request_text_sync(
                        &engine,
                        overlay.enabled,
                        overlay.tui_widgets,
                        cols,
                        view_rows,
                        ep,
                        &layout_epoch,
                        &pending_text,
                        &text_ready,
                        &text_in_flight,
                        &mut text_in_flight_since,
                        &frame_ready,
                    );
                    last_sync = Instant::now();
                }
            }
        }

        let mut should_flush = false;

        // 5. Render Path: VideoPlayer OR Servo WebView (with frame-hash dedup & zero idle CPU burn!)
        if ui_mode == UiMode::VideoPlayer {
            if let Some(ref vp) = active_video {
                if let Some(vframe) = vp.take_frame() {
                    comp.draw_rgba_octant(&vframe, vp.width, vp.height, bar_rows);
                    frame_count += 1;
                    should_flush = true;
                }
                if let Ok(mut eg) = vp.error_msg.lock() {
                    if let Some(err) = eg.take() {
                        toast_msg = format!("VID ERR: {}", err);
                        bar_dirty = true;
                    }
                }
                if vp.ended.load(Ordering::SeqCst) {
                    toast_msg = "VIDEO ENDED (Esc:Back)".to_string();
                    bar_dirty = true;
                }
            }
        } else if pending_resize_rebuild_at.is_none() {
            if last_rgba.is_empty() && last_periodic_paint.elapsed() >= Duration::from_millis(120) {
                last_periodic_paint = Instant::now();
                frame_ready.store(true, Ordering::SeqCst);
            }

            let min_interval = if Instant::now() < active_input_until || inline_video_active_until.is_some() {
                Duration::from_millis(55)
            } else {
                Duration::from_millis(180)
            };

            if frame_ready.load(Ordering::SeqCst) && last_render_flush.elapsed() >= min_interval {
                frame_ready.store(false, Ordering::SeqCst);
                last_render_flush = Instant::now();

                if need_bridge_apply {
                    install_page_bridge(&engine.active_tab().webview, mobile_ua, overlay.enabled, overlay.tui_widgets, cols, view_rows);
                    need_bridge_apply = false;
                }

                if let Some((rgba, iw, ih)) = engine.read_frame(view_size) {
                    // Break Servo's self-retriggering paint()->notify_new_frame_ready() loop on static frames!
                    let h = fast_frame_hash(&rgba, iw, ih);
                    if force_next_draw || h != last_frame_hash || last_rgba.is_empty() {
                        force_next_draw = false;
                        last_frame_hash = h;
                        last_img_w = iw;
                        last_img_h = ih;
                        last_rgba = rgba;
                        comp.draw_rgba_octant(&last_rgba, last_img_w, last_img_h, bar_rows);
                        if overlay.enabled
                            && ui_mode != UiMode::MediaPreview
                            && ui_mode != UiMode::ImageAlbum
                        {
                            if overlay.tui_widgets { comp.overlay_widgets(&overlay.widgets); }
                            comp.overlay_text(&overlay.spans);
                        }
                        frame_count += 1;
                        should_flush = true;
                        if overlay.enabled && scroll_sync_at.is_none() && last_sync.elapsed() >= Duration::from_millis(260) {
                            scroll_sync_at = Some(Instant::now() + Duration::from_millis(180));
                        }
                    }
                } else {
                    frame_ready.store(true, Ordering::SeqCst);
                }
            } else if need_redraw_cached && !last_rgba.is_empty() {
                need_redraw_cached = false;
                comp.restore_base_cells();
                if overlay.enabled
                    && ui_mode != UiMode::MediaPreview
                    && ui_mode != UiMode::ImageAlbum
                {
                    if overlay.tui_widgets { comp.overlay_widgets(&overlay.widgets); }
                            comp.overlay_text(&overlay.spans);
                }
                should_flush = true;
            }

            if overlay.enabled && need_text_sync && last_sync.elapsed() >= Duration::from_millis(80) {
                let ep = layout_epoch.load(Ordering::SeqCst);
                request_text_sync(
                    &engine,
                    overlay.enabled,
                    overlay.tui_widgets,
                    cols,
                    view_rows,
                    ep,
                    &layout_epoch,
                    &pending_text,
                    &text_ready,
                    &text_in_flight,
                    &mut text_in_flight_since,
                    &frame_ready,
                );
                need_text_sync = false;
                last_sync = Instant::now();
            }

            if text_ready.swap(false, Ordering::SeqCst) {
                if let Ok(mut guard) = pending_text.lock() {
                    if let Some((ep, payload)) = guard.take() {
                        if ep == layout_epoch.load(Ordering::SeqCst) {
                            let want_repaint = overlay.load_from_wire(&payload, cols, view_rows, bar_rows);
                            if want_repaint {
                                last_frame_hash = 0;
                                force_next_draw = true;
                                frame_ready.store(true, Ordering::SeqCst);
                                delayed_repaint_at = Some(Instant::now() + Duration::from_millis(140));
                            }
                            if !last_rgba.is_empty() {
                                comp.restore_base_cells();
                                if overlay.enabled
                                    && ui_mode != UiMode::MediaPreview
                                    && ui_mode != UiMode::ImageAlbum
                                {
                                    if overlay.tui_widgets { comp.overlay_widgets(&overlay.widgets); }
                            comp.overlay_text(&overlay.spans);
                                }
                                should_flush = true;
                            }
                        }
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
                comp.draw_modal_panel("HISTORY (H)", &store.history, Some(modal_sel));
                should_flush = true;
            }
            UiMode::ModalBookmarks => {
                comp.draw_modal_panel("BOOKMARKS (B)", &store.bookmarks, Some(modal_sel));
                should_flush = true;
            }
            UiMode::ModalDownloads => {
                comp.draw_modal_panel("DOWNLOADS (J)", &store.downloads, Some(modal_sel));
                should_flush = true;
            }
            UiMode::ModalUpload => {
                let lines = vec![format!("Path: {}", upload_buf.with_cursor_bar())];
                comp.draw_modal_panel("UPLOAD FILE (u)", &lines, None);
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
            let wasm_tag = if wasm_srv.is_running() { "WASM" } else { "OFF" };
            let mode_tag = if overlay.enabled { if overlay.tui_widgets { "V61-TUI" } else { "V61-TXT" } } else { "V61-PIX" };
            let ua_tag = if mobile_ua { "MOB" } else { "DSK" };
            let z = engine.active_tab().zoom;
            let z_tag = if z != 100 { format!("|{}%", z) } else { String::new() };
            let extra = if toast_msg.is_empty() {
                String::new()
            } else {
                format!(" | {}", toast_msg)
            };

            let status = match ui_mode {
                UiMode::UrlBar => format!(" URL [{lang_tag}]: {}  (Type:Replace Enter:Go Esc:Cancel ^U:Clear)", url_buf.with_cursor_bar()),
                UiMode::FindBar => format!(" FIND [{lang_tag}]: {}  (Enter:Find Esc:Cancel)", find_buf.with_cursor_bar()),
                UiMode::MediaPreview => format!(" MEDIA FIT [{cols}x{rows}]  (Esc:Return)"),
                UiMode::ImageAlbum => format!(" ALBUM [{}/{}]  (Left/Right:Next/Prev  Esc:Return)", album_idx + 1, album_urls.len().max(1)),
                UiMode::VideoPlayer => {
                    let st = active_video
                        .as_ref()
                        .map(|v| if v.buffering.load(Ordering::SeqCst) { "BUFFERING" } else if v.paused.load(Ordering::SeqCst) { "PAUSED" } else { "PLAY" })
                        .unwrap_or("STOP");
                    format!(" VIDEO [{st}] {fps}fps | Space:Pause Esc:Back{extra}")
                }
                UiMode::Input => format!(" INPUT [{tab_tag}|{lang_tag}|{mode_tag}|{ua_tag}{z_tag}] {fps}fps | {cur_url}{extra}"),
                _ => format!(" TGB [{tab_tag}|{lang_tag}|{mode_tag}|{ua_tag}{z_tag}|{wasm_tag}] {fps}fps | {cur_url}{extra}"),
            };
            let bg = match ui_mode {
                UiMode::UrlBar | UiMode::FindBar => (18, 52, 40),
                UiMode::VideoPlayer => (60, 20, 20),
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

        let sleep_ms = if Instant::now() < active_input_until || last_rgba.is_empty() { 4 } else { 14 };
        std::thread::sleep(Duration::from_millis(sleep_ms));
    }
}
