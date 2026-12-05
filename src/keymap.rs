#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum InputLang {
    En,
    Fa,
}

impl InputLang {
    pub fn toggle(&mut self) {
        *self = match *self {
            InputLang::En => InputLang::Fa,
            InputLang::Fa => InputLang::En,
        };
    }

    pub fn label(self) -> &'static str {
        match self {
            InputLang::En => "EN",
            InputLang::Fa => "FA",
        }
    }
}

/// Maps ASCII keystrokes to standard Linux `ir` (ISIRI 9147) Persian characters when FA mode is active.
/// Non-ASCII UTF-8 characters (e.g., from native Android/OS Persian keyboard) pass through unchanged.
pub fn map_char(ch: char, lang: InputLang) -> char {
    if lang == InputLang::En || !ch.is_ascii() {
        return ch;
    }
    match ch {
        // Top row digits
        '0' => '۰',
        '1' => '۱',
        '2' => '۲',
        '3' => '۳',
        '4' => '۴',
        '5' => '۵',
        '6' => '۶',
        '7' => '۷',
        '8' => '۸',
        '9' => '۹',

        // Lowercase QWERTY -> Persian (ISIRI 9147 / Linux ir)
        'q' => 'ض',
        'w' => 'ص',
        'e' => 'ث',
        'r' => 'ق',
        't' => 'ف',
        'y' => 'غ',
        'u' => 'ع',
        'i' => 'ه',
        'o' => 'خ',
        'p' => 'ح',
        '[' => 'ج',
        ']' => 'چ',
        '\\' => 'پ',

        'a' => 'ش',
        's' => 'س',
        'd' => 'ی',
        'f' => 'ب',
        'g' => 'ل',
        'h' => 'ا',
        'j' => 'ت',
        'k' => 'ن',
        'l' => 'م',
        ';' => 'ک',
        '\'' => 'گ',

        'z' => 'ظ',
        'x' => 'ط',
        'c' => 'ز',
        'v' => 'ر',
        'b' => 'ذ',
        'n' => 'د',
        'm' => 'پ',
        ',' => 'و',
        '.' => '.',
        '/' => '/',

        // Shifted keys
        'H' => 'آ',
        'C' => 'ژ',
        'V' => 'ؤ',
        'B' => 'إ',
        'N' => 'أ',
        'M' => 'ء',
        'D' => 'ئ',
        'S' => 'ئ',
        'T' => '،',
        '?' => '؟',
        '<' => '>',
        '>' => '<',
        'J' => 'ـ',
        'K' => '«',
        'L' => '»',
        'G' => 'ۀ',
        'F' => 'ة',
        'W' => 'ٌ',
        'E' => 'ٍ',
        'R' => 'ً',
        'A' => 'َ',
        'Q' => 'ْ',
        'Z' => 'ك',
        'X' => 'ي',
        ' ' => ' ',
        other => other,
    }
}
