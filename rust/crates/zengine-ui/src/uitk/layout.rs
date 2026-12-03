//! Flexbox layout: a port of the parts of Yoga 3.2 (which the C++ UI Toolkit used) that USS can express:
//! flex direction / wrap / grow / shrink / basis, min / max sizes, margins (incl. auto), padding, borders,
//! relative and absolute positioning, justify-content, align-items / -self / -content, measure functions for
//! leaves, and rounding to the pixel grid (point scale factor 1).
//!
//! The elements a pass needs are copied into a flat node list; the caller writes the results ([`Placed`]) back to
//! them (layout rect and padding + border for `content_rect`). Like Yoga's nodes, elements keep their unrounded
//! results and measurement caches between passes ([`FlexState`]): an element whose subtree did not change since the
//! last pass (it is not `dirty`) answers from its caches, and its children are not even visited.

use std::rc::Rc;

use super::element::{Element, Node, node_of};
use super::geometry::Rect;
use super::style::{Align, ComputedStyle, Length, Unit};

/// How a measure function must treat a size (Yoga's YGMeasureMode).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MeasureMode {
    /// No constraint (max-content).
    #[default]
    Undefined,
    /// The size is fixed (stretch-fit).
    Exactly,
    /// The size is an upper bound (fit-content).
    AtMost,
}

const ROW: usize = 0;
const COL: usize = 1;
const UNDEF: f32 = f32::NAN;

fn defined(v: f32) -> bool {
    !v.is_nan()
}
fn max_or_defined(a: f32, b: f32) -> f32 {
    if defined(a) && defined(b) {
        a.max(b)
    } else if a.is_nan() {
        b
    } else {
        a
    }
}
fn min_or_defined(a: f32, b: f32) -> f32 {
    if defined(a) && defined(b) {
        a.min(b)
    } else if a.is_nan() {
        b
    } else {
        a
    }
}
fn inexact_eq(a: f32, b: f32) -> bool {
    if defined(a) && defined(b) { (a - b).abs() < 0.0001 } else { a.is_nan() && b.is_nan() }
}

/// Resolves a length (NaN when undefined / auto / none, or a percentage of an undefined reference).
fn res(l: Length, reference: f32) -> f32 {
    match l.unit {
        Unit::Px => l.v,
        Unit::Percent => {
            if defined(reference) {
                l.v * reference * 0.01
            } else {
                UNDEF
            }
        }
        _ => UNDEF,
    }
}

// Physical edges: 0 left, 1 top, 2 right, 3 bottom. An axis' leading edge is `axis`, its trailing edge `axis + 2`.
fn start_edge(axis: usize, reverse: bool) -> usize {
    if reverse { axis + 2 } else { axis }
}
fn end_edge(axis: usize, reverse: bool) -> usize {
    if reverse { axis } else { axis + 2 }
}

fn margin_edge(s: &ComputedStyle, edge: usize, w: f32) -> f32 {
    let r = res(s.margin[edge], w);
    if defined(r) { r } else { 0.0 }
}
fn margin_auto(s: &ComputedStyle, edge: usize) -> bool {
    s.margin[edge].unit == Unit::Auto
}
fn margin_axis(s: &ComputedStyle, axis: usize, w: f32) -> f32 {
    margin_edge(s, axis, w) + margin_edge(s, axis + 2, w)
}
fn padding_edge(s: &ComputedStyle, edge: usize, w: f32) -> f32 {
    let r = res(s.padding[edge], w);
    if defined(r) { r.max(0.0) } else { 0.0 }
}
fn border_edge(s: &ComputedStyle, edge: usize) -> f32 {
    s.border_width[edge].max(0.0)
}
fn pb_edge(s: &ComputedStyle, edge: usize, w: f32) -> f32 {
    padding_edge(s, edge, w) + border_edge(s, edge)
}
fn pb_axis(s: &ComputedStyle, axis: usize, w: f32) -> f32 {
    pb_edge(s, axis, w) + pb_edge(s, axis + 2, w)
}
fn dim(s: &ComputedStyle, axis: usize) -> Length {
    if axis == ROW { s.width } else { s.height }
}
fn min_dim(s: &ComputedStyle, axis: usize, owner: f32) -> f32 {
    res(if axis == ROW { s.min_width } else { s.min_height }, owner)
}
fn max_dim(s: &ComputedStyle, axis: usize, owner: f32) -> f32 {
    res(if axis == ROW { s.max_width } else { s.max_height }, owner)
}
fn has_definite_length(s: &ComputedStyle, axis: usize, owner: f32) -> bool {
    let l = dim(s, axis);
    match l.unit {
        Unit::Px => l.v >= 0.0,
        Unit::Percent => l.v >= 0.0 && defined(owner),
        _ => false,
    }
}
fn inset(s: &ComputedStyle, edge: usize) -> Length {
    [s.left, s.top, s.right, s.bottom][edge]
}
fn inset_defined(s: &ComputedStyle, edge: usize) -> bool {
    matches!(inset(s, edge).unit, Unit::Px | Unit::Percent)
}
fn inset_value(s: &ComputedStyle, edge: usize, axis_size: f32) -> f32 {
    let r = res(inset(s, edge), axis_size);
    if defined(r) { r } else { 0.0 }
}
fn relative_position(s: &ComputedStyle, axis: usize, axis_size: f32) -> f32 {
    if inset_defined(s, axis) { inset_value(s, axis, axis_size) } else { -inset_value(s, axis + 2, axis_size) }
}
fn bound_within_min_max(s: &ComputedStyle, axis: usize, value: f32, axis_size: f32) -> f32 {
    let min = min_dim(s, axis, axis_size);
    let max = max_dim(s, axis, axis_size);
    if defined(max) && max >= 0.0 && value > max {
        return max;
    }
    if defined(min) && min >= 0.0 && value < min {
        return min;
    }
    value
}
fn bound_axis(s: &ComputedStyle, axis: usize, value: f32, axis_size: f32, width: f32) -> f32 {
    max_or_defined(bound_within_min_max(s, axis, value, axis_size), pb_axis(s, axis, width))
}
fn constrain_max(
    s: &ComputedStyle,
    axis: usize,
    owner_axis: f32,
    owner_w: f32,
    mode: &mut MeasureMode,
    size: &mut f32,
) {
    let max = max_dim(s, axis, owner_axis) + margin_axis(s, axis, owner_w);
    match mode {
        MeasureMode::Exactly | MeasureMode::AtMost => {
            if !(max.is_nan() || *size < max) {
                *size = max;
            }
        }
        MeasureMode::Undefined => {
            if defined(max) {
                *mode = MeasureMode::AtMost;
                *size = max;
            }
        }
    }
}
/// (main axis, reversed) of a container.
fn flex_dir(s: &ComputedStyle) -> (usize, bool) {
    match s.flex_direction {
        0 => (ROW, false),
        1 => (ROW, true),
        3 => (COL, true),
        _ => (COL, false),
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Cached {
    aw: f32,
    ah: f32,
    wm: MeasureMode,
    hm: MeasureMode,
    /// Owner size (percentages): part of the key since the results outlive the pass.
    ow: f32,
    oh: f32,
    w: f32,
    h: f32,
}

/// The layout state an element keeps between passes (Yoga keeps it in its node). `dirty`: the element or
/// something under it changed since the last pass, so the rest is stale.
#[derive(Clone, Debug)]
pub(crate) struct FlexState {
    pub dirty: bool,
    pos: [f32; 4],
    measured: [f32; 2],
    dim: [f32; 2],
    padding: [f32; 4],
    border: [f32; 4],
    cache: Vec<Cached>,
    layout_cache: Option<Cached>,
    /// Unrounded position in the panel the subtree was last rounded at.
    origin: [f64; 2],
    /// The subtree is zeroed (not displayed).
    zeroed: bool,
}

impl Default for FlexState {
    fn default() -> Self {
        Self {
            dirty: true,
            pos: [0.0; 4],
            measured: [UNDEF; 2],
            dim: [0.0; 2],
            padding: [0.0; 4],
            border: [0.0; 4],
            cache: Vec::new(),
            layout_cache: None,
            origin: [0.0; 2],
            zeroed: false,
        }
    }
}

struct LNode {
    e: Element,
    node: Rc<Node>,
    s: Rc<ComputedStyle>,
    /// Range in `Flex::child_pool`, filled when the pass needs them ([`Flex::expand`]).
    child_start: u32,
    child_len: u32,
    child_count: usize,
    expanded: bool,
    /// Nothing is kept from an earlier pass.
    fresh: bool,
    origin: [f64; 2],
    zeroed: bool,
    root: bool,
    measure: bool,
    /// Position per physical edge (relative to the parent's border box).
    pos: [f32; 4],
    measured: [f32; 2],
    dim: [f32; 2],
    padding: [f32; 4],
    border: [f32; 4],
    basis: f32,
    line: usize,
    cache: Vec<Cached>,
    layout_cache: Option<Cached>,
}

impl LNode {
    fn grow(&self) -> f32 {
        if self.root { 0.0 } else { self.s.flex_grow }
    }
    fn shrink(&self) -> f32 {
        if self.root { 0.0 } else { self.s.flex_shrink }
    }
    fn flexible(&self) -> bool {
        !self.s.absolute && (self.grow() != 0.0 || self.shrink() != 0.0)
    }
}

#[derive(Clone, Copy, Default)]
struct Line {
    /// Range in `Flex::flow_buf`.
    start: u32,
    len: u32,
    size_consumed: f32,
    auto_margins: usize,
    total_grow: f32,
    total_shrink: f32,
    remaining: f32,
    main_dim: f32,
    cross_dim: f32,
}

/// The results of one element of a layout pass.
pub(crate) struct Placed {
    pub node: Rc<Node>,
    /// Index of the parent's entry (`usize::MAX`: the root).
    pub parent: usize,
    /// Relative to the parent's border box, rounded.
    pub rect: Rect,
    /// Padding + border per edge.
    pub pb: [f32; 4],
    /// The element has children the pass did not visit: their results are those of an earlier one.
    pub kept: bool,
}

/// Lays out the tree under `root` in a box of `width` x `height` (C++ `YGNodeCalculateLayout`). Returns the results
/// of every element whose own may have changed, in pre-order.
pub(crate) fn calculate_layout(root: Element, width: f32, height: f32) -> Vec<Placed> {
    let mut t = Flex { nodes: Vec::new(), child_pool: Vec::new(), flow_buf: Vec::new() };
    t.build(root, true);
    t.calculate(0, width, height);
    let mut out = Vec::with_capacity(t.nodes.len());
    t.finish(0, usize::MAX, 0.0, 0.0, &mut out);
    out
}

/// Yoga's rounding to the pixel grid.
fn round_px(v: f64) -> f64 {
    let mut f = v % 1.0;
    if f < 0.0 {
        f += 1.0;
    }
    if (f - 0.0).abs() < 0.0001 {
        v - f
    } else if (f - 1.0).abs() < 0.0001 {
        v - f + 1.0
    } else {
        v - f + if f > 0.5 || (f - 0.5).abs() < 0.0001 { 1.0 } else { 0.0 }
    }
}

struct Flex {
    nodes: Vec<LNode>,
    child_pool: Vec<usize>,
    flow_buf: Vec<usize>,
}

impl Flex {
    fn build(&mut self, e: Element, root: bool) -> usize {
        let node = node_of(e);
        let (style, count) = {
            let d = node.d.borrow();
            (d.style.clone(), d.children.len())
        };
        let measure = count == 0 && node.kind.has_measure(e);
        // The previous results, unless the element changed since; marks set during this pass stay visible.
        let (state, fresh) = {
            let mut d = node.d.borrow_mut();
            let clean = FlexState { dirty: false, ..FlexState::default() };
            let st = std::mem::replace(&mut d.flex, clean);
            if st.dirty { (FlexState::default(), true) } else { (st, false) }
        };
        let i = self.nodes.len();
        self.nodes.push(LNode {
            e,
            node,
            s: style,
            child_start: 0,
            child_len: 0,
            child_count: count,
            expanded: false,
            fresh,
            origin: state.origin,
            zeroed: state.zeroed,
            root,
            measure,
            pos: state.pos,
            measured: state.measured,
            dim: state.dim,
            padding: state.padding,
            border: state.border,
            basis: UNDEF,
            line: 0,
            cache: state.cache,
            layout_cache: state.layout_cache,
        });
        i
    }

    /// Adds the children of `n` to the pass.
    fn expand(&mut self, n: usize) {
        if self.nodes[n].expanded {
            return;
        }
        self.nodes[n].expanded = true;
        let node = self.nodes[n].node.clone();
        let count = self.nodes[n].child_count;
        let start = self.child_pool.len();
        self.child_pool.reserve(count);
        for k in 0..count {
            let c = node.d.borrow().children[k];
            let idx = self.build(c, false);
            self.child_pool.push(idx);
        }
        self.nodes[n].child_start = start as u32;
        self.nodes[n].child_len = count as u32;
    }

    fn calculate(&mut self, n: usize, owner_w: f32, owner_h: f32) {
        let s = self.nodes[n].s.clone();
        let mut sizes = [(UNDEF, MeasureMode::Undefined); 2];
        for (axis, owner) in [(ROW, owner_w), (COL, owner_h)] {
            sizes[axis] = if has_definite_length(&s, axis, owner) {
                (res(dim(&s, axis), owner) + margin_axis(&s, axis, owner_w), MeasureMode::Exactly)
            } else if defined(max_dim(&s, axis, owner)) {
                (max_dim(&s, axis, owner), MeasureMode::AtMost)
            } else {
                (owner, if owner.is_nan() { MeasureMode::Undefined } else { MeasureMode::Exactly })
            };
        }
        self.layout(n, sizes[0].0, sizes[1].0, sizes[0].1, sizes[1].1, owner_w, owner_h, true);
        self.set_position(n, owner_w, owner_h);
    }

    /// Keeps the unrounded results and caches on the elements for the next pass, rounds and reports them.
    fn finish(&mut self, n: usize, parent: usize, abs_left: f64, abs_top: f64, out: &mut Vec<Placed>) {
        let node = &self.nodes[n];
        let (left, top) = (node.pos[0] as f64, node.pos[1] as f64);
        let (w, h) = (node.dim[0] as f64, node.dim[1] as f64);
        let (al, at) = (abs_left + left, abs_top + top);
        // Rounded sizes depend on the fraction of the position: a kept subtree that moved by anything but whole
        // pixels is rounded again (a zeroed one stays zero).
        let same_fraction = |a: f64, b: f64| ((a - a.floor()) - (b - b.floor())).abs() < 1e-6;
        let moved = !same_fraction(al, node.origin[0]) || !same_fraction(at, node.origin[1]);
        if node.child_count > 0 && !node.zeroed && (node.fresh || moved) {
            self.expand(n);
        }
        let node = &mut self.nodes[n];
        {
            let mut d = node.node.d.borrow_mut();
            // Changed during the pass (a measure function): recomputed next time.
            if !d.flex.dirty {
                d.flex = FlexState {
                    dirty: false,
                    pos: node.pos,
                    measured: node.measured,
                    dim: node.dim,
                    padding: node.padding,
                    border: node.border,
                    cache: std::mem::take(&mut node.cache),
                    layout_cache: node.layout_cache,
                    origin: [al, at],
                    zeroed: node.zeroed,
                };
            }
        }
        let index = out.len();
        out.push(Placed {
            node: node.node.clone(),
            parent,
            rect: Rect::new(
                round_px(left) as f32,
                round_px(top) as f32,
                (round_px(al + w) - round_px(al)) as f32,
                (round_px(at + h) - round_px(at)) as f32,
            ),
            pb: std::array::from_fn(|k| node.padding[k] + node.border[k]),
            kept: !node.expanded && node.child_count > 0,
        });
        let (cs, cl) = (self.nodes[n].child_start as usize, self.nodes[n].child_len as usize);
        for ci in cs..cs + cl {
            let c = self.child_pool[ci];
            self.finish(c, index, al, at, out);
        }
    }

    /// Initial position of a child (margin + relative offset), before the parent's justification / alignment.
    fn set_position(&mut self, n: usize, owner_w: f32, owner_h: f32) {
        let s = self.nodes[n].s.clone();
        let rel = [relative_position(&s, ROW, owner_w), relative_position(&s, COL, owner_h)];
        for edge in 0..4 {
            self.nodes[n].pos[edge] = margin_edge(&s, edge, owner_w) + rel[edge % 2];
        }
    }

    fn zero_out(&mut self, n: usize) {
        if self.nodes[n].zeroed {
            return; // with everything under it
        }
        self.expand(n);
        let (cs, cl) = {
            let node = &mut self.nodes[n];
            node.zeroed = true;
            node.pos = [0.0; 4];
            node.dim = [0.0; 2];
            node.measured = [0.0; 2];
            node.padding = [0.0; 4];
            node.border = [0.0; 4];
            // The kept results no longer describe the subtree (Yoga resets the whole layout record).
            node.cache.clear();
            node.layout_cache = None;
            (node.child_start as usize, node.child_len as usize)
        };
        for ci in cs..cs + cl {
            let c = self.child_pool[ci];
            self.zero_out(c);
        }
    }

    fn child_align(&self, n: usize, c: usize) -> Align {
        let a = if self.nodes[c].s.align_self == Align::Auto {
            self.nodes[n].s.align_items
        } else {
            self.nodes[c].s.align_self
        };
        if a == Align::Baseline && flex_dir(&self.nodes[n].s).0 == COL { Align::FlexStart } else { a }
    }

    /// calculateLayoutInternal: caches measurements.
    #[allow(clippy::too_many_arguments)]
    fn layout(
        &mut self,
        n: usize,
        aw: f32,
        ah: f32,
        wm: MeasureMode,
        hm: MeasureMode,
        ow: f32,
        oh: f32,
        perform: bool,
    ) {
        self.nodes[n].zeroed = false;
        let same = |a: f32, b: f32| a == b || (a.is_nan() && b.is_nan());
        let matches = |c: &Cached| {
            inexact_eq(c.aw, aw) && inexact_eq(c.ah, ah) && c.wm == wm && c.hm == hm && same(c.ow, ow) && same(c.oh, oh)
        };
        let cached = {
            let node = &self.nodes[n];
            if node.measure {
                node.layout_cache.filter(matches).or_else(|| node.cache.iter().copied().find(matches))
            } else if perform {
                // The single layout entry: the subtree positions from that layout are still in place.
                node.layout_cache.filter(matches)
            } else {
                node.cache.iter().copied().find(matches)
            }
        };
        if let Some(c) = cached {
            self.nodes[n].measured = [c.w, c.h];
        } else {
            self.layout_impl(n, aw, ah, wm, hm, ow, oh, perform);
            let node = &mut self.nodes[n];
            let entry = Cached { aw, ah, wm, hm, ow, oh, w: node.measured[0], h: node.measured[1] };
            if perform {
                node.layout_cache = Some(entry);
            } else {
                if node.cache.len() >= 16 {
                    node.cache.remove(0);
                }
                node.cache.push(entry);
            }
        }
        if perform {
            let node = &mut self.nodes[n];
            node.dim = node.measured;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn layout_impl(
        &mut self,
        n: usize,
        aw: f32,
        ah: f32,
        wm: MeasureMode,
        hm: MeasureMode,
        ow: f32,
        oh: f32,
        perform: bool,
    ) {
        use MeasureMode::{AtMost, Exactly, Undefined};
        let s = self.nodes[n].s.clone();
        for edge in 0..4 {
            self.nodes[n].padding[edge] = padding_edge(&s, edge, ow);
            self.nodes[n].border[edge] = border_edge(&s, edge);
        }
        let mar_row = margin_axis(&s, ROW, ow);
        let mar_col = margin_axis(&s, COL, ow);
        let pb_row = pb_axis(&s, ROW, ow);
        let pb_col = pb_axis(&s, COL, ow);

        // Leaves with a measure function.
        if self.nodes[n].measure {
            let aw = if wm == Undefined { UNDEF } else { aw - mar_row };
            let ah = if hm == Undefined { UNDEF } else { ah - mar_col };
            if wm == Exactly && hm == Exactly {
                self.nodes[n].measured = [bound_axis(&s, ROW, aw, ow, ow), bound_axis(&s, COL, ah, oh, ow)];
            } else {
                let iw = if aw.is_nan() { aw } else { (aw - pb_row).max(0.0) };
                let ih = if ah.is_nan() { ah } else { (ah - pb_col).max(0.0) };
                let m = self.nodes[n].e.measure_cached(iw, wm, ih, hm);
                let w = if wm == Undefined || wm == AtMost { m.x + pb_row } else { aw };
                let h = if hm == Undefined || hm == AtMost { m.y + pb_col } else { ah };
                self.nodes[n].measured = [bound_axis(&s, ROW, w, ow, ow), bound_axis(&s, COL, h, oh, ow)];
            }
            return;
        }
        // Without children: the available size or the padding and border.
        if self.nodes[n].child_count == 0 {
            let w = if wm == Undefined || wm == AtMost { pb_row } else { aw - mar_row };
            let h = if hm == Undefined || hm == AtMost { pb_col } else { ah - mar_col };
            self.nodes[n].measured = [bound_axis(&s, ROW, w, ow, ow), bound_axis(&s, COL, h, oh, ow)];
            return;
        }
        // Fixed size: no need to measure the children.
        if !perform {
            let (w, h) = (aw - mar_row, ah - mar_col);
            if (defined(w) && wm == AtMost && w <= 0.0)
                || (defined(h) && hm == AtMost && h <= 0.0)
                || (wm == Exactly && hm == Exactly)
            {
                let w = if w.is_nan() || (wm == AtMost && w < 0.0) { 0.0 } else { w };
                let h = if h.is_nan() || (hm == AtMost && h < 0.0) { 0.0 } else { h };
                self.nodes[n].measured = [bound_axis(&s, ROW, w, ow, ow), bound_axis(&s, COL, h, oh, ow)];
                return;
            }
        }

        self.expand(n);

        // STEP 1: values for the rest of the algorithm.
        let (main, rev) = flex_dir(&s);
        let cross = 1 - main;
        let main_row = main == ROW;
        let wrap = s.flex_wrap != 0;
        let main_owner = if main_row { ow } else { oh };
        let cross_owner = if main_row { oh } else { ow };
        let pb_main = pb_axis(&s, main, ow);
        let pb_cross = pb_axis(&s, cross, ow);
        let lead_pb_cross = pb_edge(&s, cross, ow);
        let mut mode_main = if main_row { wm } else { hm };
        let mode_cross = if main_row { hm } else { wm };

        // STEP 2: available inner sizes.
        let inner = |axis: usize, avail: f32, pb: f32, owner: f32| -> f32 {
            let mut v = avail - pb;
            if defined(v) {
                let min = min_dim(&s, axis, owner);
                let min = if min.is_nan() { 0.0 } else { min - pb };
                let max = max_dim(&s, axis, owner);
                let max = if max.is_nan() { f32::MAX } else { max - pb };
                v = max_or_defined(min_or_defined(v, max), min);
            }
            v
        };
        let avail_inner_w = inner(ROW, aw - mar_row, pb_row, ow);
        let avail_inner_h = inner(COL, ah - mar_col, pb_col, oh);
        let mut avail_inner_main = if main_row { avail_inner_w } else { avail_inner_h };
        let avail_inner_cross = if main_row { avail_inner_h } else { avail_inner_w };

        // STEP 3: flex basis of each item.
        let (cs, cl) = (self.nodes[n].child_start as usize, self.nodes[n].child_len as usize);
        let mut single_flex: Option<usize> = None;
        if mode_main == Exactly {
            for ci in cs..cs + cl {
                let c = self.child_pool[ci];
                if self.nodes[c].flexible() {
                    if single_flex.is_some() || self.nodes[c].grow() == 0.0 || self.nodes[c].shrink() == 0.0 {
                        single_flex = None;
                        break;
                    }
                    single_flex = Some(c);
                }
            }
        }
        let mut total_main = 0.0;
        for ci in cs..cs + cl {
            let c = self.child_pool[ci];
            if self.nodes[c].s.display_none {
                self.zero_out(c);
                continue;
            }
            if perform {
                self.set_position(c, avail_inner_w, avail_inner_h);
            }
            if self.nodes[c].s.absolute {
                continue;
            }
            if single_flex == Some(c) {
                self.nodes[c].basis = 0.0;
            } else {
                self.compute_flex_basis(n, c, avail_inner_w, wm, avail_inner_h, avail_inner_w, avail_inner_h, hm);
            }
            total_main += self.nodes[c].basis + margin_axis(&self.nodes[c].s, main, avail_inner_w);
        }
        let main_overflows = mode_main != Undefined && total_main > avail_inner_main;
        if wrap && main_overflows && mode_main == AtMost {
            mode_main = Exactly;
        }

        // STEP 4: flex lines.
        let flow_start = self.flow_buf.len();
        for ci in cs..cs + cl {
            let c = self.child_pool[ci];
            if !self.nodes[c].s.display_none && !self.nodes[c].s.absolute {
                self.flow_buf.push(c);
            }
        }
        let flow_end = self.flow_buf.len();
        let mut start = flow_start;
        let mut line_count = 0usize;
        let mut total_line_cross = 0.0f32;
        let mut max_line_main = 0.0f32;
        let mut lines: Vec<Line> = Vec::new();
        while start < flow_end {
            let line_start = start;
            let mut line = Line { start: line_start as u32, ..Default::default() };
            let mut consumed_min = 0.0;
            while start < flow_end {
                let c = self.flow_buf[start];
                let cs_ref = &self.nodes[c].s;
                let auto_start = margin_auto(cs_ref, start_edge(main, rev));
                let auto_end = margin_auto(cs_ref, end_edge(main, rev));
                let margin_main = margin_axis(cs_ref, main, avail_inner_w);
                let fb = bound_within_min_max(cs_ref, main, self.nodes[c].basis, main_owner);
                if consumed_min + fb + margin_main > avail_inner_main && wrap && start > line_start {
                    break;
                }
                if auto_start {
                    line.auto_margins += 1;
                }
                if auto_end {
                    line.auto_margins += 1;
                }
                self.nodes[c].line = line_count;
                consumed_min += fb + margin_main;
                line.size_consumed += fb + margin_main;
                if self.nodes[c].flexible() {
                    line.total_grow += self.nodes[c].grow();
                    line.total_shrink += -self.nodes[c].shrink() * self.nodes[c].basis;
                }
                start += 1;
            }
            line.len = (start - line_start) as u32;
            if line.total_grow > 0.0 && line.total_grow < 1.0 {
                line.total_grow = 1.0;
            }
            if line.total_shrink > 0.0 && line.total_shrink < 1.0 {
                line.total_shrink = 1.0;
            }

            let can_skip_flex = !perform && mode_cross == Exactly;

            // STEP 5: resolve flexible lengths.
            let mut size_based_on_content = false;
            if mode_main != Exactly {
                let min_inner_w = min_dim(&s, ROW, ow) - pb_row;
                let max_inner_w = max_dim(&s, ROW, ow) - pb_row;
                let min_inner_h = min_dim(&s, COL, oh) - pb_col;
                let max_inner_h = max_dim(&s, COL, oh) - pb_col;
                let min_inner_main = if main_row { min_inner_w } else { min_inner_h };
                let max_inner_main = if main_row { max_inner_w } else { max_inner_h };
                if defined(min_inner_main) && line.size_consumed < min_inner_main {
                    avail_inner_main = min_inner_main;
                } else if defined(max_inner_main) && line.size_consumed > max_inner_main {
                    avail_inner_main = max_inner_main;
                } else {
                    if line.total_grow == 0.0 || self.nodes[n].grow() == 0.0 {
                        // No children to flex or the node itself cannot flex: the space used is all it needs.
                        avail_inner_main = line.size_consumed;
                    }
                    size_based_on_content = true;
                }
            }
            if !size_based_on_content && defined(avail_inner_main) {
                line.remaining = avail_inner_main - line.size_consumed;
            } else if line.size_consumed < 0.0 {
                line.remaining = -line.size_consumed;
            }
            if !can_skip_flex {
                self.resolve_flexible_length(
                    n,
                    &mut line,
                    main,
                    ow,
                    main_owner,
                    avail_inner_main,
                    avail_inner_cross,
                    avail_inner_w,
                    avail_inner_h,
                    main_overflows,
                    mode_cross,
                    perform,
                );
            }

            // STEP 6: main-axis justification and cross-axis size.
            self.justify_main_axis(
                n,
                &mut line,
                main,
                rev,
                mode_main,
                mode_cross,
                main_owner,
                ow,
                avail_inner_main,
                avail_inner_cross,
                avail_inner_w,
                perform,
            );

            let mut container_cross = avail_inner_cross;
            if mode_cross == Undefined || mode_cross == AtMost {
                container_cross = bound_axis(&s, cross, line.cross_dim + pb_cross, cross_owner, ow) - pb_cross;
            }
            if !wrap && mode_cross == Exactly {
                line.cross_dim = avail_inner_cross;
            }
            if !wrap {
                line.cross_dim = bound_axis(&s, cross, line.cross_dim + pb_cross, cross_owner, ow) - pb_cross;
            }

            // STEP 7: cross-axis alignment.
            if perform {
                let ls = line.start as usize;
                let le = ls + line.len as usize;
                for fi in ls..le {
                    let c = self.flow_buf[fi];
                    let mut leading_cross = lead_pb_cross;
                    let align = self.child_align(n, c);
                    let cs = self.nodes[c].s.clone();
                    let auto_start = margin_auto(&cs, cross);
                    let auto_end = margin_auto(&cs, cross + 2);
                    if align == Align::Stretch && !auto_start && !auto_end {
                        if !has_definite_length(&cs, cross, avail_inner_cross) {
                            let mut child_main = self.nodes[c].measured[main];
                            let mut child_cross = line.cross_dim;
                            child_main += margin_axis(&cs, main, avail_inner_w);
                            let mut mm = Exactly;
                            let mut cm = Exactly;
                            constrain_max(&cs, main, avail_inner_main, avail_inner_w, &mut mm, &mut child_main);
                            constrain_max(&cs, cross, avail_inner_cross, avail_inner_w, &mut cm, &mut child_cross);
                            let (cw, ch) = if main_row { (child_main, child_cross) } else { (child_cross, child_main) };
                            let cross_does_not_grow = s.align_content != Align::Stretch && wrap;
                            let cwm =
                                if cw.is_nan() || (!main_row && cross_does_not_grow) { Undefined } else { Exactly };
                            let chm =
                                if ch.is_nan() || (main_row && cross_does_not_grow) { Undefined } else { Exactly };
                            self.layout(c, cw, ch, cwm, chm, avail_inner_w, avail_inner_h, true);
                        }
                    } else {
                        let remaining_cross =
                            container_cross - (self.nodes[c].measured[cross] + margin_axis(&cs, cross, avail_inner_w));
                        if auto_start && auto_end {
                            leading_cross += (remaining_cross / 2.0).max(0.0);
                        } else if auto_end {
                        } else if auto_start {
                            leading_cross += remaining_cross.max(0.0);
                        } else if align == Align::FlexStart {
                        } else if align == Align::Center {
                            leading_cross += remaining_cross / 2.0;
                        } else {
                            leading_cross += remaining_cross;
                        }
                    }
                    self.nodes[c].pos[cross] += total_line_cross + leading_cross;
                }
            }
            total_line_cross += line.cross_dim;
            max_line_main = max_or_defined(max_line_main, line.main_dim);
            if perform && wrap {
                lines.push(line);
            }
            line_count += 1;
        }

        // STEP 8: multi-line content alignment.
        if perform && wrap {
            let mut lead_per_line = 0.0;
            let mut current_lead = lead_pb_cross;
            let mut extra_per_line = 0.0;
            let unclamped = if mode_cross == Exactly {
                avail_inner_cross + pb_cross
            } else if has_definite_length(&s, cross, cross_owner) {
                res(dim(&s, cross), cross_owner)
            } else {
                total_line_cross + pb_cross
            };
            let inner_cross = bound_axis(&s, cross, unclamped, oh, ow) - pb_cross;
            let remaining = inner_cross - total_line_cross;
            let lc = line_count as f32;
            let align_content = if remaining >= 0.0 {
                s.align_content
            } else {
                match s.align_content {
                    Align::Stretch | Align::SpaceBetween | Align::SpaceAround | Align::SpaceEvenly => Align::FlexStart,
                    a => a,
                }
            };
            match align_content {
                Align::FlexEnd => current_lead += remaining,
                Align::Center => current_lead += remaining / 2.0,
                Align::Stretch => extra_per_line = remaining / lc,
                Align::SpaceAround => {
                    current_lead += remaining / (2.0 * lc);
                    lead_per_line = remaining / lc;
                }
                Align::SpaceEvenly => {
                    current_lead += remaining / (lc + 1.0);
                    lead_per_line = remaining / (lc + 1.0);
                }
                Align::SpaceBetween if line_count > 1 => lead_per_line = remaining / (lc - 1.0),
                _ => {}
            }
            for line in &lines {
                let ls = line.start as usize;
                let le = ls + line.len as usize;
                let mut line_height = 0.0f32;
                for fi in ls..le {
                    let c = self.flow_buf[fi];
                    if defined(self.nodes[c].measured[cross]) {
                        line_height = max_or_defined(
                            line_height,
                            self.nodes[c].measured[cross] + margin_axis(&self.nodes[c].s, cross, avail_inner_w),
                        );
                    }
                }
                line_height += extra_per_line;
                for fi in ls..le {
                    let c = self.flow_buf[fi];
                    let cs = self.nodes[c].s.clone();
                    match self.child_align(n, c) {
                        Align::FlexStart | Align::Baseline => {
                            // (Yoga adds the start inset here, not the margin.)
                            self.nodes[c].pos[cross] = current_lead + inset_value(&cs, cross, avail_inner_w);
                        }
                        Align::FlexEnd => {
                            self.nodes[c].pos[cross] = current_lead + line_height
                                - margin_edge(&cs, cross + 2, avail_inner_w)
                                - self.nodes[c].measured[cross];
                        }
                        Align::Center => {
                            self.nodes[c].pos[cross] =
                                current_lead + (line_height - self.nodes[c].measured[cross]) / 2.0;
                        }
                        Align::Stretch => {
                            self.nodes[c].pos[cross] = current_lead + margin_edge(&cs, cross, avail_inner_w);
                            if !has_definite_length(&cs, cross, avail_inner_cross) {
                                let cw = if main_row {
                                    self.nodes[c].measured[ROW] + margin_axis(&cs, main, avail_inner_w)
                                } else {
                                    lead_per_line + line_height
                                };
                                let ch = if !main_row {
                                    self.nodes[c].measured[COL] + margin_axis(&cs, cross, avail_inner_w)
                                } else {
                                    lead_per_line + line_height
                                };
                                if !(inexact_eq(cw, self.nodes[c].measured[ROW])
                                    && inexact_eq(ch, self.nodes[c].measured[COL]))
                                {
                                    self.layout(c, cw, ch, Exactly, Exactly, avail_inner_w, avail_inner_h, true);
                                }
                            }
                        }
                        _ => {}
                    }
                }
                current_lead += lead_per_line + line_height;
            }
        }

        // STEP 9: final dimensions.
        let mut measured = [bound_axis(&s, ROW, aw - mar_row, ow, ow), bound_axis(&s, COL, ah - mar_col, oh, ow)];
        if mode_main == Undefined || mode_main == AtMost {
            measured[main] = bound_axis(&s, main, max_line_main, main_owner, ow);
        }
        if mode_cross == Undefined || mode_cross == AtMost {
            measured[cross] = bound_axis(&s, cross, total_line_cross + pb_cross, cross_owner, ow);
        }
        self.nodes[n].measured = measured;
        let _ = pb_main;

        if perform && s.flex_wrap == 2 {
            for fi in flow_start..flow_end {
                let c = self.flow_buf[fi];
                self.nodes[c].pos[cross] = measured[cross] - self.nodes[c].pos[cross] - self.nodes[c].measured[cross];
            }
        }

        if perform {
            // STEP 10: trailing positions of a reversed main axis.
            if rev {
                for fi in flow_start..flow_end {
                    let c = self.flow_buf[fi];
                    let p = self.nodes[c].pos[start_edge(main, true)];
                    self.nodes[c].pos[end_edge(main, true)] = measured[main] - self.nodes[c].measured[main] - p;
                }
            }
            // STEP 11: absolutely positioned children.
            let width_mode = if main_row { mode_main } else { mode_cross };
            let cbw = measured[ROW] - (border_edge(&s, 0) + border_edge(&s, 2));
            let cbh = measured[COL] - (border_edge(&s, 1) + border_edge(&s, 3));
            for ci in cs..cs + cl {
                let c = self.child_pool[ci];
                if self.nodes[c].s.display_none || !self.nodes[c].s.absolute {
                    continue;
                }
                self.layout_absolute_child(n, c, cbw, cbh, width_mode);
            }
        }
        self.flow_buf.truncate(flow_start);
    }

    #[allow(clippy::too_many_arguments)]
    fn compute_flex_basis(
        &mut self,
        n: usize,
        c: usize,
        width: f32,
        wmode: MeasureMode,
        height: f32,
        ow: f32,
        oh: f32,
        hmode: MeasureMode,
    ) {
        use MeasureMode::{AtMost, Exactly, Undefined};
        let (main, _) = flex_dir(&self.nodes[n].s);
        let main_row = main == ROW;
        let main_size = if main_row { width } else { height };
        let main_owner = if main_row { ow } else { oh };
        let cs = self.nodes[c].s.clone();
        let resolved_basis = res(cs.flex_basis, main_owner);
        let row_def = has_definite_length(&cs, ROW, ow);
        let col_def = has_definite_length(&cs, COL, oh);
        let basis = if defined(resolved_basis) && defined(main_size) {
            max_or_defined(resolved_basis, pb_axis(&cs, main, ow))
        } else if main_row && row_def {
            max_or_defined(res(cs.width, ow), pb_axis(&cs, ROW, ow))
        } else if !main_row && col_def {
            max_or_defined(res(cs.height, oh), pb_axis(&cs, COL, ow))
        } else {
            let (mut cw, mut ch) = (UNDEF, UNDEF);
            let (mut cwm, mut chm) = (Undefined, Undefined);
            let mr = margin_axis(&cs, ROW, ow);
            let mc = margin_axis(&cs, COL, ow);
            if row_def {
                cw = res(cs.width, ow) + mr;
                cwm = Exactly;
            }
            if col_def {
                ch = res(cs.height, oh) + mc;
                chm = Exactly;
            }
            if cw.is_nan() && defined(width) {
                cw = width;
                cwm = AtMost;
            }
            if ch.is_nan() && defined(height) {
                ch = height;
                chm = AtMost;
            }
            let stretch = self.child_align(n, c) == Align::Stretch;
            if !main_row && !row_def && defined(width) && wmode == Exactly && stretch && cwm != Exactly {
                cw = width;
                cwm = Exactly;
            }
            if main_row && !col_def && defined(height) && hmode == Exactly && stretch && chm != Exactly {
                ch = height;
                chm = Exactly;
            }
            constrain_max(&cs, ROW, ow, ow, &mut cwm, &mut cw);
            constrain_max(&cs, COL, oh, ow, &mut chm, &mut ch);
            self.layout(c, cw, ch, cwm, chm, ow, oh, false);
            max_or_defined(self.nodes[c].measured[main], pb_axis(&cs, main, ow))
        };
        self.nodes[c].basis = basis;
    }

    #[allow(clippy::too_many_arguments)]
    fn resolve_flexible_length(
        &mut self,
        n: usize,
        line: &mut Line,
        main: usize,
        ow: f32,
        main_owner: f32,
        avail_inner_main: f32,
        avail_inner_cross: f32,
        avail_inner_w: f32,
        avail_inner_h: f32,
        main_overflows: bool,
        mode_cross: MeasureMode,
        perform: bool,
    ) {
        use MeasureMode::{AtMost, Exactly, Undefined};
        let original = line.remaining;
        let _ = ow;
        let ls = line.start as usize;
        let le = ls + line.len as usize;
        // First pass: freeze the items whose min / max constraints trigger.
        let mut delta = 0.0;
        // Whether an item can still flex after it.
        let mut open = false;
        for fi in ls..le {
            let c = self.flow_buf[fi];
            let cs = &self.nodes[c].s;
            let basis = bound_within_min_max(cs, main, self.nodes[c].basis, main_owner);
            if line.remaining < 0.0 {
                let factor = -self.nodes[c].shrink() * basis;
                if defined(factor) && factor != 0.0 {
                    let base = basis + line.remaining / line.total_shrink * factor;
                    let bound = bound_axis(cs, main, base, avail_inner_main, avail_inner_w);
                    if defined(base) && defined(bound) && base != bound {
                        delta += bound - basis;
                        line.total_shrink -= -self.nodes[c].shrink() * self.nodes[c].basis;
                    } else {
                        open = true;
                    }
                }
            } else if defined(line.remaining) && line.remaining > 0.0 {
                let grow = self.nodes[c].grow();
                if defined(grow) && grow != 0.0 {
                    let base = basis + line.remaining / line.total_grow * grow;
                    let bound = bound_axis(cs, main, base, avail_inner_main, avail_inner_w);
                    if defined(base) && defined(bound) && base != bound {
                        delta += bound - basis;
                        line.total_grow -= grow;
                    } else {
                        open = true;
                    }
                }
            }
        }
        // With every item frozen, no factors are left, but their float sum may keep a residue: dividing the free
        // space by it would size the items in millions of pixels. (Yoga only tests for an exact zero.) A grow sum
        // below one was raised to one, so what is left of it can be more than a residue.
        if !open {
            if line.remaining < 0.0 {
                line.total_shrink = 0.0;
            } else if line.total_grow.abs() < 1e-3 {
                line.total_grow = 0.0;
            }
        }
        line.remaining -= delta;

        // Second pass: the sizes of the items.
        let cross = 1 - main;
        let main_row = main == ROW;
        let wrap = self.nodes[n].s.flex_wrap != 0;
        let mut distributed = 0.0;
        for fi in ls..le {
            let c = self.flow_buf[fi];
            let cs = self.nodes[c].s.clone();
            let basis = bound_within_min_max(&cs, main, self.nodes[c].basis, main_owner);
            let mut updated = basis;
            if defined(line.remaining) && line.remaining < 0.0 {
                let factor = -self.nodes[c].shrink() * basis;
                if factor != 0.0 {
                    let size = if defined(line.total_shrink) && line.total_shrink == 0.0 {
                        basis + factor
                    } else {
                        basis + (line.remaining / line.total_shrink) * factor
                    };
                    updated = bound_axis(&cs, main, size, avail_inner_main, avail_inner_w);
                }
            } else if defined(line.remaining) && line.remaining > 0.0 {
                let grow = self.nodes[c].grow();
                if !grow.is_nan() && grow != 0.0 {
                    updated = bound_axis(
                        &cs,
                        main,
                        basis + line.remaining / line.total_grow * grow,
                        avail_inner_main,
                        avail_inner_w,
                    );
                }
            }
            distributed += updated - basis;
            let margin_main = margin_axis(&cs, main, avail_inner_w);
            let margin_cross = margin_axis(&cs, cross, avail_inner_w);
            let mut child_main = updated + margin_main;
            let mut mm = Exactly;
            let mut child_cross;
            let mut cm;
            let align = self.child_align(n, c);
            let auto_cross = margin_auto(&cs, cross) || margin_auto(&cs, cross + 2);
            if defined(avail_inner_cross)
                && !has_definite_length(&cs, cross, avail_inner_cross)
                && mode_cross == Exactly
                && !(wrap && main_overflows)
                && align == Align::Stretch
                && !auto_cross
            {
                child_cross = avail_inner_cross;
                cm = Exactly;
            } else if !has_definite_length(&cs, cross, avail_inner_cross) {
                child_cross = avail_inner_cross;
                cm = if child_cross.is_nan() { Undefined } else { AtMost };
            } else {
                child_cross = res(dim(&cs, cross), avail_inner_cross) + margin_cross;
                let loose = dim(&cs, cross).unit == Unit::Percent && mode_cross != Exactly;
                cm = if child_cross.is_nan() || loose { Undefined } else { Exactly };
            }
            constrain_max(&cs, main, avail_inner_main, avail_inner_w, &mut mm, &mut child_main);
            constrain_max(&cs, cross, avail_inner_cross, avail_inner_w, &mut cm, &mut child_cross);
            let requires_stretch =
                !has_definite_length(&cs, cross, avail_inner_cross) && align == Align::Stretch && !auto_cross;
            let (cw, ch) = if main_row { (child_main, child_cross) } else { (child_cross, child_main) };
            let (cwm, chm) = if main_row { (mm, cm) } else { (cm, mm) };
            self.layout(c, cw, ch, cwm, chm, avail_inner_w, avail_inner_h, perform && !requires_stretch);
        }
        line.remaining = original - distributed;
    }

    #[allow(clippy::too_many_arguments)]
    fn justify_main_axis(
        &mut self,
        n: usize,
        line: &mut Line,
        main: usize,
        rev: bool,
        mode_main: MeasureMode,
        mode_cross: MeasureMode,
        main_owner: f32,
        ow: f32,
        avail_inner_main: f32,
        avail_inner_cross: f32,
        avail_inner_w: f32,
        perform: bool,
    ) {
        let s = self.nodes[n].s.clone();
        let cross = 1 - main;
        let lead_pb = pb_edge(&s, start_edge(main, rev), ow);
        let trail_pb = pb_edge(&s, end_edge(main, rev), ow);
        if mode_main == MeasureMode::AtMost && line.remaining > 0.0 {
            let min = min_dim(&s, main, main_owner);
            if defined(min) {
                let min_avail = min - lead_pb - trail_pb;
                let occupied = avail_inner_main - line.remaining;
                line.remaining = (min_avail - occupied).max(0.0);
            } else {
                line.remaining = 0.0;
            }
        }
        let mut leading = 0.0;
        let mut between = 0.0;
        let count = line.len as f32;
        let justify = if line.remaining >= 0.0 {
            s.justify_content
        } else {
            match s.justify_content {
                Align::SpaceBetween => Align::FlexStart,
                Align::SpaceAround | Align::SpaceEvenly => Align::FlexStart,
                j => j,
            }
        };
        if line.auto_margins == 0 {
            match justify {
                Align::Center => leading = line.remaining / 2.0,
                Align::FlexEnd => leading = line.remaining,
                Align::SpaceBetween => {
                    if line.len > 1 {
                        between += line.remaining / (count - 1.0);
                    }
                }
                Align::SpaceEvenly => {
                    leading = line.remaining / (count + 1.0);
                    between += leading;
                }
                Align::SpaceAround => {
                    leading = 0.5 * line.remaining / count;
                    between += leading * 2.0;
                }
                _ => {}
            }
        }
        line.main_dim = lead_pb + leading;
        line.cross_dim = 0.0;
        let ls = line.start as usize;
        let le = ls + line.len as usize;
        let last = if le > ls { Some(self.flow_buf[le - 1]) } else { None };
        for fi in ls..le {
            let c = self.flow_buf[fi];
            let cs = self.nodes[c].s.clone();
            if margin_auto(&cs, start_edge(main, rev)) && line.remaining > 0.0 {
                line.main_dim += line.remaining / line.auto_margins as f32;
            }
            if perform {
                self.nodes[c].pos[start_edge(main, rev)] += line.main_dim;
            }
            if Some(c) != last {
                line.main_dim += between;
            }
            if margin_auto(&cs, end_edge(main, rev)) && line.remaining > 0.0 {
                line.main_dim += line.remaining / line.auto_margins as f32;
            }
            if !perform && mode_cross == MeasureMode::Exactly {
                line.main_dim += margin_axis(&cs, main, avail_inner_w) + self.nodes[c].basis;
                line.cross_dim = avail_inner_cross;
            } else {
                line.main_dim += self.nodes[c].measured[main] + margin_axis(&cs, main, avail_inner_w);
                line.cross_dim = max_or_defined(
                    line.cross_dim,
                    self.nodes[c].measured[cross] + margin_axis(&cs, cross, avail_inner_w),
                );
            }
        }
        line.main_dim += trail_pb;
    }

    fn layout_absolute_child(&mut self, n: usize, c: usize, cbw: f32, cbh: f32, width_mode: MeasureMode) {
        use MeasureMode::{AtMost, Exactly, Undefined};
        let s = self.nodes[n].s.clone();
        let cs = self.nodes[c].s.clone();
        let (main, rev) = flex_dir(&s);
        let main_row = main == ROW;
        let (mut cw, mut ch) = (UNDEF, UNDEF);
        let mr = margin_axis(&cs, ROW, cbw);
        let mc = margin_axis(&cs, COL, cbw);
        if has_definite_length(&cs, ROW, cbw) {
            cw = res(cs.width, cbw) + mr;
        } else if inset_defined(&cs, 0) && inset_defined(&cs, 2) {
            cw = self.nodes[n].measured[ROW]
                - (border_edge(&s, 0) + border_edge(&s, 2))
                - (inset_value(&cs, 0, cbw) + inset_value(&cs, 2, cbw));
            cw = bound_axis(&cs, ROW, cw, cbw, cbw);
        }
        if has_definite_length(&cs, COL, cbh) {
            ch = res(cs.height, cbh) + mc;
        } else if inset_defined(&cs, 1) && inset_defined(&cs, 3) {
            ch = self.nodes[n].measured[COL]
                - (border_edge(&s, 1) + border_edge(&s, 3))
                - (inset_value(&cs, 1, cbh) + inset_value(&cs, 3, cbh));
            ch = bound_axis(&cs, COL, ch, cbh, cbw);
        }
        if cw.is_nan() || ch.is_nan() {
            let mut cwm = if cw.is_nan() { Undefined } else { Exactly };
            let chm = if ch.is_nan() { Undefined } else { Exactly };
            if !main_row && cw.is_nan() && width_mode != Undefined && defined(cbw) && cbw > 0.0 {
                cw = cbw;
                cwm = AtMost;
            }
            self.layout(c, cw, ch, cwm, chm, cbw, cbh, false);
            cw = self.nodes[c].measured[ROW] + margin_axis(&cs, ROW, cbw);
            ch = self.nodes[c].measured[COL] + margin_axis(&cs, COL, cbw);
        }
        self.layout(c, cw, ch, Exactly, Exactly, cbw, cbh, true);
        self.position_absolute_child(n, c, main, rev, true, cbw, cbh);
        self.position_absolute_child(n, c, 1 - main, false, false, cbw, cbh);
    }

    #[allow(clippy::too_many_arguments)]
    fn position_absolute_child(
        &mut self,
        n: usize,
        c: usize,
        axis: usize,
        rev: bool,
        is_main: bool,
        cbw: f32,
        cbh: f32,
    ) {
        let s = self.nodes[n].s.clone();
        let cs = self.nodes[c].s.clone();
        let cb = if axis == ROW { cbw } else { cbh };
        let parent_size = self.nodes[n].measured[axis];
        let child_size = self.nodes[c].measured[axis];
        let left = if inset_defined(&cs, axis) {
            inset_value(&cs, axis, cb) + border_edge(&s, axis) + margin_edge(&cs, axis, cb)
        } else if inset_defined(&cs, axis + 2) {
            parent_size
                - child_size
                - border_edge(&s, axis + 2)
                - margin_edge(&cs, axis + 2, cb)
                - inset_value(&cs, axis + 2, cb)
        } else {
            // No insets: placed by justify-content (main axis) or align-items (cross axis), from the flex start.
            #[derive(PartialEq)]
            enum Place {
                Start,
                End,
                Center,
            }
            let place = if is_main {
                match s.justify_content {
                    Align::FlexEnd => Place::End,
                    Align::Center | Align::SpaceAround | Align::SpaceEvenly => Place::Center,
                    _ => Place::Start,
                }
            } else {
                let mut a = self.child_align(n, c);
                if s.flex_wrap == 2 {
                    a = if a == Align::FlexEnd {
                        Align::FlexStart
                    } else if a != Align::Center {
                        Align::FlexEnd
                    } else {
                        a
                    };
                }
                match a {
                    Align::FlexEnd => Place::End,
                    Align::Center => Place::Center,
                    _ => Place::Start,
                }
            };
            let fs = start_edge(axis, rev);
            let fe = end_edge(axis, rev);
            let p = match place {
                Place::Start => margin_edge(&cs, fs, cbw) + self.nodes[n].border[fs] + self.nodes[n].padding[fs],
                Place::End => {
                    let end = self.nodes[n].border[fe] + margin_edge(&cs, fe, cbw) + self.nodes[n].padding[fe];
                    parent_size - child_size - end
                }
                Place::Center => {
                    let content = parent_size
                        - self.nodes[n].border[fs]
                        - self.nodes[n].border[fe]
                        - self.nodes[n].padding[fs]
                        - self.nodes[n].padding[fe];
                    let outer = child_size + margin_axis(&cs, axis, cbw);
                    (content - outer) / 2.0
                        + self.nodes[n].border[fs]
                        + margin_edge(&cs, fs, cbw)
                        + self.nodes[n].padding[fs]
                }
            };
            if rev { parent_size - child_size - p } else { p }
        };
        self.nodes[c].pos[axis] = left;
        self.nodes[c].pos[axis + 2] = parent_size - child_size - left;
    }
}
