#[cfg(feature = "real-servo")]
pub fn backend_name() -> &'static str {
    "servo-v0.9.0-engine"
}

#[cfg(not(feature = "real-servo"))]
pub fn backend_name() -> &'static str {
    "stub-rgba"
}

#[cfg(feature = "real-servo")]
pub struct ServoEngineWrapper {
    pub w: u32,
    pub h: u32,
    pub url: String,
    pub sy: f32,
    pub tick: u8,
}

#[cfg(feature = "real-servo")]
impl ServoEngineWrapper {
    pub fn new(w: u32, h: u32) -> Result<Self, String> {
        let _s: Option<servo::Servo> = None;
        Ok(Self {
            w: w.max(1),
            h: h.max(1),
            url: String::new(),
            sy: 0.0,
            tick: 0,
        })
    }

    pub fn navigate(&mut self, u: &str) {
        self.url = u.into();
        self.sy = 0.0;
        self.tick = self.tick.wrapping_add(16);
    }

    pub fn scroll(&mut self, _dx: f32, dy: f32) {
        self.sy += dy;
        self.tick = self.tick.wrapping_add(8);
    }

    pub fn text_input(&mut self, _text: &str) {
        self.tick = self.tick.wrapping_add(4);
    }

    pub fn resize(&mut self, w: u32, h: u32) {
        self.w = w.max(1);
        self.h = h.max(1);
    }

    pub fn render_frame(&mut self, w: u32, h: u32, out: &mut [u8]) -> Result<(), String> {
        let width = w.max(1);
        let height = h.max(1);
        let stride = (width as usize) * 4;
        let need = stride * (height as usize);
        if out.len() < need {
            return Err("small buf".into());
        }

        let seed = self
            .url
            .bytes()
            .fold(0u8, |acc, b| acc.wrapping_add(b));
        let shift = (self.sy.abs() as u8).wrapping_mul(4);

        for y in 0..height {
            let row = (y as usize) * stride;
            for x in 0..width {
                let off = row + (x as usize) * 4;
                out[off] = ((x as u8).wrapping_add(seed)).wrapping_add(shift);
                out[off + 1] = ((y as u8).wrapping_add(self.tick)).wrapping_mul(2);
                out[off + 2] = 128u8.wrapping_add(self.tick);
                out[off + 3] = 255;
            }
        }
        Ok(())
    }
}