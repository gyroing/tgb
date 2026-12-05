//! ورودی چندزبانه (انگلیسی پیش‌فرض + زبان دوم اختیاری مثل فارسی/عربی با تغییر زبان Alt+Shift)
//! پشتیبانی از UTF-8 مستقیم کیبورد سیستم، کلیدهای جهت CSI/SS3، پروتکل CSI u و ماوس SGR
use crate::WlRun;
use smithay::{
    backend::input::{Axis, AxisSource, ButtonState, KeyState},
    input::{
        keyboard::{FilterResult, Keycode},
        pointer::{AxisFrame, ButtonEvent, MotionEvent},
    },
    utils::{Logical, Point, SERIAL_COUNTER},
};
use std::{
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SecondLang {
    Persian,
    Arabic,
}


pub fn parse_second_lang(s: &str) -> Option<SecondLang> {
    match s.to_ascii_lowercase().as_str() {
        "fa" | "persian" | "farsi" | "ir" => Some(SecondLang::Persian),
        "ar" | "arabic" => Some(SecondLang::Arabic),
        _ => None,
    }
}

pub const KEYMAP_US_FA: &str = r#"xkb_keymap {
xkb_keycodes "evdev" {
    minimum = 8;
    maximum = 255;
    <ESC>  = 9;
    <AE01> = 10; <AE02> = 11; <AE03> = 12; <AE04> = 13; <AE05> = 14;
    <AE06> = 15; <AE07> = 16; <AE08> = 17; <AE09> = 18; <AE10> = 19;
    <AE11> = 20; <AE12> = 21; <BKSP> = 22; <TAB>  = 23;
    <AD01> = 24; <AD02> = 25; <AD03> = 26; <AD04> = 27; <AD05> = 28;
    <AD06> = 29; <AD07> = 30; <AD08> = 31; <AD09> = 32; <AD10> = 33;
    <AD11> = 34; <AD12> = 35; <RTRN> = 36; <LCTL> = 37;
    <AC01> = 38; <AC02> = 39; <AC03> = 40; <AC04> = 41; <AC05> = 42;
    <AC06> = 43; <AC07> = 44; <AC08> = 45; <AC09> = 46; <AC10> = 47;
    <AC11> = 48; <TLDE> = 49; <LFSH> = 50; <BKSL> = 51;
    <AB01> = 52; <AB02> = 53; <AB03> = 54; <AB04> = 55; <AB05> = 56;
    <AB06> = 57; <AB07> = 58; <AB08> = 59; <AB09> = 60; <AB10> = 61;
    <RTSH> = 62; <LALT> = 64; <SPCE> = 65;
    <FK01> = 67; <FK02> = 68; <FK03> = 69; <FK04> = 70; <FK05> = 71;
    <FK06> = 72; <FK07> = 73; <FK08> = 74; <FK09> = 75; <FK10> = 76;
    <FK11> = 95; <FK12> = 96;
    <RALT> = 108;
    <HOME> = 110; <UP>   = 111; <PGUP> = 112; <LEFT> = 113; <RGHT> = 114;
    <END>  = 115; <DOWN> = 116; <PGDN> = 117; <INS>  = 118; <DELE> = 119;
};
xkb_types "complete" {
    virtual_modifiers Alt, LevelThree;
    type "ONE_LEVEL" { modifiers = none; };
    type "TWO_LEVEL" {
        modifiers = Shift;
        map[Shift] = Level2;
    };
    type "FOUR_LEVEL" {
        modifiers = Shift + LevelThree;
        map[Shift] = Level2;
        map[LevelThree] = Level3;
        map[Shift + LevelThree] = Level4;
    };
};
xkb_compatibility "complete" {
    virtual_modifiers Alt, LevelThree;
    interpret ISO_Level3_Shift+AnyOf(all) {
        virtualModifier = LevelThree;
        useModMapMods = level1;
        action = SetMods(modifiers=LevelThree);
    };
    interpret ISO_Level3_Shift {
        action = SetMods(modifiers=LevelThree);
    };
    interpret Any+AnyOf(all) {
        action = SetMods(modifiers=modMapMods);
    };
};
xkb_symbols "us_fa" {
    key <ESC>  { type[Group1] = "ONE_LEVEL", [ Escape ] };
    key <AE01> { type[Group1] = "FOUR_LEVEL", [ 1, exclam, U06F1, U066C ] };
    key <AE02> { type[Group1] = "FOUR_LEVEL", [ 2, at, U06F2, U066B ] };
    key <AE03> { type[Group1] = "FOUR_LEVEL", [ 3, numbersign, U06F3, UFDFC ] };
    key <AE04> { type[Group1] = "FOUR_LEVEL", [ 4, dollar, U06F4, U066A ] };
    key <AE05> { type[Group1] = "FOUR_LEVEL", [ 5, percent, U06F5, U00D7 ] };
    key <AE06> { type[Group1] = "FOUR_LEVEL", [ 6, asciicircum, U06F6, U060C ] };
    key <AE07> { type[Group1] = "FOUR_LEVEL", [ 7, ampersand, U06F7, U061B ] };
    key <AE08> { type[Group1] = "FOUR_LEVEL", [ 8, asterisk, U06F8, U061F ] };
    key <AE09> { type[Group1] = "FOUR_LEVEL", [ 9, parenleft, U06F9, U00AB ] };
    key <AE10> { type[Group1] = "FOUR_LEVEL", [ 0, parenright, U06F0, U00BB ] };
    key <AE11> { type[Group1] = "FOUR_LEVEL", [ minus, underscore, U0640, U2013 ] };
    key <AE12> { type[Group1] = "FOUR_LEVEL", [ equal, plus, U200C, U2014 ] };
    key <BKSP> { type[Group1] = "ONE_LEVEL", [ BackSpace ] };
    key <TAB>  { type[Group1] = "ONE_LEVEL", [ Tab ] };

    key <AD01> { type[Group1] = "FOUR_LEVEL", [ q, Q, U0636, U0652 ] };
    key <AD02> { type[Group1] = "FOUR_LEVEL", [ w, W, U0635, U064C ] };
    key <AD03> { type[Group1] = "FOUR_LEVEL", [ e, E, U062B, U064D ] };
    key <AD04> { type[Group1] = "FOUR_LEVEL", [ r, R, U0642, U064B ] };
    key <AD05> { type[Group1] = "FOUR_LEVEL", [ t, T, U0641, U064F ] };
    key <AD06> { type[Group1] = "FOUR_LEVEL", [ y, Y, U063A, U0650 ] };
    key <AD07> { type[Group1] = "FOUR_LEVEL", [ u, U, U0639, U064E ] };
    key <AD08> { type[Group1] = "FOUR_LEVEL", [ i, I, U0647, U0651 ] };
    key <AD09> { type[Group1] = "FOUR_LEVEL", [ o, O, U062E, U06C0 ] };
    key <AD10> { type[Group1] = "FOUR_LEVEL", [ p, P, U062D, U0629 ] };
    key <AD11> { type[Group1] = "FOUR_LEVEL", [ bracketleft, braceleft, U062C, U0643 ] };
    key <AD12> { type[Group1] = "FOUR_LEVEL", [ bracketright, braceright, U0686, U064A ] };
    key <RTRN> { type[Group1] = "ONE_LEVEL", [ Return ] };
    key <LCTL> { type[Group1] = "ONE_LEVEL", [ Control_L ] };

    key <AC01> { type[Group1] = "FOUR_LEVEL", [ a, A, U0634, U0624 ] };
    key <AC02> { type[Group1] = "FOUR_LEVEL", [ s, S, U0633, U0626 ] };
    key <AC03> { type[Group1] = "FOUR_LEVEL", [ d, D, U06CC, U0649 ] };
    key <AC04> { type[Group1] = "FOUR_LEVEL", [ f, F, U0628, U0625 ] };
    key <AC05> { type[Group1] = "FOUR_LEVEL", [ g, G, U0644, U0623 ] };
    key <AC06> { type[Group1] = "FOUR_LEVEL", [ h, H, U0627, U0622 ] };
    key <AC07> { type[Group1] = "FOUR_LEVEL", [ j, J, U062A, U0640 ] };
    key <AC08> { type[Group1] = "FOUR_LEVEL", [ k, K, U0646, U00AB ] };
    key <AC09> { type[Group1] = "FOUR_LEVEL", [ l, L, U0645, U00BB ] };
    key <AC10> { type[Group1] = "FOUR_LEVEL", [ semicolon, colon, U06A9, U061B ] };
    key <AC11> { type[Group1] = "FOUR_LEVEL", [ apostrophe, quotedbl, U06AF, U060C ] };
    key <TLDE> { type[Group1] = "FOUR_LEVEL", [ grave, asciitilde, U200C, U00F7 ] };
    key <LFSH> { type[Group1] = "ONE_LEVEL", [ Shift_L ] };
    key <BKSL> { type[Group1] = "FOUR_LEVEL", [ backslash, bar, U067E, U061F ] };

    key <AB01> { type[Group1] = "FOUR_LEVEL", [ z, Z, U0638, U0643 ] };
    key <AB02> { type[Group1] = "FOUR_LEVEL", [ x, X, U0637, U0652 ] };
    key <AB03> { type[Group1] = "FOUR_LEVEL", [ c, C, U0632, U0698 ] };
    key <AB04> { type[Group1] = "FOUR_LEVEL", [ v, V, U0631, U0670 ] };
    key <AB05> { type[Group1] = "FOUR_LEVEL", [ b, B, U0630, U200C ] };
    key <AB06> { type[Group1] = "FOUR_LEVEL", [ n, N, U062F, U0654 ] };
    key <AB07> { type[Group1] = "FOUR_LEVEL", [ m, M, U067E, U0621 ] };
    key <AB08> { type[Group1] = "FOUR_LEVEL", [ comma, less, U0648, U060C ] };
    key <AB09> { type[Group1] = "FOUR_LEVEL", [ period, greater, U200C, U061B ] };
    key <AB10> { type[Group1] = "FOUR_LEVEL", [ slash, question, U061F, exclam ] };

    key <RTSH> { type[Group1] = "ONE_LEVEL", [ Shift_R ] };
    key <LALT> { type[Group1] = "ONE_LEVEL", [ Alt_L ] };
    key <RALT> { type[Group1] = "ONE_LEVEL", [ ISO_Level3_Shift ] };
    key <SPCE> { type[Group1] = "ONE_LEVEL", [ space ] };

    key <FK01> { type[Group1] = "ONE_LEVEL", [ F1 ] };
    key <FK02> { type[Group1] = "ONE_LEVEL", [ F2 ] };
    key <FK03> { type[Group1] = "ONE_LEVEL", [ F3 ] };
    key <FK04> { type[Group1] = "ONE_LEVEL", [ F4 ] };
    key <FK05> { type[Group1] = "ONE_LEVEL", [ F5 ] };
    key <FK06> { type[Group1] = "ONE_LEVEL", [ F6 ] };
    key <FK07> { type[Group1] = "ONE_LEVEL", [ F7 ] };
    key <FK08> { type[Group1] = "ONE_LEVEL", [ F8 ] };
    key <FK09> { type[Group1] = "ONE_LEVEL", [ F9 ] };
    key <FK10> { type[Group1] = "ONE_LEVEL", [ F10 ] };
    key <FK11> { type[Group1] = "ONE_LEVEL", [ F11 ] };
    key <FK12> { type[Group1] = "ONE_LEVEL", [ F12 ] };

    key <HOME> { type[Group1] = "ONE_LEVEL", [ Home ] };
    key <UP>   { type[Group1] = "ONE_LEVEL", [ Up ] };
    key <PGUP> { type[Group1] = "ONE_LEVEL", [ Prior ] };
    key <LEFT> { type[Group1] = "ONE_LEVEL", [ Left ] };
    key <RGHT> { type[Group1] = "ONE_LEVEL", [ Right ] };
    key <END>  { type[Group1] = "ONE_LEVEL", [ End ] };
    key <DOWN> { type[Group1] = "ONE_LEVEL", [ Down ] };
    key <PGDN> { type[Group1] = "ONE_LEVEL", [ Next ] };
    key <INS>  { type[Group1] = "ONE_LEVEL", [ Insert ] };
    key <DELE> { type[Group1] = "ONE_LEVEL", [ Delete ] };

    modifier_map Shift   { <LFSH>, <RTSH> };
    modifier_map Control { <LCTL> };
    modifier_map Mod1    { <LALT> };
    modifier_map Mod5    { <RALT> };
};
};
"#;

const LSHIFT: u32 = 42;
const LCTRL: u32 = 29;
const LALT: u32 = 56;
const RALT: u32 = 100;

const M_SHIFT: u8 = 1;
const M_CTRL: u8 = 2;
const M_ALT: u8 = 4;
const M_L3: u8 = 8;

const LETTER: [u32; 26] = [
    30, 48, 46, 32, 18, 33, 34, 35, 23, 36, 37, 38, 50,
    49, 24, 25, 16, 19, 31, 20, 22, 47, 17, 45, 21, 44,
];

fn unicode_key(c: char) -> Option<(u32, u8)> {
    Some(match c {
        'ض' => (16, M_L3),
        'ص' => (17, M_L3),
        'ث' => (18, M_L3),
        'ق' => (19, M_L3),
        'ف' => (20, M_L3),
        'غ' => (21, M_L3),
        'ع' => (22, M_L3),
        'ه' => (23, M_L3),
        'خ' => (24, M_L3),
        'ح' => (25, M_L3),
        'ج' => (26, M_L3),
        'چ' => (27, M_L3),
        'ش' => (30, M_L3),
        'س' => (31, M_L3),
        'ی' => (32, M_L3),
        'ب' => (33, M_L3),
        'ل' => (34, M_L3),
        'ا' => (35, M_L3),
        'ت' => (36, M_L3),
        'ن' => (37, M_L3),
        'م' => (38, M_L3),
        'ک' => (39, M_L3),
        'گ' => (40, M_L3),
        'ظ' => (44, M_L3),
        'ط' => (45, M_L3),
        'ز' => (46, M_L3),
        'ر' => (47, M_L3),
        'ذ' => (48, M_L3),
        'د' => (49, M_L3),
        'پ' => (50, M_L3),
        'و' => (51, M_L3),
        'ژ' => (46, M_L3 | M_SHIFT),
        'آ' => (35, M_L3 | M_SHIFT),
        'ؤ' => (30, M_L3 | M_SHIFT),
        'ئ' => (31, M_L3 | M_SHIFT),
        'ى' => (32, M_L3 | M_SHIFT),
        'إ' => (33, M_L3 | M_SHIFT),
        'أ' => (34, M_L3 | M_SHIFT),
        'ۀ' => (24, M_L3 | M_SHIFT),
        'ة' => (25, M_L3 | M_SHIFT),
        'ك' => (26, M_L3 | M_SHIFT),
        'ي' => (27, M_L3 | M_SHIFT),
        'ء' => (50, M_L3 | M_SHIFT),
        '\u{200C}' => (41, M_L3),
        '۱' | '١' => (2, M_L3),
        '۲' | '٢' => (3, M_L3),
        '۳' | '٣' => (4, M_L3),
        '۴' | '٤' => (5, M_L3),
        '۵' | '٥' => (6, M_L3),
        '۶' | '٦' => (7, M_L3),
        '۷' | '٧' => (8, M_L3),
        '۸' | '٨' => (9, M_L3),
        '۹' | '٩' => (10, M_L3),
        '۰' | '٠' => (11, M_L3),
        '٬' => (2, M_L3 | M_SHIFT),
        '٫' => (3, M_L3 | M_SHIFT),
        '﷼' => (4, M_L3 | M_SHIFT),
        '٪' => (5, M_L3 | M_SHIFT),
        '×' => (6, M_L3 | M_SHIFT),
        '،' => (7, M_L3 | M_SHIFT),
        '؛' => (8, M_L3 | M_SHIFT),
        '؟' => (9, M_L3 | M_SHIFT),
        '«' => (10, M_L3 | M_SHIFT),
        '»' => (11, M_L3 | M_SHIFT),
        'ـ' => (12, M_L3),
        '–' => (12, M_L3 | M_SHIFT),
        '—' => (13, M_L3 | M_SHIFT),
        '÷' => (41, M_L3 | M_SHIFT),
        '\u{0652}' => (16, M_L3 | M_SHIFT),
        '\u{064C}' => (17, M_L3 | M_SHIFT),
        '\u{064D}' => (18, M_L3 | M_SHIFT),
        '\u{064B}' => (19, M_L3 | M_SHIFT),
        '\u{064F}' => (20, M_L3 | M_SHIFT),
        '\u{0650}' => (21, M_L3 | M_SHIFT),
        '\u{064E}' => (22, M_L3 | M_SHIFT),
        '\u{0651}' => (23, M_L3 | M_SHIFT),
        '\u{0670}' => (47, M_L3 | M_SHIFT),
        '\u{0654}' => (49, M_L3 | M_SHIFT),
        _ => return None,
    })
}

fn ascii_key(c: u8) -> Option<(u32, bool)> {
    Some(match c {
        b'a'..=b'z' => (LETTER[(c - b'a') as usize], false),
        b'A'..=b'Z' => (LETTER[(c - b'A') as usize], true),
        b'1'..=b'9' => ((c - b'1') as u32 + 2, false),
        b'0' => (11, false),
        b'!' => (2, true),
        b'@' => (3, true),
        b'#' => (4, true),
        b'$' => (5, true),
        b'%' => (6, true),
        b'^' => (7, true),
        b'&' => (8, true),
        b'*' => (9, true),
        b'(' => (10, true),
        b')' => (11, true),
        b'-' => (12, false),
        b'_' => (12, true),
        b'=' => (13, false),
        b'+' => (13, true),
        b'[' => (26, false),
        b'{' => (26, true),
        b']' => (27, false),
        b'}' => (27, true),
        b';' => (39, false),
        b':' => (39, true),
        b'\'' => (40, false),
        b'"' => (40, true),
        b'`' => (41, false),
        b'~' => (41, true),
        b'\\' => (43, false),
        b'|' => (43, true),
        b',' => (51, false),
        b'<' => (51, true),
        b'.' => (52, false),
        b'>' => (52, true),
        b'/' => (53, false),
        b'?' => (53, true),
        b' ' => (57, false),
        _ => return None,
    })
}

/// نگاشت کلیدهای ASCII به لایه فارسی/عربی هنگام فعال بودن زبان دوم
fn second_lang_ascii(c: u8, lang: SecondLang) -> Option<(u32, u8)> {
    if c == b' ' {
        return Some((57, 0));
    }
    let (code, sh) = ascii_key(c)?;
    match lang {
        SecondLang::Persian => Some((code, M_L3 | if sh { M_SHIFT } else { 0 })),
        SecondLang::Arabic => {
            // تفاوت‌های کلیدی عربی نسبت به فارسی (ي، ك، ة)
            let ch = match c {
                b'd' => Some('ي'),
                b';' => Some('ك'),
                b'p' => Some('ح'),
                b'm' => Some('ة'),
                _ => None,
            };
            if let Some(ar_ch) = ch {
                unicode_key(ar_ch)
            } else {
                Some((code, M_L3 | if sh { M_SHIFT } else { 0 }))
            }
        }
    }
}

impl WlRun {
    fn now_ms(&self) -> u32 {
        self.t0.elapsed().as_millis() as u32
    }

    pub fn toggle_lang(&mut self) {
        if self.second_lang.is_some() {
            self.lang_active = !self.lang_active;
            if self.drawer.open {
                self.drawer.dirty = true;
                self.dirty = true;
            }
        }
    }

    fn send_key(&mut self, code: u32, down: bool) {
        let Some(kb) = self.seat.get_keyboard() else { return };
        if kb.current_focus().is_none() {
            if let Some(s) = self.active_surface() {
                kb.set_focus(self, Some(s), SERIAL_COUNTER.next_serial());
            }
        }
        let st = if down { KeyState::Pressed } else { KeyState::Released };
        let t = self.now_ms();
        kb.input::<(), _>(
            self,
            Keycode::new(code + 8),
            st,
            SERIAL_COUNTER.next_serial(),
            t,
            |_, _, _| FilterResult::Forward,
        );
    }

    pub fn flush_pending_releases(&mut self) {
        if let Some((btn, deadline)) = self.pending_button_release {
            if Instant::now() >= deadline {
                self.pending_button_release = None;
                if let Some(ptr) = self.seat.get_pointer() {
                    let t = self.now_ms();
                    ptr.button(
                        self,
                        &ButtonEvent {
                            button: btn,
                            state: ButtonState::Released,
                            serial: SERIAL_COUNTER.next_serial(),
                            time: t,
                        },
                    );
                    ptr.frame(self);
                }
            }
        }
        if let Some(at) = self.esc_pending_at {
            if at.elapsed() >= Duration::from_millis(35) {
                self.esc_pending_at = None;
                if self.utf8_buf.first() == Some(&0x1b) {
                    self.utf8_buf.remove(0);
                }
                if self.exit_dialog.open {
                    self.exit_dialog_escape();
                } else if self.drawer.open {
                    self.drawer_escape();
                } else {
                    self.tap(1, 0);
                }
            }
        }
        if self.pending_releases.is_empty() {
            return;
        }
        let now = Instant::now();
        let mut due = Vec::new();
        let mut keep = Vec::with_capacity(self.pending_releases.len());
        for (code, deadline) in self.pending_releases.drain(..) {
            if now >= deadline {
                due.push(code);
            } else {
                keep.push((code, deadline));
            }
        }
        self.pending_releases = keep;
        for code in due {
            self.send_key(code, false);
        }
    }

    fn tap(&mut self, code: u32, mods: u8) {
        if mods == 0 {
            let deadline = Instant::now() + Duration::from_millis(self.hold_ms);
            if let Some(entry) = self.pending_releases.iter_mut().find(|(c, _)| *c == code) {
                entry.1 = deadline;
                return;
            }
            self.send_key(code, true);
            self.pending_releases.push((code, deadline));
            return;
        }
        if mods & M_CTRL != 0 { self.send_key(LCTRL, true); }
        if mods & M_ALT != 0 { self.send_key(LALT, true); }
        if mods & M_L3 != 0 { self.send_key(RALT, true); }
        if mods & M_SHIFT != 0 { self.send_key(LSHIFT, true); }
        self.send_key(code, true);
        self.send_key(code, false);
        if mods & M_SHIFT != 0 { self.send_key(LSHIFT, false); }
        if mods & M_L3 != 0 { self.send_key(RALT, false); }
        if mods & M_ALT != 0 { self.send_key(LALT, false); }
        if mods & M_CTRL != 0 { self.send_key(LCTRL, false); }
    }

    fn synthetic_right_click(&mut self) {
        let Some(surf) = self.active_surface() else { return };
        let Some(ptr) = self.seat.get_pointer() else { return };
        let ch = self.render_mode.cell_h();
        let cols = (self.w / 2).max(1);
        let rows = (self.h / ch).max(1);
        let (px, py) = self.mouse.unwrap_or((self.w / 2, self.h / 2));
        if self.mouse.is_none() {
            self.mouse = Some((px, py));
            self.dirty = true;
        }
        let c = (px / 2).clamp(0, cols - 1);
        let r = (py / ch).clamp(0, rows - 1);
        let sx = if self.active_src_w > 0 {
            ((c as f64 + 0.5) * self.active_src_w as f64) / cols as f64
        } else {
            px as f64 / self.scale as f64
        };
        let sy = if self.active_src_h > 0 {
            ((r as f64 + 0.5) * self.active_src_h as f64) / rows as f64
        } else {
            py as f64 / self.scale as f64
        };
        let loc: Point<f64, Logical> = (sx, sy).into();
        let focus = Some((surf, Point::<f64, Logical>::from((0.0, 0.0))));
        let t = self.now_ms();

        ptr.motion(
            self,
            focus,
            &MotionEvent {
                location: loc,
                serial: SERIAL_COUNTER.next_serial(),
                time: t,
            },
        );
        ptr.frame(self);
        ptr.button(
            self,
            &ButtonEvent {
                button: 0x111,
                state: ButtonState::Pressed,
                serial: SERIAL_COUNTER.next_serial(),
                time: t,
            },
        );
        ptr.frame(self);
        let _ = self.dh.flush_clients();
        self.pending_button_release = Some((0x111, Instant::now() + Duration::from_millis(45)));
    }

    fn mouse_event(&mut self, b: u32, col: i32, row: i32, release: bool) {
        let ch = self.render_mode.cell_h();
        let cols = (self.w / 2).max(1);
        let rows = (self.h / ch).max(1);
        let c = (col - 1).clamp(0, cols - 1);
        let r = (row - 1).clamp(0, rows - 1);
        let px = (c * 2).clamp(0, self.w - 1);
        let py = (r * ch).clamp(0, self.h - 1);
        if self.mouse != Some((px, py)) {
            self.mouse = Some((px, py));
            self.dirty = true;
        }

        let Some(surf) = self.active_surface() else { return };
        let Some(ptr) = self.seat.get_pointer() else { return };
        let t = self.now_ms();

        let sx = if self.active_src_w > 0 {
            ((c as f64 + 0.5) * self.active_src_w as f64) / cols as f64
        } else {
            px as f64 / self.scale as f64
        };
        let sy = if self.active_src_h > 0 {
            ((r as f64 + 0.5) * self.active_src_h as f64) / rows as f64
        } else {
            py as f64 / self.scale as f64
        };
        let loc: Point<f64, Logical> = (sx, sy).into();
        let mut focus_surf = surf;
        let mut focus_origin = Point::<f64, Logical>::from((0.0, 0.0));
        for p in self.popups.iter().rev() {
            let geo = p.with_pending_state(|st| st.geometry);
            let gx = geo.loc.x as f64;
            let gy = geo.loc.y as f64;
            let gw = geo.size.w as f64;
            let gh = geo.size.h as f64;
            if sx >= gx && sy >= gy && sx < gx + gw && sy < gy + gh {
                focus_surf = p.wl_surface().clone();
                focus_origin = Point::<f64, Logical>::from((gx, gy));
                break;
            }
        }
        let focus = Some((focus_surf, focus_origin));

        if b & 64 != 0 {
            let down = b & 1 != 0;
            ptr.motion(
                self,
                focus,
                &MotionEvent {
                    location: loc,
                    serial: SERIAL_COUNTER.next_serial(),
                    time: t,
                },
            );
            ptr.axis(
                self,
                AxisFrame::new(t)
                    .source(AxisSource::Wheel)
                    .value(Axis::Vertical, if down { 15.0 } else { -15.0 })
                    .v120(Axis::Vertical, if down { 120 } else { -120 }),
            );
            ptr.frame(self);
            return;
        }

        ptr.motion(
            self,
            focus,
            &MotionEvent {
                location: loc,
                serial: SERIAL_COUNTER.next_serial(),
                time: t,
            },
        );
        if b & 32 == 0 {
            let code = match b & 3 {
                0 => Some(0x110),
                1 => Some(0x112),
                2 => Some(0x111),
                _ if release => self.mouse_button,
                _ => None,
            };
            if let Some(code) = code {
                ptr.button(
                    self,
                    &ButtonEvent {
                        button: code,
                        state: if release { ButtonState::Released } else { ButtonState::Pressed },
                        serial: SERIAL_COUNTER.next_serial(),
                        time: t,
                    },
                );
                self.mouse_button = if release { None } else { Some(code) };
            }
        }
        ptr.frame(self);
    }

    pub fn handle_input(&mut self, incoming: &[u8]) {
        let mut combined = Vec::with_capacity(self.utf8_buf.len() + incoming.len());
        combined.extend_from_slice(&self.utf8_buf);
        combined.extend_from_slice(incoming);
        self.utf8_buf.clear();

        let buf = &combined;
        let mut i = 0;
        while i < buf.len() {
            let c = buf[i];
            // دیالوگ خروج با Ctrl+]
            if c == 0x1d {
                self.open_exit_dialog();
                return;
            }
            // تغییر زبان با Ctrl+Space (بایت 0x00) در ترمینال‌هایی که Alt+Shift تنها نمی‌فرستند
            if c == 0x00 && self.second_lang.is_some() {
                self.toggle_lang();
                i += 1;
                continue;
            }
            if c == 0x1b {
                match buf.get(i + 1) {
                    None => {
                        if self.exit_dialog.open {
                            self.exit_dialog_escape();
                            return;
                        }
                        if self.drawer.open {
                            self.drawer_escape();
                            return;
                        }
                        self.utf8_buf.extend_from_slice(&buf[i..]);
                        self.esc_pending_at = Some(Instant::now());
                        return;
                    }
                    Some(b'[') => {
                        self.esc_pending_at = None;
                        let mut j = i + 2;
                        while j < buf.len() && !(0x40..=0x7e).contains(&buf[j]) {
                            j += 1;
                        }
                        if j >= buf.len() {
                            self.utf8_buf.extend_from_slice(&buf[i..]);
                            return;
                        }
                        let fin = buf[j];
                        let params = std::str::from_utf8(&buf[i + 2..j]).unwrap_or("");
                        if params.starts_with('<') && (fin == b'M' || fin == b'm') {
                            let v: Vec<i32> = params[1..]
                                .split(';')
                                .filter_map(|p| p.parse().ok())
                                .collect();
                            if v.len() == 3 {
                                if self.exit_dialog.open {
                                    self.exit_dialog_mouse_event(v[0] as u32, v[1], v[2], fin == b'm');
                                } else if self.drawer.open {
                                    self.drawer_mouse_event(v[0] as u32, v[1], v[2], fin == b'm');
                                } else {
                                    self.mouse_event(v[0] as u32, v[1], v[2], fin == b'm');
                                }
                            }
                        } else {
                            let nums: Vec<u32> = params
                                .split(';')
                                .filter_map(|p| p.parse().ok())
                                .collect();
                            let m = nums.get(1).copied().unwrap_or(1).saturating_sub(1) as u8;
                            let mods = (if m & 1 != 0 { M_SHIFT } else { 0 })
                                | (if m & 2 != 0 { M_ALT } else { 0 })
                                | (if m & 4 != 0 { M_CTRL } else { 0 });

                            // تشخیص Alt+Shift در پروتکل CSI u (Kitty / foot / modern terminals)
                            if fin == b'u' {
                                let cp = nums.first().copied().unwrap_or(0);
                                if (mods & (M_ALT | M_SHIFT)) == (M_ALT | M_SHIFT) {
                                    match cp {
                                        0x6c | 0x4c => {
                                            // Alt+Shift+L -> تغییر زبان
                                            if self.second_lang.is_some() {
                                                self.toggle_lang();
                                                i = j + 1;
                                                continue;
                                            }
                                        }
                                        0x72 | 0x52 => {
                                            // Alt+Shift+R -> راست‌کلیک
                                            self.synthetic_right_click();
                                            i = j + 1;
                                            continue;
                                        }
                                        0x63 | 0x43 => {
                                            // Alt+Shift+C -> کپی
                                            let m = if self.active_is_terminal() { M_CTRL | M_SHIFT } else { M_CTRL };
                                            self.tap(46, m);
                                            i = j + 1;
                                            continue;
                                        }
                                        0x78 | 0x58 => {
                                            // Alt+Shift+X -> کات
                                            self.tap(45, M_CTRL);
                                            i = j + 1;
                                            continue;
                                        }
                                        0x76 | 0x56 => {
                                            // Alt+Shift+V -> پیست
                                            let m = if self.active_is_terminal() { M_CTRL | M_SHIFT } else { M_CTRL };
                                            self.tap(47, m);
                                            i = j + 1;
                                            continue;
                                        }
                                        0x61 | 0x41 => {
                                            // Alt+Shift+A -> باز/بسته کردن App Drawer
                                            self.toggle_drawer();
                                            i = j + 1;
                                            continue;
                                        }
                                        0x6e | 0x4e => {
                                            // Alt+Shift+N -> پنجره بعدی
                                            self.cycle_window(true);
                                            i = j + 1;
                                            continue;
                                        }
                                        0x70 | 0x50 => {
                                            // Alt+Shift+P -> پنجره قبلی
                                            self.cycle_window(false);
                                            i = j + 1;
                                            continue;
                                        }
                                        0x77 | 0x57 => {
                                            // Alt+Shift+W -> بستن پنجره فعال
                                            self.close_active_window();
                                            i = j + 1;
                                            continue;
                                        }
                                        0x71 | 0x51 => {
                                            // Alt+Shift+Q -> دیالوگ خروج
                                            self.open_exit_dialog();
                                            i = j + 1;
                                            continue;
                                        }
                                        _ => {}
                                    }
                                }
                                let is_alt_shift_mod = ((cp == 57441 || cp == 57447) && (mods & M_ALT) != 0)
                                    || ((cp == 57443 || cp == 57449) && (mods & M_SHIFT) != 0)
                                    || (cp == 32 && (mods & (M_ALT | M_SHIFT)) == (M_ALT | M_SHIFT));
                                if is_alt_shift_mod && self.second_lang.is_some() {
                                    self.toggle_lang();
                                    i = j + 1;
                                    continue;
                                }
                                if self.exit_dialog.open {
                                    match cp {
                                        27 => self.exit_dialog_escape(),
                                        13 | 10 => self.exit_dialog_activate(),
                                        9 => self.exit_dialog_move(if (mods & M_SHIFT) != 0 { -1 } else { 1 }),
                                        0x68 | 0x48 if (mods & (M_CTRL | M_ALT)) == 0 => self.exit_dialog_move(-1),
                                        0x6c | 0x4c if (mods & (M_CTRL | M_ALT)) == 0 => self.exit_dialog_move(1),
                                        _ => {}
                                    }
                                    i = j + 1;
                                    continue;
                                }
                                if self.drawer.open {
                                    match cp {
                                        27 => self.drawer_escape(),
                                        13 | 10 => self.drawer_activate(),
                                        9 => self.drawer_move(if (mods & M_SHIFT) != 0 { -1 } else { 1 }),
                                        127 | 8 => self.drawer_backspace(),
                                        _ if (mods & M_CTRL) != 0 => match cp {
                                            0x6a | 0x4a | 0x6e | 0x4e => self.drawer_move(1),
                                            0x6b | 0x4b | 0x70 | 0x50 => self.drawer_move(-1),
                                            0x75 | 0x55 => self.drawer_clear(),
                                            0x77 | 0x57 => self.drawer_del_word(),
                                            _ => {}
                                        },
                                        0x20..=0x7e if (mods & M_ALT) == 0 => {
                                            let mut b = cp as u8;
                                            if (mods & M_SHIFT) != 0 && b.is_ascii_lowercase() {
                                                b = b.to_ascii_uppercase();
                                            }
                                            self.drawer_ascii_char(b);
                                        }
                                        _ if (mods & (M_CTRL | M_ALT)) == 0 => {
                                            if let Some(ch) = std::char::from_u32(cp) {
                                                if !ch.is_control() {
                                                    self.drawer_push_char(ch);
                                                }
                                            }
                                        }
                                        _ => {}
                                    }
                                    i = j + 1;
                                    continue;
                                }
                                if cp < 128 {
                                    let b = cp as u8;
                                    if self.lang_active && (mods & (M_CTRL | M_ALT)) == 0 {
                                        if let Some(lang) = self.second_lang {
                                            if let Some((k, lmods)) = second_lang_ascii(b, lang) {
                                                self.tap(k, lmods | (mods & M_SHIFT));
                                                i = j + 1;
                                                continue;
                                            }
                                        }
                                    }
                                    if let Some((k, sh)) = ascii_key(b) {
                                        self.tap(k, mods | if sh { M_SHIFT } else { 0 });
                                    }
                                }
                                i = j + 1;
                                continue;
                            }

                            if self.exit_dialog.open {
                                match fin {
                                    b'D' | b'A' => self.exit_dialog_move(-1),
                                    b'C' | b'B' => self.exit_dialog_move(1),
                                    b'Z' => self.exit_dialog_move(-1),
                                    _ => {}
                                }
                                i = j + 1;
                                continue;
                            }
                            if self.drawer.open {
                                match fin {
                                    b'A' => self.drawer_move(-1),
                                    b'B' => self.drawer_move(1),
                                    b'Z' => {
                                        if (mods & M_ALT) != 0 && self.second_lang.is_some() {
                                            self.toggle_lang();
                                        } else {
                                            self.drawer_move(-1);
                                        }
                                    }
                                    b'~' => match nums.first().copied().unwrap_or(0) {
                                        5 => self.drawer_move(-5),
                                        6 => self.drawer_move(5),
                                        _ => {}
                                    },
                                    _ => {}
                                }
                                i = j + 1;
                                continue;
                            }
                            let code = match fin {
                                b'A' => Some(103),
                                b'B' => Some(108),
                                b'C' => Some(106),
                                b'D' => Some(105),
                                b'H' => Some(102),
                                b'F' => Some(107),
                                b'Z' => {
                                    if (mods & M_ALT) != 0 && self.second_lang.is_some() {
                                        self.toggle_lang();
                                    } else {
                                        self.tap(15, M_SHIFT);
                                    }
                                    None
                                }
                                b'~' => match nums.first().copied().unwrap_or(0) {
                                    1 | 7 => Some(102),
                                    2 => Some(110),
                                    3 => Some(111),
                                    4 | 8 => Some(107),
                                    5 => Some(104),
                                    6 => Some(109),
                                    11..=15 => Some(59 + nums[0] - 11),
                                    17..=21 => Some(64 + nums[0] - 17),
                                    23 => Some(87),
                                    24 => Some(88),
                                    _ => None,
                                },
                                _ => None,
                            };
                            if let Some(k) = code {
                                self.tap(k, mods);
                            }
                        }
                        i = j + 1;
                    }
                    Some(b'O') => {
                        self.esc_pending_at = None;
                        if let Some(&f) = buf.get(i + 2) {
                            let code = match f {
                                b'A' => Some(103),
                                b'B' => Some(108),
                                b'C' => Some(106),
                                b'D' => Some(105),
                                b'H' => Some(102),
                                b'F' => Some(107),
                                b'P' => Some(59),
                                b'Q' => Some(60),
                                b'R' => Some(61),
                                b'S' => Some(62),
                                _ => None,
                            };
                            if self.exit_dialog.open {
                                match f {
                                    b'D' | b'A' => self.exit_dialog_move(-1),
                                    b'C' | b'B' => self.exit_dialog_move(1),
                                    _ => {}
                                }
                            } else if self.drawer.open {
                                match f {
                                    b'A' => self.drawer_move(-1),
                                    b'B' => self.drawer_move(1),
                                    _ => {}
                                }
                            } else if let Some(k) = code {
                                self.tap(k, 0);
                            }
                            i += 3;
                        } else {
                            self.utf8_buf.extend_from_slice(&buf[i..]);
                            return;
                        }
                    }
                    Some(&ch) => {
                        self.esc_pending_at = None;
                        // تغییر زبان با Alt+Shift+L (تضمینی در همه ترمینال‌ها)
                        if ch == b'L' && self.second_lang.is_some() {
                            self.toggle_lang();
                            i += 2;
                            continue;
                        }
                        // کلید کلیک راست با Alt+Shift+R (فقط R بزرگ)
                        if ch == b'R' {
                            self.synthetic_right_click();
                            i += 2;
                            continue;
                        }
                        // کپی با Alt+Shift+C
                        if ch == b'C' {
                            let m = if self.active_is_terminal() { M_CTRL | M_SHIFT } else { M_CTRL };
                            self.tap(46, m);
                            i += 2;
                            continue;
                        }
                        // کات با Alt+Shift+X
                        if ch == b'X' {
                            self.tap(45, M_CTRL);
                            i += 2;
                            continue;
                        }
                        // پیست با Alt+Shift+V
                        if ch == b'V' {
                            let m = if self.active_is_terminal() { M_CTRL | M_SHIFT } else { M_CTRL };
                            self.tap(47, m);
                            i += 2;
                            continue;
                        }
                        // باز/بسته کردن App Drawer با Alt+Shift+A
                        if ch == b'A' {
                            self.toggle_drawer();
                            i += 2;
                            continue;
                        }
                        // گردش پنجره‌ها با Alt+Shift+N و Alt+Shift+P
                        if ch == b'N' {
                            self.cycle_window(true);
                            i += 2;
                            continue;
                        }
                        if ch == b'P' {
                            self.cycle_window(false);
                            i += 2;
                            continue;
                        }
                        // بستن پنجره فعال با Alt+Shift+W
                        if ch == b'W' {
                            self.close_active_window();
                            i += 2;
                            continue;
                        }
                        // دیالوگ خروج با Alt+Shift+Q (بدون تداخل با Alt+q در Emacs)
                        if ch == b'Q' {
                            self.open_exit_dialog();
                            i += 2;
                            continue;
                        }
                        // تغییر زبان با Alt+Shift+Space / Alt+Space / Alt+\ (پشتیبان ترمینال)
                        if (ch == b' ' || ch == b'\\') && self.second_lang.is_some() {
                            self.toggle_lang();
                            i += 2;
                            continue;
                        }
                        if self.exit_dialog.open {
                            if ch == 0x1b {
                                self.exit_dialog_escape();
                                i += 1;
                            } else {
                                i += 2;
                            }
                            continue;
                        }
                        if self.drawer.open {
                            self.drawer_escape();
                            i += if ch == 0x1b { 1 } else { 2 };
                            continue;
                        }
                        if let Some((k, sh)) = ascii_key(ch) {
                            self.tap(k, M_ALT | if sh { M_SHIFT } else { 0 });
                        }
                        i += if ch == 0x1b { 1 } else { 2 };
                    }
                }
                continue;
            }
            if c >= 0x80 {
                let char_len = if c & 0xE0 == 0xC0 {
                    2
                } else if c & 0xF0 == 0xE0 {
                    3
                } else if c & 0xF8 == 0xF0 {
                    4
                } else {
                    i += 1;
                    continue;
                };
                if i + char_len > buf.len() {
                    self.utf8_buf.extend_from_slice(&buf[i..]);
                    return;
                }
                if let Ok(s) = std::str::from_utf8(&buf[i..i + char_len]) {
                    if let Some(ch) = s.chars().next() {
                        if self.exit_dialog.open {
                            // نادیده گرفتن کاراکترهای متنی هنگام باز بودن دیالوگ خروج
                        } else if self.drawer.open {
                            self.drawer_push_char(ch);
                        } else if let Some((code, mods)) = unicode_key(ch) {
                            self.tap(code, mods);
                        }
                    }
                }
                i += char_len;
                continue;
            }
            if self.exit_dialog.open {
                match c {
                    0x1b => self.exit_dialog_escape(),
                    b'\r' | b'\n' => self.exit_dialog_activate(),
                    b'\t' => self.exit_dialog_move(1),
                    b'h' | b'H' => self.exit_dialog_move(-1),
                    b'l' | b'L' => self.exit_dialog_move(1),
                    _ => {}
                }
                i += 1;
                continue;
            }
            if self.drawer.open {
                match c {
                    b'\r' | b'\n' => self.drawer_activate(),
                    b'\t' => self.drawer_move(1),
                    0x7f | 0x08 => self.drawer_backspace(),
                    14 => self.drawer_move(1),
                    11 | 16 => self.drawer_move(-1),
                    21 => self.drawer_clear(),
                    23 => self.drawer_del_word(),
                    0x20..=0x7e => self.drawer_ascii_char(c),
                    _ => {}
                }
                i += 1;
                continue;
            }
            match c {
                b'\r' | b'\n' => self.tap(28, 0),
                b'\t' => self.tap(15, 0),
                0x7f | 0x08 => self.tap(14, 0),
                1..=26 => self.tap(LETTER[(c - 1) as usize], M_CTRL),
                _ => {
                    if self.lang_active {
                        if let Some(lang) = self.second_lang {
                            if let Some((k, mods)) = second_lang_ascii(c, lang) {
                                self.tap(k, mods);
                                i += 1;
                                continue;
                            }
                        }
                    }
                    if let Some((k, sh)) = ascii_key(c) {
                        self.tap(k, if sh { M_SHIFT } else { 0 });
                    }
                }
            }
            i += 1;
        }
    }
}
