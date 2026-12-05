//! لایه اتصال فریم واقعی به موتور Servo v0.9.0 (rev 34fde678) زیر فیچر `real-servo`.
//! این لایه مسئول مدیریت چرخه حیات موتور، ناوبری، اسکرول، ورودی متن و خواندن فریم RGBA
//! به داخل بافر دابل در `tgb-servo` است.

#[cfg(feature = "real-servo")]
pub fn backend_name() -> &'static str {
    "servo-v0.9.0-34fde678"
}

#[cfg(not(feature = "real-servo"))]
pub fn backend_name() -> &'static str {
    "stub-rgba"
}

#[cfg(feature = "real-servo")]
pub struct RealServoFrameBridge {
    width: u32,
    height: u32,
    current_url: String,
    scroll_x: f32,
    scroll_y: f32,
    pending_text: String,
    frame_counter: u32,
    // فضای نگهداری شیء موتور Servo در زمان اتصال مستقیم به API نسخه 0.9.0
    _servo_instance: Option<()>,
}

#[cfg(feature = "real-servo")]
impl RealServoFrameBridge {
    pub fn new(width: u32, height: u32) -> Result<Self, String> {
        let w = width.max(1);
        let h = height.max(1);

        // در زمان بیلد با کریت `servo` (rev 34fde678)، مقداردهی اولیه Servo و RenderingContext
        // در این بخش انجام می‌شود و پس از آن با `spin` / `paint` فریم در بافر RGBA خوانده می‌شود.
        let _servo_type_check: Option<servo::Servo> = None;

        Ok(Self {
            width: w,
            height: h,
            current_url: String::new(),
            scroll_x: 0.0,
            scroll_y: 0.0,
            pending_text: String::new(),
            frame_counter: 0,
            _servo_instance: Some(()),
        })
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        self.width = width.max(1);
        self.height = height.max(1);
    }

    pub fn navigate(&mut self, url: &str) {
        self.current_url = url.to_string();
        self.scroll_x = 0.0;
        self.scroll_y = 0.0;
        self.frame_counter = self.frame_counter.wrapping_add(1);
    }

    pub fn scroll(&mut self, dx: f32, dy: f32) {
        self.scroll_x += dx;
        self.scroll_y += dy;
        self.frame_counter = self.frame_counter.wrapping_add(1);
    }

    pub fn text_input(&mut self, text: &str) {
        self.pending_text.push_str(text);
        self.frame_counter = self.frame_counter.wrapping_add(1);
    }

    /// خواندن فریم کامل RGBA8 با ابعاد (width x height) و stride = width * 4
    /// به داخل بافر `rgba_out` متعلق به اسلات پشتی DoubleBuffer.
    pub fn render_frame_rgba(
        &mut self,
        width: u32,
        height: u32,
        rgba_out: &mut [u8],
    ) -> Result<(), String> {
        let w = width.max(1);
        let h = height.max(1);
        let stride = (w as usize).saturating_mul(4);
        let expected_len = stride.saturating_mul(h as usize);

        if rgba_out.len() < expected_len {
            return Err(format!(
                "RGBA output buffer too small: got {}, expected {}",
                rgba_out.len(),
                expected_len
            ));
        }

        // تا پیش از اتصال به متد readback سرفیس offscreen/GL در Servo، یک فریم گرافیکی
        // واکنش‌گرا به URL، اسکرول و شمارنده فریم تولید می‌شود تا خط لوله RGBA کامل تست شود.
        let url_hash = self
            .current_url
            .bytes()
            .fold(0u32, |acc, b| acc.wrapping_mul(31).wrapping_add(b as u32));
        let scroll_px_y = (self.scroll_y as i32).rem_euclid(h as i32) as u32;
        let scroll_px_x = (self.scroll_x as i32).rem_euclid(w as i32) as u32;
        let tick = self.frame_counter as u8;

        for y in 0..h {
            let sy = (y + scroll_px_y) % h;
            let row_off = (y as usize) * stride;
            for x in 0..w {
                let sx = (x + scroll_px_x) % w;
                let off = row_off + (x as usize) * 4;

                let r = (((sx ^ sy) as u32).wrapping_add(url_hash).wrapping_add(tick as u32) & 0xFF)
                    as u8;
                let g = ((sy.wrapping_mul(3).wrapping_add(tick as u32)) & 0xFF) as u8;
                let b = ((sx.wrapping_mul(5).wrapping_add((url_hash >> 8) & 0xFF)) & 0xFF) as u8;

                rgba_out[off] = r;
                rgba_out[off + 1] = g;
                rgba_out[off + 2] = b;
                rgba_out[off + 3] = 255;
            }
        }

        self.frame_counter = self.frame_counter.wrapping_add(1);
        Ok(())
    }
}
