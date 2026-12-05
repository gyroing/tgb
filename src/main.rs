mod compositor;
mod input;
mod render;
mod text_overlay;

use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use dpi::PhysicalSize;
use euclid::{Point2D, Rect, Size2D};
use servo::{
    RenderingContext, ServoBuilder, SoftwareRenderingContext, WebView, WebViewBuilder,
    WebViewDelegate,
};
use url::Url;

use compositor::HybridCompositor;
use input::{poll_event, terminal_size, TermEvent, TermGuard};
use text_overlay::TextOverlay;

static FRAME_READY: AtomicBool = AtomicBool::new(false);
static QUIT: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    QUIT.store(true, Ordering::SeqCst);
}

struct TgbDelegate;
impl WebViewDelegate for TgbDelegate {
    fn notify_new_frame_ready(&self, webview: WebView) {
        webview.paint();
        FRAME_READY.store(true, Ordering::SeqCst);
    }
}

/// Disables Android Scudo Heap Tagging (TBI / 0xB4 pointer tag) before Servo/mozjs initializes.
#[cfg(target_os = "android")]
fn disable_android_heap_tagging() {
    extern "C" {
        fn mallopt(param: libc::c_int, value: libc::c_int) -> libc::c_int;
    }
    unsafe {
        mallopt(-204, 0);
    }
}

fn main() {
    #[cfg(target_os = "android")]
    disable_android_heap_tagging();

    unsafe {
        libc::signal(libc::SIGINT, on_signal as usize);
        libc::signal(libc::SIGTERM, on_signal as usize);
    }

    let target_url = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "https://example.com".to_string());
    let url = Url::parse(&target_url).expect("Invalid URL");

    let (cols, rows) = terminal_size();
    let bar_rows = if rows > 4 { 1 } else { 0 };
    let view_rows = rows.saturating_sub(bar_rows).max(1);
    let width = (cols * 2) as u32;
    let height = (view_rows * 4) as u32;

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

    let rect = Rect::new(
        Point2D::new(0, 0),
        Size2D::new(width as i32, height as i32),
    );

    let mut frame_count: u32 = 0;
    let mut fps: u32 = 0;
    let mut fps_timer = Instant::now();
    let mut bar_dirty = true;

    while !QUIT.load(Ordering::SeqCst) {
        while let Some(ev) = poll_event() {
            match ev {
                TermEvent::Quit => QUIT.store(true, Ordering::SeqCst),
                TermEvent::ToggleTextOverlay => {
                    overlay.toggle();
                    comp.invalidate();
                    FRAME_READY.store(true, Ordering::SeqCst);
                    bar_dirty = true;
                }
                TermEvent::ForceRedraw => {
                    comp.invalidate();
                    FRAME_READY.store(true, Ordering::SeqCst);
                    bar_dirty = true;
                }
                TermEvent::Scroll(_) | TermEvent::Click(_, _) => {
                    // Ready to forward into Servo input APIs once target revision signatures are locked.
                }
            }
        }

        servo.spin_event_loop();

        let has_frame = FRAME_READY.swap(false, Ordering::SeqCst);
        if has_frame {
            webview.paint();
            if let Some(img) = rendering_context.read_to_image(rect.into()) {
                comp.draw_rgba_octant(img.as_raw(), width as usize, height as usize, bar_rows);
                if overlay.enabled {
                    comp.overlay_text(&overlay.spans);
                }
                frame_count += 1;
            }
        }

        if fps_timer.elapsed() >= Duration::from_secs(1) {
            fps = frame_count;
            frame_count = 0;
            fps_timer = Instant::now();
            bar_dirty = true;
        }

        if bar_rows > 0 && (bar_dirty || has_frame) {
            let mode = if overlay.enabled { "HYBRID" } else { "OCTANT" };
            let status = format!(
                " TGB [{mode}] {fps}fps | {target_url}  (q:quit  t:mode  r:redraw)"
            );
            comp.draw_bar(0, &status, (235, 240, 255), (24, 30, 44));
            bar_dirty = false;
            let _ = comp.flush();
        } else if has_frame {
            let _ = comp.flush();
        }

        std::thread::sleep(Duration::from_millis(16));
    }
}
