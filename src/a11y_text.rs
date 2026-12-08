//! 100% Native Servo AccessKit Text Layout Engine (ZERO JavaScript!)
//! - Traverses the live `servo::accesskit::TreeUpdate` tree from `root`
//! - Prunes stale/detached nodes on every update so old pages never leave ghost text
//! - Filters out large non-text container/banner/layout boxes (`div`/`span`/wrapper divs) so
//!   only genuine text runs, headings, links, buttons, and form inputs become crisp terminal text
//! - Places every text line at its exact layout row & column without shifting or wrapping across
//!   unrelated news cards/banners, and protects images/videos/canvases from text overlap

use std::collections::{HashMap, HashSet};
use dpi::PhysicalSize;
use servo::accesskit::{Node, NodeId, Rect, TreeUpdate};

use crate::bidi;
use crate::compositor::{SpanKind, TextSpan};

#[derive(Clone, Copy, Debug)]
struct GridRect {
    c0: usize,
    r0: usize,
    c1: usize,
    r1: usize,
}

#[derive(Clone, Debug)]
struct StyledPiece {
    text: String,
    kind: SpanKind,
}

#[derive(Clone, Debug)]
struct A11yBlock {
    c0: usize,
    c1: usize,
    r0: usize,
    r1: usize,
    is_input: bool,
    is_focused: bool,
    pieces: Vec<StyledPiece>,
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
        is_text_input_role(&format!("{:?}", node.role()).to_ascii_lowercase())
    }

    /// Extracts crisp terminal text spans + clear-boxes from genuine text/control nodes only.
    pub fn build_spans(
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

        let total_rows = row_offset + view_rows;

        let mut obstacles: Vec<GridRect> = Vec::new();
        let mut blocks: Vec<A11yBlock> = Vec::new();
        let mut visited: HashSet<NodeId> = HashSet::with_capacity(self.nodes.len());

        if let Some(root_id) = self.root {
            if self.nodes.contains_key(&root_id) {
                self.collect_from_tree(
                    root_id,
                    None,
                    SpanKind::Normal,
                    vp,
                    cols,
                    view_rows,
                    row_offset,
                    blink_on,
                    &mut visited,
                    &mut obstacles,
                    &mut blocks,
                );
            }
        }

        if blocks.is_empty() && obstacles.is_empty() {
            for &id in self.nodes.keys() {
                if !visited.contains(&id) {
                    self.collect_from_tree(
                        id,
                        None,
                        SpanKind::Normal,
                        vp,
                        cols,
                        view_rows,
                        row_offset,
                        blink_on,
                        &mut visited,
                        &mut obstacles,
                        &mut blocks,
                    );
                }
            }
        }

        // Reading order: top-to-bottom; for RTL rows, right-to-left (`c1` descending)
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

            let mut words: Vec<(String, SpanKind)> = Vec::new();
            let mut full_plain = String::new();
            for p in &blk.pieces {
                let cleaned: String = p
                    .text
                    .chars()
                    .map(|ch| if ch.is_control() { ' ' } else { ch })
                    .collect();
                for w in cleaned.split_whitespace() {
                    if !full_plain.is_empty() {
                        full_plain.push(' ');
                    }
                    full_plain.push_str(w);
                    words.push((w.to_string(), p.kind));
                }
            }

            if words.is_empty() && !blk.is_input {
                continue;
            }

            let base_rtl = full_plain
                .chars()
                .find(|ch| bidi::is_rtl_char(*ch) || ch.is_ascii_alphabetic())
                .map(bidi::is_rtl_char)
                .unwrap_or(false);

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

                let tagged_line: Vec<(char, Option<usize>)> = if words.is_empty() {
                    if blk.is_focused {
                        let cursor_ch = if blink_on { '█' } else { '▏' };
                        vec![(cursor_ch, Some(SpanKind::Input.to_tag()))]
                    } else {
                        Vec::new()
                    }
                } else {
                    let (line, next_idx) = pack_tagged_words(&words, w_idx, seg_w);
                    w_idx = next_idx;
                    line
                };

                if !tagged_line.is_empty() {
                    let visual_tagged = bidi::to_visual_tagged(&tagged_line, base_rtl);
                    let vis_len = visual_tagged.len().min(seg_w);
                    let draw_col = if base_rtl && vis_len < seg_w {
                        seg_c0 + (seg_w - vis_len)
                    } else {
                        seg_c0
                    };
                    for c in seg_c0..seg_c1 {
                        text_busy[cur_row * cols + c] = true;
                    }
                    let chars: Vec<(char, SpanKind)> = visual_tagged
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

        spans
    }

    #[allow(clippy::too_many_arguments)]
    fn collect_from_tree(
        &self,
        id: NodeId,
        inherited_bounds: Option<Rect>,
        inherited_kind: SpanKind,
        vp: PhysicalSize<u32>,
        cols: usize,
        view_rows: usize,
        row_offset: usize,
        blink_on: bool,
        visited: &mut HashSet<NodeId>,
        obstacles: &mut Vec<GridRect>,
        blocks: &mut Vec<A11yBlock>,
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

        let cur_bounds = node.bounds().or(inherited_bounds);
        let vw = vp.width as f64;
        let vh = vp.height as f64;
        let total_rows = row_offset + view_rows;

        // Protect images, videos, and canvases so Octant graphics stay intact
        if role == "image" || role == "canvas" || role == "video" || role == "svgroot" {
            if let Some(b) = cur_bounds {
                if rect_is_visible(b, vw, vh) && (b.x1 - b.x0) >= 18.0 && (b.y1 - b.y0) >= 18.0 {
                    if let Some(gr) = rect_to_grid(b, vw, vh, cols, view_rows, row_offset, total_rows) {
                        obstacles.push(gr);
                    }
                }
            }
            return true;
        }

        let cur_kind = if role == "link" {
            SpanKind::Link
        } else if role == "heading" {
            SpanKind::Heading
        } else if is_text_input_role(&role) {
            SpanKind::Input
        } else {
            inherited_kind
        };

        // Text input controls
        if is_text_input_role(&role) {
            if let Some(b) = cur_bounds {
                if rect_is_visible(b, vw, vh) {
                    if let Some(gr) = rect_to_grid(b, vw, vh, cols, view_rows, row_offset, total_rows) {
                        let is_focused = self.focus == Some(id);
                        let raw = node
                            .value()
                            .filter(|s| !s.is_empty())
                            .or_else(|| node.label())
                            .unwrap_or("");
                        let mut txt = raw.to_string();
                        if is_focused {
                            txt.push(if blink_on { '█' } else { '▏' });
                        }
                        blocks.push(A11yBlock {
                            c0: gr.c0,
                            c1: gr.c1,
                            r0: gr.r0,
                            r1: gr.r1,
                            is_input: true,
                            is_focused,
                            pieces: vec![StyledPiece {
                                text: txt,
                                kind: SpanKind::Input,
                            }],
                        });
                        return true;
                    }
                }
            }
            return false;
        }

        // Only group inline runs inside compact text/control blocks (prevents huge `div`/`span` news cards
        // from turning entire multi-line banners/cards into one giant text block!)
        let box_h_px = cur_bounds.map(|b| (b.y1 - b.y0).max(0.0)).unwrap_or(0.0);
        let is_compact_block = is_compact_text_role(&role) && box_h_px <= 96.0;

        if is_compact_block && !node.children().is_empty() {
            if let Some(b) = cur_bounds {
                if rect_is_visible(b, vw, vh) {
                    let mut inline_pieces: Vec<StyledPiece> = Vec::new();
                    if self.try_collect_inline_subtree(node, cur_kind, &mut inline_pieces)
                        && !inline_pieces.is_empty()
                    {
                        for &cid in node.children() {
                            self.mark_subtree_visited(cid, visited);
                        }
                        if let Some(gr) =
                            rect_to_grid(b, vw, vh, cols, view_rows, row_offset, total_rows)
                        {
                            blocks.push(A11yBlock {
                                c0: gr.c0,
                                c1: gr.c1,
                                r0: gr.r0,
                                r1: gr.r1,
                                is_input: false,
                                is_focused: false,
                                pieces: inline_pieces,
                            });
                            return true;
                        }
                    }
                }
            }
        }

        // Recurse into children
        let mut any_child_rendered = false;
        for &cid in node.children() {
            if self.collect_from_tree(
                cid,
                cur_bounds,
                cur_kind,
                vp,
                cols,
                view_rows,
                row_offset,
                blink_on,
                visited,
                obstacles,
                blocks,
            ) {
                any_child_rendered = true;
            }
        }

        // Leaf text or genuine text/heading/link/button leaf without children:
        // Skip generic `generic`/`div`/`span` wrapper nodes that have huge bounds or no actual text value
        if !any_child_rendered && is_genuine_leaf_text_role(&role) && box_h_px <= 96.0 {
            let raw = node
                .value()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| node.label())
                .unwrap_or("");
            if !raw.trim().is_empty() {
                if let Some(b) = cur_bounds {
                    if rect_is_visible(b, vw, vh) {
                        if let Some(gr) =
                            rect_to_grid(b, vw, vh, cols, view_rows, row_offset, total_rows)
                        {
                            blocks.push(A11yBlock {
                                c0: gr.c0,
                                c1: gr.c1,
                                r0: gr.r0,
                                r1: gr.r1,
                                is_input: false,
                                is_focused: false,
                                pieces: vec![StyledPiece {
                                    text: raw.trim().to_string(),
                                    kind: cur_kind,
                                }],
                            });
                            return true;
                        }
                    }
                }
            }
        }

        any_child_rendered
    }

    fn try_collect_inline_subtree(
        &self,
        node: &Node,
        cur_kind: SpanKind,
        out: &mut Vec<StyledPiece>,
    ) -> bool {
        for &cid in node.children() {
            let Some(child) = self.nodes.get(&cid) else {
                continue;
            };
            let crole = format!("{:?}", child.role()).to_ascii_lowercase();
            if crole == "inlinetextbox" {
                continue;
            }
            if crole == "image"
                || crole == "canvas"
                || crole == "video"
                || crole == "svgroot"
                || is_text_input_role(&crole)
                || !is_inline_allowed_role(&crole)
            {
                return false;
            }
            let next_kind = if crole == "link" {
                SpanKind::Link
            } else if crole == "heading" {
                SpanKind::Heading
            } else {
                cur_kind
            };
            if child.children().is_empty() {
                let raw = child
                    .value()
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| child.label())
                    .unwrap_or("");
                if !raw.trim().is_empty() {
                    out.push(StyledPiece {
                        text: raw.trim().to_string(),
                        kind: next_kind,
                    });
                }
            } else if !self.try_collect_inline_subtree(child, next_kind, out) {
                return false;
            }
        }
        true
    }

    fn mark_subtree_visited(&self, id: NodeId, visited: &mut HashSet<NodeId>) {
        if visited.insert(id) {
            if let Some(n) = self.nodes.get(&id) {
                for &cid in n.children() {
                    self.mark_subtree_visited(cid, visited);
                }
            }
        }
    }
}

fn is_text_input_role(role: &str) -> bool {
    role.contains("textinput")
        || role.contains("searchinput")
        || role.contains("passwordinput")
        || role.contains("emailinput")
        || role.contains("urlinput")
        || role.contains("numberinput")
        || role.contains("multiline")
        || role == "combobox"
        || role == "spinbutton"
}

fn is_compact_text_role(role: &str) -> bool {
    matches!(
        role,
        "paragraph"
            | "heading"
            | "listitem"
            | "blockquote"
            | "button"
            | "link"
            | "label"
            | "caption"
            | "code"
            | "pre"
    )
}

fn is_inline_allowed_role(role: &str) -> bool {
    matches!(
        role,
        "textrun"
            | "statictext"
            | "label"
            | "link"
            | "heading"
            | "button"
            | "code"
            | "emphasis"
            | "strong"
    )
}

fn is_genuine_leaf_text_role(role: &str) -> bool {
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
) -> Option<GridRect> {
    let c0 = coord_to_grid(b.x0, vw, cols).min(cols.saturating_sub(1));
    let c1 = coord_to_grid_ceil(b.x1, vw, cols).max(c0 + 1).min(cols);
    let r0 = (row_offset + coord_to_grid(b.y0, vh, view_rows)).min(total_rows.saturating_sub(1));
    let r1 = (row_offset + coord_to_grid_ceil(b.y1, vh, view_rows))
        .max(r0 + 1)
        .min(total_rows);
    if c1 > c0 && r1 > r0 {
        Some(GridRect { c0, r0, c1, r1 })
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

fn pack_tagged_words(
    words: &[(String, SpanKind)],
    start: usize,
    max_cols: usize,
) -> (Vec<(char, Option<usize>)>, usize) {
    let mut out: Vec<(char, Option<usize>)> = Vec::new();
    let mut used = 0usize;
    let mut idx = start;
    while idx < words.len() {
        let (ref w, kind) = words[idx];
        let wl = w.chars().count();
        let need = if used == 0 { wl } else { wl + 1 };
        if used + need > max_cols {
            if used == 0 {
                for ch in w.chars().take(max_cols) {
                    out.push((ch, Some(kind.to_tag())));
                }
                return (out, idx + 1);
            }
            break;
        }
        if used > 0 {
            out.push((' ', Some(kind.to_tag())));
            used += 1;
        }
        for ch in w.chars() {
            out.push((ch, Some(kind.to_tag())));
        }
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
