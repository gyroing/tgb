mod a11y_text;
mod bidi;
mod clipboard;
mod compositor;
mod engine;
mod input;
mod keymap;
mod profile;
mod render;
mod text_edit;
mod video_player;
mod wasm_server;

#[cfg(feature = "c-abi-so")]
pub mod c_abi;

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use servo::{Modifiers, MouseButton, NamedKey, Preferences, ServoBuilder};

use compositor::HybridCompositor;
use engine::{cell_to_viewport_px, fast_frame_hash, viewport_for_term, BrowserEngine};
use input::{terminal_size, InputReader, TermEvent, TermGuard};
use keymap::{map_char, InputLang};
use profile::{local_path_to_file_url, ProfileStore};
use render::{RenderColorMode, RenderMode};
use text_edit::TextBuffer;
use video_player::TerminalVideoPlayer;
use wasm_server::LocalWasmServer;

static RESIZED: AtomicBool = AtomicBool::new(false);
static QUIT: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, PartialEq, Eq)]
enum UiMode {
    Nav,
    Input,
    UrlBar,
    VideoPlayer,
    ModalHistory,
    ModalBookmarks,
    ModalDownloads,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ViewMode {
    Graphics,
    Text,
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
    } else if t.contains('.') && !t.contains(' ') {
        format!("https://{}", t)
    } else {
        format!("https://www.google.com/search?q={}", t.replace(' ', "+"))
    }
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
        .unwrap_or_else(|| "https://www.google.com".to_string());
    let initial_url = normalize_url_input(&raw_arg);

    let (mut cols, mut rows) = terminal_size();
    let mut bar_rows = if rows > 4 { 1 } else { 0 };
    let mut view_rows = rows.saturating_sub(bar_rows).max(1);
    let mut mobile_ua = true;
    let mut view_mode = ViewMode::Graphics;
    let mut render_mode = RenderMode::Octant;
    let mut color_mode = RenderColorMode::Color;
    let mut exact_mode = false;
    let mut view_size = viewport_for_term(cols, view_rows, mobile_ua);

    let frame_ready = Arc::new(AtomicBool::new(true));
    let mut prefs = Preferences::default();
    prefs.accessibility_enabled = true;
    let servo = ServoBuilder::default().preferences(prefs).build();
    let mut engine = BrowserEngine::new(&servo, &initial_url, view_size, Arc::clone(&frame_ready));
    engine.set_accessibility_active(true);

    let mut store = ProfileStore::load();
    store.record_history(&initial_url);

    let mut wasm_srv = LocalWasmServer::new();
    let _ = wasm_srv.start(&store.downloads_dir);

    let _guard = TermGuard::enter();
    let mut reader = InputReader::new();
    let mut comp = HybridCompositor::new(cols, rows);

    let mut ui_mode = UiMode::Nav;
    let mut lang = InputLang::En;

    let mut url_buf = TextBuffer::from_str(&initial_url);
    let mut modal_sel: usize = 0;
    let mut toast_msg = String::new();
    let mut last_cursor_px: (f32, f32) = (
        view_size.width as f32 * 0.5,
        view_size.height as f32 * 0.5,
    );
    let mut active_video: Option<TerminalVideoPlayer> = None;

    let mut last_rgba: Vec<u8> = Vec::new();
    let mut last_img_w: usize = 0;
    let mut last_img_h: usize = 0;
    let mut last_frame_hash: u64 = 0;
    let mut last_a11y_version: u64 = u64::MAX;
    let mut last_a11y_spans: usize = 0;
    let mut last_blink: bool = true;
    let mut force_next_draw = true;
    let mut need_redraw_cached = false;
    let mut pending_resize_rebuild_at: Option<Instant> = None;
    let mut focus_check_at: Option<Instant> = None;
    let mut active_input_until = Instant::now() + Duration::from_secs(3);

    let mut last_meta_poll = Instant::now();
    let mut last_render_flush = Instant::now() - Duration::from_secs(1);
    let mut last_periodic_paint = Instant::now();
    let mut frame_count: u32 = 0;
    let mut fps: u32 = 0;
    let mut fps_timer = Instant::now();
    let mut bar_dirty = true;

    while !QUIT.load(Ordering::SeqCst) {
        // 1. Dynamic Resize Detection
        let winch_hit = RESIZED.swap(false, Ordering::SeqCst);
        let (new_cols, new_rows) = terminal_size();
        if (winch_hit || new_cols != cols || new_rows != rows) && new_cols >= 4 && new_rows >= 2 {
            if new_cols != cols || new_rows != rows {
                cols = new_cols;
                rows = new_rows;
                bar_rows = if rows > 4 { 1 } else { 0 };
                view_rows = rows.saturating_sub(bar_rows).max(1);
                view_size = viewport_for_term(cols, view_rows, mobile_ua);

                comp.resize(cols, rows);
                comp.invalidate_full_clear();
                comp.clear_viewport(bar_rows);
                last_rgba.clear();
                last_img_w = 0;
                last_img_h = 0;
                last_frame_hash = 0;
                last_a11y_version = u64::MAX;
                force_next_draw = true;
                need_redraw_cached = false;

                if let Some(ref mut vp) = active_video {
                    let vurl = vp.url.clone();
                    vp.stop();
                    active_video =
                        TerminalVideoPlayer::start(&vurl, cols, view_rows, Arc::clone(&frame_ready))
                            .ok();
                } else {
                    pending_resize_rebuild_at = Some(Instant::now() + Duration::from_millis(160));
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
                    view_size = viewport_for_term(cols, view_rows, mobile_ua);
                    comp.resize(cols, rows);
                }
                last_rgba.clear();
                last_frame_hash = 0;
                last_a11y_version = u64::MAX;
                force_next_draw = true;
                comp.invalidate_full_clear();
                engine.rebuild_surface_for_size(&servo, view_size);
                toast_msg.clear();
                active_input_until = Instant::now() + Duration::from_secs(3);
                bar_dirty = true;
            }
        }

        // 2. Native Servo URL & Title sync
        if ui_mode != UiMode::VideoPlayer && last_meta_poll.elapsed() >= Duration::from_millis(300) {
            last_meta_poll = Instant::now();
            if let Some(new_url) = engine.sync_native_metadata() {
                store.record_history(&new_url);
                if ui_mode == UiMode::Input {
                    ui_mode = UiMode::Nav;
                }
                bar_dirty = true;
            }
        }

        // ONLY auto-enter Input mode if an ACTUAL text input element has AccessKit focus
        // (NEVER use cursor_is_text(), which falsely triggers on normal webpage paragraphs!)
        if let Some(t) = focus_check_at {
            if Instant::now() >= t {
                focus_check_at = None;
                let a11y_inp = engine
                    .a11y
                    .lock()
                    .map(|s| s.focused_is_text_input())
                    .unwrap_or(false);
                if ui_mode == UiMode::Nav && a11y_inp {
                    ui_mode = UiMode::Input;
                    toast_msg = "INPUT (Esc:Nav)".to_string();
                    bar_dirty = true;
                }
            }
        }

        // 3. Process ALL Queued Terminal Input Events
        while let Some(ev) = reader.poll_event() {
            active_input_until = Instant::now() + Duration::from_secs(2);

            let ev = if ui_mode == UiMode::Nav {
                match ev {
                    TermEvent::Char('t') | TermEvent::Char('v') | TermEvent::Char('V') => {
                        TermEvent::ToggleTextMode
                    }
                    TermEvent::Char('c') => TermEvent::ToggleColorMono,
                    TermEvent::Char('g') | TermEvent::Char('o') => TermEvent::OpenUrlBar,
                    TermEvent::Char('b') | TermEvent::Backspace => TermEvent::NavBack,
                    TermEvent::Char('f') => TermEvent::NavForward,
                    TermEvent::Char('r') => TermEvent::NavReload,
                    TermEvent::Char('T') => TermEvent::TabNew,
                    TermEvent::Char('W') => TermEvent::TabClose,
                    TermEvent::Char('[') => TermEvent::TabPrev,
                    TermEvent::Char(']') => TermEvent::TabNext,
                    TermEvent::Char('+') | TermEvent::Char('=') => TermEvent::ZoomIn,
                    TermEvent::Char('-') => TermEvent::ZoomOut,
                    TermEvent::Char('0') => TermEvent::ZoomReset,
                    TermEvent::Char('m') => TermEvent::ToggleUserAgent,
                    TermEvent::Char('H') => TermEvent::OpenHistory,
                    TermEvent::Char('B') => TermEvent::OpenBookmarks,
                    TermEvent::Char('a') => TermEvent::AddBookmark,
                    TermEvent::Char('J') => TermEvent::OpenDownloads,
                    TermEvent::Char('?') => TermEvent::OpenHelpHtml,
                    TermEvent::Char(d @ '1'..='8') => TermEvent::TabSelect((d as u8 - b'0') as usize),
                    TermEvent::Char('9') => TermEvent::TabSelectLast,
                    other => other,
                }
            } else {
                ev
            };

            match ev {
                // Global: works in BOTH Nav and Input modes!
                TermEvent::ToggleTextMode => {
                    if ui_mode == UiMode::VideoPlayer {
                        continue;
                    }
                    if ui_mode == UiMode::Input {
                        ui_mode = UiMode::Nav;
                    }
                    view_mode = match view_mode {
                        ViewMode::Graphics => ViewMode::Text,
                        ViewMode::Text => ViewMode::Graphics,
                    };
                    comp.invalidate_full_clear();
                    last_a11y_version = u64::MAX;
                    force_next_draw = true;
                    need_redraw_cached = true;
                    if view_mode == ViewMode::Text {
                        engine.set_accessibility_active(true);
                        engine.active_tab().webview.paint();
                        toast_msg = "TXT MODE".to_string();
                    } else {
                        frame_ready.store(true, Ordering::SeqCst);
                        toast_msg = format!("PIX {}:{}", render_mode.name(), color_mode.label());
                    }
                    bar_dirty = true;
                }
                TermEvent::ToggleColorMono => {
                    color_mode.toggle();
                    if view_mode == ViewMode::Graphics {
                        comp.invalidate_full_clear();
                        need_redraw_cached = !last_rgba.is_empty();
                        force_next_draw = true;
                    }
                    toast_msg = format!("RENDER:{}", color_mode.label());
                    bar_dirty = true;
                }
                TermEvent::ForceRedraw => {
                    comp.invalidate_full_clear();
                    last_a11y_version = u64::MAX;
                    force_next_draw = true;
                    need_redraw_cached = true;
                    bar_dirty = true;
                }
                TermEvent::QuitApp => {
                    let urls: Vec<String> = engine.tabs.iter().map(|t| t.url.clone()).collect();
                    store.save_session(&urls);
                    if let Some(mut vp) = active_video.take() {
                        vp.stop();
                    }
                    wasm_srv.stop();
                    QUIT.store(true, Ordering::SeqCst);
                }
                TermEvent::CtrlC => {
                    if ui_mode == UiMode::Input {
                        engine.send_char('c', Modifiers::CONTROL);
                        toast_msg = "COPY".to_string();
                        bar_dirty = true;
                    } else if ui_mode == UiMode::UrlBar {
                        ui_mode = UiMode::Nav;
                        bar_dirty = true;
                    } else {
                        let urls: Vec<String> = engine.tabs.iter().map(|t| t.url.clone()).collect();
                        store.save_session(&urls);
                        if let Some(mut vp) = active_video.take() {
                            vp.stop();
                        }
                        wasm_srv.stop();
                        QUIT.store(true, Ordering::SeqCst);
                    }
                }
                TermEvent::ToggleLang => {
                    lang.toggle();
                    toast_msg = format!("LANG:{}", lang.label());
                    bar_dirty = true;
                }
                TermEvent::ClearLine => {
                    if ui_mode == UiMode::UrlBar {
                        url_buf.clear();
                        bar_dirty = true;
                    } else if ui_mode == UiMode::Input {
                        engine.send_char('a', Modifiers::CONTROL);
                        engine.send_named_key(NamedKey::Backspace, Modifiers::empty());
                    }
                }
                TermEvent::TabNew => {
                    if let Ok(mut s) = engine.a11y.lock() {
                        s.clear();
                    }
                    last_a11y_version = u64::MAX;
                    engine.new_tab(&servo, "about:blank", view_size);
                    ui_mode = UiMode::UrlBar;
                    url_buf.clear();
                    last_rgba.clear();
                    comp.invalidate_full_clear();
                    toast_msg = format!("TAB {}/{}", engine.active + 1, engine.len());
                    frame_ready.store(true, Ordering::SeqCst);
                    bar_dirty = true;
                }
                TermEvent::TabClose => {
                    if engine.close_active() {
                        engine.ensure_active_matches_size(&servo, view_size);
                        last_rgba.clear();
                        last_frame_hash = 0;
                        last_a11y_version = u64::MAX;
                        force_next_draw = true;
                        comp.invalidate_full_clear();
                        bar_dirty = true;
                    } else {
                        let urls: Vec<String> = engine.tabs.iter().map(|t| t.url.clone()).collect();
                        store.save_session(&urls);
                        if let Some(mut vp) = active_video.take() {
                            vp.stop();
                        }
                        wasm_srv.stop();
                        QUIT.store(true, Ordering::SeqCst);
                    }
                }
                TermEvent::TabNext => {
                    if let Ok(mut s) = engine.a11y.lock() {
                        s.clear();
                    }
                    last_a11y_version = u64::MAX;
                    engine.next();
                    engine.ensure_active_matches_size(&servo, view_size);
                    last_rgba.clear();
                    last_frame_hash = 0;
                    force_next_draw = true;
                    comp.invalidate_full_clear();
                    bar_dirty = true;
                }
                TermEvent::TabPrev => {
                    if let Ok(mut s) = engine.a11y.lock() {
                        s.clear();
                    }
                    last_a11y_version = u64::MAX;
                    engine.prev();
                    engine.ensure_active_matches_size(&servo, view_size);
                    last_rgba.clear();
                    last_frame_hash = 0;
                    force_next_draw = true;
                    comp.invalidate_full_clear();
                    bar_dirty = true;
                }
                TermEvent::TabSelect(n) => {
                    if let Ok(mut s) = engine.a11y.lock() {
                        s.clear();
                    }
                    last_a11y_version = u64::MAX;
                    engine.select_one_based(n);
                    engine.ensure_active_matches_size(&servo, view_size);
                    last_rgba.clear();
                    last_frame_hash = 0;
                    force_next_draw = true;
                    comp.invalidate_full_clear();
                    bar_dirty = true;
                }
                TermEvent::TabSelectLast => {
                    if let Ok(mut s) = engine.a11y.lock() {
                        s.clear();
                    }
                    last_a11y_version = u64::MAX;
                    engine.select_last();
                    engine.ensure_active_matches_size(&servo, view_size);
                    last_rgba.clear();
                    last_frame_hash = 0;
                    force_next_draw = true;
                    comp.invalidate_full_clear();
                    bar_dirty = true;
                }
                TermEvent::TabDuplicate => {
                    let cur_url = engine.active_tab().url.clone();
                    engine.new_tab(&servo, &cur_url, view_size);
                    last_rgba.clear();
                    last_frame_hash = 0;
                    last_a11y_version = u64::MAX;
                    force_next_draw = true;
                    comp.invalidate_full_clear();
                    frame_ready.store(true, Ordering::SeqCst);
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
                    engine.navigate_active(&help_url);
                    last_frame_hash = 0;
                    last_a11y_version = u64::MAX;
                    force_next_draw = true;
                    bar_dirty = true;
                }
                TermEvent::OpenUrlBar => {
                    ui_mode = UiMode::UrlBar;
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
                TermEvent::NavBack => {
                    if engine.go_back() {
                        if let Ok(mut s) = engine.a11y.lock() {
                            s.clear();
                        }
                        last_a11y_version = u64::MAX;
                        last_a11y_spans = 0;
                        if view_mode == ViewMode::Text {
                            engine.set_accessibility_active(true);
                        }
                        toast_msg = "BACK".to_string();
                    } else {
                        toast_msg = "NO BACK".to_string();
                    }
                    last_frame_hash = 0;
                    force_next_draw = true;
                    bar_dirty = true;
                }
                TermEvent::NavForward => {
                    if engine.go_forward() {
                        if let Ok(mut s) = engine.a11y.lock() {
                            s.clear();
                        }
                        last_a11y_version = u64::MAX;
                        last_a11y_spans = 0;
                        if view_mode == ViewMode::Text {
                            engine.set_accessibility_active(true);
                        }
                        toast_msg = "FWD".to_string();
                    } else {
                        toast_msg = "NO FWD".to_string();
                    }
                    last_frame_hash = 0;
                    force_next_draw = true;
                    bar_dirty = true;
                }
                TermEvent::NavReload => {
                    engine.reload_active();
                    if let Ok(mut s) = engine.a11y.lock() {
                        s.clear();
                    }
                    last_a11y_version = u64::MAX;
                    last_a11y_spans = 0;
                    if view_mode == ViewMode::Text {
                        engine.set_accessibility_active(true);
                    }
                    toast_msg = "RELOAD".to_string();
                    last_frame_hash = 0;
                    force_next_draw = true;
                    bar_dirty = true;
                }
                TermEvent::ZoomIn => {
                    let next = engine.active_tab().zoom.saturating_add(15);
                    let z = engine.set_zoom(next);
                    toast_msg = format!("ZOOM {}%", z);
                    last_frame_hash = 0;
                    last_a11y_version = u64::MAX;
                    force_next_draw = true;
                    bar_dirty = true;
                }
                TermEvent::ZoomOut => {
                    let next = engine.active_tab().zoom.saturating_sub(15);
                    let z = engine.set_zoom(next);
                    toast_msg = format!("ZOOM {}%", z);
                    last_frame_hash = 0;
                    last_a11y_version = u64::MAX;
                    force_next_draw = true;
                    bar_dirty = true;
                }
                TermEvent::ZoomReset => {
                    let z = engine.set_zoom(100);
                    toast_msg = format!("ZOOM {}%", z);
                    last_frame_hash = 0;
                    last_a11y_version = u64::MAX;
                    force_next_draw = true;
                    bar_dirty = true;
                }
                TermEvent::ToggleUserAgent => {
                    mobile_ua = !mobile_ua;
                    view_size = viewport_for_term(cols, view_rows, mobile_ua);
                    last_rgba.clear();
                    last_frame_hash = 0;
                    last_a11y_version = u64::MAX;
                    force_next_draw = true;
                    comp.invalidate_full_clear();
                    engine.rebuild_surface_for_size(&servo, view_size);
                    toast_msg = if mobile_ua {
                        "MODE:MOB".to_string()
                    } else {
                        "MODE:DSK".to_string()
                    };
                    bar_dirty = true;
                }
                TermEvent::CopyRealText => {
                    if ui_mode == UiMode::UrlBar {
                        let _ = clipboard::write_system_clipboard(&url_buf.as_string());
                        toast_msg = "COPIED URL".to_string();
                    } else {
                        engine.send_char('c', Modifiers::CONTROL);
                        let _ = clipboard::write_system_clipboard(&engine.active_tab().url);
                        toast_msg = "COPY SENT".to_string();
                    }
                    bar_dirty = true;
                }
                TermEvent::CutRealText => {
                    engine.send_char('x', Modifiers::CONTROL);
                    toast_msg = "CUT SENT".to_string();
                    bar_dirty = true;
                }
                TermEvent::PasteSafe => {
                    if let Some(raw) = clipboard::read_system_clipboard() {
                        let safe = clipboard::sanitize_paste_for_single_line(&raw);
                        if ui_mode == UiMode::UrlBar {
                            url_buf.insert_str(&safe);
                            bar_dirty = true;
                        } else {
                            engine.send_text_string(&safe);
                        }
                    }
                }
                TermEvent::BracketedPaste(raw) => {
                    let safe = clipboard::sanitize_paste_for_single_line(&raw);
                    if ui_mode == UiMode::UrlBar {
                        url_buf.insert_str(&safe);
                        bar_dirty = true;
                    } else {
                        engine.send_text_string(&safe);
                    }
                }
                TermEvent::ContextMenu => {
                    let (px, py) = last_cursor_px;
                    engine.send_mouse_click(px, py, MouseButton::Secondary);
                }
                TermEvent::Escape => {
                    if ui_mode == UiMode::VideoPlayer {
                        if let Some(mut vp) = active_video.take() {
                            vp.stop();
                        }
                        ui_mode = UiMode::Nav;
                        toast_msg.clear();
                        comp.invalidate_full_clear();
                        need_redraw_cached = true;
                        frame_ready.store(true, Ordering::SeqCst);
                        bar_dirty = true;
                        continue;
                    }
                    if ui_mode == UiMode::Input {
                        ui_mode = UiMode::Nav;
                        toast_msg.clear();
                        bar_dirty = true;
                        continue;
                    }
                    if ui_mode != UiMode::Nav {
                        ui_mode = UiMode::Nav;
                        need_redraw_cached = true;
                        comp.invalidate();
                        bar_dirty = true;
                    } else {
                        engine.send_named_key(NamedKey::Escape, Modifiers::empty());
                    }
                }
                TermEvent::TabKey => {
                    engine.send_named_key(NamedKey::Tab, Modifiers::empty());
                }
                TermEvent::PageUp => {
                    let step = -((view_size.height as f64) * 0.85).max(120.0);
                    engine.send_wheel_scroll(last_cursor_px.0, last_cursor_px.1, 0.0, step);
                    if view_mode == ViewMode::Text {
                        engine.active_tab().webview.paint();
                        need_redraw_cached = true;
                    }
                }
                TermEvent::PageDown => {
                    let step = ((view_size.height as f64) * 0.85).max(120.0);
                    engine.send_wheel_scroll(last_cursor_px.0, last_cursor_px.1, 0.0, step);
                    if view_mode == ViewMode::Text {
                        engine.active_tab().webview.paint();
                        need_redraw_cached = true;
                    }
                }
                TermEvent::Home => match ui_mode {
                    UiMode::UrlBar => {
                        url_buf.move_home();
                        bar_dirty = true;
                    }
                    _ => {
                        engine.send_named_key(NamedKey::Home, Modifiers::empty());
                    }
                },
                TermEvent::End => match ui_mode {
                    UiMode::UrlBar => {
                        url_buf.move_end();
                        bar_dirty = true;
                    }
                    _ => {
                        engine.send_named_key(NamedKey::End, Modifiers::empty());
                    }
                },
                TermEvent::ArrowLeft => match ui_mode {
                    UiMode::UrlBar => {
                        url_buf.move_left();
                        bar_dirty = true;
                    }
                    UiMode::Input => {
                        engine.send_named_key(NamedKey::ArrowLeft, Modifiers::empty());
                    }
                    UiMode::Nav => {
                        engine.send_wheel_scroll(last_cursor_px.0, last_cursor_px.1, -60.0, 0.0);
                    }
                    _ => {}
                },
                TermEvent::ArrowRight => match ui_mode {
                    UiMode::UrlBar => {
                        url_buf.move_right();
                        bar_dirty = true;
                    }
                    UiMode::Input => {
                        engine.send_named_key(NamedKey::ArrowRight, Modifiers::empty());
                    }
                    UiMode::Nav => {
                        engine.send_wheel_scroll(last_cursor_px.0, last_cursor_px.1, 60.0, 0.0);
                    }
                    _ => {}
                },
                TermEvent::Delete => match ui_mode {
                    UiMode::UrlBar => {
                        url_buf.delete();
                        bar_dirty = true;
                    }
                    _ => {
                        engine.send_named_key(NamedKey::Delete, Modifiers::empty());
                    }
                },
                TermEvent::Scroll(dy) => {
                    if ui_mode != UiMode::VideoPlayer {
                        engine.send_wheel_scroll(last_cursor_px.0, last_cursor_px.1, 0.0, dy as f64);
                        if view_mode == ViewMode::Text {
                            engine.active_tab().webview.paint();
                            need_redraw_cached = true;
                        }
                    }
                }
                TermEvent::ArrowUp => match ui_mode {
                    UiMode::ModalHistory | UiMode::ModalBookmarks | UiMode::ModalDownloads => {
                        modal_sel = modal_sel.saturating_sub(1);
                        bar_dirty = true;
                    }
                    UiMode::Input => {
                        engine.send_named_key(NamedKey::ArrowUp, Modifiers::empty());
                    }
                    UiMode::Nav => {
                        engine.send_wheel_scroll(last_cursor_px.0, last_cursor_px.1, 0.0, -72.0);
                        if view_mode == ViewMode::Text {
                            engine.active_tab().webview.paint();
                            need_redraw_cached = true;
                        }
                    }
                    _ => {}
                },
                TermEvent::ArrowDown => match ui_mode {
                    UiMode::ModalHistory => {
                        if modal_sel + 1 < store.history.len() {
                            modal_sel += 1;
                        }
                        bar_dirty = true;
                    }
                    UiMode::ModalBookmarks => {
                        if modal_sel + 1 < store.bookmarks.len() {
                            modal_sel += 1;
                        }
                        bar_dirty = true;
                    }
                    UiMode::ModalDownloads => {
                        if modal_sel + 1 < store.downloads.len() {
                            modal_sel += 1;
                        }
                        bar_dirty = true;
                    }
                    UiMode::Input => {
                        engine.send_named_key(NamedKey::ArrowDown, Modifiers::empty());
                    }
                    UiMode::Nav => {
                        engine.send_wheel_scroll(last_cursor_px.0, last_cursor_px.1, 0.0, 72.0);
                        if view_mode == ViewMode::Text {
                            engine.active_tab().webview.paint();
                            need_redraw_cached = true;
                        }
                    }
                    _ => {}
                },
                TermEvent::RightClick(col, row) => {
                    if row >= bar_rows && ui_mode != UiMode::VideoPlayer {
                        let (px, py) =
                            cell_to_viewport_px(col, row, bar_rows, cols, view_rows, view_size);
                        last_cursor_px = (px, py);
                        engine.send_mouse_click(px, py, MouseButton::Secondary);
                    }
                }
                TermEvent::Click(col, row) => {
                    if row == 0 && bar_rows > 0 {
                        if ui_mode == UiMode::VideoPlayer {
                            if let Some(mut vp) = active_video.take() {
                                vp.stop();
                            }
                            ui_mode = UiMode::Nav;
                            comp.invalidate_full_clear();
                            need_redraw_cached = true;
                            frame_ready.store(true, Ordering::SeqCst);
                            bar_dirty = true;
                            continue;
                        }
                        ui_mode = UiMode::UrlBar;
                        url_buf.set_selected(&engine.active_tab().url);
                        bar_dirty = true;
                    } else if ui_mode == UiMode::VideoPlayer {
                        if let Some(ref vp) = active_video {
                            let p = vp.toggle_pause();
                            toast_msg = if p {
                                "PAUSED".to_string()
                            } else {
                                "PLAYING".to_string()
                            };
                            bar_dirty = true;
                        }
                    } else if matches!(
                        ui_mode,
                        UiMode::ModalHistory | UiMode::ModalBookmarks | UiMode::ModalDownloads
                    ) {
                        ui_mode = UiMode::Nav;
                        need_redraw_cached = true;
                        comp.invalidate();
                        bar_dirty = true;
                    } else if row >= bar_rows {
                        if ui_mode == UiMode::UrlBar {
                            ui_mode = UiMode::Nav;
                            bar_dirty = true;
                        }
                        let (px, py) =
                            cell_to_viewport_px(col, row, bar_rows, cols, view_rows, view_size);
                        last_cursor_px = (px, py);
                        engine.send_mouse_click(px, py, MouseButton::Primary);
                        if view_mode == ViewMode::Text {
                            engine.active_tab().webview.paint();
                        }
                        focus_check_at = Some(Instant::now() + Duration::from_millis(120));
                    }
                }
                TermEvent::Enter => match ui_mode {
                    UiMode::VideoPlayer => {}
                    UiMode::UrlBar => {
                        let target = normalize_url_input(&url_buf.as_string());
                        if target.starts_with("mailto:") || target.starts_with("tel:") {
                            toast_msg = format!("LINK: {}", target);
                        } else if !target.is_empty() {
                            if let Ok(mut s) = engine.a11y.lock() {
                                s.clear();
                            }
                            last_a11y_version = u64::MAX;
                            last_a11y_spans = 0;
                            engine.navigate_active(&target);
                            if view_mode == ViewMode::Text {
                                engine.set_accessibility_active(true);
                            }
                            store.record_history(&target);
                            last_frame_hash = 0;
                            force_next_draw = true;
                        }
                        ui_mode = UiMode::Nav;
                        bar_dirty = true;
                    }
                    UiMode::ModalHistory => {
                        if let Some(u) = store.history.get(modal_sel).cloned() {
                            engine.navigate_active(&u);
                            last_frame_hash = 0;
                            last_a11y_version = u64::MAX;
                            force_next_draw = true;
                        } else {
                            need_redraw_cached = true;
                        }
                        ui_mode = UiMode::Nav;
                        bar_dirty = true;
                    }
                    UiMode::ModalBookmarks => {
                        if let Some(u) = store.bookmarks.get(modal_sel).cloned() {
                            engine.navigate_active(&u);
                            last_frame_hash = 0;
                            last_a11y_version = u64::MAX;
                            force_next_draw = true;
                        } else {
                            need_redraw_cached = true;
                        }
                        ui_mode = UiMode::Nav;
                        bar_dirty = true;
                    }
                    UiMode::ModalDownloads => {
                        need_redraw_cached = true;
                        ui_mode = UiMode::Nav;
                        bar_dirty = true;
                    }
                    UiMode::Input | UiMode::Nav => {
                        engine.send_named_key(NamedKey::Enter, Modifiers::empty());
                    }
                },
                TermEvent::Backspace => match ui_mode {
                    UiMode::UrlBar => {
                        url_buf.backspace();
                        bar_dirty = true;
                    }
                    UiMode::Input => {
                        engine.send_named_key(NamedKey::Backspace, Modifiers::empty());
                    }
                    _ => {}
                },
                TermEvent::Char(raw_ch) => match ui_mode {
                    UiMode::VideoPlayer => {
                        if raw_ch == ' ' {
                            if let Some(ref vp) = active_video {
                                let p = vp.toggle_pause();
                                toast_msg = if p {
                                    "PAUSED".to_string()
                                } else {
                                    "PLAYING".to_string()
                                };
                                bar_dirty = true;
                            }
                        } else if raw_ch == 'q' {
                            if let Some(mut vp) = active_video.take() {
                                vp.stop();
                            }
                            ui_mode = UiMode::Nav;
                            comp.invalidate_full_clear();
                            need_redraw_cached = true;
                            frame_ready.store(true, Ordering::SeqCst);
                            bar_dirty = true;
                        }
                    }
                    UiMode::UrlBar => {
                        url_buf.insert_char(map_char(raw_ch, lang));
                        bar_dirty = true;
                    }
                    UiMode::Input => {
                        let ch = map_char(raw_ch, lang);
                        engine.send_char(ch, Modifiers::empty());
                    }
                    UiMode::Nav => match raw_ch {
                        'x' => {
                            render_mode = render_mode.next();
                            if view_mode == ViewMode::Graphics {
                                comp.invalidate_full_clear();
                                need_redraw_cached = !last_rgba.is_empty();
                                force_next_draw = true;
                            }
                            toast_msg = format!("GLYPH:{}", render_mode.name());
                            bar_dirty = true;
                        }
                        'e' => {
                            exact_mode = !exact_mode;
                            if view_mode == ViewMode::Graphics {
                                need_redraw_cached = !last_rgba.is_empty();
                                force_next_draw = true;
                            }
                            toast_msg = if exact_mode {
                                "COLOR:EXACT".to_string()
                            } else {
                                "COLOR:FAST".to_string()
                            };
                            bar_dirty = true;
                        }
                        'i' => {
                            ui_mode = UiMode::Input;
                            toast_msg = "INPUT (Esc:Nav)".to_string();
                            bar_dirty = true;
                        }
                        'j' => {
                            engine.send_wheel_scroll(last_cursor_px.0, last_cursor_px.1, 0.0, 72.0);
                            if view_mode == ViewMode::Text {
                                engine.active_tab().webview.paint();
                                need_redraw_cached = true;
                            }
                        }
                        'k' => {
                            engine.send_wheel_scroll(last_cursor_px.0, last_cursor_px.1, 0.0, -72.0);
                            if view_mode == ViewMode::Text {
                                engine.active_tab().webview.paint();
                                need_redraw_cached = true;
                            }
                        }
                        ' ' => {
                            let step = ((view_size.height as f64) * 0.70).max(120.0);
                            engine.send_wheel_scroll(last_cursor_px.0, last_cursor_px.1, 0.0, step);
                            if view_mode == ViewMode::Text {
                                engine.active_tab().webview.paint();
                                need_redraw_cached = true;
                            }
                        }
                        'p' | 'P' => {
                            let page_url = format!("PAGE:{}", engine.active_tab().url);
                            if let Some(mut old) = active_video.take() {
                                old.stop();
                            }
                            match TerminalVideoPlayer::start(
                                &page_url,
                                cols,
                                view_rows,
                                Arc::clone(&frame_ready),
                            ) {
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
                        'q' => {
                            let urls: Vec<String> =
                                engine.tabs.iter().map(|t| t.url.clone()).collect();
                            store.save_session(&urls);
                            if let Some(mut vp) = active_video.take() {
                                vp.stop();
                            }
                            wasm_srv.stop();
                            QUIT.store(true, Ordering::SeqCst);
                        }
                        ch if !ch.is_ascii() => {
                            engine.send_char(ch, Modifiers::empty());
                        }
                        _ => {}
                    },
                    _ => {}
                },
                _ => {}
            }
        }

        // Pump Servo rapidly (4x per tick)
        for _ in 0..4 {
            servo.spin_event_loop();
        }

        let mut should_flush = false;

        // 4. Strictly Exclusive Render Path: VideoPlayer OR ViewMode::Text OR ViewMode::Graphics
        if ui_mode == UiMode::VideoPlayer {
            if let Some(ref vp) = active_video {
                if let Some(vframe) = vp.take_frame() {
                    comp.draw_rgba_gfx(
                        &vframe,
                        vp.width,
                        vp.height,
                        bar_rows,
                        render_mode,
                        color_mode,
                        exact_mode,
                    );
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
            match view_mode {
                // ==========================================================
                // PURE TEXT MODE: ZERO Octant/Graphics rendering!
                // ==========================================================
                ViewMode::Text => {
                    if last_periodic_paint.elapsed() >= Duration::from_millis(220) {
                        last_periodic_paint = Instant::now();
                        engine.active_tab().webview.paint();
                    }
                    let blink_now = (fps_timer.elapsed().as_millis() / 500) % 2 == 0;
                    let cur_a11y_ver = engine.a11y.lock().map(|a| a.version).unwrap_or(0);
                    let need_txt = force_next_draw
                        || need_redraw_cached
                        || cur_a11y_ver != last_a11y_version
                        || (ui_mode == UiMode::Input && blink_now != last_blink);

                    if need_txt {
                        force_next_draw = false;
                        need_redraw_cached = false;
                        if let Ok(a11y) = engine.a11y.lock() {
                            let spans = a11y.build_layout(
                                view_size,
                                cols,
                                view_rows,
                                bar_rows,
                                blink_now,
                            );
                            last_a11y_version = a11y.version;
                            last_a11y_spans = spans.len();
                            last_blink = blink_now;
                            let empty_msg = if a11y.nodes.is_empty() {
                                Some("Loading page text tree... (t or Ctrl+T for Graphics)")
                            } else {
                                Some("No visible text on viewport (scroll j/k or press t for Graphics)")
                            };
                            comp.draw_txt_mode_pure(bar_rows, &spans, empty_msg);
                            frame_count += 1;
                            bar_dirty = true;
                            should_flush = true;
                        }
                    }
                }

                // ==========================================================
                // PURE GRAPHICS MODE: Exact Color / Mono C99 renderer!
                // ==========================================================
                ViewMode::Graphics => {
                    if last_rgba.is_empty()
                        && last_periodic_paint.elapsed() >= Duration::from_millis(120)
                    {
                        last_periodic_paint = Instant::now();
                        frame_ready.store(true, Ordering::SeqCst);
                    }
                    if engine.animating.load(Ordering::SeqCst) {
                        frame_ready.store(true, Ordering::SeqCst);
                    }
                    let min_interval = if Instant::now() < active_input_until
                        || engine.animating.load(Ordering::SeqCst)
                    {
                        Duration::from_millis(45)
                    } else {
                        Duration::from_millis(140)
                    };

                    if frame_ready.load(Ordering::SeqCst)
                        && last_render_flush.elapsed() >= min_interval
                    {
                        frame_ready.store(false, Ordering::SeqCst);
                        last_render_flush = Instant::now();

                        if let Some((rgba, iw, ih)) = engine.read_frame(view_size) {
                            let h = fast_frame_hash(&rgba, iw, ih);
                            if force_next_draw || h != last_frame_hash || last_rgba.is_empty() {
                                force_next_draw = false;
                                need_redraw_cached = false;
                                last_frame_hash = h;
                                last_img_w = iw;
                                last_img_h = ih;
                                last_rgba = rgba;
                                comp.draw_rgba_gfx(
                                    &last_rgba,
                                    last_img_w,
                                    last_img_h,
                                    bar_rows,
                                    render_mode,
                                    color_mode,
                                    exact_mode,
                                );
                                frame_count += 1;
                                should_flush = true;
                            } else if need_redraw_cached && !last_rgba.is_empty() {
                                need_redraw_cached = false;
                                comp.draw_rgba_gfx(
                                    &last_rgba,
                                    last_img_w,
                                    last_img_h,
                                    bar_rows,
                                    render_mode,
                                    color_mode,
                                    exact_mode,
                                );
                                should_flush = true;
                            }
                        } else {
                            frame_ready.store(true, Ordering::SeqCst);
                        }
                    } else if need_redraw_cached && !last_rgba.is_empty() {
                        need_redraw_cached = false;
                        comp.draw_rgba_gfx(
                            &last_rgba,
                            last_img_w,
                            last_img_h,
                            bar_rows,
                            render_mode,
                            color_mode,
                            exact_mode,
                        );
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
            _ => {}
        }

        if bar_rows > 0 && (bar_dirty || should_flush) {
            let lang_tag = lang.label();
            let cur_url = &engine.active_tab().url;
            let tab_tag = format!("T{}/{}", engine.active + 1, engine.len());
            let ua_tag = if mobile_ua { "MOB" } else { "DSK" };
            let mode_tag = match view_mode {
                ViewMode::Text => {
                    if last_a11y_spans > 0 {
                        format!("TXT({})", last_a11y_spans)
                    } else {
                        "TXT(...)".to_string()
                    }
                }
                ViewMode::Graphics => {
                    format!("PIX:{}:{}", render_mode.name(), color_mode.label())
                }
            };
            let z = engine.active_tab().zoom;
            let z_tag = if z != 100 {
                format!("|{}%", z)
            } else {
                String::new()
            };
            let extra = if toast_msg.is_empty() {
                String::new()
            } else {
                format!(" | {}", toast_msg)
            };

            let status = match ui_mode {
                UiMode::UrlBar => format!(
                    " URL [{lang_tag}]: {}  (Enter:Go Esc:Cancel ^U:Clear)",
                    url_buf.with_cursor_bar()
                ),
                UiMode::VideoPlayer => {
                    let st = active_video
                        .as_ref()
                        .map(|v| {
                            if v.buffering.load(Ordering::SeqCst) {
                                "BUFFERING"
                            } else if v.paused.load(Ordering::SeqCst) {
                                "PAUSED"
                            } else {
                                "PLAY"
                            }
                        })
                        .unwrap_or("STOP");
                    format!(" VIDEO [{st}] {fps}fps | Space:Pause Esc:Back{extra}")
                }
                UiMode::Input => format!(
                    " INPUT [{tab_tag}|{lang_tag}|{mode_tag}|{ua_tag}{z_tag}] {fps}fps | {cur_url}{extra}"
                ),
                _ => format!(
                    " TGB [{tab_tag}|{lang_tag}|{mode_tag}|{ua_tag}{z_tag}] {fps}fps | {cur_url}{extra}"
                ),
            };
            let bg = match ui_mode {
                UiMode::UrlBar => (18, 52, 40),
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

        let sleep_ms = if Instant::now() < active_input_until || last_rgba.is_empty() {
            4
        } else {
            14
        };
        std::thread::sleep(Duration::from_millis(sleep_ms));
    }
}
