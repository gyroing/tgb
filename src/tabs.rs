use std::rc::Rc;
use dpi::PhysicalSize;
use servo::{Servo, SoftwareRenderingContext, WebView, WebViewBuilder, WebViewDelegate};
use url::Url;

pub struct BrowserTab {
    pub webview: WebView,
    pub url: String,
    pub muted: bool,
    pub zoom: u16,
}

pub struct TabManager {
    pub tabs: Vec<BrowserTab>,
    pub active: usize,
}

impl TabManager {
    pub fn new(first: BrowserTab) -> Self {
        Self {
            tabs: vec![first],
            active: 0,
        }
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

    pub fn new_tab(
        &mut self,
        servo: &Servo,
        ctx: &Rc<SoftwareRenderingContext>,
        delegate: Rc<dyn WebViewDelegate>,
        raw_url: &str,
        size: PhysicalSize<u32>,
    ) {
        let parsed = Url::parse(raw_url).unwrap_or_else(|_| Url::parse("about:blank").unwrap());
        let wv = WebViewBuilder::new(servo, ctx.clone())
            .url(parsed)
            .delegate(delegate)
            .build();
        wv.resize(size);
        self.tabs.push(BrowserTab {
            webview: wv,
            url: raw_url.to_string(),
            muted: false,
            zoom: 100,
        });
        self.active = self.tabs.len() - 1;
    }

    pub fn close_active(&mut self) -> bool {
        if self.tabs.len() <= 1 {
            return false;
        }
        self.tabs.remove(self.active);
        if self.active >= self.tabs.len() {
            self.active = self.tabs.len() - 1;
        }
        true
    }

    pub fn next(&mut self) {
        if !self.tabs.is_empty() {
            self.active = (self.active + 1) % self.tabs.len();
        }
    }

    pub fn prev(&mut self) {
        if !self.tabs.is_empty() {
            self.active = if self.active == 0 {
                self.tabs.len() - 1
            } else {
                self.active - 1
            };
        }
    }

    pub fn select_one_based(&mut self, n: usize) {
        if n > 0 && n - 1 < self.tabs.len() {
            self.active = n - 1;
        }
    }

    pub fn select_last(&mut self) {
        if !self.tabs.is_empty() {
            self.active = self.tabs.len() - 1;
        }
    }
}
