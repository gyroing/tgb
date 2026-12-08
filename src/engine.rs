use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use crate::a11y_text::A11yStore;
use std::time::{Duration, Instant};

use dpi::PhysicalSize;
use euclid::{Point2D, Rect, Size2D};
use servo::{
    DevicePoint, InputEvent, Key, KeyState, KeyboardEvent, Modifiers, MouseButton,
    MouseButtonAction, MouseButtonEvent, MouseMoveEvent, NamedKey, RenderingContext, Servo,
    SoftwareRenderingContext, WebView, WebViewBuilder, WebViewDelegate, WheelDelta, WheelEvent,
    WheelMode,
};
use url::Url;

/// Exact 1:1 subpixel viewport for razor-sharp Octant rendering:
/// - MOB mode: tracks terminal subpixel width 1:1 from 320px..760px (below 768px desktop breakpoint).
/// - DSK mode: tracks terminal subpixel width 1:1 from 1024px..1920px.
pub fn viewport_for_term(cols: usize, view_rows: usize, mobile: bool) -> PhysicalSize<u32> {
    let sub_w = (cols as u64 * 2).max(1);
    let sub_h = (view_rows as u64 * 4).max(1);
    let css_w: u64 = if mobile {
        sub_w.clamp(320, 760)
    } else {
        sub_w.clamp(1024, 1920)
    };
    let css_h = if css_w == sub_w {
        sub_h.clamp(180, 2400)
    } else {
        ((css_w * sub_h) / sub_w).clamp(180, 2400)
    };
    PhysicalSize::new(css_w as u32, css_h as u32)
}

pub fn cell_to_viewport_px(
    col: usize,
    row: usize,
    bar_rows: usize,
    cols: usize,
    view_rows: usize,
    vp: PhysicalSize<u32>,
) -> (f32, f32) {
    let vr = row.saturating_sub(bar_rows);
    let px = ((col as f64 + 0.5) * vp.width as f64) / (cols as f64).max(1.0);
    let py = ((vr as f64 + 0.5) * vp.height as f64) / (view_rows as f64).max(1.0);
    (
        (px as f32).clamp(0.0, vp.width.saturating_sub(1) as f32),
        (py as f32).clamp(0.0, vp.height.saturating_sub(1) as f32),
    )
}

/// Fast sampled 64-bit FNV-1a hash of RGBA frame to skip redundant Octant + PTY work on static frames.
pub fn fast_frame_hash(rgba: &[u8], w: usize, h: usize) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    hash ^= (w as u64) << 16 ^ (h as u64);
    hash = hash.wrapping_mul(0x100000001b3);
    let len = rgba.len();
    if len < 4 {
        return hash;
    }
    let step = ((len / 4) / 1024).max(1) * 4;
    let mut i = 0;
    while i + 3 < len {
        let px = u32::from_ne_bytes([rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]) as u64;
        hash ^= px;
        hash = hash.wrapping_mul(0x100000001b3);
        i += step;
    }
    hash
}

pub struct TabDelegate {
    pub tab_id: u64,
    pub active_tab_id: Arc<AtomicU64>,
    pub frame_ready: Arc<AtomicBool>,
    pub animating: Arc<AtomicBool>,
    pub a11y: Arc<Mutex<A11yStore>>,
}

impl WebViewDelegate for TabDelegate {
    fn notify_new_frame_ready(&self, _webview: WebView) {
        if self.active_tab_id.load(Ordering::SeqCst) == self.tab_id {
            self.frame_ready.store(true, Ordering::SeqCst);
        }
    }

    fn notify_animating_changed(&self, _webview: WebView, animating: bool) {
        if self.active_tab_id.load(Ordering::SeqCst) == self.tab_id {
            self.animating.store(animating, Ordering::SeqCst);
        }
    }

    fn notify_accessibility_tree_update(
        &self,
        _webview: WebView,
        tree_update: servo::accesskit::TreeUpdate,
    ) {
        if self.active_tab_id.load(Ordering::SeqCst) == self.tab_id {
            if let Ok(mut store) = self.a11y.lock() {
                store.apply_update(tree_update);
            }
            self.frame_ready.store(true, Ordering::SeqCst);
        }
    }
}

pub struct BrowserTab {
    pub id: u64,
    pub ctx_gen: u64,
    pub webview: WebView,
    pub url: String,
    pub title: String,
    pub size: PhysicalSize<u32>,
    pub zoom: u16,
    pub nav_grace_until: Instant,
}

pub struct BrowserEngine {
    pub ctx: Rc<SoftwareRenderingContext>,
    pub ctx_size: PhysicalSize<u32>,
    pub ctx_gen: u64,
    pub tabs: Vec<BrowserTab>,
    pub active: usize,
    next_id: u64,
    pub active_tab_id: Arc<AtomicU64>,
    pub frame_ready: Arc<AtomicBool>,
    pub animating: Arc<AtomicBool>,
    pub a11y: Arc<Mutex<A11yStore>>,
    pub a11y_enabled: bool,
}

impl BrowserEngine {
    pub fn new(
        servo: &Servo,
        initial_url: &str,
        size: PhysicalSize<u32>,
        frame_ready: Arc<AtomicBool>,
    ) -> Self {
        let ctx = Rc::new(
            SoftwareRenderingContext::new(size)
                .expect("Failed to create headless software rendering context"),
        );
        let active_tab_id = Arc::new(AtomicU64::new(1));
        let mut eng = Self {
            ctx,
            ctx_size: size,
            ctx_gen: 1,
            tabs: Vec::new(),
            active: 0,
            next_id: 1,
            active_tab_id,
            frame_ready,
            animating: Arc::new(AtomicBool::new(false)),
            a11y: Arc::new(Mutex::new(A11yStore::default())),
            a11y_enabled: false,
        };
        eng.new_tab(servo, initial_url, size);
        eng
    }

    pub fn len(&self) -> usize {
        self.tabs.len()
    }

    pub fn active_tab(&self) -> &BrowserTab {
        &self.tabs[self.active]
    }

    pub fn active_tab_mut(&mut self) -> &mut BrowserTab {
        &mut self.tabs[self.active]
    }

    fn sync_active_id(&self) {
        if let Some(t) = self.tabs.get(self.active) {
            self.active_tab_id.store(t.id, Ordering::SeqCst);
        }
    }

    fn build_webview(
        &self,
        servo: &Servo,
        tab_id: u64,
        raw_url: &str,
        size: PhysicalSize<u32>,
        zoom: u16,
    ) -> WebView {
        let parsed = Url::parse(raw_url).unwrap_or_else(|_| Url::parse("about:blank").unwrap());
        let delegate = Rc::new(TabDelegate {
            tab_id,
            active_tab_id: Arc::clone(&self.active_tab_id),
            frame_ready: Arc::clone(&self.frame_ready),
            animating: Arc::clone(&self.animating),
            a11y: Arc::clone(&self.a11y),
        });
        let wv = WebViewBuilder::new(servo, self.ctx.clone())
            .url(parsed)
            .delegate(delegate)
            .build();
        wv.resize(size);
        wv.set_focused(true);
        if self.a11y_enabled {
            wv.set_accessibility_active(true);
        }
        if zoom != 100 {
            wv.set_page_zoom(zoom as f32 / 100.0);
        }
        wv
    }

    pub fn new_tab(&mut self, servo: &Servo, raw_url: &str, size: PhysicalSize<u32>) {
        let id = self.next_id;
        self.next_id += 1;
        self.active_tab_id.store(id, Ordering::SeqCst);
        let webview = self.build_webview(servo, id, raw_url, size, 100);
        self.tabs.push(BrowserTab {
            id,
            ctx_gen: self.ctx_gen,
            webview,
            url: raw_url.to_string(),
            title: String::new(),
            size,
            zoom: 100,
            nav_grace_until: Instant::now() + Duration::from_millis(1200),
        });
        self.active = self.tabs.len() - 1;
        self.sync_active_id();
    }

    /// Rebuilds the SoftwareRenderingContext AND active WebView at exact `size` so WebRender's
    /// internal GL viewport ALWAYS matches `size` 100% edge-to-edge on resize / MOB-DSK switch.
    pub fn rebuild_surface_for_size(&mut self, servo: &Servo, size: PhysicalSize<u32>) {
        self.sync_native_metadata();
        if let Ok(fresh_ctx) = SoftwareRenderingContext::new(size) {
            self.ctx = Rc::new(fresh_ctx);
            self.ctx_size = size;
            self.ctx_gen += 1;
        } else {
            self.ctx.resize(size);
            self.ctx_size = size;
        }

        let active_idx = self.active;
        let tab_id = self.tabs[active_idx].id;
        let cur_url = self.tabs[active_idx].url.clone();
        let cur_zoom = self.tabs[active_idx].zoom;
        let new_wv = self.build_webview(servo, tab_id, &cur_url, size, cur_zoom);
        let tab = &mut self.tabs[active_idx];
        tab.webview = new_wv;
        tab.ctx_gen = self.ctx_gen;
        tab.size = size;
        tab.nav_grace_until = Instant::now() + Duration::from_millis(1500);
        self.sync_active_id();
        self.frame_ready.store(true, Ordering::SeqCst);
    }

    pub fn ensure_active_matches_size(&mut self, servo: &Servo, size: PhysicalSize<u32>) {
        if self.ctx_size != size {
            self.rebuild_surface_for_size(servo, size);
            return;
        }
        let need_rebind = {
            let tab = &self.tabs[self.active];
            tab.ctx_gen != self.ctx_gen || tab.size != size
        };
        if need_rebind {
            let active_idx = self.active;
            let tab_id = self.tabs[active_idx].id;
            let cur_url = self.tabs[active_idx].url.clone();
            let cur_zoom = self.tabs[active_idx].zoom;
            let new_wv = self.build_webview(servo, tab_id, &cur_url, size, cur_zoom);
            let tab = &mut self.tabs[active_idx];
            tab.webview = new_wv;
            tab.ctx_gen = self.ctx_gen;
            tab.size = size;
            tab.nav_grace_until = Instant::now() + Duration::from_millis(1200);
        } else {
            self.tabs[self.active].webview.set_focused(true);
        }
        self.sync_active_id();
        self.frame_ready.store(true, Ordering::SeqCst);
    }

    /// Native Servo navigation via `WebView::load(url)` — ZERO JS!
    pub fn navigate_active(&mut self, new_url: &str) {
        let Ok(parsed) = Url::parse(new_url) else {
            return;
        };
        let tab = &mut self.tabs[self.active];
        tab.url = parsed.to_string();
        tab.nav_grace_until = Instant::now() + Duration::from_millis(1200);
        tab.webview.load(parsed);
        tab.webview.set_focused(true);
        self.frame_ready.store(true, Ordering::SeqCst);
    }

    /// Native Servo history back/forward/reload — ZERO JS!
    pub fn go_back(&mut self) -> bool {
        let tab = &mut self.tabs[self.active];
        if tab.webview.can_go_back() {
            tab.nav_grace_until = Instant::now() + Duration::from_millis(1000);
            tab.webview.go_back(1);
            self.frame_ready.store(true, Ordering::SeqCst);
            true
        } else {
            false
        }
    }

    pub fn go_forward(&mut self) -> bool {
        let tab = &mut self.tabs[self.active];
        if tab.webview.can_go_forward() {
            tab.nav_grace_until = Instant::now() + Duration::from_millis(1000);
            tab.webview.go_forward(1);
            self.frame_ready.store(true, Ordering::SeqCst);
            true
        } else {
            false
        }
    }

    pub fn reload_active(&mut self) {
        let tab = &mut self.tabs[self.active];
        tab.nav_grace_until = Instant::now() + Duration::from_millis(1000);
        tab.webview.reload();
        self.frame_ready.store(true, Ordering::SeqCst);
    }

    /// Native Servo page zoom — instant reflow with ZERO reload and ZERO JS!
    pub fn set_zoom(&mut self, zoom_pct: u16) -> u16 {
        let z = zoom_pct.clamp(50, 250);
        let tab = &mut self.tabs[self.active];
        tab.zoom = z;
        tab.webview.set_page_zoom(z as f32 / 100.0);
        self.frame_ready.store(true, Ordering::SeqCst);
        z
    }

    /// Reads current URL & title directly from Servo's native `WebView::url()` / `page_title()` — ZERO JS!
    pub fn sync_native_metadata(&mut self) -> Option<String> {
        let tab = &mut self.tabs[self.active];
        if let Some(t) = tab.webview.page_title() {
            tab.title = t;
        }
        if Instant::now() < tab.nav_grace_until {
            return None;
        }
        if let Some(u) = tab.webview.url() {
            let s = u.to_string();
            if !s.is_empty() && s != "about:blank" && s != tab.url {
                tab.url = s.clone();
                return Some(s);
            }
        }
        None
    }

    /// Detects natively whether Servo's hit-tested cursor is a text I-beam (`Cursor::Text` / `IBeam`).
    pub fn set_accessibility_active(&mut self, active: bool) {
        self.a11y_enabled = active;
        if !active {
            if let Ok(mut s) = self.a11y.lock() {
                s.clear();
            }
        }
        self.active_tab().webview.set_accessibility_active(active);
        self.frame_ready.store(true, Ordering::SeqCst);
    }

    pub fn cursor_is_text(&self) -> bool {
        let dbg = format!("{:?}", self.active_tab().webview.cursor()).to_ascii_lowercase();
        dbg.contains("text") || dbg.contains("ibeam")
    }

    /// Native Servo hit-tested mouse click (resolves z-index, Shadow DOM, nested elements & cross-origin iframes!).
    pub fn send_mouse_click(&self, px: f32, py: f32, button: MouseButton) {
        let wv = &self.active_tab().webview;
        let pt = DevicePoint::new(px, py).into();
        wv.set_focused(true);
        wv.notify_input_event(InputEvent::MouseMove(MouseMoveEvent::new(pt)));
        wv.notify_input_event(InputEvent::MouseButton(MouseButtonEvent::new(
            MouseButtonAction::Down,
            button,
            pt,
        )));
        wv.notify_input_event(InputEvent::MouseButton(MouseButtonEvent::new(
            MouseButtonAction::Up,
            button,
            pt,
        )));
        self.frame_ready.store(true, Ordering::SeqCst);
    }

    /// Native Servo wheel scroll at `(px, py)` (scrolls main page OR scrollable modals/iframes under pointer!).
    /// Positive `dy` scrolls DOWN the page (mapped to negative Servo `WheelDelta.y`).
    pub fn send_wheel_scroll(&self, px: f32, py: f32, dx: f64, dy: f64) {
        let wv = &self.active_tab().webview;
        let pt = DevicePoint::new(px, py).into();
        let delta = WheelDelta {
            x: -dx,
            y: -dy,
            z: 0.0,
            mode: WheelMode::DeltaPixel,
        };
        wv.notify_input_event(InputEvent::Wheel(WheelEvent::new(
            delta,
            pt,
            Modifiers::empty(),
        )));
        self.frame_ready.store(true, Ordering::SeqCst);
    }

    /// Native Servo keyboard press+release with optional modifiers (handles text input, caret, Enter, Tab, etc.).
    pub fn send_key(&self, key: Key, modifiers: Modifiers) {
        let wv = &self.active_tab().webview;
        wv.set_focused(true);
        let mut down = KeyboardEvent::from_state_and_key(KeyState::Down, key.clone());
        down.event.modifiers = modifiers;
        let mut up = KeyboardEvent::from_state_and_key(KeyState::Up, key);
        up.event.modifiers = modifiers;
        wv.notify_input_event(InputEvent::Keyboard(down));
        wv.notify_input_event(InputEvent::Keyboard(up));
        self.frame_ready.store(true, Ordering::SeqCst);
    }

    pub fn send_named_key(&self, named: NamedKey, modifiers: Modifiers) {
        self.send_key(Key::Named(named), modifiers);
    }

    pub fn send_char(&self, ch: char, modifiers: Modifiers) {
        self.send_key(Key::Character(ch.to_string()), modifiers);
    }

    pub fn send_text_string(&self, text: &str) {
        for ch in text.chars() {
            if !ch.is_control() {
                self.send_char(ch, Modifiers::empty());
            }
        }
    }

    pub fn read_frame(&mut self, size: PhysicalSize<u32>) -> Option<(Vec<u8>, usize, usize)> {
        self.active_tab().webview.paint();
        let rect = Rect::new(
            Point2D::new(0, 0),
            Size2D::new(size.width as i32, size.height as i32),
        );
        if let Some(img) = self.ctx.read_to_image(rect.into()) {
            let iw = img.width() as usize;
            let ih = img.height() as usize;
            return Some((img.as_raw().to_vec(), iw, ih));
        }
        None
    }

    pub fn close_active(&mut self) -> bool {
        if self.tabs.len() <= 1 {
            return false;
        }
        self.tabs.remove(self.active);
        if self.active >= self.tabs.len() {
            self.active = self.tabs.len() - 1;
        }
        self.tabs[self.active].webview.set_focused(true);
        self.sync_active_id();
        true
    }

    pub fn next(&mut self) {
        if !self.tabs.is_empty() {
            self.active = (self.active + 1) % self.tabs.len();
            self.sync_active_id();
        }
    }

    pub fn prev(&mut self) {
        if !self.tabs.is_empty() {
            self.active = if self.active == 0 {
                self.tabs.len() - 1
            } else {
                self.active - 1
            };
            self.sync_active_id();
        }
    }

    pub fn select_one_based(&mut self, n: usize) {
        if n > 0 && n - 1 < self.tabs.len() {
            self.active = n - 1;
            self.sync_active_id();
        }
    }

    pub fn select_last(&mut self) {
        if !self.tabs.is_empty() {
            self.active = self.tabs.len() - 1;
            self.sync_active_id();
        }
    }
}
