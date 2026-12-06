use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use dpi::PhysicalSize;
use servo::{
    RenderingContext, Servo, SoftwareRenderingContext, WebView, WebViewBuilder, WebViewDelegate,
};
use url::Url;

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

pub struct TabManager {
    pub ctx: Rc<SoftwareRenderingContext>,
    pub tabs: Vec<BrowserTab>,
    pub active: usize,
    next_id: u64,
    pub active_tab_id: Arc<AtomicU64>,
    pub frame_ready: Arc<AtomicBool>,
}

impl TabManager {
    pub fn new(
        servo: &Servo,
        ctx: Rc<SoftwareRenderingContext>,
        initial_url: &str,
        size: PhysicalSize<u32>,
        frame_ready: Arc<AtomicBool>,
    ) -> Self {
        let active_tab_id = Arc::new(AtomicU64::new(1));
        let mut mgr = Self {
            ctx,
            tabs: Vec::new(),
            active: 0,
            next_id: 1,
            active_tab_id,
            frame_ready,
        };
        mgr.new_tab(servo, initial_url, size);
        mgr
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

    /// Navigate IN-PLACE on the active tab's existing WebView (zero stacked/duplicate pages).
    pub fn navigate_active(
        &mut self,
        _servo: &Servo,
        new_url: &str,
        size: PhysicalSize<u32>,
        record_back: bool,
    ) {
        let old_url = self.tabs[self.active].url.clone();
        if record_back && !old_url.is_empty() && old_url != new_url && old_url != "about:blank" {
            self.tabs[self.active].back_stack.push(old_url);
            self.tabs[self.active].forward_stack.clear();
        }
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
        self.sync_active_id();
    }

    /// Syncs observed URL from page ONLY after navigation grace period expires,
    /// preventing stale pre-navigation URLs from corrupting Back/Forward stacks.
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

    pub fn resize_active(&mut self, size: PhysicalSize<u32>) {
        self.ctx.resize(size);
        let tab = &mut self.tabs[self.active];
        tab.webview.resize(size);
        tab.size = size;
        tab.webview.paint();
        tab.webview.evaluate_javascript(
            "window.dispatchEvent(new Event('resize'));".to_string(),
            |_| {},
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
