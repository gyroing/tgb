//! 100% Native Servo AccessKit Text & Media Layout Engine (ZERO JavaScript!)
//! - Resolves AccessKit `transform()` + `scroll_x()` / `scroll_y()` offsets down the tree
//!   so scrolled text stays aligned with its exact viewport position
//! - Returns both `TextSpan`s and `MediaRect`s so `TXT` mode never renders pixel-text underneath
//! - Shapes Persian/Arabic & mixed BiDi text cleanly while protecting media elements

use std::collections::{HashMap, HashSet};
use dpi::PhysicalSize;
use servo::accesskit::{Node, NodeId, Rect, TreeUpdate};

use crate::bidi;
use crate::compositor::{MediaRect, SpanKind, TextSpan};

#[derive(Clone, Debug)]
struct TextBox {
    c0: usize,
    c1: usize,
    r0: usize,
    r1: usize,
    kind: SpanKind,
    is_input: bool,
    is_focused: bool,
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
        self.prune_unreachable();
        self.version = self.version.wrapping_add(1);
    }

    pub fn clear(&mut self) {
        self.nodes.clear();
        self.root = None;
        self.focus = None;
        self.version = self.version.wrapping_add(1);
    }

    fn prune_unreachable(&mut self) {
        let Some(root_id) = self.root else {
            return;
        };
        if !self.nodes.contains_key(&root_id) {
            return;
        }
        let mut reachable = HashSet::with_capacity(self.nodes.len());
        let mut stack = vec![root_id];
        while let Some(id) = stack.pop() {
            if reachable.insert(id) {
                if let Some(node) = self.nodes.get(&id) {
                    for &cid in node.children() {
                        if !reachable.contains(&cid) {
                            stack.push(cid);
                        }
                    }
                }
            }
        }
        if reachable.len() < self.nodes.len() {
            self.nodes.retain(|id, _| reachable.contains(id));
        }
    }

    pub fn focused_is_text_input(&self) -> bool {
        let Some(fid) = self.focus else {
            return false;
        };
        let Some(node) = self.nodes.get(&fid) else {
            return false;
        };
        is_input_role(&format!("{:?}", node.role()).to_ascii_lowercase())
    }

    pub fn build_layout(
        &self,
        vp: PhysicalSize<u32>,
        cols: usize,
        view_rows: usize,
        row_offset: usize,
        blink_on: bool,
    ) -> (Vec<TextSpan>, Vec<MediaRect>) {
        if self.nodes.is_empty() || cols < 4 || view_rows == 0 || vp.width == 0 || vp.height == 0 {
            return (Vec::new(), Vec::new());
        }

        let vw = vp.width as f64;
        let vh = vp.height as f64;
        let total_rows = row_offset + view_rows;

        let mut media_rects: Vec<MediaRect> = Vec::new();
        let mut boxes: Vec<TextBox> = Vec::new();
        let mut visited: HashSet<NodeId> = HashSet::with_capacity(self.nodes.len());

        if let Some(root_id) = self.root {
            if self.nodes.contains_key(&root_id) {
                self.collect_nodes(
                    root_id,
                    None,
                    0.0,
                    0.0,
                    SpanKind::Normal,
                    vw,
                    vh,
                    cols,
                    view_rows,
                    row_offset,
                    total_rows,
                    blink_on,
                    &mut visited,
                    &mut media_rects,
                    &mut boxes,
                );
            }
        }

        boxes.sort_by(|a, b| a.r0.cmp(&b.r0).then_with(|| a.c0.cmp(&b.c0)));

        let mut media_busy = vec![false; total_rows * cols];
        for m in &media_rects {
            for r in m.r0..m.r1.min(total_rows) {
                for c in m.c0..m.c1.min(cols) {
                    media_busy[r * cols + c] = true;
                }
            }
        }

        let mut text_busy = vec![false; total_rows * cols];
        let mut spans: Vec<TextSpan> = Vec::new();

        for bx in boxes {
            if bx.r0 >= total_rows || bx.c1 <= bx.c0 {
                continue;
            }
            let cleaned: String = bx
                .text
                .chars()
                .map(|ch| if ch.is_control() { ' ' } else { ch })
                .collect();
            let words: Vec<&str> = cleaned.split_whitespace().collect();
            if words.is_empty() && !bx.is_input {
                continue;
            }

            let base_rtl = cleaned
                .chars()
                .find(|ch| bidi::is_rtl_char(*ch) || ch.is_ascii_alphabetic())
                .map(bidi::is_rtl_char)
                .unwrap_or(false);

            let row_end = bx.r1.min(total_rows);
            let mut cur_row = bx.r0;
            let mut w_idx = 0usize;

            while cur_row < row_end {
                let Some((seg_c0, seg_c1)) =
                    widest_free_segment(&media_busy, &text_busy, cols, cur_row, bx.c0, bx.c1)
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
                    if bx.is_focused {
                        if blink_on { "█".to_string() } else { "▏".to_string() }
                    } else {
                        String::new()
                    }
                } else {
                    let (packed, next_w) = pack_words(&words, w_idx, seg_w);
                    w_idx = next_w;
                    packed
                };

                if !line_logical.is_empty() {
                    let tagged: Vec<(char, Option<usize>)> = line_logical
                        .chars()
                        .map(|ch| (ch, Some(bx.kind.to_tag())))
                        .collect();
                    let visual = bidi::to_visual_tagged(&tagged, base_rtl);
                    let vis_len = visual.len().min(seg_w);
                    let draw_col = if base_rtl && vis_len < seg_w {
                        seg_c0 + (seg_w - vis_len)
                    } else {
                        seg_c0
                    };

                    for c in seg_c0..seg_c1 {
                        text_busy[cur_row * cols + c] = true;
                    }

                    let chars: Vec<(char, SpanKind)> = visual
                        .into_iter()
                        .take(seg_w)
                        .map(|(ch, tag)| (ch, SpanKind::from_tag(tag)))
                        .collect();

                    spans.push(TextSpan {
                        col: draw_col,
                        row: cur_row,
                        clear_c0: seg_c0,
                        clear_c1: seg_c1,
                        max_cols: seg_w,
                        chars,
                    });
                }

                cur_row += 1;
                if w_idx >= words.len() {
                    break;
                }
            }
        }

        (spans, media_rects)
    }

    #[allow(clippy::too_many_arguments)]
    fn collect_nodes(
        &self,
        id: NodeId,
        inherited_bounds: Option<Rect>,
        offset_x: f64,
        offset_y: f64,
        inherited_kind: SpanKind,
        vw: f64,
        vh: f64,
        cols: usize,
        view_rows: usize,
        row_offset: usize,
        total_rows: usize,
        blink_on: bool,
        visited: &mut HashSet<NodeId>,
        media_rects: &mut Vec<MediaRect>,
        boxes: &mut Vec<TextBox>,
    ) -> bool {
        if !visited.insert(id) {
            return false;
        }
        let Some(node) = self.nodes.get(&id) else {
            return false;
        };
        let role = format!("{:?}", node.role()).to_ascii_lowercase();
        if role == "inlinetextbox" {
            return false;
        }

        let (tx, ty) = node
            .transform()
            .map(|t| {
                let c = t.as_coeffs();
                (c[4], c[5])
            })
            .unwrap_or((0.0, 0.0));
        let cur_ox = offset_x + tx;
        let cur_oy = offset_y + ty;

        let bounds = node
            .bounds()
            .map(|b| Rect {
                x0: b.x0 + cur_ox,
                y0: b.y0 + cur_oy,
                x1: b.x1 + cur_ox,
                y1: b.y1 + cur_oy,
            })
            .or(inherited_bounds);

        if is_media_role(&role) {
            if let Some(b) = bounds {
                if rect_is_visible(b, vw, vh) && (b.x1 - b.x0) >= 16.0 && (b.y1 - b.y0) >= 16.0 {
                    if let Some(gr) = rect_to_grid(b, vw, vh, cols, view_rows, row_offset, total_rows) {
                        media_rects.push(gr);
                    }
                }
            }
            return true;
        }

        let kind = if role == "link" {
            SpanKind::Link
        } else if role == "heading" {
            SpanKind::Heading
        } else if is_input_role(&role) {
            SpanKind::Input
        } else {
            inherited_kind
        };

        if is_input_role(&role) {
            if let Some(b) = bounds {
                if rect_is_visible(b, vw, vh) {
                    if let Some(gr) = rect_to_grid(b, vw, vh, cols, view_rows, row_offset, total_rows) {
                        let is_focused = self.focus == Some(id);
                        let mut txt = node
                            .value()
                            .filter(|s| !s.is_empty())
                            .or_else(|| node.label())
                            .unwrap_or("")
                            .to_string();
                        if is_focused {
                            txt.push(if blink_on { '█' } else { '▏' });
                        }
                        boxes.push(TextBox {
                            c0: gr.c0,
                            c1: gr.c1,
                            r0: gr.r0,
                            r1: gr.r1.max(gr.r0 + 1),
                            kind: SpanKind::Input,
                            is_input: true,
                            is_focused,
                            text: txt,
                        });
                        return true;
                    }
                }
            }
            return false;
        }

        let child_ox = cur_ox - node.scroll_x().unwrap_or(0.0);
        let child_oy = cur_oy - node.scroll_y().unwrap_or(0.0);

        let mut rendered_child = false;
        for &cid in node.children() {
            if self.collect_nodes(
                cid,
                bounds,
                child_ox,
                child_oy,
                kind,
                vw,
                vh,
                cols,
                view_rows,
                row_offset,
                total_rows,
                blink_on,
                visited,
                media_rects,
                boxes,
            ) {
                rendered_child = true;
            }
        }

        if !rendered_child && is_text_capable_role(&role) {
            let txt = node
                .value()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| node.label())
                .unwrap_or("")
                .trim();
            if !txt.is_empty() {
                if let Some(b) = bounds {
                    if rect_is_visible(b, vw, vh) {
                        if let Some(gr) = rect_to_grid(b, vw, vh, cols, view_rows, row_offset, total_rows) {
                            boxes.push(TextBox {
                                c0: gr.c0,
                                c1: gr.c1,
                                r0: gr.r0,
                                r1: gr.r1.max(gr.r0 + 1),
                                kind,
                                is_input: false,
                                is_focused: false,
                                text: txt.to_string(),
                            });
                            return true;
                        }
                    }
                }
            }
        }

        rendered_child
    }
}

fn is_media_role(role: &str) -> bool {
    matches!(role, "image" | "canvas" | "video" | "svgroot" | "graphicsdocument")
}

fn is_input_role(role: &str) -> bool {
    role.contains("textinput")
        || role.contains("searchinput")
        || role.contains("passwordinput")
        || role.contains("emailinput")
        || role.contains("urlinput")
        || role.contains("numberinput")
        || role.contains("multiline")
}

fn is_text_capable_role(role: &str) -> bool {
    matches!(
        role,
        "textrun"
            | "statictext"
            | "label"
            | "heading"
            | "link"
            | "button"
            | "paragraph"
            | "listitem"
            | "caption"
            | "code"
            | "pre"
            | "blockquote"
            | "cell"
            | "gridcell"
            | "columnheader"
            | "rowheader"
    )
}

fn rect_is_visible(b: Rect, vw: f64, vh: f64) -> bool {
    b.x1 > b.x0 && b.y1 > b.y0 && b.y1 > 0.0 && b.y0 < vh && b.x1 > 0.0 && b.x0 < vw
}

fn rect_to_grid(
    b: Rect,
    vw: f64,
    vh: f64,
    cols: usize,
    view_rows: usize,
    row_offset: usize,
    total_rows: usize,
) -> Option<MediaRect> {
    let c0 = coord_to_grid(b.x0, vw, cols).min(cols.saturating_sub(1));
    let c1 = coord_to_grid_ceil(b.x1, vw, cols).max(c0 + 1).min(cols);
    let r0 = (row_offset + coord_to_grid(b.y0, vh, view_rows)).min(total_rows.saturating_sub(1));
    let r1 = (row_offset + coord_to_grid_ceil(b.y1, vh, view_rows))
        .max(r0 + 1)
        .min(total_rows);
    if c1 > c0 && r1 > r0 {
        Some(MediaRect { c0, r0, c1, r1 })
    } else {
        None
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
    media_busy: &[bool],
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
        let free = !media_busy[row_base + c] && !text_busy[row_base + c];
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
