/// Pure-Rust Persian/Arabic contextual shaper + BiDi visual reorderer with per-character link tagging.
/// - Handles all Persian letters including پ چ ژ گ ک ی ۀ and Lam-Alef ligatures + ZWNJ (نیم‌فاصله)
/// - Keeps Persian/Arabic/ASCII numbers & dates/decimals strictly LTR
/// - Carries per-character `Option<usize>` link tags cleanly through shaping and visual reordering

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
        'ۀ' => Forms { iso: '\u{FBA4}', fin: '\u{FBA5}', ini: None, med: None },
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

fn is_ignored_mark(ch: char) -> bool {
    let c = ch as u32;
    (0x064B..=0x065F).contains(&c)
        || c == 0x0670
        || matches!(
            c,
            0x200E | 0x200F | 0x202A..=0x202E | 0x2066..=0x2069 | 0xFEFF
        )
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

fn shape_tagged(input: &[(char, Option<usize>)]) -> Vec<(char, Option<usize>)> {
    let chars: Vec<(char, Option<usize>)> = input
        .iter()
        .copied()
        .filter(|&(c, _)| !is_ignored_mark(c))
        .collect();
    let mut out = Vec::with_capacity(chars.len());
    let mut i = 0;

    while i < chars.len() {
        let (ch, tag) = chars[i];
        if ch == '\u{200C}' {
            i += 1;
            continue;
        }

        let prev_connects = i > 0 && connects_left(chars[i - 1].0);

        if ch == 'ل' && i + 1 < chars.len() {
            if let Some(lig) = lam_alef(chars[i + 1].0, prev_connects) {
                out.push((lig, tag.or(chars[i + 1].1)));
                i += 2;
                continue;
            }
        }

        if let Some(f) = forms_of(ch) {
            let next_joins = i + 1 < chars.len() && is_arabic_letter(chars[i + 1].0);
            let shaped = match (prev_connects, next_joins) {
                (true, true) => f.med.unwrap_or(f.fin),
                (true, false) => f.fin,
                (false, true) => f.ini.unwrap_or(f.iso),
                (false, false) => f.iso,
            };
            out.push((shaped, tag));
        } else {
            out.push((ch, tag));
        }
        i += 1;
    }
    out
}

pub fn to_visual_tagged(
    input: &[(char, Option<usize>)],
    base_rtl: bool,
) -> Vec<(char, Option<usize>)> {
    if !input.iter().any(|&(c, _)| is_rtl_char(c)) {
        return input
            .iter()
            .copied()
            .filter(|&(c, _)| !is_ignored_mark(c) && c != '\u{200C}')
            .collect();
    }

    let shaped = shape_tagged(input);

    let mut runs: Vec<(bool, Vec<(char, Option<usize>)>)> = Vec::new();
    let mut cur_rtl = base_rtl;
    let mut cur: Vec<(char, Option<usize>)> = Vec::new();
    let mut pending_neutral: Vec<(char, Option<usize>)> = Vec::new();

    for (ch, tag) in shaped {
        let strong = if is_rtl_char(ch) {
            Some(true)
        } else if ch.is_ascii_alphanumeric() || is_rtl_digit(ch) {
            Some(false)
        } else {
            None
        };

        match strong {
            None => {
                pending_neutral.push((ch, tag));
            }
            Some(dir) => {
                if cur.is_empty() {
                    cur_rtl = dir;
                    if !pending_neutral.is_empty() {
                        if dir == base_rtl {
                            cur.append(&mut pending_neutral);
                        } else {
                            runs.push((base_rtl, std::mem::take(&mut pending_neutral)));
                        }
                    }
                    cur.push((ch, tag));
                } else if dir == cur_rtl {
                    cur.append(&mut pending_neutral);
                    cur.push((ch, tag));
                } else {
                    runs.push((cur_rtl, std::mem::take(&mut cur)));
                    if !pending_neutral.is_empty() {
                        runs.push((base_rtl, std::mem::take(&mut pending_neutral)));
                    }
                    cur_rtl = dir;
                    cur.push((ch, tag));
                }
            }
        }
    }

    if !cur.is_empty() {
        if cur_rtl == base_rtl {
            cur.append(&mut pending_neutral);
        }
        runs.push((cur_rtl, cur));
    }
    if !pending_neutral.is_empty() {
        runs.push((base_rtl, pending_neutral));
    }

    if base_rtl {
        runs.reverse();
    }

    let mut visual = Vec::with_capacity(input.len());
    for (is_rtl, run) in runs {
        if is_rtl {
            for (ch, tag) in run.into_iter().rev() {
                visual.push((mirror_bracket(ch), tag));
            }
        } else {
            visual.extend(run);
        }
    }
    visual
}

#[allow(dead_code)]
pub fn to_visual_terminal(input: &str, base_rtl: bool) -> String {
    let tagged: Vec<(char, Option<usize>)> = input.chars().map(|c| (c, None)).collect();
    to_visual_tagged(&tagged, base_rtl)
        .into_iter()
        .map(|(c, _)| c)
        .collect()
}
