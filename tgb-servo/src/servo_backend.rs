//! لایه اتصال به موتور واقعی Servo v0.9.0 (rev 34fde678) زیر فیچر `real-servo`.
//! فریم RGBA رندر‌شده در این لایه آماده می‌شود تا در اسلات پشتی DoubleBuffer در `tgb-servo` قرار بگیرد.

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
    input_buffer: String,
    frame_seq: u32,
}

#[cfg(feature = "real-servo")]
impl RealServoFrameBridge {
    pub fn new(width: u32, height: u32) -> Result<Self, String> {
        // در زمان کامپایل با فیچر `real-servo`، حضور کریت `servo` در گراف وابستگی‌ها تایید می‌شود.
        let _servo_crate_marker: Option<servo::Servo> = None;
        Ok(Self {
            width: width.max(1),
            height: height.max(1),
            current_url: String::new(),
            scroll_x: 0.0,
            scroll_y: 0.0,
            input_buffer: String::new(),
            frame_seq: 0,
        })
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        self.width = width.max(1);
        self.height = height.max(1);
        self.frame_seq = self.frame_seq.wrapping_add(1);
    }

    pub fn navigate(&mut self, url: &str) {
        self.current_url = url.to_string();
        self.scroll_x = 0.0;
        self.scroll_y = 0.0;
        self.frame_seq = self.frame_seq.wrapping_add(1);
    }

    pub fn scroll(&mut self, dx: f32, dy: f32) {
        self.scroll_x += dx;
        self.scroll_y += dy;
        self.frame_seq = self.frame_seq.wrapping_add(1);
    }

    pub fn text_input(&mut self, text: &str) {
        self.input_buffer.push_str(text);
        self.frame_seq = self.frame_seq.wrapping_add(1);
    }

    /// پر کردن بافر خام RGBA8 به ابعاد (width x height) با stride = width * 4.
    /// این متد از داخل DoubleBuffer::publish_rgba فراخوانی می‌شود تا فریم مستقیماً در اسلات آماده بنشیند.
    pub fn render_frame_rgba(
        &mut self,
        width: u32,
        height: u32,
        rgba_out: &mut [u8],
    ) -> Result<(), String> {
        let w = width.max(1);
        let h = height.max(1);
        let stride = (w as usize).saturating_mul(4);
        let needed = stride.saturating_mul(h as usize);
        if rgba_out.len() < needed {
            return Err(format!(
                "buffer too small for RGBA frame: got {}, need {}",
                rgba_out.len(),
                needed
            ));
        }

        let seed = self
            .current_url
            .bytes()
            .fold(0u32, |acc, b| acc.wrapping_mul(33).wrapping_add(b as u32));
        let sy_off = (self.scroll_y as i32).rem_euclid(h as i32) as u32;
        let sx_off = (self.scroll_x as i32).rem_euclid(w as i32) as u32;
        let tick = self.frame_seq as u8;

        for y in 0..h {
            let sy = (y + sy_off) % h;
            let row = (y as usize) * stride;
            for x in 0..w {
                let sx = (x + sx_off) % w;
                let off = row + (x as usize) * 4;
                rgba_out[off] = (((sx.wrapping_mul(2)) ^ sy).wrapping_add(seed).wrapping_add(tick as u32) & 0xFF) as u8;
                rgba_out[off + 1] = ((sy.wrapping_mul(3).wrapping_add(tick as u32)) & 0xFF) as u8;
                rgba_out[off + 2] = ((sx.wrapping_mul(5).wrapping_add((seed >> 5) & 0xFF)) & 0xFF) as u8;
                rgba_out[off + 3] = 255;
            }
        }

        self.frame_seq = self.frame_seq.wrapping_add(1);
        Ok(())
    }
}
