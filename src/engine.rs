use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dpi::PhysicalSize;
use euclid::{Point2D, Rect, Size2D};
use servo::{
    JSValue, RenderingContext, Servo, SoftwareRenderingContext, WebView, WebViewBuilder,
    WebViewDelegate,
};
use url::Url;

/// True Character-Grid Proportional Viewport sent directly to Servo:
/// - Both width AND height scale proportionally from `(cols, view_rows)` so changing Termux font size
///   or hiding the virtual keyboard causes Servo to re-render natively at exact sharp resolution (ZERO artificial stretch!).
/// - Mobile mode (default): 1 col = 8 CSS px, 1 row = 16 CSS px (exact 1:2 Octant cell ratio).
///   Example: 50x45 -> 400x720 (mobile), 40x25 -> 320x400 (large font), 90x55 -> 720x880 (small font).
/// - Desktop mode: 1 col = 14 CSS px (min 980px), height preserves exact `(cols*2):(view_rows*4)` cell ratio.
/// - Zoom (`zoom_pct`): scales inversely (`* 100 / zoom`) so images & layout reflow cleanly.
pub fn viewport_for_term(
    cols: usize,
    view_rows: usize,
    mobile: bool,
    zoom_pct: u16,
) -> PhysicalSize<u32> {
    let z = (zoom_pct as u64).clamp(50, 250);
    let base_w: u64 = if mobile {
        ((cols as u64) * 8).clamp(320, 1280)
    } else {
        ((cols as u64) * 14).clamp(980, 1600)
    };
    let css_w = ((base_w * 100) / z).clamp(240, 1920);
    let sub_w = (cols as u64 * 2).max(1);
    let sub_h = (view_rows as u64 * 4).max(1);
    let css_h = ((css_w * sub_h) / sub_w).clamp(180, 2400);
    PhysicalSize::new(css_w as u32, css_h as u32)
}

pub fn cell_to_viewport_px(
    col: usize,
    row: usize,
    bar_rows: usize,
    cols: usize,
    view_rows: usize,
    vp: PhysicalSize<u32>,
) -> (usize, usize) {
    let vr = row.saturating_sub(bar_rows);
    let px = ((col as u64 * vp.width as u64 + vp.width as u64 / 2) / (cols as u64).max(1)) as usize;
    let py =
        ((vr as u64 * vp.height as u64 + vp.height as u64 / 2) / (view_rows as u64).max(1)) as usize;
    (
        px.min(vp.width.saturating_sub(1) as usize),
        py.min(vp.height.saturating_sub(1) as usize),
    )
}

/// Detects when Android SWGL leaves the bottom portion of a newly grown framebuffer unpainted after keyboard hide.
fn bottom_strip_is_dead(rgba: &[u8], w: usize, h: usize) -> bool {
    if w < 16 || h < 64 || rgba.len() < w * h * 4 {
        return false;
    }
    // Check bottom 18% of the frame: if every sampled pixel has alpha == 0 (unpainted) OR
    // is pure (0,0,0) while the upper half is NOT pure (0,0,0), the bottom was not rendered.
    let y_bot_start = (h * 82) / 100;
    let mut bot_all_zero_alpha = true;
    let mut bot_all_black = true;
    let step_x = (w / 16).max(1);
    let step_y = ((h - y_bot_start) / 6).max(1);

    let mut y = y_bot_start;
    while y < h {
        let mut x = 0;
        while x < w {
            let idx = (y * w + x) * 4;
            let (r, g, b, a) = (rgba[idx], rgba[idx + 1], rgba[idx + 2], rgba[idx + 3]);
            if a != 0 {
                bot_all_zero_alpha = false;
            }
            if r > 4 || g > 4 || b > 4 {
                bot_all_black = false;
            }
            x += step_x;
        }
        y += step_y;
    }

    if bot_all_zero_alpha {
        return true;
    }
    if !bot_all_black {
        return false;
    }

    // Bottom is all pure black; check if top 40% has bright/non-black content
    let y_top_end = (h * 40) / 100;
    let mut top_non_black = 0usize;
    let mut top_total = 0usize;
    let mut ty = 4;
    while ty < y_top_end {
        let mut tx = 0;
        while tx < w {
            let idx = (ty * w + tx) * 4;
            if rgba[idx] > 16 || rgba[idx + 1] > 16 || rgba[idx + 2] > 16 {
                top_non_black += 1;
            }
            top_total += 1;
            tx += step_x;
        }
        ty += (y_top_end / 6).max(1);
    }
    top_total > 0 && top_non_black * 4 >= top_total
}

pub struct TabDelegate {
    pub tab_id: u64,
    pub active_tab_id: Arc<AtomicU64>,
    pub frame_ready: Arc<AtomicBool>,
}

impl WebViewDelegate for TabDelegate {
    fn notify_new_frame_ready(&self, _webview: WebView) {
        if self.active_tab_id.load(Ordering::SeqCst) == self.tab_id {
            self.frame_ready.store(true, Ordering::SeqCst);
        }
    }
}

pub struct BrowserTab {
    pub id: u64,
    pub webview: WebView,
    pub url: String,
    pub size: PhysicalSize<u32>,
    pub muted: bool,
    pub zoom: u16,
    pub back_stack: Vec<String>,
    pub forward_stack: Vec<String>,
    pub nav_grace_until: Instant,
}

pub struct BrowserEngine {
    pub ctx: Rc<SoftwareRenderingContext>,
    pub ctx_size: PhysicalSize<u32>,
    pub tabs: Vec<BrowserTab>,
    pub active: usize,
    next_id: u64,
    pub active_tab_id: Arc<AtomicU64>,
    pub frame_ready: Arc<AtomicBool>,
    pub resize_started_at: Option<Instant>,
    pub pending_restore_scroll: Option<i32>,
    pub grew_height_pending: bool,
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
            tabs: Vec::new(),
            active: 0,
            next_id: 1,
            active_tab_id,
            frame_ready,
            resize_started_at: None,
            pending_restore_scroll: None,
            grew_height_pending: false,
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
    ) -> WebView {
        let parsed = Url::parse(raw_url).unwrap_or_else(|_| Url::parse("about:blank").unwrap());
        let delegate = Rc::new(TabDelegate {
            tab_id,
            active_tab_id: Arc::clone(&self.active_tab_id),
            frame_ready: Arc::clone(&self.frame_ready),
        });
        let wv = WebViewBuilder::new(servo, self.ctx.clone())
            .url(parsed)
            .delegate(delegate)
            .build();
        wv.resize(size);
        wv
    }

    pub fn new_tab(&mut self, servo: &Servo, raw_url: &str, size: PhysicalSize<u32>) {
        let id = self.next_id;
        self.next_id += 1;
        self.active_tab_id.store(id, Ordering::SeqCst);
        let webview = self.build_webview(servo, id, raw_url, size);
        self.tabs.push(BrowserTab {
            id,
            webview,
            url: raw_url.to_string(),
            size,
            muted: false,
            zoom: 100,
            back_stack: Vec::new(),
            forward_stack: Vec::new(),
            nav_grace_until: Instant::now() + Duration::from_millis(2000),
        });
        self.active = self.tabs.len() - 1;
        self.sync_active_id();
    }

    pub fn navigate_active(
        &mut self,
        servo: &Servo,
        new_url: &str,
        size: PhysicalSize<u32>,
        record_back: bool,
    ) {
        let old_url = self.tabs[self.active].url.clone();
        if record_back && !old_url.is_empty() && old_url != new_url && old_url != "about:blank" {
            self.tabs[self.active].back_stack.push(old_url.clone());
            self.tabs[self.active].forward_stack.clear();
        }

        let can_js_nav = (old_url.starts_with("http://") || old_url.starts_with("https://"))
            && (new_url.starts_with("http://") || new_url.starts_with("https://"));

        if can_js_nav {
            let esc = new_url.replace('\\', "\\\\").replace('\'', "\\'");
            let tab = &mut self.tabs[self.active];
            tab.url = new_url.to_string();
            tab.size = size;
            tab.nav_grace_until = Instant::now() + Duration::from_millis(2500);
            let js = if record_back {
                format!("window.location.assign('{}');", esc)
            } else {
                format!("window.location.replace('{}');", esc)
            };
            tab.webview.evaluate_javascript(js, |_| {});
        } else {
            let tab_id = self.tabs[self.active].id;
            let new_wv = self.build_webview(servo, tab_id, new_url, size);
            let tab = &mut self.tabs[self.active];
            tab.webview = new_wv;
            tab.url = new_url.to_string();
            tab.size = size;
            tab.nav_grace_until = Instant::now() + Duration::from_millis(2500);
        }
        self.sync_active_id();
    }

    pub fn sync_observed_url(&mut self, observed: &str) -> bool {
        if observed.is_empty() || observed == "about:blank" {
            return false;
        }
        let tab = &mut self.tabs[self.active];
        if Instant::now() < tab.nav_grace_until {
            return false;
        }
        if tab.url != observed {
            if !tab.url.is_empty() && tab.url != "about:blank" {
                if tab.back_stack.last().map(|s| s.as_str()) != Some(tab.url.as_str()) {
                    tab.back_stack.push(tab.url.clone());
                }
            }
            tab.url = observed.to_string();
            return true;
        }
        false
    }

    pub fn go_back(&mut self, servo: &Servo, size: PhysicalSize<u32>) -> bool {
        if let Some(target) = self.tabs[self.active].back_stack.pop() {
            let cur = self.tabs[self.active].url.clone();
            if !cur.is_empty() && cur != "about:blank" {
                self.tabs[self.active].forward_stack.push(cur);
            }
            self.navigate_active(servo, &target, size, false);
            true
        } else {
            let tab = &mut self.tabs[self.active];
            tab.nav_grace_until = Instant::now() + Duration::from_millis(1500);
            tab.webview
                .evaluate_javascript("window.history.back();".to_string(), |_| {});
            false
        }
    }

    pub fn go_forward(&mut self, servo: &Servo, size: PhysicalSize<u32>) -> bool {
        if let Some(target) = self.tabs[self.active].forward_stack.pop() {
            let cur = self.tabs[self.active].url.clone();
            if !cur.is_empty() && cur != "about:blank" {
                self.tabs[self.active].back_stack.push(cur);
            }
            self.navigate_active(servo, &target, size, false);
            true
        } else {
            let tab = &mut self.tabs[self.active];
            tab.nav_grace_until = Instant::now() + Duration::from_millis(1500);
            tab.webview
                .evaluate_javascript("window.history.forward();".to_string(), |_| {});
            false
        }
    }

    pub fn reload_active(&mut self) {
        let tab = &mut self.tabs[self.active];
        tab.nav_grace_until = Instant::now() + Duration::from_millis(2000);
        tab.webview
            .evaluate_javascript("window.location.reload();".to_string(), |_| {});
    }

    /// Tier-1 Dynamic Resize: resizes SoftwareRenderingContext and active WebView immediately.
    /// Marks `grew_height_pending` when viewport height increased (e.g. Termux keyboard hidden).
    pub fn request_resize(&mut self, size: PhysicalSize<u32>) {
        let grew_h = size.height > self.ctx_size.height + 24;
        self.ctx.resize(size);
        self.ctx_size = size;
        let tab = &mut self.tabs[self.active];
        tab.webview.resize(size);
        tab.size = size;
        tab.webview.evaluate_javascript(
            "window.dispatchEvent(new Event('resize')); if(document.body) void document.body.offsetHeight;".to_string(),
            |_| {},
        );
        self.resize_started_at = Some(Instant::now());
        if grew_h {
            self.grew_height_pending = true;
        }
        self.frame_ready.store(true, Ordering::SeqCst);
    }

    /// Tier-2 Self-Healing Resize Supervisor:
    /// When Termux hides the virtual keyboard and height grows, Android SWGL often keeps clipping
    /// the bottom half unpainted. If no healthy full-height frame arrives within 300ms, rebuilds
    /// SoftwareRenderingContext + active WebView at exact full dimensions and restores scrollY!
    pub fn heal_resize_if_stalled(
        &mut self,
        servo: &Servo,
        size: PhysicalSize<u32>,
        saved_scroll_y: i32,
    ) -> bool {
        let Some(started) = self.resize_started_at else {
            return false;
        };
        if started.elapsed() < Duration::from_millis(300) {
            return false;
        }
        self.resize_started_at = None;
        self.grew_height_pending = false;
        if let Ok(fresh_ctx) = SoftwareRenderingContext::new(size) {
            self.ctx = Rc::new(fresh_ctx);
            self.ctx_size = size;
            let active_idx = self.active;
            let tab_id = self.tabs[active_idx].id;
            let cur_url = self.tabs[active_idx].url.clone();
            let new_wv = self.build_webview(servo, tab_id, &cur_url, size);
            self.tabs[active_idx].webview = new_wv;
            self.tabs[active_idx].size = size;
            self.tabs[active_idx].nav_grace_until = Instant::now() + Duration::from_millis(2000);
            self.pending_restore_scroll = if saved_scroll_y > 0 {
                Some(saved_scroll_y)
            } else {
                None
            };
            self.sync_active_id();
            self.frame_ready.store(true, Ordering::SeqCst);
            return true;
        }
        false
    }

    /// Returns `(rgba, width, height, healthy)`.
    /// `healthy` is ONLY true when dimensions match AND (if height grew) the bottom strip is actually painted!
    pub fn read_frame(&mut self, size: PhysicalSize<u32>) -> Option<(Vec<u8>, usize, usize, bool)> {
        self.active_tab().webview.paint();
        let rect = Rect::new(
            Point2D::new(0, 0),
            Size2D::new(size.width as i32, size.height as i32),
        );
        if let Some(img) = self.ctx.read_to_image(rect.into()) {
            let iw = img.width() as usize;
            let ih = img.height() as usize;
            let raw = img.as_raw().to_vec();
            let size_ok = iw == size.width as usize && ih == size.height as usize;
            let bottom_dead = self.grew_height_pending && bottom_strip_is_dead(&raw, iw, ih);
            let healthy = size_ok && !bottom_dead;
            if healthy {
                self.resize_started_at = None;
                self.grew_height_pending = false;
                if let Some(sy) = self.pending_restore_scroll.take() {
                    self.active_tab().webview.evaluate_javascript(
                        format!("window.scrollTo(0, {});", sy),
                        |_| {},
                    );
                }
            }
            return Some((raw, iw, ih, healthy));
        }
        None
    }

    pub fn query_scroll_y(&self, out_slot: &Arc<std::sync::atomic::AtomicI32>) {
        let slot = Arc::clone(out_slot);
        self.active_tab().webview.evaluate_javascript(
            "String(Math.round(window.scrollY || document.documentElement.scrollTop || 0))".to_string(),
            move |res| {
                if let Ok(JSValue::String(s)) = res {
                    if let Ok(v) = s.trim().parse::<i32>() {
                        slot.store(v, Ordering::SeqCst);
                    }
                }
            },
        );
    }

    pub fn close_active(&mut self) -> bool {
        if self.tabs.len() <= 1 {
            return false;
        }
        self.tabs.remove(self.active);
        if self.active >= self.tabs.len() {
            self.active = self.tabs.len() - 1;
        }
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
