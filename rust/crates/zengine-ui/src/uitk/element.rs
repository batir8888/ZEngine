//! Visual elements (UIToolkit.h `VisualElement`, UITKElement.cpp).
//!
//! Elements live in a per-thread registry and are addressed by copyable handles: [`Element`] (any element, the
//! C++ `VisualElement*`) and [`Handle<T>`] (an element whose kind is `T`, e.g. `Handle<Button>`). Ownership follows
//! the C++ `unique_ptr` rules: an element in a tree is owned by its parent; a detached element is owned by an
//! [`Owned`] value, which destroys it (and its subtree) when dropped unless it is added to a parent. Using the
//! handle of a destroyed element panics.
//!
//! The per-type behaviour (C++ virtual methods) is the [`Kind`] trait. Kinds keep their state in `Cell`s and
//! `RefCell`s: callbacks run while the element is in use, so all methods take `&self`.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;
use std::ops::Deref;
use std::rc::{Rc, Weak};

use zengine_core::Json;
use zengine_math::Vec2;

use super::events::{Event, EventType, PickingMode};
use super::geometry::{Affine, Rect};
use super::layout::{FlexState, MeasureMode};
use super::paint::Painter;
use super::panel::PanelInner;
use super::style::{
    ComputedStyle, Declaration, Ease, Prop, StyleSheet, Token, ancestor_pseudo_mask, class_affects_descendants,
    name_affects_descendants, parse_declarations, pseudo, tokens_text,
};
use super::util::atoi;

pub use super::controls::{FieldData, TextData};

// ------------------------------------------------------------------ kinds

/// `&dyn Any` access for [`Kind`] objects (implemented for every `'static` type).
pub trait AsAny {
    fn as_any(&self) -> &dyn Any;
}
impl<T: Any> AsAny for T {
    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// The per-type behaviour of an element (the C++ virtual methods of `VisualElement`). `e` is the element the kind
/// belongs to.
#[allow(unused_variables)]
pub trait Kind: AsAny + 'static {
    fn type_name(&self) -> &'static str {
        "VisualElement"
    }
    /// Where `add` / `insert` put children (e.g. a ScrollView's content).
    fn content_container(&self, e: Element) -> Element {
        e
    }
    /// Default action, called for each element on the bubble path.
    fn handle_event(&self, e: Element, ev: &mut Event) {}
    /// Whether `handle_event` acts on `EventType::GeometryChanged` (false avoids building an event per layout box).
    fn handles_geometry_changed(&self) -> bool {
        false
    }
    fn paint_content(&self, e: Element, p: &mut Painter) {}
    fn on_attach(&self, e: Element) {}
    fn on_style_resolved(&self, e: Element) {}
    /// UXML attributes. Overrides fall back to [`Handle::base_set_attribute`] (or a base kind's version).
    fn set_attribute(&self, e: Element, attr: &str, value: &str) -> bool {
        e.base_set_attribute(attr, value)
    }
    fn is_bindable(&self) -> bool {
        false
    }
    fn get_value_json(&self) -> Json {
        Json::Null
    }
    fn set_value_json(&self, e: Element, v: &Json, notify: bool) {}
    /// For leaves with intrinsic size (text, images).
    fn has_measure(&self, e: Element) -> bool {
        false
    }
    fn measure(&self, e: Element, width: f32, width_mode: MeasureMode, height: f32, height_mode: MeasureMode) -> Vec2 {
        Vec2::default()
    }
    /// Text-bearing elements (C++ `TextElement` and its subclasses).
    fn text_data(&self) -> Option<&TextData> {
        None
    }
    /// Labelled fields (C++ `BaseField` and its subclasses).
    fn field_data(&self) -> Option<&FieldData> {
        None
    }
    /// The element's text (TextElement::Text, TextInput::text, ...).
    fn text(&self, e: Element) -> String {
        self.text_data().map(|t| t.text.borrow().clone()).unwrap_or_default()
    }
    /// SetText of the C++ classes that have one.
    fn set_text(&self, e: Element, t: &str) {
        if let Some(d) = self.text_data() {
            d.set(e, t);
        }
    }
}

/// A plain element (C++ `VisualElement`).
#[derive(Default)]
pub struct VisualElement;
impl Kind for VisualElement {}

impl VisualElement {
    #[allow(clippy::new_ret_no_self)]
    pub fn new() -> Owned<VisualElement> {
        Owned::new(VisualElement)
    }
}

// ------------------------------------------------------------------ handles

/// A handle to an element whose kind is `T` (`T = dyn Kind`: any element, see [`Element`]).
pub struct Handle<T: ?Sized> {
    id: u32,
    _p: PhantomData<*const T>,
}

/// Any element (C++ `VisualElement*`).
pub type Element = Handle<dyn Kind>;

impl<T: ?Sized> Clone for Handle<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T: ?Sized> Copy for Handle<T> {}
impl<A: ?Sized, B: ?Sized> PartialEq<Handle<B>> for Handle<A> {
    fn eq(&self, o: &Handle<B>) -> bool {
        self.id == o.id
    }
}
impl<T: ?Sized> Eq for Handle<T> {}
impl<T: ?Sized> Hash for Handle<T> {
    fn hash<H: Hasher>(&self, h: &mut H) {
        self.id.hash(h);
    }
}
impl<T: ?Sized> fmt::Debug for Handle<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Element({})", self.id)
    }
}
impl<T: ?Sized> Default for Handle<T> {
    fn default() -> Self {
        Self::NONE
    }
}
impl<T: Kind> From<Handle<T>> for Element {
    fn from(h: Handle<T>) -> Element {
        h.el()
    }
}

/// Typed access to an element's kind (keeps the element's data alive while borrowed).
pub struct KindRef<T> {
    node: Rc<Node>,
    _p: PhantomData<T>,
}
impl<T: Kind> Deref for KindRef<T> {
    type Target = T;
    fn deref(&self) -> &T {
        self.node.kind.as_ref().as_any().downcast_ref::<T>().expect("element kind")
    }
}

impl<T: Kind> Handle<T> {
    /// The kind data (C++ fields of the subclass).
    pub fn kind(self) -> KindRef<T> {
        let node = node_of(self.el());
        assert!(node.kind.as_ref().as_any().is::<T>(), "element {} is not a {}", self.id, std::any::type_name::<T>());
        KindRef { node, _p: PhantomData }
    }
    /// Runs `f` on the kind data.
    pub fn with<R>(self, f: impl FnOnce(&T) -> R) -> R {
        f(&self.kind())
    }
}

// ------------------------------------------------------------------ owned elements

/// An element that is not in a tree (C++ `std::unique_ptr<VisualElement>`): dropping it destroys the element and
/// its subtree; adding it to a parent hands the ownership over.
pub struct Owned<T: ?Sized = dyn Kind> {
    h: Handle<T>,
}

impl<T: Kind> Owned<T> {
    /// Creates a detached element of kind `T`.
    pub fn new(kind: T) -> Owned<T> {
        let id = create_node(Box::new(kind));
        Owned { h: Handle { id, _p: PhantomData } }
    }
    /// The untyped owner.
    pub fn upcast(self) -> Owned {
        let id = std::mem::ManuallyDrop::new(self).h.id;
        Owned { h: Handle { id, _p: PhantomData } }
    }
}

impl<T: ?Sized> Owned<T> {
    pub fn handle(&self) -> Handle<T> {
        self.h
    }
    /// Releases the ownership without destroying the element (it stays alive, detached, until `destroy`).
    pub fn into_handle(self) -> Handle<T> {
        std::mem::ManuallyDrop::new(self).h
    }
    pub(crate) fn from_handle(h: Handle<T>) -> Owned<T> {
        Owned { h }
    }
}

impl Owned {
    /// The typed owner, if the element's kind is `U`.
    pub fn downcast<U: Kind>(self) -> Result<Owned<U>, Owned> {
        if self.h.is::<U>() {
            let id = std::mem::ManuallyDrop::new(self).h.id;
            Ok(Owned { h: Handle { id, _p: PhantomData } })
        } else {
            Err(self)
        }
    }
}

impl<T: ?Sized> Deref for Owned<T> {
    type Target = Handle<T>;
    fn deref(&self) -> &Handle<T> {
        &self.h
    }
}

impl<T: ?Sized> Drop for Owned<T> {
    fn drop(&mut self) {
        if self.h.id != 0 {
            destroy(self.h.id);
        }
    }
}

// ------------------------------------------------------------------ node storage

pub(crate) type EventFn = Rc<dyn Fn(&mut Event)>;
pub(crate) type PaintFn = Rc<dyn Fn(&mut Painter, Rect)>;

#[derive(Clone)]
pub(crate) struct Callback {
    pub id: i32,
    pub ty: EventType,
    pub trickle: bool,
    pub f: EventFn,
}

/// Transitions in flight: property -> (from, to, start, duration, delay, ease) on 4 floats.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Transition {
    pub prop: Prop,
    pub from: [f32; 4],
    pub to: [f32; 4],
    pub start: f64,
    pub duration: f32,
    pub delay: f32,
    pub ease: Ease,
}

pub(crate) struct NodeData {
    pub parent: Option<Element>,
    pub panel: Weak<PanelInner>,
    pub children: Vec<Element>,
    pub name: String,
    pub tooltip: String,
    pub binding_path: String,
    pub view_data_key: String,
    pub classes: Vec<String>,
    pub inline: Vec<Declaration>,
    pub sheets: Vec<Rc<StyleSheet>>,
    pub style: Rc<ComputedStyle>,
    pub style_dirty: bool,
    /// Some descendant has `style_dirty` (restyling skips clean subtrees). Set on every ancestor of a dirty
    /// element until the next restyle.
    pub child_style_dirty: bool,
    /// The style copies a non-inherited property of the parent (`inherit`).
    pub style_uses_parent: bool,
    pub has_style: bool,
    pub pseudo: u32,
    pub enabled_self: bool,
    pub picking_mode: PickingMode,
    pub focusable: bool,
    pub tab_index: i32,
    pub delegates_focus: bool,
    pub user_data: Option<Rc<dyn Any>>,
    pub user_json: Json,
    pub extra_translate: Vec2,
    /// Layout results: relative to the parent's border box.
    pub layout: Rect,
    /// Padding + border per edge (left, top, right, bottom) from the last layout.
    pub pb: [f32; 4],
    pub world: Affine,
    pub callbacks: Vec<Callback>,
    pub transitions: Vec<Transition>,
    pub gvc: Option<PaintFn>,
    pub live_content: bool,
    /// What the subtree painted last time, clipping ignored: bounds (x0, y0, x1, y1) relative to the element's
    /// painter-space origin and the linear part of the painter transform then. A paint skips a subtree whose bounds
    /// miss the clip. Valid while `ink_epoch` is the panel's (0: the element or something under it changed).
    pub ink: [f32; 4],
    pub ink_lin: [f32; 4],
    pub ink_epoch: u64,
    /// Results of `Kind::measure` since the element last changed: (width, mode, height, mode) -> size.
    pub measure_cache: Vec<(f32, MeasureMode, f32, MeasureMode, Vec2)>,
    /// Layout results and caches kept between layout passes.
    pub flex: FlexState,
}

impl Default for NodeData {
    fn default() -> Self {
        Self {
            parent: None,
            panel: Weak::new(),
            children: Vec::new(),
            name: String::new(),
            tooltip: String::new(),
            binding_path: String::new(),
            view_data_key: String::new(),
            classes: Vec::new(),
            inline: Vec::new(),
            sheets: Vec::new(),
            style: DEFAULT_STYLE.with(Rc::clone),
            style_dirty: true,
            child_style_dirty: false,
            style_uses_parent: false,
            has_style: false,
            pseudo: 0,
            enabled_self: true,
            picking_mode: PickingMode::Position,
            focusable: false,
            tab_index: 0,
            delegates_focus: false,
            user_data: None,
            user_json: Json::Null,
            extra_translate: Vec2::default(),
            layout: Rect::default(),
            pb: [0.0; 4],
            world: Affine::IDENTITY,
            callbacks: Vec::new(),
            transitions: Vec::new(),
            gvc: None,
            live_content: false,
            ink: [0.0; 4],
            ink_lin: [0.0; 4],
            ink_epoch: 0,
            measure_cache: Vec::new(),
            flex: FlexState::default(),
        }
    }
}

/// Measurements an element keeps.
const MEASURE_CACHE: usize = 16;

/// Zero-allocation result of matching an element's callbacks for `(ty, trickle)`.
pub(crate) enum MatchedCallbacks {
    None,
    One(EventFn),
    Many(Vec<EventFn>),
}

pub(crate) struct Node {
    pub kind: Box<dyn Kind>,
    pub d: RefCell<NodeData>,
}

/// Packed 32-bit generational handle layout: 20-bit slot index | (12-bit generation << 20).
/// Generation lives in `1..=4095`, so valid handles are always non-zero (`0` = `NONE`).
const IDX_BITS: u32 = 20;
const IDX_MASK: u32 = (1 << IDX_BITS) - 1;
const MAX_GEN: u32 = (1 << (32 - IDX_BITS)) - 1;

#[inline]
fn pack_id(idx: usize, generation: u32) -> u32 {
    debug_assert!(idx <= IDX_MASK as usize && (1..=MAX_GEN).contains(&generation));
    (generation << IDX_BITS) | (idx as u32)
}

#[inline]
fn unpack_id(id: u32) -> (usize, u32) {
    ((id & IDX_MASK) as usize, id >> IDX_BITS)
}

struct Slot {
    generation: u32,
    node: Option<Rc<Node>>,
}

struct Registry {
    slots: Vec<Slot>,
    free: Vec<u32>,
}

impl Registry {
    #[inline]
    fn get_ref(&self, id: u32) -> Option<&Node> {
        if id == 0 {
            return None;
        }
        let (idx, generation) = unpack_id(id);
        let slot = self.slots.get(idx)?;
        if slot.generation != generation {
            return None;
        }
        slot.node.as_deref()
    }

    #[inline]
    fn get_rc(&self, id: u32) -> Option<Rc<Node>> {
        if id == 0 {
            return None;
        }
        let (idx, generation) = unpack_id(id);
        let slot = self.slots.get(idx)?;
        if slot.generation != generation {
            return None;
        }
        slot.node.clone()
    }

    #[inline]
    fn remove(&mut self, id: u32) -> Option<Rc<Node>> {
        if id == 0 {
            return None;
        }
        let (idx, generation) = unpack_id(id);
        let slot = self.slots.get_mut(idx)?;
        if slot.generation != generation {
            return None;
        }
        let removed = slot.node.take()?;
        slot.generation = if slot.generation >= MAX_GEN { 1 } else { slot.generation + 1 };
        self.free.push(idx as u32);
        Some(removed)
    }
}

thread_local! {
    // Dense per-thread generational slab (O(1) array indexing, zero hashing).
    static REGISTRY: RefCell<Registry> = const { RefCell::new(Registry { slots: Vec::new(), free: Vec::new() }) };
    static NEXT_CALLBACK: Cell<i32> = const { Cell::new(1) };
    /// A trickle-down GeometryChanged callback was registered (ancestors then hear about layout changes below).
    static GEOMETRY_TRICKLE: Cell<bool> = const { Cell::new(false) };
    /// Shared initial style for newly created elements before their first restyle.
    static DEFAULT_STYLE: Rc<ComputedStyle> = Rc::new(ComputedStyle::default());
}

pub(crate) fn geometry_trickle_used() -> bool {
    GEOMETRY_TRICKLE.with(Cell::get)
}

fn create_node(kind: Box<dyn Kind>) -> u32 {
    let node = Rc::new(Node { kind, d: RefCell::new(NodeData::default()) });
    REGISTRY.with(|r| {
        let mut r = r.borrow_mut();
        if let Some(idx) = r.free.pop() {
            let slot = &mut r.slots[idx as usize];
            slot.node = Some(node);
            pack_id(idx as usize, slot.generation)
        } else {
            let idx = r.slots.len();
            assert!(idx <= IDX_MASK as usize, "UI element slab capacity exceeded");
            r.slots.push(Slot { generation: 1, node: Some(node) });
            pack_id(idx, 1)
        }
    })
}

/// Runs `f` on a direct `&Node` borrow from the slab (zero hashing, zero `Rc::clone`).
/// `f` must be non-reentrant and must not create or destroy UI elements.
#[inline]
pub(crate) fn try_with_node<R>(id: u32, f: impl FnOnce(&Node) -> R) -> Option<R> {
    if id == 0 {
        return None;
    }
    REGISTRY
        .try_with(|r| {
            let r = r.borrow();
            Some(f(r.get_ref(id)?))
        })
        .ok()
        .flatten()
}

/// Runs `f` on a direct `&Node` borrow from the slab, panicking if destroyed.
#[inline]
pub(crate) fn with_node<T: ?Sized, R>(e: Handle<T>, f: impl FnOnce(&Node) -> R) -> R {
    try_with_node(e.id, f).unwrap_or_else(|| panic!("use of a destroyed UI element ({})", e.id))
}

#[inline]
pub(crate) fn try_node(id: u32) -> Option<Rc<Node>> {
    if id == 0 {
        return None;
    }
    REGISTRY.try_with(|r| r.borrow().get_rc(id)).ok().flatten()
}

#[inline]
pub(crate) fn node_of<T: ?Sized>(e: Handle<T>) -> Rc<Node> {
    try_node(e.id).unwrap_or_else(|| panic!("use of a destroyed UI element ({})", e.id))
}

/// Destroys an element and its subtree (C++ `~VisualElement`).
fn destroy(id: u32) {
    let Some(node) = try_node(id) else { return };
    let e = Element { id, _p: PhantomData };
    let panel = node.d.borrow().panel.upgrade();
    if let Some(p) = panel {
        p.element_detached(e); // covers the subtree
    }
    let parent = node.d.borrow_mut().parent.take();
    if let Some(p) = parent.filter(|p| p.is_alive()) {
        with_node(p, |pn| pn.d.borrow_mut().children.retain(|c| c.id != id));
        p.mark_dirty_layout();
    }
    let mut dropped = Vec::new();
    collect_and_remove_subtree(id, &mut dropped);
    drop(node);
    // Dropped outside the registry borrow: kinds/callbacks may destroy other elements on drop.
    drop(dropped);
}

/// Collects and removes `id` and all its descendants from `REGISTRY` in a single batch.
fn collect_and_remove_subtree(root_id: u32, dropped: &mut Vec<Rc<Node>>) {
    let mut stack = vec![root_id];
    let _ = REGISTRY.try_with(|r| {
        let mut r = r.borrow_mut();
        while let Some(id) = stack.pop() {
            let Some(node) = r.remove(id) else { continue };
            let mut d = node.d.borrow_mut();
            d.parent = None;
            for c in d.children.drain(..) {
                stack.push(c.id);
            }
            drop(d);
            dropped.push(node);
        }
    });
}

// ------------------------------------------------------------------ element API

impl<T: ?Sized> Handle<T> {
    /// The null handle.
    pub const NONE: Self = Handle { id: 0, _p: PhantomData };

    /// The untyped handle.
    pub fn el(self) -> Element {
        Handle { id: self.id, _p: PhantomData }
    }
    /// A typed handle without checking the kind (for kinds that know their own element).
    pub fn cast<U: ?Sized>(self) -> Handle<U> {
        Handle { id: self.id, _p: PhantomData }
    }
    pub fn handle(self) -> u32 {
        self.id
    }
    pub fn from_handle(h: u32) -> Option<Element> {
        try_with_node(h, |_| Element { id: h, _p: PhantomData })
    }
    pub fn is_none(self) -> bool {
        self.id == 0
    }
    /// The element has not been destroyed.
    pub fn is_alive(self) -> bool {
        try_with_node(self.id, |_| ()).is_some()
    }
    fn node(self) -> Rc<Node> {
        node_of(self)
    }

    pub fn type_name(self) -> &'static str {
        with_node(self, |n| n.kind.type_name())
    }
    pub fn is<U: Kind>(self) -> bool {
        try_with_node(self.id, |n| n.kind.as_ref().as_any().is::<U>()).unwrap_or(false)
    }
    pub fn downcast<U: Kind>(self) -> Option<Handle<U>> {
        self.is::<U>().then(|| self.cast())
    }

    // -------------------------------------------------------------- hierarchy

    pub fn parent(self) -> Option<Element> {
        with_node(self, |n| n.d.borrow().parent)
    }
    pub fn panel(self) -> Option<Rc<PanelInner>> {
        with_node(self, |n| n.d.borrow().panel.upgrade())
    }
    pub fn content_container(self) -> Element {
        self.node().kind.content_container(self.el())
    }
    /// Adds into the content container (e.g. a ScrollView's content).
    #[allow(clippy::should_implement_trait)]
    pub fn add<U: ?Sized>(self, child: Owned<U>) -> Handle<U> {
        let c = self.content_container();
        if c == self { self.hierarchy_add(child) } else { c.add(child) }
    }
    pub fn insert<U: ?Sized>(self, index: usize, child: Owned<U>) -> Handle<U> {
        let c = self.content_container();
        if c == self { self.hierarchy_insert(index, child) } else { c.insert(index, child) }
    }
    /// Adds into the element itself (not its content container).
    pub fn hierarchy_add<U: ?Sized>(self, child: Owned<U>) -> Handle<U> {
        self.hierarchy_insert(usize::MAX, child)
    }
    pub fn hierarchy_insert<U: ?Sized>(self, index: usize, child: Owned<U>) -> Handle<U> {
        let raw = child.into_handle();
        if raw.id == 0 {
            return raw;
        }
        let node = self.node();
        let cn = raw.node();
        // Re-parenting an element owned elsewhere is not supported: callers move ownership.
        cn.d.borrow_mut().parent = None;
        let panel = {
            let mut d = node.d.borrow_mut();
            let index = index.min(d.children.len());
            d.children.insert(index, raw.el());
            // Leaves with a measure function cannot get layout children.
            d.measure_cache.clear();
            d.flex.dirty = true;
            d.panel.upgrade()
        };
        cn.d.borrow_mut().parent = Some(self.el());
        if let Some(p) = &panel {
            raw.set_panel(Some(p));
            p.bump_structure();
        } else {
            raw.mark_dirty_style();
        }
        self.mark_dirty_layout();
        raw
    }
    /// Detaches the element; dropping the result destroys it.
    #[must_use = "dropping the removed element destroys it"]
    pub fn remove_from_hierarchy(self) -> Option<Owned<T>> {
        let p = self.parent()?;
        let pn = p.node();
        {
            let mut d = pn.d.borrow_mut();
            let pos = d.children.iter().position(|c| c.id == self.id)?;
            d.children.remove(pos);
            d.measure_cache.clear();
        }
        self.node().d.borrow_mut().parent = None;
        if let Some(pp) = p.panel() {
            pp.bump_structure();
        }
        if self.panel().is_some() {
            self.set_panel(None);
        }
        p.mark_dirty_layout();
        Some(Owned::from_handle(self))
    }
    /// Removes and destroys the element (`RemoveFromHierarchy()` with the result discarded).
    pub fn remove(self) {
        drop(self.remove_from_hierarchy());
    }
    /// Removes and destroys all children of the content container in a single batched pass.
    pub fn clear(self) {
        let c = self.content_container();
        if c != self {
            c.clear();
            return;
        }
        let (children, panel) = with_node(self, |node| {
            let mut d = node.d.borrow_mut();
            if d.children.is_empty() {
                return (Vec::new(), None);
            }
            let ch = std::mem::take(&mut d.children);
            d.measure_cache.clear();
            (ch, d.panel.upgrade())
        });
        if children.is_empty() {
            return;
        }
        if let Some(p) = &panel {
            for &ch in &children {
                if ch.is_alive() {
                    ch.detach_panel_rec();
                }
            }
            // Single O(S + B + G) cleanup pass across all detached subtrees while `parent` links still point here.
            p.children_detached(self.el());
            p.bump_structure();
        }
        let mut dropped = Vec::with_capacity(children.len());
        for ch in children {
            collect_and_remove_subtree(ch.id, &mut dropped);
        }
        drop(dropped);
        self.mark_dirty_layout();
    }

    /// Recursively notifies `DetachFromPanel` and clears the panel weak pointer without invoking per-node panel cleanup.
    fn detach_panel_rec(self) {
        let Some(node) = try_node(self.id) else { return };
        if node.d.borrow().panel.strong_count() == 0 {
            return;
        }
        self.invoke_direct(&node, EventType::DetachFromPanel);
        node.d.borrow_mut().panel = Weak::new();
        let mut i = 0;
        loop {
            let c = node.d.borrow().children.get(i).copied();
            let Some(c) = c else { break };
            c.detach_panel_rec();
            i += 1;
        }
    }

    pub fn child_count(self) -> usize {
        with_node(self, |n| n.d.borrow().children.len())
    }
    pub fn child_at(self, i: usize) -> Element {
        with_node(self, |n| n.d.borrow().children[i])
    }
    pub fn children(self) -> Vec<Element> {
        with_node(self, |n| n.d.borrow().children.clone())
    }
    pub fn index_in_parent(self) -> Option<usize> {
        REGISTRY.with(|r| {
            let r = r.borrow();
            let p = r.get_ref(self.id)?.d.borrow().parent?;
            r.get_ref(p.id)?.d.borrow().children.iter().position(|c| c.id == self.id)
        })
    }
    pub fn bring_to_front(self) {
        if let Some(p) = self.parent()
            && let Some(o) = self.remove_from_hierarchy()
        {
            p.hierarchy_add(o);
        }
    }
    pub fn send_to_back(self) {
        if let Some(p) = self.parent()
            && let Some(o) = self.remove_from_hierarchy()
        {
            p.hierarchy_insert(0, o);
        }
    }
    pub fn is_ancestor_of<U: ?Sized>(self, e: Handle<U>) -> bool {
        if e.id == 0 || self.id == 0 {
            return false;
        }
        REGISTRY.with(|r| {
            let r = r.borrow();
            let mut a = r.get_ref(e.id).and_then(|n| n.d.borrow().parent);
            while let Some(x) = a {
                if x.id == self.id {
                    return true;
                }
                a = r.get_ref(x.id).and_then(|n| n.d.borrow().parent);
            }
            false
        })
    }
    /// `e` is this element or inside it.
    pub fn contains_element<U: ?Sized>(self, e: Handle<U>) -> bool {
        e.id != 0 && (e.id == self.id || self.is_ancestor_of(e))
    }

    /// Moves the element and its subtree to a panel (or out of one).
    pub(crate) fn set_panel(self, p: Option<&Rc<PanelInner>>) {
        let old = self.panel();
        if old.as_ref().map(Rc::as_ptr) == p.map(Rc::as_ptr) {
            return;
        }
        self.set_panel_rec(p);
        if let Some(p) = p {
            self.flag_ancestors_style_dirty();
            p.request_style();
        }
        // Once for the whole subtree: the panel drops what belongs to the element or anything under it.
        if let Some(old) = old {
            old.element_detached(self.el());
        }
    }

    fn set_panel_rec(self, p: Option<&Rc<PanelInner>>) {
        let node = self.node();
        let old = node.d.borrow().panel.upgrade();
        if old.as_ref().map(Rc::as_ptr) == p.map(Rc::as_ptr) {
            return;
        }
        if old.is_some() {
            self.invoke_direct(&node, EventType::DetachFromPanel);
        }
        node.d.borrow_mut().panel = p.map_or_else(Weak::new, Rc::downgrade);
        let mut i = 0;
        loop {
            let c = node.d.borrow().children.get(i).copied();
            let Some(c) = c else { break };
            c.set_panel_rec(p);
            i += 1;
        }
        if p.is_some() {
            {
                let mut d = node.d.borrow_mut();
                d.style_dirty = true;
                d.child_style_dirty = true;
                // Sizes and transforms kept from before may not hold here (another text scale, scrolled away).
                d.measure_cache.clear();
                d.flex.dirty = true;
            }
            node.kind.on_attach(self.el());
            self.invoke_direct(&node, EventType::AttachToPanel);
        }
    }

    /// Calls the callbacks registered for `ty` directly (attach / detach notifications).
    fn invoke_direct(self, node: &Node, ty: EventType) {
        let has = node.d.borrow().callbacks.iter().any(|c| c.ty == ty);
        if !has {
            return;
        }
        let cbs: Vec<Callback> = node.d.borrow().callbacks.iter().filter(|c| c.ty == ty).cloned().collect();
        let mut ev = Event::new(ty);
        ev.target = Some(self.el());
        ev.current_target = Some(self.el());
        for cb in cbs {
            (cb.f)(&mut ev);
        }
    }

    // -------------------------------------------------------------- identity and styling

    pub fn name(self) -> String {
        with_node(self, |n| n.d.borrow().name.clone())
    }
    pub fn set_name(self, n: &str) {
        let old = with_node(self, |node| std::mem::replace(&mut node.d.borrow_mut().name, n.to_string()));
        if old == n {
            return;
        }
        if name_affects_descendants(&old) || name_affects_descendants(n) {
            self.mark_dirty_style();
        } else {
            self.mark_dirty_style_self();
        }
    }
    pub fn tooltip(self) -> String {
        with_node(self, |n| n.d.borrow().tooltip.clone())
    }
    pub fn set_tooltip(self, t: &str) {
        with_node(self, |n| n.d.borrow_mut().tooltip = t.to_string());
    }
    pub fn binding_path(self) -> String {
        with_node(self, |n| n.d.borrow().binding_path.clone())
    }
    pub fn set_binding_path(self, p: &str) {
        let panel = with_node(self, |n| {
            let mut d = n.d.borrow_mut();
            if d.binding_path == p {
                return None;
            }
            d.binding_path = p.to_string();
            d.panel.upgrade()
        });
        if let Some(panel) = panel {
            panel.bump_structure();
        }
    }
    pub fn view_data_key(self) -> String {
        with_node(self, |n| n.d.borrow().view_data_key.clone())
    }
    pub fn set_view_data_key(self, k: &str) {
        with_node(self, |n| n.d.borrow_mut().view_data_key = k.to_string());
    }

    pub fn add_class(self, c: &str) {
        if c.is_empty() {
            return;
        }
        let node = self.node();
        let skip_dirty = {
            let mut d = node.d.borrow_mut();
            if d.classes.iter().any(|x| x == c) {
                return;
            }
            d.classes.push(c.to_string());
            d.panel.strong_count() == 0 && d.style_dirty && d.children.is_empty()
        };
        if !skip_dirty {
            self.mark_dirty_class(c);
        }
    }
    pub fn remove_class(self, c: &str) {
        let node = self.node();
        let removed = {
            let mut d = node.d.borrow_mut();
            match d.classes.iter().position(|x| x == c) {
                Some(i) => {
                    d.classes.remove(i);
                    true
                }
                None => false,
            }
        };
        if removed {
            self.mark_dirty_class(c);
        }
    }
    /// Restyles after a class change: the subtree when sheets use the class in an ancestor position.
    fn mark_dirty_class(self, c: &str) {
        if class_affects_descendants(c) { self.mark_dirty_style() } else { self.mark_dirty_style_self() }
    }
    pub fn enable_class(self, c: &str, on: bool) {
        if on { self.add_class(c) } else { self.remove_class(c) }
    }
    pub fn toggle_class(self, c: &str) {
        self.enable_class(c, !self.has_class(c));
    }
    pub fn has_class(self, c: &str) -> bool {
        with_node(self, |n| n.d.borrow().classes.iter().any(|x| x == c))
    }
    pub fn classes(self) -> Vec<String> {
        with_node(self, |n| n.d.borrow().classes.clone())
    }
    pub fn clear_classes(self) {
        let node = self.node();
        if node.d.borrow().classes.is_empty() {
            return;
        }
        let classes = std::mem::take(&mut node.d.borrow_mut().classes);
        if classes.iter().any(|c| class_affects_descendants(c)) {
            self.mark_dirty_style();
        } else {
            self.mark_dirty_style_self();
        }
    }

    /// Inline style property ("" removes it).
    pub fn set_style(self, property: &str, value: &str) {
        let d: Vec<Declaration> =
            if value.is_empty() { Vec::new() } else { parse_declarations(&format!("{property}:{value}"), None) };
        let node = self.node();
        {
            // Setting the value it already has changes nothing: no restyle (controls set styles on every refresh).
            let nd = node.d.borrow();
            let cur: Vec<&Declaration> = nd.inline.iter().filter(|x| x.name == property).collect();
            let same = cur.len() == d.len()
                && d.iter().zip(&cur).all(|(n, c)| {
                    n.name == property && c.prop == n.prop && c.has_var == n.has_var && same_tokens(&c.value, &n.value)
                });
            if same {
                return;
            }
        }
        {
            let mut nd = node.d.borrow_mut();
            nd.inline.retain(|x| x.name != property);
            nd.inline.extend(d);
        }
        self.mark_dirty_style_self();
    }
    pub fn set_inline_style(self, css: &str) {
        let d = parse_declarations(css, None);
        let node = self.node();
        if node.d.borrow().inline == d {
            return;
        }
        node.d.borrow_mut().inline = d;
        self.mark_dirty_style_self();
    }
    pub fn inline_style_text(self) -> String {
        let node = self.node();
        let d = node.d.borrow();
        let mut out: String =
            d.inline.iter().map(|decl| format!("{}: {}; ", decl.name, tokens_text(&decl.value))).collect();
        out.pop();
        out
    }
    pub fn inline_declarations(self) -> Vec<Declaration> {
        self.node().d.borrow().inline.clone()
    }
    pub fn add_style_sheet(self, s: Rc<StyleSheet>) {
        let node = self.node();
        if node.d.borrow().sheets.iter().any(|x| Rc::ptr_eq(x, &s)) {
            return;
        }
        node.d.borrow_mut().sheets.push(s);
        self.mark_dirty_style();
    }
    pub fn remove_style_sheet(self, s: &Rc<StyleSheet>) {
        let node = self.node();
        let pos = node.d.borrow().sheets.iter().position(|x| Rc::ptr_eq(x, s));
        if let Some(i) = pos {
            node.d.borrow_mut().sheets.remove(i);
            self.mark_dirty_style();
        }
    }
    pub fn style_sheets(self) -> Vec<Rc<StyleSheet>> {
        self.node().d.borrow().sheets.clone()
    }
    /// The computed style.
    pub fn style(self) -> Rc<ComputedStyle> {
        with_node(self, |n| n.d.borrow().style.clone())
    }
    pub fn pseudo_states(self) -> u32 {
        with_node(self, |n| n.d.borrow().pseudo)
    }
    pub fn set_pseudo(self, state: u32, on: bool) {
        let changed = with_node(self, |node| {
            let mut d = node.d.borrow_mut();
            let n = if on { d.pseudo | state } else { d.pseudo & !state };
            if n == d.pseudo {
                return false;
            }
            d.pseudo = n;
            true
        });
        if !changed {
            return;
        }
        if state & ancestor_pseudo_mask() != 0 {
            self.mark_dirty_style();
        } else {
            self.mark_dirty_style_self();
        }
    }

    pub fn enabled_self(self) -> bool {
        with_node(self, |n| n.d.borrow().enabled_self)
    }
    pub fn set_enabled(self, on: bool) {
        let changed = with_node(self, |node| {
            let mut d = node.d.borrow_mut();
            if d.enabled_self == on {
                return false;
            }
            d.enabled_self = on;
            true
        });
        if !changed {
            return;
        }
        self.el().visit(&mut |e| e.set_pseudo(pseudo::DISABLED, !e.enabled_in_hierarchy()));
    }
    pub fn enabled_in_hierarchy(self) -> bool {
        REGISTRY.with(|r| {
            let r = r.borrow();
            let mut a = Some(self.el());
            while let Some(x) = a {
                let n = r.get_ref(x.id).unwrap_or_else(|| panic!("use of a destroyed UI element ({})", x.id));
                let d = n.d.borrow();
                if !d.enabled_self {
                    return false;
                }
                a = d.parent;
            }
            true
        })
    }
    pub fn picking_mode(self) -> PickingMode {
        with_node(self, |n| n.d.borrow().picking_mode)
    }
    pub fn set_picking_mode(self, m: PickingMode) {
        with_node(self, |n| n.d.borrow_mut().picking_mode = m);
    }
    pub fn focusable(self) -> bool {
        with_node(self, |n| n.d.borrow().focusable)
    }
    pub fn set_focusable(self, on: bool) {
        with_node(self, |n| n.d.borrow_mut().focusable = on);
    }
    pub fn tab_index(self) -> i32 {
        with_node(self, |n| n.d.borrow().tab_index)
    }
    pub fn set_tab_index(self, i: i32) {
        with_node(self, |n| n.d.borrow_mut().tab_index = i);
    }
    /// Focusing it focuses the first focusable child.
    pub fn delegates_focus(self) -> bool {
        with_node(self, |n| n.d.borrow().delegates_focus)
    }
    pub fn set_delegates_focus(self, on: bool) {
        with_node(self, |n| n.d.borrow_mut().delegates_focus = on);
    }
    /// Free data (C++ `void* userData`).
    pub fn user_data(self) -> Option<Rc<dyn Any>> {
        with_node(self, |n| n.d.borrow().user_data.clone())
    }
    pub fn set_user_data(self, data: Option<Rc<dyn Any>>) {
        let old = with_node(self, |n| std::mem::replace(&mut n.d.borrow_mut().user_data, data));
        drop(old);
    }
    /// Free JSON data (e.g. scripts).
    pub fn user_json(self) -> Json {
        with_node(self, |n| n.d.borrow().user_json.clone())
    }
    pub fn set_user_json(self, j: Json) {
        with_node(self, |n| n.d.borrow_mut().user_json = j);
    }
    /// Borrows the user JSON immutably without cloning.
    pub fn read_user_json<R>(self, f: impl FnOnce(&Json) -> R) -> R {
        let node = self.node();
        let d = node.d.borrow();
        f(&d.user_json)
    }
    /// Edits the user JSON in place (it is turned into an object when it is null).
    pub fn with_user_json<R>(self, f: impl FnOnce(&mut Json) -> R) -> R {
        let node = self.node();
        let mut d = node.d.borrow_mut();
        f(&mut d.user_json)
    }
    /// `userJson.value(key, default)`.
    pub fn user_value(self, key: &str) -> Option<Json> {
        with_node(self, |n| n.d.borrow().user_json.get(key).cloned())
    }
    /// Sets `userJson[key]`.
    pub fn set_user_value(self, key: &str, v: impl Into<Json>) {
        self.with_user_json(|j| {
            if !j.is_object() {
                *j = Json::Object(Default::default());
            }
            j[key] = v.into();
        });
    }
    /// Offset applied after layout (scrolling). Changing it moves the subtree on the next update without a
    /// layout pass.
    pub fn extra_translate(self) -> Vec2 {
        with_node(self, |n| n.d.borrow().extra_translate)
    }
    pub fn set_extra_translate(self, t: Vec2) {
        let (p, parent) = with_node(self, |node| {
            let mut d = node.d.borrow_mut();
            if d.extra_translate == t {
                return (None, None);
            }
            d.extra_translate = t;
            (d.panel.upgrade(), d.parent)
        });
        // The subtree keeps its own painted bounds (relative to it); the ancestors' moved.
        if let Some(parent) = parent {
            parent.invalidate_ink();
        }
        if let Some(p) = p {
            p.request_transform_subtree(self.el());
        }
    }

    // -------------------------------------------------------------- layout results

    /// Relative to the parent's border box.
    pub fn layout(self) -> Rect {
        with_node(self, |n| n.d.borrow().layout)
    }
    /// Panel space (bounding box of the transformed rect).
    pub fn world_bound(self) -> Rect {
        let (w, l) = with_node(self, |node| {
            let d = node.d.borrow();
            (d.world, d.layout)
        });
        let p = [
            w.apply(Vec2::new(0.0, 0.0)),
            w.apply(Vec2::new(l.w, 0.0)),
            w.apply(Vec2::new(l.w, l.h)),
            w.apply(Vec2::new(0.0, l.h)),
        ];
        let (mut x0, mut y0, mut x1, mut y1) = (p[0].x, p[0].y, p[0].x, p[0].y);
        for q in &p {
            x0 = x0.min(q.x);
            y0 = y0.min(q.y);
            x1 = x1.max(q.x);
            y1 = y1.max(q.y);
        }
        Rect::new(x0, y0, x1 - x0, y1 - y0)
    }
    /// Local, inside padding and border.
    pub fn content_rect(self) -> Rect {
        with_node(self, |node| {
            let d = node.d.borrow();
            let [l, t, r, b] = d.pb;
            Rect::new(l, t, (d.layout.w - l - r).max(0.0), (d.layout.h - t - b).max(0.0))
        })
    }
    pub fn world_transform(self) -> Affine {
        with_node(self, |n| n.d.borrow().world)
    }
    pub fn world_to_local(self, p: Vec2) -> Vec2 {
        self.world_transform().inverse().apply(p)
    }
    pub fn local_to_world(self, p: Vec2) -> Vec2 {
        self.world_transform().apply(p)
    }
    pub fn mark_dirty_repaint(self) {
        // Children may paint from this element's state (a toggle's checkmark): their kept bounds go too.
        self.el().visit_live(&mut |e| e.node().d.borrow_mut().ink_epoch = 0);
        self.invalidate_ink();
        if let Some(p) = self.panel() {
            p.note_repaint();
        }
    }
    pub fn mark_dirty_layout(self) {
        let node = self.node();
        let p = {
            let mut d = node.d.borrow_mut();
            d.measure_cache.clear();
            d.panel.upgrade()
        };
        self.invalidate_layout();
        if let Some(p) = p {
            p.request_layout();
        }
    }
    /// The element's text changed. While it measures the same at every size it was asked about, the layout stays.
    pub(crate) fn mark_dirty_text(self) {
        let node = self.node();
        let kept = {
            let d = node.d.borrow();
            // A full cache may have dropped a size the kept layout results depend on.
            let complete = !d.measure_cache.is_empty() && d.measure_cache.len() < MEASURE_CACHE;
            (complete && !d.flex.dirty).then(|| d.measure_cache.clone())
        };
        let same = kept.is_some_and(|c| c.iter().all(|c| node.kind.measure(self.el(), c.0, c.1, c.2, c.3) == c.4));
        if !same {
            self.mark_dirty_layout();
        }
    }
    /// Drops the kept layout results of the element and its ancestors (their sizes may depend on it), and the
    /// painted bounds.
    pub(crate) fn invalidate_layout(self) {
        REGISTRY.with(|r| {
            let r = r.borrow();
            let mut a = Some(self.el());
            let mut first = true;
            while let Some(x) = a {
                let Some(node) = r.get_ref(x.id) else { break };
                let mut d = node.d.borrow_mut();
                if !first && d.flex.dirty && d.ink_epoch == 0 {
                    break;
                }
                d.flex.dirty = true;
                d.ink_epoch = 0;
                a = d.parent;
                first = false;
            }
        });
    }
    /// The element's picture changed: the painted bounds of it and its ancestors are measured again on the next
    /// paint (paint culls subtrees by them).
    pub(crate) fn invalidate_ink(self) {
        REGISTRY.with(|r| {
            let r = r.borrow();
            let mut a = Some(self.el());
            while let Some(x) = a {
                let Some(node) = r.get_ref(x.id) else { break };
                let mut d = node.d.borrow_mut();
                d.ink_epoch = 0;
                a = d.parent;
            }
        });
    }
    /// Restyles the element and its subtree (class, name or sheet changes that selectors of descendants see).
    pub fn mark_dirty_style(self) {
        self.el().visit_live(&mut |e| {
            with_node(e, |node| {
                let mut d = node.d.borrow_mut();
                d.style_dirty = true;
                d.child_style_dirty = true;
            });
        });
        self.flag_ancestors_style_dirty();
        if let Some(p) = self.panel() {
            p.request_style();
        }
    }
    /// Restyles the element only (inline styles, pseudo states and classes no selector uses for descendants);
    /// children follow when inherited properties change.
    pub(crate) fn mark_dirty_style_self(self) {
        let p = with_node(self, |node| {
            let mut d = node.d.borrow_mut();
            d.style_dirty = true;
            d.panel.upgrade()
        });
        self.flag_ancestors_style_dirty();
        if let Some(p) = p {
            p.request_style();
        }
    }
    fn flag_ancestors_style_dirty(self) {
        REGISTRY.with(|r| {
            let r = r.borrow();
            let mut a = r.get_ref(self.id).and_then(|n| n.d.borrow().parent);
            while let Some(x) = a {
                let Some(node) = r.get_ref(x.id) else { break };
                let mut d = node.d.borrow_mut();
                if d.child_style_dirty {
                    break;
                }
                d.child_style_dirty = true;
                a = d.parent;
            }
        });
    }

    // -------------------------------------------------------------- events

    /// Registers a bubble-up / at-target callback; returns an id for `unregister_callback`.
    pub fn register_callback(self, ty: EventType, f: impl Fn(&mut Event) + 'static) -> i32 {
        self.register_callback_ex(ty, false, f)
    }
    /// Registers a trickle-down callback (called on the way from the root to the target).
    pub fn register_trickle_callback(self, ty: EventType, f: impl Fn(&mut Event) + 'static) -> i32 {
        self.register_callback_ex(ty, true, f)
    }
    pub fn register_callback_ex(self, ty: EventType, trickle_down: bool, f: impl Fn(&mut Event) + 'static) -> i32 {
        let id = NEXT_CALLBACK.with(|c| {
            let id = c.get();
            c.set(id + 1);
            id
        });
        if trickle_down && ty == EventType::GeometryChanged {
            GEOMETRY_TRICKLE.with(|g| g.set(true));
        }
        self.node().d.borrow_mut().callbacks.push(Callback { id, ty, trickle: trickle_down, f: Rc::new(f) });
        id
    }
    pub fn unregister_callback(self, id: i32) {
        self.node().d.borrow_mut().callbacks.retain(|c| c.id != id);
    }
    pub(crate) fn callbacks(self) -> Vec<Callback> {
        with_node(self, |n| n.d.borrow().callbacks.clone())
    }
    pub(crate) fn has_callback(self, ty: EventType) -> bool {
        with_node(self, |n| n.d.borrow().callbacks.iter().any(|c| c.ty == ty))
    }
    /// Collects only callbacks matching `(ty, trickle)` without allocating when 0 or 1 match.
    pub(crate) fn matching_callbacks(self, ty: EventType, trickle: bool) -> MatchedCallbacks {
        with_node(self, |n| {
            let d = n.d.borrow();
            let mut out = MatchedCallbacks::None;
            for cb in &d.callbacks {
                if cb.ty != ty || cb.trickle != trickle {
                    continue;
                }
                out = match out {
                    MatchedCallbacks::None => MatchedCallbacks::One(Rc::clone(&cb.f)),
                    MatchedCallbacks::One(first) => MatchedCallbacks::Many(vec![first, Rc::clone(&cb.f)]),
                    MatchedCallbacks::Many(mut v) => {
                        v.push(Rc::clone(&cb.f));
                        MatchedCallbacks::Many(v)
                    }
                };
            }
            out
        })
    }
    /// Dispatches with this element as the target.
    pub fn send_event(self, ev: &mut Event) {
        ev.target = Some(self.el());
        if let Some(p) = self.panel() {
            p.dispatch(ev);
        } else {
            ev.current_target = Some(self.el());
            ev.phase = 2;
            for cb in self.callbacks() {
                if cb.ty == ev.ty {
                    (cb.f)(ev);
                }
            }
            if !ev.default_prevented {
                self.handle_event(ev);
            }
        }
    }
    /// The default action of the element's kind.
    pub fn handle_event(self, ev: &mut Event) {
        let node = self.node();
        node.kind.handle_event(self.el(), ev);
    }
    /// Sends a Change event (C++ `SendChange`).
    pub fn send_change(self, previous: impl Into<Json>, now: impl Into<Json>) {
        let mut e = Event::new(EventType::Change);
        e.previous_value = previous.into();
        e.new_value = now.into();
        self.send_event(&mut e);
    }
    pub fn focus(self) -> bool {
        let Some(panel) = self.panel() else { return false };
        let mut target = self.el();
        if self.delegates_focus() {
            let mut found: Option<Element> = None;
            let me = self.el();
            me.visit(&mut |e| {
                if found.is_none() && e != me && e.focusable() && e.enabled_in_hierarchy() {
                    found = Some(e);
                }
            });
            if let Some(f) = found {
                target = f;
            }
        }
        if !target.focusable() {
            return false;
        }
        panel.set_focus(Some(target));
        true
    }
    pub fn blur(self) {
        if let Some(p) = self.panel()
            && p.focused() == Some(self.el())
        {
            p.set_focus(None);
        }
    }
    pub fn has_focus(self) -> bool {
        self.panel().is_some_and(|p| p.focused() == Some(self.el()))
    }

    // -------------------------------------------------------------- painting and scheduling

    /// Custom drawing after the background, border and content (Unity's generateVisualContent).
    pub fn set_generate_visual_content(self, f: impl Fn(&mut Painter, Rect) + 'static) {
        self.node().d.borrow_mut().gvc = Some(Rc::new(f));
        self.mark_dirty_repaint();
    }
    pub fn clear_generate_visual_content(self) {
        self.node().d.borrow_mut().gvc = None;
        self.mark_dirty_repaint();
    }
    /// generateVisualContent draws state that changes without `mark_dirty_repaint` (a live graph, a progress
    /// bar): the panel is then repainted every frame instead of only when something marked it dirty.
    pub fn live_content(self) -> bool {
        with_node(self, |n| n.d.borrow().live_content)
    }
    pub fn set_live_content(self, on: bool) {
        with_node(self, |n| n.d.borrow_mut().live_content = on);
    }
    /// Runs `f` after `delay_ms`, then every `interval_ms` (0 = once). Returns an id for `unschedule` (0 when the
    /// element is not in a panel).
    pub fn schedule(self, f: impl Fn() + 'static, delay_ms: i32, interval_ms: i32) -> i32 {
        match self.panel() {
            Some(p) => p.add_scheduled(Some(self.el()), Rc::new(f), delay_ms, interval_ms),
            None => 0,
        }
    }
    pub fn unschedule(self, id: i32) {
        if let Some(p) = self.panel() {
            p.remove_scheduled(id);
        }
    }

    // -------------------------------------------------------------- queries

    /// Calls `f` for this element and its descendants (pre-order).
    pub fn visit(self, f: &mut dyn FnMut(Element)) {
        f(self.el());
        for c in self.children() {
            c.visit(f);
        }
    }
    /// `visit` without copying child lists, for visitors that do not add or remove elements.
    pub(crate) fn visit_live(self, f: &mut dyn FnMut(Element)) {
        f(self.el());
        let node = self.node();
        let mut i = 0;
        loop {
            let c = node.d.borrow().children.get(i).copied();
            let Some(c) = c else { break };
            c.visit_live(f);
            i += 1;
        }
    }
    /// First element of the subtree by name, class and type name (empty = any).
    pub fn q(self, name: &str, cls: &str, ty: &str) -> Option<Element> {
        self.query(name, cls, ty).into_iter().next()
    }
    /// First element by name.
    pub fn q_name(self, name: &str) -> Option<Element> {
        self.q(name, "", "")
    }
    /// First element of kind `U` matching name and class (empty = any).
    pub fn q_as<U: Kind>(self, name: &str, cls: &str) -> Option<Handle<U>> {
        self.query(name, cls, "").into_iter().find_map(|e| e.downcast::<U>())
    }
    pub fn query(self, name: &str, cls: &str, ty: &str) -> Vec<Element> {
        let mut out = Vec::new();
        self.el().visit(&mut |e| {
            let n = e.node();
            let d = n.d.borrow();
            if (name.is_empty() || d.name == name)
                && (cls.is_empty() || d.classes.iter().any(|c| c == cls))
                && (ty.is_empty() || ty == n.kind.type_name())
            {
                out.push(e);
            }
        });
        out
    }

    // -------------------------------------------------------------- virtual methods

    /// UXML attributes (dispatches to the kind).
    pub fn set_attribute(self, attr: &str, value: &str) -> bool {
        let node = self.node();
        node.kind.set_attribute(self.el(), attr, value)
    }
    /// The attributes every element understands (C++ `VisualElement::SetAttribute`).
    pub fn base_set_attribute(self, attr: &str, value: &str) -> bool {
        match attr {
            "name" => self.set_name(value),
            "class" => {
                for c in value.split(' ') {
                    if !c.is_empty() {
                        self.add_class(c);
                    }
                }
            }
            "style" => self.set_inline_style(value),
            "tooltip" => self.set_tooltip(value),
            "binding-path" => self.set_binding_path(value),
            "view-data-key" => self.set_view_data_key(value),
            "picking-mode" => self.set_picking_mode(if value == "Ignore" || value == "ignore" {
                PickingMode::Ignore
            } else {
                PickingMode::Position
            }),
            "focusable" => self.set_focusable(value == "true"),
            "tabindex" => self.set_tab_index(atoi(value)),
            "enabled" => self.set_enabled(value != "false"),
            _ => return false,
        }
        true
    }
    pub fn is_bindable(self) -> bool {
        with_node(self, |n| n.kind.is_bindable())
    }
    pub fn get_value_json(self) -> Json {
        self.node().kind.get_value_json()
    }
    pub fn set_value_json(self, v: &Json, notify: bool) {
        let node = self.node();
        node.kind.set_value_json(self.el(), v, notify);
    }
    pub fn has_measure(self) -> bool {
        let node = self.node();
        node.kind.has_measure(self.el())
    }
    pub fn measure(self, width: f32, width_mode: MeasureMode, height: f32, height_mode: MeasureMode) -> Vec2 {
        let node = self.node();
        node.kind.measure(self.el(), width, width_mode, height, height_mode)
    }
    /// `measure` with a cache that lives until the element is marked dirty (C++ Yoga's measure cache).
    pub(crate) fn measure_cached(self, w: f32, wm: MeasureMode, h: f32, hm: MeasureMode) -> Vec2 {
        let node = self.node();
        let same = |a: f32, b: f32| (a.is_nan() && b.is_nan()) || a == b;
        if let Some(c) =
            node.d.borrow().measure_cache.iter().find(|c| same(c.0, w) && c.1 == wm && same(c.2, h) && c.3 == hm)
        {
            return c.4;
        }
        let r = node.kind.measure(self.el(), w, wm, h, hm);
        let mut d = node.d.borrow_mut();
        if d.measure_cache.len() >= MEASURE_CACHE {
            d.measure_cache.remove(0);
        }
        d.measure_cache.push((w, wm, h, hm, r));
        r
    }
    /// Read a label's current UTF-8 bytes without cloning its string. The callback must not mutate the label.
    pub fn with_label_text<R>(self, read: impl FnOnce(&str) -> R) -> Option<R> {
        let node = self.node();
        let data = node.kind.text_data()?;
        Some(read(&data.text.borrow()))
    }

    /// Text of text elements and text inputs ("" for others).
    pub fn text(self) -> String {
        let node = self.node();
        node.kind.text(self.el())
    }
    /// SetText of the elements that have one (labels, buttons, toggles, foldouts, text inputs, group boxes...).
    pub fn set_text(self, t: &str) {
        let node = self.node();
        node.kind.set_text(self.el(), t);
    }

    // -------------------------------------------------------------- fields

    /// The label of a field (C++ `BaseField::labelElement`).
    pub fn label_element(self) -> Option<Element> {
        with_node(self, |n| n.kind.field_data().map(|f| f.label_element.get()))
    }
    /// The input part of a field (C++ `BaseField::inputElement`).
    pub fn input_element(self) -> Option<Element> {
        with_node(self, |n| n.kind.field_data().map(|f| f.input_element.get()))
    }
    /// BaseField::SetLabel.
    pub fn set_label(self, text: &str) {
        if let Some(l) = self.label_element() {
            l.set_text(text);
            l.set_style("display", if text.is_empty() { "none" } else { "" });
            self.enable_class("unity-base-field--no-label", text.is_empty());
        }
    }
    /// BaseField::GetLabel.
    pub fn label(self) -> String {
        self.label_element().map(|l| l.text()).unwrap_or_default()
    }
}

fn same_tokens(a: &[Token], b: &[Token]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(x, y)| x.ty == y.ty && x.text == y.text && x.num == y.num && same_tokens(&x.args, &y.args))
}

/// Creates an element by UXML type name (see [`super::register_element`]).
pub fn create_element(type_name: &str) -> Option<Owned> {
    super::uxml::create_element(type_name)
}
