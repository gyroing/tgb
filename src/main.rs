mod render;

use std::io::{self, Write};
use std::rc::Rc;
use std::time::Duration;

use dpi::PhysicalSize;
use euclid::{Point2D, Rect, Size2D};
use servo::{
    RenderingContext, ServoBuilder, SoftwareRenderingContext, WebViewBuilder, WebViewDelegate,
};
use url::Url;

struct TgbDelegate;
impl WebViewDelegate for TgbDelegate {}

fn terminal_size() -> (usize, usize) {
    unsafe {
        let mut ws: libc::winsize = std::mem::zeroed();
        if libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut ws) == 0
            && ws.ws_col > 0
            && ws.ws_row > 0
        {
            return (ws.ws_col as usize, ws.ws_row as usize);
        }
    }
    (80, 24)
}

fn blit_rgba_to_terminal(rgba: &[u8], width: usize, height: usize, out: &mut Vec<u8>) {
    out.clear();
    out.extend_from_slice(b"\x1b[H");

    let cols = width / 2;
    let rows = height / 4;

    for row in 0..rows {
        for col in 0..cols {
            let mut block = [[0u8; 3]; 8];
            for dy in 0..4 {
                for dx in 0..2 {
                    let px = col * 2 + dx;
                    let py = row * 4 + dy;
                    let idx = (py * width + px) * 4;
                    block[dy * 2 + dx] = [rgba[idx], rgba[idx + 1], rgba[idx + 2]];
                }
            }

            let (mask, fg, bg) = render::cluster_octant_fast(&block);
            let ch = char::from_u32(render::mask_to_octant(mask)).unwrap_or(' ');

            let _ = write!(
                out,
                "\x1b[38;2;{};{};{};48;2;{};{};{}m{}",
                fg.0, fg.1, fg.2, bg.0, bg.1, bg.2, ch
            );
        }
        if row + 1 < rows {
            out.extend_from_slice(b"\x1b[0m\r\n");
        }
    }
    out.extend_from_slice(b"\x1b[0m");
    let _ = io::stdout().write_all(out);
    let _ = io::stdout().flush();
}

fn main() {
    let target_url = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "https://example.com".to_string());
    let url = Url::parse(&target_url).expect("Invalid URL");

    let (cols, rows) = terminal_size();
    let width = (cols * 2) as u32;
    let height = (rows * 4) as u32;

    let rendering_context = Rc::new(
        SoftwareRenderingContext::new(PhysicalSize::new(width, height))
            .expect("Failed to create headless software rendering context"),
    );

    let servo = ServoBuilder::default().build();
    let _webview = WebViewBuilder::new(&servo, rendering_context.clone())
        .url(url)
        .delegate(Rc::new(TgbDelegate))
        .build();

    let _ = io::stdout().write_all(b"\x1b[?1049h\x1b[?25l");
    let _ = io::stdout().flush();

    let mut frame_out = Vec::with_capacity(width as usize * height as usize);
    let rect = Rect::new(
        Point2D::new(0, 0),
        Size2D::new(width as i32, height as i32),
    );

    loop {
        servo.spin_event_loop();

        if let Some(img) = rendering_context.read_to_image(rect.into()) {
            blit_rgba_to_terminal(img.as_raw(), width as usize, height as usize, &mut frame_out);
        }

        std::thread::sleep(Duration::from_millis(33));
    }
}
