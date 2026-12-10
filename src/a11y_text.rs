//! 100% Native Servo AccessKit Text Layout Engine (v7.3 Overhaul)
//! - Full 2D Affine matrix composition (handles translation, zoom, and DPI scale accurately)
//! - Strict `is_hidden()` subtree pruning & `clips_children()` viewport/container clipping
//! - Exact `InlineTextBox` per-line bounding boxes (falls back to TextRun/StaticText/Label)
//! - Clean 2D cell-occupancy placement preserving true webpage (col, row) positions
//! - Proper Persian/Arabic BiDi shaping & right-alignment inside element bounds

use std::collections::{HashMap, HashSet};
use dpi::PhysicalSize;
use servo::accesskit::{Node, NodeId, Rect, TreeUpdate};

use crate::bidi;
use crate::compositor::{SpanKind, TextSpan};

#[derive(Clone, Debug)]
struct TextItem {
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    c0: usize,
    c1: usize,
    r0: usize,
    r1: usize,
    mid_row: usize,
    kind: SpanKind,
    is_input: bool,
    is_focused: bool,
    single_line: bool,
    text: String,
}

#[derive(Default)]
pub struct A11yStore {
    pub nodes: HashMap<NodeId, Node>,
    pub root: Option<NodeId>,
    pub focus: Option<NodeId>,
    pub version: u64,
}

#[inline]
fn identity_affine() -> [f64; 6] {
    [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]
}

#[inline]
fn mul_affine(p: [f64; 6], l: [f64; 6]) -> [f64; 6] {
    [
        p[0] * l[0] + p[2] * l[1],
        p[1] * l[0] + p[3] * l[1],
        p[0] * l[2] + p[2] * l[3],
        p[1] * l[2] + p[3] * l[3],
        p[0] * l[4] + p[2] * l[5] + p[4],
        p[1] * l[4] + p[3] * l[5] + p[5],
    ]
}

#[inline]
fn translate_affine(m: [f64; 6], dx: f64, dy: f64) -> [f64; 6] {
    mul_affine(m, [1.0, 0.0, 0.0, 1.0, dx, dy])
}

#[inline]
fn transform_rect(m: [f64; 6], r: Rect) -> Rect {
    let pts = [(r.x0, r.y0), (r.x1, r.y0), (r.x0, r.y1), (r.x1, r.y1)];
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for (x, y) in pts {
        let nx = m[0] * x + m[2] * y + m[4];
        let ny = m[1] * x + m[3] * y + m[5];
        if nx < min_x { min_x = nx; }
        if ny < min_y { min_y = ny; }
        if nx > max_x { max_x = nx; }
        if ny > max_y { max_y = ny; }
    }
    Rect {
        x0: min_x,
        y0: min_y,
        x1: max_x,
        y1: max_y,
    }
}

#[inline]
fn intersect_rect(a: Rect, b: Rect) -> Option<Rect> {
    let x0 = a.x0.max(b.x0);
    let y0 = a.y0.max(b.y0);
    let x1 = a.x1.min(b.x1);
    let y1 = a.y1.min(b.y1);
    if x1 > x0 + 0.5 && y1 > y0 + 0.5 {
        Some(Rect { x0, y0, x1, y1 })
    } else {
        None
    }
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
    ) -> Vec<TextSpan> {
        if self.nodes.is_empty() || cols < 4 || view_rows == 0 || vp.width == 0 || vp.height == 0 {
            return Vec::new();
        }

        let vw = vp.width as f64;
        let vh = vp.height as f64;
        let total_rows = row_offset + view_rows;
        let vp_rect = Rect {
            x0: 0.0,
            y0: 0.0,
            x1: vw,
            y1: vh,
        };

        let mut items: Vec<TextItem> = Vec::new();
        let mut visited: HashSet<NodeId> = HashSet::with_capacity(self.nodes.len());

        if let Some(root_id) = self.root {
            if self.nodes.contains_key(&root_id) {
                self.collect_nodes(
                    root_id,
                    None,
                    identity_affine(),
                    vp_rect,
                    SpanKind::Normal,
                    vw,
                    vh,
                    cols,
                    view_rows,
                    row_offset,
                    total_rows,
                    blink_on,
                    &mut visited,
                    &mut items,
                );
            }
        }

        // Sort top-to-bottom by exact pixel y0 (bucketed to cell row), then left-to-right by x0
        items.sort_by(|a, b| {
            a.mid_row
                .cmp(&b.mid_row)
                .then_with(|| a.c0.cmp(&b.c0))
                .then_with(|| a.x0.partial_cmp(&b.x0).unwrap_or(std::cmp::Ordering::Equal))
        });

        let mut busy = vec![false; total_rows * cols];
        let mut spans: Vec<TextSpan> = Vec::new();

        for item in items {
            if item.r0 >= total_rows || item.c1 <= item.c0 {
                continue;
            }
            let cleaned: String = item
                .text
                .chars()
                .map(|ch| if ch.is_control() { ' ' } else { ch })
                .collect();
            let words: Vec<&str> = cleaned.split_whitespace().collect();
            if words.is_empty() && !item.is_input {
                continue;
            }

            let base_rtl = cleaned
                .chars()
                .find(|ch| bidi::is_rtl_char(*ch) || ch.is_ascii_alphabetic())
                .map(bidi::is_rtl_char)
                .unwrap_or(false);

            let row_end = item.r1.min(total_rows);

            if item.single_line || row_end <= item.r0 + 1 {
                // Single-line item: place at its exact visual row (mid_row), falling back to +1 only if inside box
                let mut target_row = item.mid_row.clamp(row_offset, total_rows - 1);
                if !is_range_free(&busy, cols, target_row, item.c0, (item.c0 + 2).min(item.c1)) {
                    if target_row + 1 < row_end
                        && is_range_free(&busy, cols, target_row + 1, item.c0, (item.c0 + 2).min(item.c1))
                    {
                        target_row += 1;
                    } else if target_row > row_offset
                        && target_row - 1 >= item.r0
                        && is_range_free(&busy, cols, target_row - 1, item.c0, (item.c0 + 2).min(item.c1))
                    {
                        target_row -= 1;
                    } else {
                        continue;
                    }
                }

                let line_logical = if words.is_empty() {
                    if item.is_focused {
                        if blink_on { "█".to_string() } else { "▏".to_string() }
                    } else {
                        String::new()
                    }
                } else {
                    words.join(" ")
                };
                if line_logical.is_empty() {
                    continue;
                }

                let tagged: Vec<(char, Option<usize>)> = line_logical
                    .chars()
                    .map(|ch| (ch, Some(item.kind.to_tag())))
                    .collect();
                let visual = bidi::to_visual_tagged(&tagged, base_rtl);
                let desired_len = visual.len();

                // Allow gentle extension into adjacent free cells if monospace text is slightly wider than CSS box
                let (avail_c0, avail_c1) =
                    contiguous_free_around(&busy, cols, target_row, item.c0, item.c1, desired_len, base_rtl);
                let avail_w = avail_c1.saturating_sub(avail_c0);
                if avail_w == 0 {
                    continue;
                }

                let vis_len = desired_len.min(avail_w);
                let draw_col = if base_rtl {
                    avail_c1.saturating_sub(vis_len)
                } else {
                    avail_c0
                };

                let mut chars: Vec<(char, SpanKind)> = visual
                    .into_iter()
                    .take(vis_len)
                    .map(|(ch, tag)| (ch, SpanKind::from_tag(tag)))
                    .collect();
                if desired_len > avail_w && avail_w >= 2 {
                    if base_rtl {
                        chars[0].0 = '…';
                    } else if let Some(last) = chars.last_mut() {
                        last.0 = '…';
                    }
                }

                let mark_c0 = draw_col.min(item.c0);
                let mark_c1 = (draw_col + chars.len()).max(item.c1).min(avail_c1);
                for c in mark_c0..mark_c1 {
                    busy[target_row * cols + c] = true;
                }

                spans.push(TextSpan {
                    col: draw_col,
                    row: target_row,
                    box_c0: item.c0,
                    box_c1: item.c1.max(draw_col + chars.len()).min(cols),
                    kind: item.kind,
                    chars,
                });
            } else {
                // Multi-line block: wrap words strictly inside [item.c0..item.c1) across rows r0..row_end
                let mut cur_row = item.r0.max(row_offset);
                let mut w_idx = 0usize;

                while cur_row < row_end && (w_idx < words.len() || (words.is_empty() && item.is_input)) {
                    let (seg_c0, seg_c1) =
                        free_prefix_in_box(&busy, cols, cur_row, item.c0, item.c1, base_rtl);
                    let seg_w = seg_c1.saturating_sub(seg_c0);
                    if seg_w < 2 {
                        cur_row += 1;
                        continue;
                    }

                    let line_logical = if words.is_empty() {
                        if item.is_focused {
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
                            .map(|ch| (ch, Some(item.kind.to_tag())))
                            .collect();
                        let visual = bidi::to_visual_tagged(&tagged, base_rtl);
                        let vis_len = visual.len().min(seg_w);
                        let draw_col = if base_rtl {
                            seg_c1.saturating_sub(vis_len)
                        } else {
                            seg_c0
                        };

                        for c in draw_col..(draw_col + vis_len).min(cols) {
                            busy[cur_row * cols + c] = true;
                        }

                        let chars: Vec<(char, SpanKind)> = visual
                            .into_iter()
                            .take(vis_len)
                            .map(|(ch, tag)| (ch, SpanKind::from_tag(tag)))
                            .collect();

                        spans.push(TextSpan {
                            col: draw_col,
                            row: cur_row,
                            box_c0: seg_c0,
                            box_c1: seg_c1,
                            kind: item.kind,
                            chars,
                        });
                    }

                    cur_row += 1;
                    if words.is_empty() {
                        break;
                    }
                }
            }
        }

        spans
    }

    #[allow(clippy::too_many_arguments)]
    fn collect_nodes(
        &self,
        id: NodeId,
        inherited_bounds: Option<Rect>,
        parent_affine: [f64; 6],
        clip_rect: Rect,
        inherited_kind: SpanKind,
        vw: f64,
        vh: f64,
        cols: usize,
        view_rows: usize,
        row_offset: usize,
        total_rows: usize,
        blink_on: bool,
        visited: &mut HashSet<NodeId>,
        items: &mut Vec<TextItem>,
    ) -> bool {
        if !visited.insert(id) {
            return false;
        }
        let Some(node) = self.nodes.get(&id) else {
            return false;
        };

        // 1. Skip hidden subtrees completely!
        if node.is_hidden() {
            return false;
        }

        let role = format!("{:?}", node.role()).to_ascii_lowercase();

        // 2. Compose full 2D Affine transform
        let cur_affine = if let Some(t) = node.transform() {
            mul_affine(parent_affine, t.as_coeffs())
        } else {
            parent_affine
        };

        // 3. Transform local bounds into viewport space
        let world_bounds = node
            .bounds()
            .map(|b| transform_rect(cur_affine, b))
            .or(inherited_bounds);

        // 4. Propagate clips_children() clipping rectangle
        let next_clip = if node.clips_children() {
            if let Some(wb) = world_bounds {
                match intersect_rect(clip_rect, wb) {
                    Some(c) => c,
                    None => return false, // Entire clipped container is offscreen
                }
            } else {
                clip_rect
            }
        } else {
            clip_rect
        };

        // 5. Media nodes: show clean subtle [IMG] placeholder only if visible & has meaningful size
        if is_media_role(&role) {
            if let Some(wb) = world_bounds {
                if let Some(vis) = intersect_rect(wb, next_clip) {
                    if (vis.x1 - vis.x0) >= 24.0 && (vis.y1 - vis.y0) >= 18.0 {
                        if let Some((c0, c1, r0, r1, mid_row)) =
                            rect_to_cells(vis, vw, vh, cols, view_rows, row_offset, total_rows)
                        {
                            let alt = node.label().unwrap_or("").trim();
                            let txt = if alt.is_empty() {
                                "[IMG]".to_string()
                            } else {
                                format!("[IMG: {}]", alt.chars().take(24).collect::<String>())
                            };
                            items.push(TextItem {
                                x0: vis.x0,
                                y0: vis.y0,
                                x1: vis.x1,
                                y1: vis.y1,
                                c0,
                                c1,
                                r0,
                                r1,
                                mid_row,
                                kind: SpanKind::MediaPlaceholder,
                                is_input: false,
                                is_focused: false,
                                single_line: true,
                                text: txt,
                            });
                            return true;
                        }
                    }
                }
            }
            return false;
        }

        let kind = if role == "link" {
            SpanKind::Link
        } else if role == "heading" {
            SpanKind::Heading
        } else if role == "button" {
            SpanKind::Button
        } else if is_input_role(&role) {
            SpanKind::Input
        } else {
            inherited_kind
        };

        // 6. Input controls
        if is_input_role(&role) {
            if let Some(wb) = world_bounds {
                if let Some(vis) = intersect_rect(wb, next_clip) {
                    if let Some((c0, c1, r0, r1, mid_row)) =
                        rect_to_cells(vis, vw, vh, cols, view_rows, row_offset, total_rows)
                    {
                        let is_focused = self.focus == Some(id);
                        let raw = node
                            .value()
                            .filter(|s| !s.is_empty())
                            .or_else(|| node.label())
                            .unwrap_or("");
                        let mut txt = if raw.is_empty() {
                            if is_focused {
                                String::new()
                            } else {
                                "[...]".to_string()
                            }
                        } else {
                            raw.to_string()
                        };
                        if is_focused {
                            txt.push(if blink_on { '█' } else { '▏' });
                        }
                        items.push(TextItem {
                            x0: vis.x0,
                            y0: vis.y0,
                            x1: vis.x1,
                            y1: vis.y1,
                            c0,
                            c1,
                            r0,
                            r1,
                            mid_row,
                            kind: SpanKind::Input,
                            is_input: true,
                            is_focused,
                            single_line: !role.contains("multiline"),
                            text: txt,
                        });
                        return true;
                    }
                }
            }
            return false;
        }

        // 7. Apply scroll offset in local space before visiting children
        let sx = node.scroll_x().unwrap_or(0.0);
        let sy = node.scroll_y().unwrap_or(0.0);
        let child_affine = if sx != 0.0 || sy != 0.0 {
            translate_affine(cur_affine, -sx, -sy)
        } else {
            cur_affine
        };

        // 8. Recurse into children (including InlineTextBox which gives exact per-line rects!)
        let mut rendered_child = false;
        for &cid in node.children() {
            if self.collect_nodes(
                cid,
                world_bounds,
                child_affine,
                next_clip,
                kind,
                vw,
                vh,
                cols,
                view_rows,
                row_offset,
                total_rows,
                blink_on,
                visited,
                items,
            ) {
                rendered_child = true;
            }
        }

        // 9. Leaf text node (or InlineTextBox, or button/link without child text nodes)
        if !rendered_child && (role == "inlinetextbox" || is_text_capable_role(&role)) {
            let txt = node
                .value()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| node.label())
                .unwrap_or("")
                .trim();
            if !txt.is_empty() {
                if let Some(wb) = world_bounds {
                    if let Some(vis) = intersect_rect(wb, next_clip) {
                        if let Some((c0, c1, r0, r1, mid_row)) =
                            rect_to_cells(vis, vw, vh, cols, view_rows, row_offset, total_rows)
                        {
                            let is_single = role == "inlinetextbox" || r1 <= r0 + 1;
                            let display_txt = if kind == SpanKind::Button && !txt.starts_with('[') {
                                format!("[{}]", txt)
                            } else {
                                txt.to_string()
                            };
                            items.push(TextItem {
                                x0: vis.x0,
                                y0: vis.y0,
                                x1: vis.x1,
                                y1: vis.y1,
                                c0,
                                c1,
                                r0,
                                r1,
                                mid_row,
                                kind,
                                is_input: false,
                                is_focused: false,
                                single_line: is_single,
                                text: display_txt,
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
            | "tab"
            | "menuitem"
    )
}

fn rect_to_cells(
    b: Rect,
    vw: f64,
    vh: f64,
    cols: usize,
    view_rows: usize,
    row_offset: usize,
    total_rows: usize,
) -> Option<(usize, usize, usize, usize, usize)> {
    let c0 = ((b.x0 / vw).clamp(0.0, 1.0) * cols as f64).floor() as usize;
    let c0 = c0.min(cols.saturating_sub(1));
    let c1 = ((b.x1 / vw).clamp(0.0, 1.0) * cols as f64).ceil() as usize;
    let c1 = c1.max(c0 + 1).min(cols);

    let r0 = row_offset + (((b.y0 / vh).clamp(0.0, 1.0) * view_rows as f64).floor() as usize);
    let r0 = r0.min(total_rows.saturating_sub(1));
    let r1 = row_offset + (((b.y1 / vh).clamp(0.0, 1.0) * view_rows as f64).ceil() as usize);
    let r1 = r1.max(r0 + 1).min(total_rows);

    let mid_y = (b.y0 + b.y1) * 0.5;
    let mid_row = row_offset + (((mid_y / vh).clamp(0.0, 1.0) * view_rows as f64).floor() as usize);
    let mid_row = mid_row.clamp(row_offset, total_rows.saturating_sub(1));

    if c1 > c0 && r1 > r0 {
        Some((c0, c1, r0, r1, mid_row))
    } else {
        None
    }
}

fn is_range_free(busy: &[bool], cols: usize, row: usize, c0: usize, c1: usize) -> bool {
    let base = row * cols;
    let s = c0.min(cols);
    let e = c1.min(cols);
    if e <= s {
        return false;
    }
    for c in s..e {
        if busy[base + c] {
            return false;
        }
    }
    true
}

/// Finds a contiguous free span anchored at `[c0, c1)` (expanding into adjacent free space
/// only if `desired_len` exceeds `c1 - c0`, NEVER jumping over occupied cells).
fn contiguous_free_around(
    busy: &[bool],
    cols: usize,
    row: usize,
    c0: usize,
    c1: usize,
    desired_len: usize,
    base_rtl: bool,
) -> (usize, usize) {
    let base = row * cols;
    if base_rtl {
        let mut right = c1.min(cols);
        while right > 0 && busy[base + right - 1] {
            if right <= c0 {
                return (0, 0);
            }
            right -= 1;
        }
        let target_left = right.saturating_sub(desired_len.max(c1.saturating_sub(c0)));
        let mut left = right;
        while left > target_left && !busy[base + left - 1] {
            left -= 1;
        }
        (left, right)
    } else {
        let mut left = c0.min(cols);
        while left < c1.min(cols) && busy[base + left] {
            left += 1;
        }
        if left >= cols || busy[base + left] {
            return (0, 0);
        }
        let target_right = (left + desired_len.max(c1.saturating_sub(c0))).min(cols);
        let mut right = left;
        while right < target_right && !busy[base + right] {
            right += 1;
        }
        (left, right)
    }
}

fn free_prefix_in_box(
    busy: &[bool],
    cols: usize,
    row: usize,
    c0: usize,
    c1: usize,
    base_rtl: bool,
) -> (usize, usize) {
    let base = row * cols;
    let s = c0.min(cols);
    let e = c1.min(cols);
    if e <= s {
        return (0, 0);
    }
    if base_rtl {
        let mut right = e;
        while right > s && busy[base + right - 1] {
            right -= 1;
        }
        let mut left = right;
        while left > s && !busy[base + left - 1] {
            left -= 1;
        }
        (left, right)
    } else {
        let mut left = s;
        while left < e && busy[base + left] {
            left += 1;
        }
        let mut right = left;
        while right < e && !busy[base + right] {
            right += 1;
        }
        (left, right)
    }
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
