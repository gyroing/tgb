//! Bilingual (FA/EN) mid-text cursor buffer with Select-All instant-replace, Home/End/Left/Right/Backspace/Delete.

#[derive(Clone, Debug, Default)]
pub struct TextBuffer {
    chars: Vec<char>,
    cursor: usize,
    pub selected_all: bool,
}

impl TextBuffer {
    pub fn from_str(s: &str) -> Self {
        let chars: Vec<char> = s.chars().collect();
        let cursor = chars.len();
        Self {
            chars,
            cursor,
            selected_all: false,
        }
    }

    pub fn set(&mut self, s: &str) {
        self.chars = s.chars().collect();
        self.cursor = self.chars.len();
        self.selected_all = false;
    }

    /// Sets text as pre-selected: first typed char, paste, or Backspace/Delete replaces the entire text instantly;
    /// Left/Right/Home/End deselects to edit in-place.
    pub fn set_selected(&mut self, s: &str) {
        self.chars = s.chars().collect();
        self.cursor = self.chars.len();
        self.selected_all = !self.chars.is_empty();
    }

    pub fn clear(&mut self) {
        self.chars.clear();
        self.cursor = 0;
        self.selected_all = false;
    }

    pub fn as_string(&self) -> String {
        self.chars.iter().collect()
    }

    pub fn with_cursor_bar(&self) -> String {
        if self.selected_all {
            return format!("[{}]", self.as_string());
        }
        let mut s = String::with_capacity(self.chars.len() * 2 + 1);
        for (i, ch) in self.chars.iter().enumerate() {
            if i == self.cursor {
                s.push('|');
            }
            s.push(*ch);
        }
        if self.cursor == self.chars.len() {
            s.push('|');
        }
        s
    }

    pub fn is_empty(&self) -> bool {
        self.chars.is_empty()
    }

    pub fn insert_char(&mut self, ch: char) {
        if self.selected_all {
            self.clear();
        }
        self.chars.insert(self.cursor, ch);
        self.cursor += 1;
    }

    pub fn insert_str(&mut self, s: &str) {
        if self.selected_all {
            self.clear();
        }
        for ch in s.chars() {
            self.chars.insert(self.cursor, ch);
            self.cursor += 1;
        }
    }

    pub fn move_left(&mut self) {
        if self.selected_all {
            self.selected_all = false;
            self.cursor = 0;
            return;
        }
        if self.cursor > 0 {
            self.cursor -= 1;
        }
    }

    pub fn move_right(&mut self) {
        if self.selected_all {
            self.selected_all = false;
            self.cursor = self.chars.len();
            return;
        }
        if self.cursor < self.chars.len() {
            self.cursor += 1;
        }
    }

    pub fn move_home(&mut self) {
        self.selected_all = false;
        self.cursor = 0;
    }

    pub fn move_end(&mut self) {
        self.selected_all = false;
        self.cursor = self.chars.len();
    }

    pub fn backspace(&mut self) {
        if self.selected_all {
            self.clear();
            return;
        }
        if self.cursor > 0 {
            self.cursor -= 1;
            self.chars.remove(self.cursor);
        }
    }

    pub fn delete(&mut self) {
        if self.selected_all {
            self.clear();
            return;
        }
        if self.cursor < self.chars.len() {
            self.chars.remove(self.cursor);
        }
    }
}
