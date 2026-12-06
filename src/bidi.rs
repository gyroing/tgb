/// Pure-Rust Persian/Arabic contextual shaper + BiDi visual reorderer for terminal UTF-8 cells.
/// Preserves LTR order for Persian/Arabic/ASCII numbers and clean spacing between mixed RTL/LTR runs.

#[derive(Clone, Copy)]
struct Forms {
    iso: char,
    fin: char,
    ini: Option<char>,
    med: Option<char>,
}

fn forms_of(ch: char) -> Option<Forms> {
    let f = match ch {
        'آ' => Forms { iso: '\u{FE81}', fin: '\u{FE82}', ini: None, med: None },
        'أ' => Forms { iso: '\u{FE83}', fin: '\u{FE84}', ini: None, med: None },
        'ؤ' => Forms { iso: '\u{FE85}', fin: '\u{FE86}', ini: None, med: None },
        'إ' => Forms { iso: '\u{FE87}', fin: '\u{FE88}', ini: None, med: None },
        'ئ' => Forms { iso: '\u{FE89}', fin: '\u{FE8A}', ini: Some('\u{FE8B}'), med: Some('\u{FE8C}') },
        'ا' => Forms { iso: '\u{FE8D}', fin: '\u{FE8E}', ini: None, med: None },
        'ب' => Forms { iso: '\u{FE8F}', fin: '\u{FE90}', ini: Some('\u{FE91}'), med: Some('\u{FE92}') },
        'پ' => Forms { iso: '\u{FB56}', fin: '\u{FB57}', ini: Some('\u{FB58}'), med: Some('\u{FB59}') },
        'ة' => Forms { iso: '\u{FE93}', fin: '\u{FE94}', ini: None, med: None },
        'ت' => Forms { iso: '\u{FE95}', fin: '\u{FE96}', ini: Some('\u{FE97}'), med: Some('\u{FE98}') },
        'ث' => Forms { iso: '\u{FE99}', fin: '\u{FE9A}', ini: Some('\u{FE9B}'), med: Some('\u{FE9C}') },
        'ج' => Forms { iso: '\u{FE9D}', fin: '\u{FE9E}', ini: Some('\u{FE9F}'), med: Some('\u{FEA0}') },
        'چ' => Forms { iso: '\u{FB7A}', fin: '\u{FB7B}', ini: Some('\u{FB7C}'), med: Some('\u{FB7D}') },
        'ح' => Forms { iso: '\u{FEA1}', fin: '\u{FEA2}', ini: Some('\u{FEA3}'), med: Some('\u{FEA4}') },
        'خ' => Forms { iso: '\u{FEA5}', fin: '\u{FEA6}', ini: Some('\u{FEA7}'), med: Some('\u{FEA8}') },
        'د' => Forms { iso: '\u{FEA9}', fin: '\u{FEAA}', ini: None, med: None },
        'ذ' => Forms { iso: '\u{FEAB}', fin: '\u{FEAC}', ini: None, med: None },
        'ر' => Forms { iso: '\u{FEAD}', fin: '\u{FEAE}', ini: None, med: None },
        'ز' => Forms { iso: '\u{FEAF}', fin: '\u{FEB0}', ini: None, med: None },
        'ژ' => Forms { iso: '\u{FB8A}', fin: '\u{FB8B}', ini: None, med: None },
        'س' => Forms { iso: '\u{FEB1}', fin: '\u{FEB2}', ini: Some('\u{FEB3}'), med: Some('\u{FEB4}') },
        'ش' => Forms { iso: '\u{FEB5}', fin: '\u{FEB6}', ini: Some('\u{FEB7}'), med: Some('\u{FEB8}') },
        'ص' => Forms { iso: '\u{FEB9}', fin: '\u{FEBA}', ini: Some('\u{FEBB}'), med: Some('\u{FEBC}') },
        'ض' => Forms { iso: '\u{FEBD}', fin: '\u{FEBE}', ini: Some('\u{FEBF}'), med: Some('\u{FEC0}') },
        'ط' => Forms { iso: '\u{FEC1}', fin: '\u{FEC2}', ini: Some('\u{FEC3}'), med: Some('\u{FEC4}') },
        'ظ' => Forms { iso: '\u{FEC5}', fin: '\u{FEC6}', ini: Some('\u{FEC7}'), med: Some('\u{FEC8}') },
        'ع' => Forms { iso: '\u{FEC9}', fin: '\u{FECA}', ini: Some('\u{FECB}'), med: Some('\u{FECC}') },
        'غ' => Forms { iso: '\u{FECD}', fin: '\u{FECE}', ini: Some('\u{FECF}'), med: Some('\u{FED0}') },
        'ف' => Forms { iso: '\u{FED1}', fin: '\u{FED2}', ini: Some('\u{FED3}'), med: Some('\u{FED4}') },
        'ق' => Forms { iso: '\u{FED5}', fin: '\u{FED6}', ini: Some('\u{FED7}'), med: Some('\u{FED8}') },
        'ك' => Forms { iso: '\u{FED9}', fin: '\u{FEDA}', ini: Some('\u{FEDB}'), med: Some('\u{FEDC}') },
        'ک' => Forms { iso: '\u{FB8E}', fin: '\u{FB8F}', ini: Some('\u{FB90}'), med: Some('\u{FB91}') },
        'گ' => Forms { iso: '\u{FB92}', fin: '\u{FB93}', ini: Some('\u{FB94}'), med: Some('\u{FB95}') },
        'ل' => Forms { iso: '\u{FEDD}', fin: '\u{FEDE}', ini: Some('\u{FEDF}'), med: Some('\u{FEE0}') },
        'م' => Forms { iso: '\u{FEE1}', fin: '\u{FEE2}', ini: Some('\u{FEE3}'), med: Some('\u{FEE4}') },
        'ن' => Forms { iso: '\u{FEE5}', fin: '\u{FEE6}', ini: Some('\u{FEE7}'), med: Some('\u{FEE8}') },
        'ه' => Forms { iso: '\u{FEE9}', fin: '\u{FEEA}', ini: Some('\u{FEEB}'), med: Some('\u{FEEC}') },
        'و' => Forms { iso: '\u{FEED}', fin: '\u{FEEE}', ini: None, med: None },
        'ى' => Forms { iso: '\u{FEEF}', fin: '\u{FEF0}', ini: None, med: None },
        'ي' => Forms { iso: '\u{FEF1}', fin: '\u{FEF2}', ini: Some('\u{FEF3}'), med: Some('\u{FEF4}') },
        'ی' => Forms { iso: '\u{FBFC}', fin: '\u{FBFD}', ini: Some('\u{FBFE}'), med: Some('\u{FBFF}') },
        _ => return None,
    };
    Some(f)
}

fn connects_left(ch: char) -> bool {
    forms_of(ch).and_then(|f| f.ini).is_some()
}

fn is_arabic_letter(ch: char) -> bool {
    forms_of(ch).is_some()
}

fn is_rtl_digit(ch: char) -> bool {
    let c = ch as u32;
    (0x0660..=0x0669).contains(&c) || (0x06F0..=0x06F9).contains(&c)
}

pub fn is_rtl_char(ch: char) -> bool {
    if is_rtl_digit(ch) {
        return false;
    }
    let c = ch as u32;
    (0x0590..=0x08FF).contains(&c)
        || (0xFB50..=0xFDFF).contains(&c)
        || (0xFE70..=0xFEFF).contains(&c)
}

fn is_diacritic(ch: char) -> bool {
    let c = ch as u32;
    (0x064B..=0x065F).contains(&c) || c == 0x0670
}

fn lam_alef(alef: char, prev_connects: bool) -> Option<char> {
    let (iso, fin) = match alef {
        'آ' => ('\u{FEF5}', '\u{FEF6}'),
        'أ' => ('\u{FEF7}', '\u{FEF8}'),
        'إ' => ('\u{FEF9}', '\u{FEFA}'),
        'ا' => ('\u{FEFB}', '\u{FEFC}'),
        _ => return None,
    };
    Some(if prev_connects { fin } else { iso })
}

fn shape_arabic(input: &str) -> String {
    let chars: Vec<char> = input.chars().filter(|&c| !is_diacritic(c)).collect();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;

    while i < chars.len() {
        let ch = chars[i];
        if ch == '\u{200C}' {
            i += 1;
            continue;
        }

        let prev_connects = i > 0 && connects_left(chars[i - 1]);

        if ch == 'ل' && i + 1 < chars.len() {
            if let Some(lig) = lam_alef(chars[i + 1], prev_connects) {
                out.push(lig);
                i += 2;
                continue;
            }
        }

        if let Some(f) = forms_of(ch) {
            let next_joins = i + 1 < chars.len() && is_arabic_letter(chars[i + 1]);
            let shaped = match (prev_connects, next_joins) {
                (true, true) => f.med.unwrap_or(f.fin),
                (true, false) => f.fin,
                (false, true) => f.ini.unwrap_or(f.iso),
                (false, false) => f.iso,
            };
            out.push(shaped);
        } else {
            out.push(ch);
        }
        i += 1;
    }
    out
}

fn mirror_bracket(ch: char) -> char {
    match ch {
        '(' => ')',
        ')' => '(',
        '[' => ']',
        ']' => '[',
        '{' => '}',
        '}' => '{',
        '<' => '>',
        '>' => '<',
        '«' => '»',
        '»' => '«',
        _ => ch,
    }
}

pub fn to_visual_terminal(input: &str, base_rtl: bool) -> String {
    if !input.chars().any(is_rtl_char) {
        return input.to_string();
    }

    let shaped = shape_arabic(input);

    // Split into strong directional runs, isolating boundary spaces cleanly so mixed RTL/LTR never drops or doubles spaces
    let mut runs: Vec<(bool, String)> = Vec::new();
    let mut cur_rtl = base_rtl;
    let mut cur = String::new();
    let mut pending_neutral = String::new();

    for ch in shaped.chars() {
        let strong = if is_rtl_char(ch) {
            Some(true)
        } else if ch.is_ascii_alphanumeric() || is_rtl_digit(ch) {
            Some(false)
        } else {
            None
        };

        match strong {
            None => {
                pending_neutral.push(ch);
            }
            Some(dir) => {
                if cur.is_empty() {
                    cur_rtl = dir;
                    if !pending_neutral.is_empty() {
                        if dir == base_rtl {
                            cur.push_str(&pending_neutral);
                        } else {
                            runs.push((base_rtl, std::mem::take(&mut pending_neutral)));
                        }
                        pending_neutral.clear();
                    }
                    cur.push(ch);
                } else if dir == cur_rtl {
                    cur.push_str(&pending_neutral);
                    pending_neutral.clear();
                    cur.push(ch);
                } else {
                    runs.push((cur_rtl, std::mem::take(&mut cur)));
                    if !pending_neutral.is_empty() {
                        runs.push((base_rtl, std::mem::take(&mut pending_neutral)));
                    }
                    cur_rtl = dir;
                    cur.push(ch);
                }
            }
        }
    }

    if !cur.is_empty() {
        if cur_rtl == base_rtl {
            cur.push_str(&pending_neutral);
            pending_neutral.clear();
        }
        runs.push((cur_rtl, cur));
    }
    if !pending_neutral.is_empty() {
        runs.push((base_rtl, pending_neutral));
    }

    if base_rtl {
        runs.reverse();
    }

    let mut visual = String::with_capacity(shaped.len());
    for (is_rtl, run) in runs {
        if is_rtl {
            for ch in run.chars().rev() {
                visual.push(mirror_bracket(ch));
            }
        } else {
            visual.push_str(&run);
        }
    }
    visual
}
