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
use servo::{JSValue, RenderingContext, ServoBuilder, SoftwareRenderingContext, WebView};

use compositor::HybridCompositor;
use input::{terminal_size, InputReader, TermEvent, TermGuard};
use keymap::{map_char, InputLang};
use profile::{local_path_to_file_url, ProfileStore};
use tabs::TabManager;
use text_edit::TextBuffer;
use text_overlay::{build_extract_js, build_restore_pixel_text_js, TextOverlay};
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

fn compute_viewport_size(cols: usize, view_rows: usize) -> (u32, u32) {
    // Responsive CSS viewport proportional to terminal aspect ratio (cell 2:4), always fitting cleanly
    let css_w = ((cols as u32) * 4).clamp(360, 1024);
    let dst_w = (cols as u64 * 2).max(1);
    let dst_h = (view_rows as u64 * 4).max(1);
    let css_h = ((css_w as u64 * dst_h) / dst_w).clamp(240, 2400) as u32;
    (css_w, css_h)
}

fn cell_to_css_px(
    col: usize,
    row: usize,
    bar_rows: usize,
    cols: usize,
    view_rows: usize,
    css_w: u32,
    css_h: u32,
) -> (usize, usize) {
    let vr = row.saturating_sub(bar_rows);
    let px = ((col as u64 * css_w as u64 + (css_w as u64 / 2)) / (cols as u64).max(1)) as usize;
    let py = ((vr as u64 * css_h as u64 + (css_h as u64 / 2)) / (view_rows as u64).max(1)) as usize;
    (
        px.min(css_w.saturating_sub(1) as usize),
        py.min(css_h.saturating_sub(1) as usize),
    )
}

fn build_album_collect_js() -> String {
    r#"(() => {
        const urls = [];
        const seen = new Set();
        for (const img of document.querySelectorAll('img')) {
            const src = img.currentSrc || img.src || '';
            if (!src || src.startsWith('data:image/svg') || seen.has(src)) continue;
            const r = img.getBoundingClientRect();
            const w = Math.max(img.naturalWidth || 0, r.width || 0);
            const h = Math.max(img.naturalHeight || 0, r.height || 0);
            if (w < 40 || h < 40) continue;
            seen.add(src);
            urls.push(src);
        }
        return urls.join('\n');
    })()"#.to_string()
}

fn build_album_show_js(url: &str) -> String {
    let esc = js_escape(url);
    format!(
        r#"(() => {{
            let box = document.getElementById('__tgb_media_lightbox');
            if (!box) {{
                box = document.createElement('div');
                box.id = '__tgb_media_lightbox';
                box.style.cssText = 'position:fixed;inset:0;z-index:2147483647;background:#000;display:flex;align-items:center;justify-content:center;margin:0;padding:0;overflow:hidden;';
                document.body.appendChild(box);
            }}
            box.innerHTML = '';
            const im = document.createElement('img');
            im.src = '{}';
            im.style.cssText = 'max-width:100vw;max-height:100vh;width:100vw;height:100vh;object-fit:contain;background:#000;';
            box.appendChild(im);
        }})()"#,
        esc
    )
}

fn build_media_lightbox_js(px: usize, py: usize) -> String {
    format!(
        r#"(() => {{
            const probes = [[{0},{1}], [{0}-8,{1}], [{0}+8,{1}], [{0},{1}-8], [{0},{1}+8]];
            let media = null;
            for (const [qx, qy] of probes) {{
                const el = document.elementFromPoint(qx, qy);
                if (!el) continue;
                const hit = el.closest ? el.closest('img, video, picture, canvas') : null;
                if (hit) {{
                    media = hit.tagName === 'PICTURE' ? (hit.querySelector('img') || hit) : hit;
                    break;
                }}
                if (el.querySelector) {{
                    const inner = el.querySelector('img, video');
                    if (inner) {{
                        const r = inner.getBoundingClientRect();
                        if (qx >= r.left - 12 && qx <= r.right + 12 && qy >= r.top - 12 && qy <= r.bottom + 12) {{
                            media = inner;
                            break;
                        }}
                    }}
                }}
            }}
            if (!media) {{
                const el = document.elementFromPoint({0}, {1});
                if (el) el.dispatchEvent(new MouseEvent('contextmenu', {{bubbles:true, cancelable:true, button:2, clientX:{0}, clientY:{1}}}));
                return 'CTX';
            }}
            const old = document.getElementById('__tgb_media_lightbox');
            if (old) old.remove();
            const box = document.createElement('div');
            box.id = '__tgb_media_lightbox';
            box.style.cssText = 'position:fixed;inset:0;z-index:2147483647;background:#000;display:flex;align-items:center;justify-content:center;margin:0;padding:0;overflow:hidden;';
            if (media.tagName === 'VIDEO') {{
                window.__tgb_vid_restore = {{ parent: media.parentNode, next: media.nextSibling, css: media.style.cssText }};
                media.style.cssText = 'max-width:100vw;max-height:100vh;width:100vw;height:100vh;object-fit:contain;background:#000;';
                box.appendChild(media);
            }} else if (media.tagName === 'IMG') {{
                const im = document.createElement('img');
                im.src = media.currentSrc || media.src;
                im.style.cssText = 'max-width:100vw;max-height:100vh;width:100vw;height:100vh;object-fit:contain;background:#000;';
                box.appendChild(im);
            }} else if (media.tagName === 'CANVAS') {{
                try {{
                    const im = document.createElement('img');
                    im.src = media.toDataURL('image/png');
                    im.style.cssText = 'max-width:100vw;max-height:100vh;width:100vw;height:100vh;object-fit:contain;background:#000;';
                    box.appendChild(im);
                }} catch (_) {{ return 'CTX'; }}
            }}
            document.body.appendChild(box);
            return 'MEDIA';
        }})()"#,
        px, py
    )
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

fn smart_scroll_js(dy: i32, dx: i32) -> String {
    format!(
        r#"(() => {{
            const se = document.scrollingElement || document.documentElement || document.body;
            if (se && (se.scrollHeight > window.innerHeight + 4 || se.scrollWidth > window.innerWidth + 4)) {{
                window.scrollBy({dx}, {dy});
                return;
            }}
            let best = null;
            let bestArea = 0;
            for (const el of document.querySelectorAll('main, section, div, article')) {{
                const st = getComputedStyle(el);
                if ((st.overflowY === 'auto' || st.overflowY === 'scroll') && el.scrollHeight > el.clientHeight + 8) {{
                    const area = el.clientWidth * el.clientHeight;
                    if (area > bestArea) {{ bestArea = area; best = el; }}
                }}
            }}
            if (best) {{ best.scrollTop += {dy}; best.scrollLeft += {dx}; }}
            else {{ window.scrollBy({dx}, {dy}); }}
        }})()"#
    )
}

fn smart_scroll_edge_js(to_bottom: bool) -> String {
    let dir = if to_bottom { "true" } else { "false" };
    format!(
        r#"(() => {{
            const toBottom = {dir};
            const se = document.scrollingElement || document.documentElement || document.body;
            if (se && se.scrollHeight > window.innerHeight + 4) {{
                window.scrollTo(0, toBottom ? se.scrollHeight : 0);
                return;
            }}
            let best = null;
            let bestArea = 0;
            for (const el of document.querySelectorAll('main, section, div, article')) {{
                const st = getComputedStyle(el);
                if ((st.overflowY === 'auto' || st.overflowY === 'scroll') && el.scrollHeight > el.clientHeight + 8) {{
                    const area = el.clientWidth * el.clientHeight;
                    if (area > bestArea) {{ bestArea = area; best = el; }}
                }}
            }}
            if (best) {{ best.scrollTop = toBottom ? best.scrollHeight : 0; }}
            else {{ window.scrollTo(0, toBottom ? document.body.scrollHeight : 0); }}
        }})()"#
    )
}

/// Non-destructive page bridge:
/// - ZERO color or background overrides (keeps 100% original site colors!)
/// - Strong cosmetic + MutationObserver AdBlocker (global & Iranian ad networks, banners, sticky ads)
/// - Prevents horizontal overflow so page fits terminal width cleanly
fn install_page_bridge(webview: &WebView, mobile_ua: bool) {
    let ua_str = if mobile_ua {
        "Mozilla/5.0 (Linux; Android 14; Mobile) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Mobile Safari/537.36"
    } else {
        "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36"
    };
    let js = format!(
        r#"(() => {{
            try {{
                Object.defineProperty(navigator, 'userAgent', {{ get: () => '{ua_str}', configurable: true }});
            }} catch (_) {{}}

            // Fit page width to viewport + Strong AdBlocker CSS (no color changes!)
            if (!document.getElementById('__tgb_adblock_fit') && document.head) {{
                const st = document.createElement('style');
                st.id = '__tgb_adblock_fit';
                st.textContent = `
                  html, body {{ max-width: 100vw !important; overflow-x: hidden !important; }}
                  ins.adsbygoogle, [id^="google_ads"], [id*="div-gpt-ad"], [class*="adsbygoogle"],
                  [class*="ad-banner"], [class*="ad_banner"], [class*="ad-container"], [class*="ad-slot"],
                  [class*="sponsored-"], [data-ad], [data-ad-slot], [aria-label*="advertisement" i],
                  iframe[src*="doubleclick"], iframe[src*="googlesyndication"], iframe[src*="taboola"],
                  iframe[src*="outbrain"], iframe[src*="yektanet"], iframe[src*="sabavision"],
                  iframe[src*="mediaad"], iframe[src*="kaprila"], [id*="yektanet"], [class*="yektanet"],
                  [id*="sabavision"], [class*="sabavision"], [id*="mediaad"], [class*="mediaad"],
                  [id*="taboola"], [class*="taboola"], [class*="outbrain"] {{
                    display: none !important; visibility: hidden !important; height: 0 !important; width: 0 !important;
                  }}
                `;
                document.head.appendChild(st);
            }}

            if (!window.__tgb_bridge_installed) {{
                window.__tgb_bridge_installed = true;
                window.__tgb_queue = [];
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
    text_in_flight: &Arc<AtomicBool>,
) {
    if text_in_flight.swap(true, Ordering::SeqCst) {
        return;
    }
    let script = build_extract_js(hide_in_page);
    let slot = Arc::clone(pending_text);
    let flag = Arc::clone(text_ready);
    let inflight = Arc::clone(text_in_flight);
    webview.evaluate_javascript(script, move |res| {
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
    let (mut width, mut height) = compute_viewport_size(cols, view_rows);
    let mut view_size = PhysicalSize::new(width, height);

    let rendering_context = Rc::new(
        SoftwareRenderingContext::new(view_size)
            .expect("Failed to create headless software rendering context"),
    );

    let frame_ready = Arc::new(AtomicBool::new(true));
    let servo = ServoBuilder::default().build();
    let mut tab_mgr = TabManager::new(
        &servo,
        rendering_context.clone(),
        &initial_url,
        view_size,
        Arc::clone(&frame_ready),
    );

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
    let mut mobile_ua = false;

    let mut url_buf = TextBuffer::from_str(&initial_url);
    let mut find_buf = TextBuffer::default();
    let mut upload_buf = TextBuffer::default();
    let mut active_dialog: Option<PendingDialog> = None;
    let mut modal_sel: usize = 0;
    let mut toast_msg = String::new();
    let mut last_cursor_px: (usize, usize) = (20, 20);
    let mut cursor_cell: (usize, usize) = (cols / 2, bar_rows + view_rows / 2);
    let media_preview_opened = Arc::new(AtomicBool::new(false));
    let pending_album_list: Arc<Mutex<Option<Vec<String>>>> = Arc::new(Mutex::new(None));
    let mut album_urls: Vec<String> = Vec::new();
    let mut album_idx: usize = 0;
    let mut cursor_visible_until: Option<Instant> = None;

    let input_focused = Arc::new(AtomicBool::new(false));
    let focus_changed = Arc::new(AtomicBool::new(false));
    let open_upload_req = Arc::new(AtomicBool::new(false));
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
    let mut pending_settled_resize: Option<Instant> = None;

    let mut last_sync = Instant::now() - Duration::from_secs(2);
    let mut last_bridge_poll = Instant::now();
    let mut last_render_flush = Instant::now() - Duration::from_secs(1);
    let mut last_periodic_paint = Instant::now();

    let mut rect = Rect::new(
        Point2D::new(0, 0),
        Size2D::new(width as i32, height as i32),
    );

    let mut frame_count: u32 = 0;
    let mut fps: u32 = 0;
    let mut fps_timer = Instant::now();
    let mut bar_dirty = true;

    while !QUIT.load(Ordering::SeqCst) {
        // 1. Dynamic resize (Termux virtual keyboard show/hide, screen rotation, PC terminal resize)
        let winch_hit = RESIZED.swap(false, Ordering::SeqCst);
        let (new_cols, new_rows) = terminal_size();
        if (winch_hit || new_cols != cols || new_rows != rows) && new_cols >= 4 && new_rows >= 2 {
            cols = new_cols;
            rows = new_rows;
            bar_rows = if rows > 4 { 1 } else { 0 };
            view_rows = rows.saturating_sub(bar_rows).max(1);
            let (nw, nh) = compute_viewport_size(cols, view_rows);
            width = nw;
            height = nh;
            view_size = PhysicalSize::new(width, height);
            rect = Rect::new(
                Point2D::new(0, 0),
                Size2D::new(width as i32, height as i32),
            );
            cursor_cell.0 = cursor_cell.0.min(cols.saturating_sub(1));
            cursor_cell.1 = cursor_cell.1.clamp(bar_rows, rows.saturating_sub(1));
            tab_mgr.resize_active(view_size);
            comp.resize(cols, rows);
            comp.invalidate_full_clear();
            last_rgba.clear();
            last_img_w = 0;
            last_img_h = 0;
            overlay.spans.clear();
            overlay.links.clear();
            comp.clear_viewport(bar_rows);
            need_redraw_cached = false;
            need_text_sync = overlay.enabled && (ui_mode != UiMode::MediaPreview && ui_mode != UiMode::ImageAlbum);
            pending_settled_resize = Some(Instant::now() + Duration::from_millis(200));
            bar_dirty = true;
            frame_ready.store(true, Ordering::SeqCst);
        }

        // Second-stage settled resize ONLY if Termux keyboard animation changed dimensions again
        if let Some(deadline) = pending_settled_resize {
            if Instant::now() >= deadline {
                pending_settled_resize = None;
                let (sc, sr) = terminal_size();
                if sc >= 4 && sr >= 2 && (sc != cols || sr != rows) {
                    cols = sc;
                    rows = sr;
                    bar_rows = if rows > 4 { 1 } else { 0 };
                    view_rows = rows.saturating_sub(bar_rows).max(1);
                    let (nw, nh) = compute_viewport_size(cols, view_rows);
                    width = nw;
                    height = nh;
                    view_size = PhysicalSize::new(width, height);
                    rect = Rect::new(
                        Point2D::new(0, 0),
                        Size2D::new(width as i32, height as i32),
                    );
                    tab_mgr.resize_active(view_size);
                    comp.resize(cols, rows);
                    comp.invalidate_full_clear();
                    comp.clear_viewport(bar_rows);
                    last_rgba.clear();
                    last_img_w = 0;
                    last_img_h = 0;
                    need_redraw_cached = false;
                    need_text_sync = overlay.enabled && (ui_mode != UiMode::MediaPreview && ui_mode != UiMode::ImageAlbum);
                    frame_ready.store(true, Ordering::SeqCst);
                    bar_dirty = true;
                } else {
                    // Dimensions settled: just request a clean paint + text sync without resetting surface
                    need_text_sync = overlay.enabled && (ui_mode != UiMode::MediaPreview && ui_mode != UiMode::ImageAlbum);
                    frame_ready.store(true, Ordering::SeqCst);
                }
            }
        }

        if media_preview_opened.swap(false, Ordering::SeqCst) {
            ui_mode = UiMode::MediaPreview;
            comp.invalidate_full_clear();
            toast_msg = "MEDIA FIT (Esc:Back)".to_string();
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
                    let js = build_album_show_js(&album_urls[0]);
                    tab_mgr.active_tab().webview.evaluate_javascript(js, |_| {});
                    comp.invalidate_full_clear();
                    frame_ready.store(true, Ordering::SeqCst);
                    bar_dirty = true;
                }
            }
        }

        // 2. Drain async results
        if open_upload_req.swap(false, Ordering::SeqCst) {
            ui_mode = UiMode::ModalUpload;
            upload_buf.clear();
            bar_dirty = true;
        }

        if let Ok(mut g) = pending_nav_url.lock() {
            if let Some(target_url) = g.take() {
                tab_mgr.navigate_active(&servo, &target_url, view_size, true);
                store.record_history(&target_url);
                last_rgba.clear();
                overlay.spans.clear();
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
                    if tab_mgr.sync_observed_url(cur_href) {
                        store.record_history(cur_href);
                        need_bridge_apply = true;
                        need_text_sync = overlay.enabled;
                        bar_dirty = true;
                    }
                } else if let Some(pop_url) = item.strip_prefix("POPUP|") {
                    tab_mgr.new_tab(&servo, pop_url, view_size);
                    store.record_history(pop_url);
                    last_rgba.clear();
                    overlay.spans.clear();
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

        // 3. Process ALL queued terminal input events
        while let Some(ev) = reader.poll_event() {
            match ev {
                TermEvent::ToggleLang => {
                    lang.toggle();
                    toast_msg = format!("LANG:{}", lang.label());
                    bar_dirty = true;
                }
                TermEvent::TabNew => {
                    tab_mgr.new_tab(&servo, "about:blank", view_size);
                    ui_mode = UiMode::UrlBar;
                    url_buf.clear();
                    last_rgba.clear();
                    overlay.spans.clear();
                    comp.invalidate_full_clear();
                    need_bridge_apply = true;
                    toast_msg = format!("TAB {}/{}", tab_mgr.active + 1, tab_mgr.len());
                    frame_ready.store(true, Ordering::SeqCst);
                    bar_dirty = true;
                }
                TermEvent::TabClose => {
                    if tab_mgr.close_active() {
                        tab_mgr.resize_active(view_size);
                        last_rgba.clear();
                        overlay.spans.clear();
                        comp.invalidate_full_clear();
                        need_text_sync = overlay.enabled;
                        frame_ready.store(true, Ordering::SeqCst);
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
                    tab_mgr.resize_active(view_size);
                    last_rgba.clear();
                    overlay.spans.clear();
                    comp.invalidate_full_clear();
                    need_text_sync = overlay.enabled;
                    frame_ready.store(true, Ordering::SeqCst);
                    bar_dirty = true;
                }
                TermEvent::TabPrev => {
                    tab_mgr.prev();
                    tab_mgr.resize_active(view_size);
                    last_rgba.clear();
                    overlay.spans.clear();
                    comp.invalidate_full_clear();
                    need_text_sync = overlay.enabled;
                    frame_ready.store(true, Ordering::SeqCst);
                    bar_dirty = true;
                }
                TermEvent::TabSelect(n) => {
                    tab_mgr.select_one_based(n);
                    tab_mgr.resize_active(view_size);
                    last_rgba.clear();
                    overlay.spans.clear();
                    comp.invalidate_full_clear();
                    need_text_sync = overlay.enabled;
                    frame_ready.store(true, Ordering::SeqCst);
                    bar_dirty = true;
                }
                TermEvent::TabSelectLast => {
                    tab_mgr.select_last();
                    tab_mgr.resize_active(view_size);
                    last_rgba.clear();
                    overlay.spans.clear();
                    comp.invalidate_full_clear();
                    need_text_sync = overlay.enabled;
                    frame_ready.store(true, Ordering::SeqCst);
                    bar_dirty = true;
                }
                TermEvent::TabDuplicate => {
                    let cur_url = tab_mgr.active_tab().url.clone();
                    tab_mgr.new_tab(&servo, &cur_url, view_size);
                    last_rgba.clear();
                    overlay.spans.clear();
                    comp.invalidate_full_clear();
                    need_bridge_apply = true;
                    need_text_sync = overlay.enabled;
                    frame_ready.store(true, Ordering::SeqCst);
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
                    tab_mgr.active_tab().webview.evaluate_javascript(build_album_collect_js(), move |res| {
                        if let Ok(JSValue::String(s)) = res {
                            let list: Vec<String> = s.lines().filter(|l| !l.trim().is_empty()).map(|l| l.to_string()).collect();
                            if let Ok(mut g) = slot.lock() {
                                *g = Some(list);
                            }
                        }
                    });
                }
                TermEvent::OpenHelpHtml => {
                    let help_url = store.ensure_help_html_url();
                    tab_mgr.new_tab(&servo, &help_url, view_size);
                    last_rgba.clear();
                    overlay.spans.clear();
                    comp.invalidate_full_clear();
                    need_bridge_apply = true;
                    need_text_sync = overlay.enabled;
                    frame_ready.store(true, Ordering::SeqCst);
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
                        frame_ready.store(true, Ordering::SeqCst);
                    }
                }
                TermEvent::NavBack => {
                    tab_mgr.go_back(&servo, view_size);
                    last_rgba.clear();
                    overlay.spans.clear();
                    comp.invalidate_full_clear();
                    need_bridge_apply = true;
                    need_text_sync = overlay.enabled;
                    toast_msg = "BACK".to_string();
                    frame_ready.store(true, Ordering::SeqCst);
                    bar_dirty = true;
                }
                TermEvent::NavForward => {
                    tab_mgr.go_forward(&servo, view_size);
                    last_rgba.clear();
                    overlay.spans.clear();
                    comp.invalidate_full_clear();
                    need_bridge_apply = true;
                    need_text_sync = overlay.enabled;
                    toast_msg = "FWD".to_string();
                    frame_ready.store(true, Ordering::SeqCst);
                    bar_dirty = true;
                }
                TermEvent::NavReload => {
                    tab_mgr.reload_active();
                    last_rgba.clear();
                    overlay.spans.clear();
                    comp.invalidate_full_clear();
                    need_bridge_apply = true;
                    need_text_sync = overlay.enabled;
                    toast_msg = "RELOAD".to_string();
                    frame_ready.store(true, Ordering::SeqCst);
                    bar_dirty = true;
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
                    toast_msg = format!("ZOOM {}%", z);
                    need_text_sync = overlay.enabled;
                    frame_ready.store(true, Ordering::SeqCst);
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
                    toast_msg = format!("ZOOM {}%", z);
                    need_text_sync = overlay.enabled;
                    frame_ready.store(true, Ordering::SeqCst);
                    bar_dirty = true;
                }
                TermEvent::ZoomReset => {
                    let tab = tab_mgr.active_tab_mut();
                    tab.zoom = 100;
                    tab.webview.evaluate_javascript(
                        "document.documentElement.style.zoom='100%';".to_string(),
                        |_| {},
                    );
                    toast_msg = "ZOOM 100%".to_string();
                    need_text_sync = overlay.enabled;
                    frame_ready.store(true, Ordering::SeqCst);
                    bar_dirty = true;
                }
                TermEvent::TogglePureBlack => {
                    toast_msg = "ORIG COLORS".to_string();
                    bar_dirty = true;
                }
                TermEvent::ToggleUserAgent => {
                    mobile_ua = !mobile_ua;
                    install_page_bridge(&tab_mgr.active_tab().webview, mobile_ua);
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
                            tab_mgr.active_tab().webview.evaluate_javascript(js, |_| {});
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
                    let js = build_media_lightbox_js(px, py);
                    let mp = Arc::clone(&media_preview_opened);
                    tab_mgr.active_tab().webview.evaluate_javascript(js, move |res| {
                        if let Ok(JSValue::String(ref s)) = res {
                            if s == "MEDIA" {
                                mp.store(true, Ordering::SeqCst);
                            }
                        }
                    });
                    frame_ready.store(true, Ordering::SeqCst);
                }
                TermEvent::Escape => {
                    let was_media = ui_mode == UiMode::MediaPreview || ui_mode == UiMode::ImageAlbum;
                    ui_mode = UiMode::Nav;
                    active_dialog = None;
                    if was_media {
                        let close_js = r#"(() => {
                            const box = document.getElementById('__tgb_media_lightbox');
                            if (window.__tgb_vid_restore && box) {
                                const v = box.querySelector('video');
                                const r = window.__tgb_vid_restore;
                                if (v && r.parent) {
                                    v.style.cssText = r.css || '';
                                    if (r.next && r.next.parentNode === r.parent) r.parent.insertBefore(v, r.next);
                                    else r.parent.appendChild(v);
                                }
                                window.__tgb_vid_restore = null;
                            }
                            if (box) box.remove();
                        })()"#.to_string();
                        tab_mgr.active_tab().webview.evaluate_javascript(close_js, |_| {});
                        toast_msg.clear();
                        comp.invalidate_full_clear();
                        need_text_sync = overlay.enabled;
                        frame_ready.store(true, Ordering::SeqCst);
                    } else {
                        tab_mgr.active_tab().webview.evaluate_javascript(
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
                    tab_mgr.active_tab().webview.evaluate_javascript(js, move |res| {
                        if let Ok(JSValue::String(ref s)) = res {
                            f_slot.store(s == "INPUT", Ordering::SeqCst);
                            f_chg.store(true, Ordering::SeqCst);
                        }
                    });
                    need_text_sync = overlay.enabled;
                    frame_ready.store(true, Ordering::SeqCst);
                }
                TermEvent::PageUp => {
                    let step = -((height as i32) * 85 / 100).max(120);
                    tab_mgr.active_tab().webview.evaluate_javascript(smart_scroll_js(step, 0), |_| {});
                    need_text_sync = overlay.enabled;
                    frame_ready.store(true, Ordering::SeqCst);
                }
                TermEvent::PageDown => {
                    let step = ((height as i32) * 85 / 100).max(120);
                    tab_mgr.active_tab().webview.evaluate_javascript(smart_scroll_js(step, 0), |_| {});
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
                        tab_mgr.active_tab().webview.evaluate_javascript(
                            "const e=document.activeElement; if(e && e.setSelectionRange) e.setSelectionRange(0,0);".to_string(),
                            |_| {},
                        );
                    }
                    _ => {
                        tab_mgr.active_tab().webview.evaluate_javascript(smart_scroll_edge_js(false), |_| {});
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
                        tab_mgr.active_tab().webview.evaluate_javascript(
                            "const e=document.activeElement; if(e && e.setSelectionRange && typeof e.value==='string') e.setSelectionRange(e.value.length,e.value.length);".to_string(),
                            |_| {},
                        );
                    }
                    _ => {
                        tab_mgr.active_tab().webview.evaluate_javascript(smart_scroll_edge_js(true), |_| {});
                        need_text_sync = overlay.enabled;
                        frame_ready.store(true, Ordering::SeqCst);
                    }
                },
                TermEvent::ArrowLeft => match ui_mode {
                    UiMode::ImageAlbum => {
                        if !album_urls.is_empty() {
                            album_idx = if album_idx == 0 { album_urls.len() - 1 } else { album_idx - 1 };
                            let js = build_album_show_js(&album_urls[album_idx]);
                            tab_mgr.active_tab().webview.evaluate_javascript(js, |_| {});
                            comp.invalidate_full_clear();
                            frame_ready.store(true, Ordering::SeqCst);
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
                        tab_mgr.active_tab().webview.evaluate_javascript(
                            "const e=document.activeElement; if(e && e.setSelectionRange){const p=Math.max(0,(e.selectionStart||0)-1); e.setSelectionRange(p,p);}".to_string(),
                            |_| {},
                        );
                    }
                    _ => {
                        tab_mgr.active_tab().webview.evaluate_javascript(smart_scroll_js(0, -40), |_| {});
                        need_text_sync = overlay.enabled;
                        frame_ready.store(true, Ordering::SeqCst);
                    }
                },
                TermEvent::ArrowRight => match ui_mode {
                    UiMode::ImageAlbum => {
                        if !album_urls.is_empty() {
                            album_idx = (album_idx + 1) % album_urls.len();
                            let js = build_album_show_js(&album_urls[album_idx]);
                            tab_mgr.active_tab().webview.evaluate_javascript(js, |_| {});
                            comp.invalidate_full_clear();
                            frame_ready.store(true, Ordering::SeqCst);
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
                        tab_mgr.active_tab().webview.evaluate_javascript(
                            "const e=document.activeElement; if(e && e.setSelectionRange && typeof e.value==='string'){const p=Math.min(e.value.length,(e.selectionStart||0)+1); e.setSelectionRange(p,p);}".to_string(),
                            |_| {},
                        );
                    }
                    _ => {
                        tab_mgr.active_tab().webview.evaluate_javascript(smart_scroll_js(0, 40), |_| {});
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
                        tab_mgr.active_tab().webview.evaluate_javascript(js, |_| {});
                        need_text_sync = overlay.enabled;
                        frame_ready.store(true, Ordering::SeqCst);
                    }
                    _ => {}
                },
                TermEvent::Scroll(dy) => {
                    tab_mgr.active_tab().webview.evaluate_javascript(smart_scroll_js(dy, 0), |_| {});
                    need_text_sync = overlay.enabled;
                    frame_ready.store(true, Ordering::SeqCst);
                }
                TermEvent::ArrowUp => match ui_mode {
                    UiMode::ModalHistory | UiMode::ModalBookmarks | UiMode::ModalDownloads => {
                        modal_sel = modal_sel.saturating_sub(1);
                        bar_dirty = true;
                    }
                    _ => {
                        tab_mgr.active_tab().webview.evaluate_javascript(smart_scroll_js(-48, 0), |_| {});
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
                        tab_mgr.active_tab().webview.evaluate_javascript(smart_scroll_js(48, 0), |_| {});
                        need_text_sync = overlay.enabled;
                        frame_ready.store(true, Ordering::SeqCst);
                    }
                },
                TermEvent::RightClick(col, row) => {
                    if row >= bar_rows {
                        cursor_cell = (col.min(cols.saturating_sub(1)), row.min(rows.saturating_sub(1)));
                        cursor_visible_until = Some(Instant::now() + Duration::from_millis(1500));
                        let (px, py) = cell_to_css_px(col, row, bar_rows, cols, view_rows, width, height);
                        last_cursor_px = (px, py);
                        let js = build_media_lightbox_js(px, py);
                        let mp = Arc::clone(&media_preview_opened);
                        tab_mgr.active_tab().webview.evaluate_javascript(js, move |res| {
                            if let Ok(JSValue::String(ref s)) = res {
                                if s == "MEDIA" {
                                    mp.store(true, Ordering::SeqCst);
                                }
                            }
                        });
                        need_redraw_cached = !last_rgba.is_empty();
                        frame_ready.store(true, Ordering::SeqCst);
                    }
                }
                TermEvent::Click(col, row) => {
                    if row == 0 && bar_rows > 0 {
                        ui_mode = UiMode::UrlBar;
                        url_buf.set(&tab_mgr.active_tab().url);
                        bar_dirty = true;
                    } else if row >= bar_rows {
                        cursor_cell = (col.min(cols.saturating_sub(1)), row.min(rows.saturating_sub(1)));
                        cursor_visible_until = Some(Instant::now() + Duration::from_millis(1500));
                        if overlay.enabled && (ui_mode != UiMode::MediaPreview && ui_mode != UiMode::ImageAlbum) {
                            if let Some(href) = overlay.link_at(col, row).map(|s| s.to_string()) {
                                tab_mgr.navigate_active(&servo, &href, view_size, true);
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
                        let (px, py) = cell_to_css_px(col, row, bar_rows, cols, view_rows, width, height);
                        last_cursor_px = (px, py);
                        need_redraw_cached = !last_rgba.is_empty();
                        let js = format!(
                            r#"(() => {{
                                function deepEl(x, y) {{
                                    let el = document.elementFromPoint(x, y);
                                    while (el && el.shadowRoot) {{
                                        const inner = el.shadowRoot.elementFromPoint(x, y);
                                        if (!inner || inner === el) break;
                                        el = inner;
                                    }}
                                    return el;
                                }}
                                const interactiveSel = 'a[href], button, [role="button"], input, textarea, select, label, [onclick], [aria-label*="close" i], [aria-label*="dismiss" i], [class*="close" i], [class*="dismiss" i], svg';
                                const probes = [[{0},{1}], [{0}-2,{1}], [{0}+2,{1}], [{0},{1}-3], [{0},{1}+3]];
                                let el = deepEl({0}, {1});
                                let best = el && el.closest ? el.closest(interactiveSel) : null;
                                if (!best) {{
                                    for (const [qx, qy] of probes) {{
                                        const cand = deepEl(qx, qy);
                                        if (cand && cand.closest) {{
                                            const hit = cand.closest(interactiveSel);
                                            if (hit) {{ el = cand; best = hit; break; }}
                                        }}
                                    }}
                                }}
                                const hitEl = best || el;
                                if (!hitEl) return 'NAV';

                                const protoA = hitEl.closest ? hitEl.closest('a[href^="mailto:"], a[href^="tel:"]') : null;
                                if (protoA) return 'PROTO:' + protoA.getAttribute('href');

                                const linkA = hitEl.closest ? hitEl.closest('a[href]') : null;
                                if (linkA && linkA.getAttribute('target') === '_blank' && linkA.href) {{
                                    return 'BLANK:' + linkA.href;
                                }}

                                const fileInp = hitEl.closest ? hitEl.closest('input[type="file"]') : null;
                                if (fileInp) {{ window.__tgb_file_input = fileInp; return 'UPLOAD'; }}

                                const opts = {{bubbles:true, cancelable:true, composed:true, view:window, clientX:{0}, clientY:{1}, button:0, buttons:1}};
                                try {{ hitEl.dispatchEvent(new PointerEvent('pointerdown', opts)); }} catch(_) {{}}
                                hitEl.dispatchEvent(new MouseEvent('mousedown', opts));

                                const inp = hitEl.closest ? hitEl.closest('input, textarea, [contenteditable="true"]') : null;
                                if (inp && !['checkbox','radio','submit','button','file'].includes((inp.type||'text').toLowerCase())) {{
                                    inp.focus();
                                    try {{ hitEl.dispatchEvent(new PointerEvent('pointerup', opts)); }} catch(_) {{}}
                                    hitEl.dispatchEvent(new MouseEvent('mouseup', opts));
                                    hitEl.dispatchEvent(new MouseEvent('click', opts));
                                    return 'INPUT';
                                }}

                                try {{ hitEl.dispatchEvent(new PointerEvent('pointerup', opts)); }} catch(_) {{}}
                                hitEl.dispatchEvent(new MouseEvent('mouseup', opts));
                                let notCanceled = true;
                                if (typeof hitEl.click === 'function') {{
                                    hitEl.click();
                                }} else {{
                                    notCanceled = hitEl.dispatchEvent(new MouseEvent('click', opts));
                                }}

                                if (linkA && notCanceled && linkA.href) {{
                                    const rawHref = (linkA.getAttribute('href') || '').trim();
                                    if (rawHref && !rawHref.startsWith('#') && !rawHref.toLowerCase().startsWith('javascript:')) {{
                                        return 'NAVURL:' + linkA.href;
                                    }}
                                }}
                                return 'NAV';
                            }})()"#,
                            px, py
                        );
                        let f_slot = Arc::clone(&input_focused);
                        let f_chg = Arc::clone(&focus_changed);
                        let u_req = Arc::clone(&open_upload_req);
                        let ev_slot = Arc::clone(&pending_bridge_events);
                        let nav_slot = Arc::clone(&pending_nav_url);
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
                                if let Some(nu) = s.strip_prefix("NAVURL:") {
                                    if let Ok(mut g) = nav_slot.lock() {
                                        *g = Some(nu.to_string());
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
                        need_text_sync = overlay.enabled;
                        frame_ready.store(true, Ordering::SeqCst);
                    }
                }
                TermEvent::Enter => match ui_mode {
                    UiMode::MediaPreview | UiMode::ImageAlbum => {}
                    UiMode::UrlBar => {
                        let target = normalize_url_input(&url_buf.as_string());
                        if target.starts_with("mailto:") || target.starts_with("tel:") {
                            toast_msg = format!("LINK: {}", target);
                        } else if !target.is_empty() {
                            tab_mgr.navigate_active(&servo, &target, view_size, true);
                            store.record_history(&target);
                            last_rgba.clear();
                            overlay.spans.clear();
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
                            tab_mgr.active_tab().webview.evaluate_javascript(js, |_| {});
                            frame_ready.store(true, Ordering::SeqCst);
                        }
                        ui_mode = UiMode::Nav;
                        bar_dirty = true;
                    }
                    UiMode::ModalHistory => {
                        if let Some(u) = store.history.get(modal_sel).cloned() {
                            tab_mgr.navigate_active(&servo, &u, view_size, true);
                            last_rgba.clear();
                            overlay.spans.clear();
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
                            tab_mgr.navigate_active(&servo, &u, view_size, true);
                            last_rgba.clear();
                            overlay.spans.clear();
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
                                tab_mgr.active_tab().webview.evaluate_javascript(js, |_| {});
                                toast_msg = format!("UPLOADED {} ({} B)", fname, bytes.len());
                                frame_ready.store(true, Ordering::SeqCst);
                            }
                            Err(e) => {
                                toast_msg = format!("UPLOAD ERR: {}", e);
                            }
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
                        tab_mgr.active_tab().webview.evaluate_javascript(js, |_| {});
                        need_text_sync = overlay.enabled;
                        frame_ready.store(true, Ordering::SeqCst);
                    }
                    UiMode::Nav => {
                        tab_mgr.active_tab().webview.evaluate_javascript(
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
                        tab_mgr.active_tab().webview.evaluate_javascript(js, |_| {});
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
                        tab_mgr.active_tab().webview.evaluate_javascript(js, |_| {});
                        need_text_sync = overlay.enabled;
                        frame_ready.store(true, Ordering::SeqCst);
                    }
                    UiMode::Nav => match raw_ch {
                        'j' => {
                            tab_mgr.active_tab().webview.evaluate_javascript(smart_scroll_js(48, 0), |_| {});
                            need_text_sync = overlay.enabled;
                            frame_ready.store(true, Ordering::SeqCst);
                        }
                        'k' => {
                            tab_mgr.active_tab().webview.evaluate_javascript(smart_scroll_js(-48, 0), |_| {});
                            need_text_sync = overlay.enabled;
                            frame_ready.store(true, Ordering::SeqCst);
                        }
                        ' ' => {
                            let step = ((height as i32) * 65 / 100).max(100);
                            tab_mgr.active_tab().webview.evaluate_javascript(smart_scroll_js(step, 0), |_| {});
                            need_text_sync = overlay.enabled;
                            frame_ready.store(true, Ordering::SeqCst);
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
                            let is_txt = overlay.toggle();
                            if !is_txt {
                                tab_mgr.active_tab().webview.evaluate_javascript(
                                    build_restore_pixel_text_js(),
                                    |_| {},
                                );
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

        // 4. Lightweight non-blocking bridge poll (every 600ms, guarded by in_flight)
        if last_bridge_poll.elapsed() >= Duration::from_millis(600)
            && !bridge_in_flight.swap(true, Ordering::SeqCst)
        {
            last_bridge_poll = Instant::now();
            let ev_slot = Arc::clone(&pending_bridge_events);
            let inflight = Arc::clone(&bridge_in_flight);
            tab_mgr.active_tab().webview.evaluate_javascript(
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

        if last_rgba.is_empty() && last_periodic_paint.elapsed() >= Duration::from_millis(160) {
            last_periodic_paint = Instant::now();
            frame_ready.store(true, Ordering::SeqCst);
        }

        let mut should_flush = false;

        // Throttled render & PTY flush (~22 FPS max) so Termux never freezes/stalls
        if frame_ready.load(Ordering::SeqCst)
            && last_render_flush.elapsed() >= Duration::from_millis(45)
        {
            frame_ready.store(false, Ordering::SeqCst);
            last_render_flush = Instant::now();

            if need_bridge_apply {
                install_page_bridge(&tab_mgr.active_tab().webview, mobile_ua);
                need_bridge_apply = false;
            }
            tab_mgr.active_tab().webview.paint();
            let img_opt = tab_mgr.ctx.read_to_image(rect.into());
            if img_opt.is_none() {
                // Surface is still painting at the new size; keep retrying paint without resetting ctx
                frame_ready.store(true, Ordering::SeqCst);
            }
            if let Some(img) = img_opt {
                last_img_w = img.width() as usize;
                last_img_h = img.height() as usize;
                last_rgba.clear();
                last_rgba.extend_from_slice(img.as_raw());
                comp.draw_rgba_octant(&last_rgba, last_img_w, last_img_h, bar_rows);
                if overlay.enabled && (ui_mode != UiMode::MediaPreview && ui_mode != UiMode::ImageAlbum) {
                    comp.overlay_text(&overlay.spans);
                }
                frame_count += 1;
                should_flush = true;
            }
            if overlay.enabled && last_sync.elapsed() >= Duration::from_millis(350) {
                need_text_sync = true;
            }
        } else if need_redraw_cached && !last_rgba.is_empty() {
            need_redraw_cached = false;
            comp.draw_rgba_octant(&last_rgba, last_img_w, last_img_h, bar_rows);
            if overlay.enabled && (ui_mode != UiMode::MediaPreview && ui_mode != UiMode::ImageAlbum) {
                comp.overlay_text(&overlay.spans);
            }
            should_flush = true;
        }

        if overlay.enabled && need_text_sync && last_sync.elapsed() >= Duration::from_millis(120) {
            request_text_sync(
                &tab_mgr.active_tab().webview,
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
                        if overlay.enabled && (ui_mode != UiMode::MediaPreview && ui_mode != UiMode::ImageAlbum) {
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
            let txt_tag = if overlay.enabled { "V20-TXT" } else { "V20-PIX" };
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
                UiMode::Input => format!(" INPUT [{tab_tag}|{lang_tag}|{txt_tag}|{ua_tag}|{wasm_tag}] {fps}fps | {cur_url}{extra}"),
                _ => format!(" TGB [{tab_tag}|{lang_tag}|{txt_tag}|{ua_tag}|{wasm_tag}] {fps}fps | {cur_url}{extra}"),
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
