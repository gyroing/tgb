//! 100% Native Servo AccessKit Text Overlay (ZERO JavaScript!)
//! Reads live layout bounds, text, headings, links, inputs, and media obstacles directly
//! from `servo::accesskit::TreeUpdate` and lays out crisp Persian/English terminal text
//! without touching photos or videos.

use std::collections::HashMap;
use dpi::PhysicalSize;
use servo::accesskit::{Node, NodeId, TreeUpdate};

use crate::bidi;
use crate::compositor::TextSpan;

#[derive(Clone, Copy, Debug)]
struct GridRect {
    c0: usize,
    r0: usize,
    c1: usize,
    r1: usize,
}

#[derive(Clone, Debug)]
struct A11yBlock {
    c0: usize,
    c1: usize,
    r0: usize,
    r1: usize,
    is_input: bool,
    is_focused: bool,
    is_heading: bool,
    is_link: bool,
    base_rtl: bool,
    text: String,
}

#[derive(Default)]
pub struct A11yStore {
    pub nodes: HashMap<NodeId, Node>,
    pub root: Option<NodeId>,
    pub focus: Option<NodeId>,
    pub version: u64,
}

impl A11yStore {
    pub fn apply_update(&mut self, update: TreeUpdate) {
        if let Some(tree) = update.tree {
            if self.root != Some(tree.root) {
                self.nodes.clear();
                self.root = Some(tree.root);
            }
        }
        self.focus = Some(update.focus);
        for (id, node) in update.nodes {
            self.nodes.insert(id, node);
        }
        self.version = self.version.wrapping_add(1);
    }

    pub fn clear(&mut self) {
        self.nodes.clear();
        self.root = None;
        self.focus = None;
        self.version = self.version.wrapping_add(1);
    }

    pub fn focused_is_text_input(&self) -> bool {
        let Some(fid) = self.focus else {
            return false;
        };
        let Some(node) = self.nodes.get(&fid) else {
            return false;
        };
        let role = format!("{:?}", node.role()).to_ascii_lowercase();
        role.contains("textinput")
            || role.contains("searchinput")
            || role.contains("passwordinput")
            || role.contains("emailinput")
            || role.contains("urlinput")
            || role.contains("numberinput")
            || role.contains("multiline")
    }

    /// Extracts crisp terminal text spans + clear-boxes from the live AccessKit tree.
    pub fn build_spans(
        &self,
        vp: PhysicalSize<u32>,
        cols: usize,
        view_rows: usize,
        row_offset: usize,
    ) -> Vec<TextSpan> {
        if self.nodes.is_empty() || cols < 4 || view_rows == 0 || vp.width == 0 || vp.height == 0 {
            return Vec::new();
        }

        let vw = vp.width as f64;
        let vh = vp.height as f64;
        let total_rows = row_offset + view_rows;

        let mut obstacles: Vec<GridRect> = Vec::new();
        let mut blocks: Vec<A11yBlock> = Vec::new();

        for (&id, node) in &self.nodes {
            let Some(b) = node.bounds() else {
                continue;
            };
            if b.x1 <= b.x0 || b.y1 <= b.y0 {
                continue;
            }
            if b.y1 <= 0.0 || b.y0 >= vh || b.x1 <= 0.0 || b.x0 >= vw {
                continue;
            }

            let role = format!("{:?}", node.role()).to_ascii_lowercase();
            let c0 = coord_to_grid(b.x0, vw, cols).min(cols.saturating_sub(1));
            let c1 = coord_to_grid_ceil(b.x1, vw, cols).max(c0 + 1).min(cols);
            let r0 = (row_offset + coord_to_grid(b.y0, vh, view_rows))
                .min(total_rows.saturating_sub(1));
            let r1 = (row_offset + coord_to_grid_ceil(b.y1, vh, view_rows))
                .max(r0 + 1)
                .min(total_rows);

            // Protect images, videos, and canvases so Octant graphics stay 100% intact!
            if role == "image" || role == "canvas" || role == "video" || role == "svgroot" {
                if (b.x1 - b.x0) >= 18.0 && (b.y1 - b.y0) >= 18.0 {
                    obstacles.push(GridRect { c0, r0, c1, r1 });
                }
                continue;
            }

            let is_input = role.contains("textinput")
                || role.contains("searchinput")
                || role.contains("passwordinput")
                || role.contains("emailinput")
                || role.contains("urlinput")
                || role.contains("multiline");

            // Avoid duplicating container text when children carry the actual text nodes
            let is_leaf_text = role == "textrun"
                || role == "label"
                || role == "statictext"
                || role == "inlinetextbox"
                || role == "button"
                || role == "link"
                || role == "heading"
                || is_input;
            if !is_leaf_text {
                continue;
            }
            if !is_input && !node.children().is_empty() && (role == "heading" || role == "link" || role == "button") {
                // If this container has text children, let the leaf text runs render to avoid double-drawing
                let has_text_child = node.children().iter().any(|cid| {
                    self.nodes.get(cid).map(|cn| {
                        let cr = format!("{:?}", cn.role()).to_ascii_lowercase();
                        cr == "textrun" || cr == "label" || cr == "statictext" || cr == "inlinetextbox"
                    }).unwrap_or(false)
                });
                if has_text_child {
                    continue;
                }
            }

            let raw_text = if is_input {
                node.value()
                    .filter(|s| !s.is_empty())
                    .or_else(|| node.label())
                    .unwrap_or("")
            } else {
                node.value()
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| node.label())
                    .unwrap_or("")
            };

            let cleaned: String = raw_text
                .chars()
                .map(|ch| if ch.is_control() { ' ' } else { ch })
                .collect();
            let trimmed = cleaned.trim();
            if trimmed.is_empty() && !is_input {
                continue;
            }

            let is_focused = self.focus == Some(id);
            let mut text = trimmed.to_string();
            if is_input && is_focused {
                text.push('█');
            }

            let base_rtl = text
                .chars()
                .find(|ch| bidi::is_rtl_char(*ch) || ch.is_ascii_alphabetic())
                .map(bidi::is_rtl_char)
                .unwrap_or(false);

            blocks.push(A11yBlock {
                c0,
                c1,
                r0,
                r1,
                is_input,
                is_focused,
                is_heading: role == "heading",
                is_link: role == "link",
                base_rtl,
                text,
            });
        }

        // Top-to-bottom reading order
        blocks.sort_by(|a, b| a.r0.cmp(&b.r0).then_with(|| a.c0.cmp(&b.c0)));

        let mut img_busy = vec![false; total_rows * cols];
        for obs in &obstacles {
            for r in obs.r0..obs.r1.min(total_rows) {
                for c in obs.c0..obs.c1.min(cols) {
                    img_busy[r * cols + c] = true;
                }
            }
        }
        let mut text_busy = vec![false; total_rows * cols];
        let mut spans: Vec<TextSpan> = Vec::new();

        for blk in blocks {
            if blk.r0 >= total_rows || blk.c1 <= blk.c0 {
                continue;
            }
            let words: Vec<&str> = blk.text.split_whitespace().collect();
            if words.is_empty() && !blk.is_input {
                continue;
            }

            let mut w_idx = 0usize;
            let mut cur_row = blk.r0;
            let row_end = blk.r1.min(total_rows);

            while cur_row < row_end {
                let Some((seg_c0, seg_c1)) =
                    widest_free_segment(&img_busy, &text_busy, cols, cur_row, blk.c0, blk.c1)
                else {
                    cur_row += 1;
                    continue;
                };
                let seg_w = seg_c1 - seg_c0;
                if seg_w == 0 {
                    cur_row += 1;
                    continue;
                }

                let line_logical = if words.is_empty() {
                    if blk.is_focused { "█".to_string() } else { String::new() }
                } else {
                    let (line, next_idx) = pack_words(&words, w_idx, seg_w);
                    w_idx = next_idx;
                    line
                };

                if !line_logical.is_empty() {
                    let visual = bidi::to_visual_terminal(&line_logical, blk.base_rtl);
                    let vis_len = visual.chars().count().min(seg_w);
                    let draw_col = if blk.base_rtl && vis_len < seg_w {
                        seg_c0 + (seg_w - vis_len)
                    } else {
                        seg_c0
                    };
                    for c in seg_c0..seg_c1 {
                        text_busy[cur_row * cols + c] = true;
                    }
                    let fg = if blk.is_link {
                        Some((120, 185, 255))
                    } else if blk.is_heading {
                        Some((255, 245, 210))
                    } else {
                        None
                    };
                    spans.push(TextSpan {
                        col: draw_col,
                        row: cur_row,
                        clear_c0: seg_c0,
                        clear_c1: seg_c1,
                        max_cols: seg_w,
                        text: visual,
                        fg,
                    });
                }

                cur_row += 1;
                if w_idx >= words.len() {
                    break;
                }
            }
        }

        spans
    }
}

fn coord_to_grid(v: f64, max_px: f64, max_cells: usize) -> usize {
    let frac = (v / max_px).clamp(0.0, 1.0);
    (frac * max_cells as f64).floor() as usize
}

fn coord_to_grid_ceil(v: f64, max_px: f64, max_cells: usize) -> usize {
    let frac = (v / max_px).clamp(0.0, 1.0);
    (frac * max_cells as f64).ceil() as usize
}

fn pack_words(words: &[&str], start: usize, max_cols: usize) -> (String, usize) {
    let mut out = String::new();
    let mut used = 0usize;
    let mut idx = start;
    while idx < words.len() {
        let w = words[idx];
        let wl = w.chars().count();
        let need = if used == 0 { wl } else { wl + 1 };
        if used + need > max_cols {
            if used == 0 {
                out.extend(w.chars().take(max_cols));
                return (out, idx + 1);
            }
            break;
        }
        if used > 0 {
            out.push(' ');
            used += 1;
        }
        out.push_str(w);
        used += wl;
        idx += 1;
    }
    (out, idx)
}

fn widest_free_segment(
    img_busy: &[bool],
    text_busy: &[bool],
    cols: usize,
    row: usize,
    c0: usize,
    c1: usize,
) -> Option<(usize, usize)> {
    let start = c0.min(cols);
    let end = c1.min(cols);
    if end <= start {
        return None;
    }
    let row_base = row * cols;
    let mut best: Option<(usize, usize)> = None;
    let mut cur_start: Option<usize> = None;

    for c in start..end {
        let free = !img_busy[row_base + c] && !text_busy[row_base + c];
        if free {
            if cur_start.is_none() {
                cur_start = Some(c);
            }
        } else if let Some(s) = cur_start.take() {
            if best.map(|(bs, be)| c - s > be - bs).unwrap_or(true) {
                best = Some((s, c));
            }
        }
    }
    if let Some(s) = cur_start {
        if best.map(|(bs, be)| end - s > be - bs).unwrap_or(true) {
            best = Some((s, end));
        }
    }
    best
}
