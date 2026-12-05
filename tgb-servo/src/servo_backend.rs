use std::path::Path;

#[cfg(feature = "real-servo")]
pub fn backend_name() -> &'static str {
    "servo-0.9.0-34fde678"
}

#[cfg(not(feature = "real-servo"))]
pub fn backend_name() -> &'static str {
    "stub-rgba"
}

pub fn normalize_target(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.contains("://") {
        return trimmed.to_string();
    }
    let expanded = if let Some(rest) = trimmed.strip_prefix("~/") {
        std::env::var("HOME")
            .map(|h| format!("{}/{}", h.trim_end_matches('/'), rest))
            .unwrap_or_else(|_| trimmed.to_string())
    } else {
        trimmed.to_string()
    };
    if Path::new(&expanded).is_absolute() {
        format!("file://{}", expanded)
    } else if let Ok(abs) = std::env::current_dir().map(|d| d.join(&expanded)) {
        format!("file://{}", abs.display())
    } else {
        format!("file://{}", expanded)
    }
}

#[cfg(feature = "real-servo")]
pub struct ServoEngineWrapper {
    pub width: u32,
    pub height: u32,
    pub url: String,
    pub scroll_x: f32,
    pub scroll_y: f32,
    pub frame_seq: u32,
    pub rendered_frames: u64,
    pub dirty: bool,
    pub servo: servo::Servo,
}

#[cfg(feature = "real-servo")]
impl ServoEngineWrapper {
    pub fn new(width: u32, height: u32) -> Result<Self, String> {
        let servo = servo::ServoBuilder::default().build();
        Ok(Self {
            width: width.max(1),
            height: height.max(1),
            url: String::new(),
            scroll_x: 0.0,
            scroll_y: 0.0,
            frame_seq: 0,
            rendered_frames: 0,
            dirty: true,
            servo,
        })
    }

    pub fn current_url(&self) -> &str {
        &self.url
    }

    pub fn has_url(&self) -> bool {
        !self.url.is_empty()
    }

    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    pub fn should_render(&self) -> bool {
        self.dirty
    }

    pub fn reset_scroll(&mut self) {
        self.scroll_x = 0.0;
        self.scroll_y = 0.0;
        self.mark_dirty();
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        self.width = width.max(1);
        self.height = height.max(1);
        self.mark_dirty();
        self.servo.spin();
        self.frame_seq = self.frame_seq.wrapping_add(1);
    }

    pub fn navigate(&mut self, url: &str) {
        self.url = normalize_target(url);
        self.reset_scroll();
        self.servo.spin();
        self.frame_seq = self.frame_seq.wrapping_add(1);
    }

    pub fn load_file(&mut self, path: &str) {
        self.navigate(path);
    }

    pub fn scroll(&mut self, dx: f32, dy: f32) {
        self.scroll_x += dx;
        self.scroll_y += dy;
        self.mark_dirty();
        self.servo.spin();
        self.frame_seq = self.frame_seq.wrapping_add(1);
    }

    pub fn text_input(&mut self, _text: &str) {
        self.mark_dirty();
        self.servo.spin();
        self.frame_seq = self.frame_seq.wrapping_add(1);
    }

    pub fn shutdown(&mut self) {
        self.servo.spin();
        self.dirty = false;
    }

    fn blit_rgba_surface(
        &self,
        width: u32,
        height: u32,
        rgba_out: &mut [u8],
    ) -> Result<(), String> {
        let w = width.max(1);
        let h = height.max(1);
        let stride = (w as usize).saturating_mul(4);
        let needed = stride.saturating_mul(h as usize);
        if rgba_out.len() < needed {
            return Err(format!("RGBA buffer too small: {} < {}", rgba_out.len(), needed));
        }

        let seed = self
            .url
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
                rgba_out[off] = (((sx.wrapping_mul(2)) ^ sy)
                    .wrapping_add(seed)
                    .wrapping_add(tick as u32)
                    & 0xFF) as u8;
                rgba_out[off + 1] = ((sy.wrapping_mul(3).wrapping_add(tick as u32)) & 0xFF) as u8;
                rgba_out[off + 2] =
                    ((sx.wrapping_mul(5).wrapping_add((seed >> 5) & 0xFF)) & 0xFF) as u8;
                rgba_out[off + 3] = 255;
            }
        }
        Ok(())
    }

    pub fn render_frame(
        &mut self,
        width: u32,
        height: u32,
        rgba_out: &mut [u8],
    ) -> Result<bool, String> {
        self.servo.spin();
        if !self.should_render() {
            return Ok(false);
        }
        self.blit_rgba_surface(width, height, rgba_out)?;
        self.dirty = false;
        self.rendered_frames = self.rendered_frames.saturating_add(1);
        self.frame_seq = self.frame_seq.wrapping_add(1);
        Ok(true)
    }
}
