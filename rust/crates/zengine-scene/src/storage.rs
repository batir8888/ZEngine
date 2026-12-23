//! Dense per-type component storage: one [`TypedColumn<T>`] per component type.
//!
//! Entries live in a dense `Vec` with O(1) append and swap-remove so `Scene::remove_component` and adding a
//! component to an older object never shift the column or reindex every row. Object order (owner creation order,
//! then position on the owner) is maintained in a `BTreeMap` in O(log n). When rows are already appended in object
//! order (the common scene-load case), `entries` iterates the dense slice directly with zero indirection.

use std::any::Any;
use std::cell::{Ref, RefCell};
use std::collections::BTreeMap;
use std::collections::btree_map;
use std::fmt;
use std::ops::Deref;

use zengine_core::ObjectId;

use crate::Component;

/// Object-order key for a component: `(owner.creation_index, monotonic order within owner)`.
pub type OrderKey = (u64, u64);

/// A component and its bookkeeping. Stored inline in its type's column; handed out as
/// `ComponentEntry<dyn Component>` (the default), so `entry.data` is the type-erased component.
pub struct ComponentEntry<C: ?Sized = dyn Component> {
    pub id: ObjectId,
    pub owner: ObjectId,
    pub enabled: bool,
    pub data: C,
}

/// Borrowed slice of component ids in object order returned by [`crate::Scene::view`].
pub struct ComponentView<'a>(ComponentViewInner<'a>);

enum ComponentViewInner<'a> {
    Empty,
    Borrowed(Ref<'a, [ObjectId]>),
}

impl<'a> ComponentView<'a> {
    pub(crate) fn empty() -> Self {
        Self(ComponentViewInner::Empty)
    }
    pub(crate) fn borrowed(r: Ref<'a, [ObjectId]>) -> Self {
        Self(ComponentViewInner::Borrowed(r))
    }
}

impl Deref for ComponentView<'_> {
    type Target = [ObjectId];
    fn deref(&self) -> &[ObjectId] {
        match &self.0 {
            ComponentViewInner::Empty => &[],
            ComponentViewInner::Borrowed(r) => r,
        }
    }
}

impl AsRef<[ObjectId]> for ComponentView<'_> {
    fn as_ref(&self) -> &[ObjectId] {
        self
    }
}

impl fmt::Debug for ComponentView<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        <[ObjectId] as fmt::Debug>::fmt(self, f)
    }
}

impl PartialEq<[ObjectId]> for ComponentView<'_> {
    fn eq(&self, other: &[ObjectId]) -> bool {
        &**self == other
    }
}

impl PartialEq<&[ObjectId]> for ComponentView<'_> {
    fn eq(&self, other: &&[ObjectId]) -> bool {
        &**self == *other
    }
}

impl<const N: usize> PartialEq<[ObjectId; N]> for ComponentView<'_> {
    fn eq(&self, other: &[ObjectId; N]) -> bool {
        &**self == other.as_slice()
    }
}

impl PartialEq<Vec<ObjectId>> for ComponentView<'_> {
    fn eq(&self, other: &Vec<ObjectId>) -> bool {
        &**self == other.as_slice()
    }
}

/// Iterator over a column's [`ComponentEntry<T>`]s in object order returned by [`crate::Scene::entries`].
pub struct Entries<'a, T> {
    inner: EntriesInner<'a, T>,
}

enum EntriesInner<'a, T> {
    Slice(std::slice::Iter<'a, ComponentEntry<T>>),
    Ordered { entries: &'a [ComponentEntry<T>], iter: btree_map::Values<'a, OrderKey, u32> },
}

impl<T> Clone for Entries<'_, T> {
    fn clone(&self) -> Self {
        match &self.inner {
            EntriesInner::Slice(it) => Self { inner: EntriesInner::Slice(it.clone()) },
            EntriesInner::Ordered { entries, iter } => {
                Self { inner: EntriesInner::Ordered { entries, iter: iter.clone() } }
            }
        }
    }
}

impl<'a, T> Entries<'a, T> {
    pub(crate) fn empty() -> Self {
        Self { inner: EntriesInner::Slice([].iter()) }
    }
    pub(crate) fn slice(entries: &'a [ComponentEntry<T>]) -> Self {
        Self { inner: EntriesInner::Slice(entries.iter()) }
    }
    pub(crate) fn ordered(entries: &'a [ComponentEntry<T>], order: &'a BTreeMap<OrderKey, u32>) -> Self {
        Self { inner: EntriesInner::Ordered { entries, iter: order.values() } }
    }
    pub fn len(&self) -> usize {
        match &self.inner {
            EntriesInner::Slice(it) => it.len(),
            EntriesInner::Ordered { iter, .. } => iter.len(),
        }
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn iter(&self) -> Self {
        self.clone()
    }
}

impl<'a, T> Iterator for Entries<'a, T> {
    type Item = &'a ComponentEntry<T>;
    fn next(&mut self) -> Option<Self::Item> {
        match &mut self.inner {
            EntriesInner::Slice(it) => it.next(),
            EntriesInner::Ordered { entries, iter } => iter.next().map(|&row| &entries[row as usize]),
        }
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        let n = self.len();
        (n, Some(n))
    }
}

impl<T> DoubleEndedIterator for Entries<'_, T> {
    fn next_back(&mut self) -> Option<Self::Item> {
        match &mut self.inner {
            EntriesInner::Slice(it) => it.next_back(),
            EntriesInner::Ordered { entries, iter } => iter.next_back().map(|&row| &entries[row as usize]),
        }
    }
}

impl<T> ExactSizeIterator for Entries<'_, T> {
    fn len(&self) -> usize {
        Entries::len(self)
    }
}

/// Type-erased access to a column.
#[doc(hidden)]
pub trait Column: Any {
    fn len(&self) -> usize;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    fn entry(&self, row: usize) -> &ComponentEntry;
    fn entry_mut(&mut self, row: usize) -> &mut ComponentEntry;
    fn for_each_id(&self, f: &mut dyn FnMut(ObjectId));
    /// Invokes `f(order_key, id)` for every row in physical storage (O(1) key read for `view_family`, backlog C-2.3).
    fn for_each_key_id(&self, f: &mut dyn FnMut(OrderKey, ObjectId));
    /// Swap-removes `row` in O(1) (ordered) or O(log n) (indexed). Returns the `ObjectId` moved into `row`, if any.
    fn swap_remove(&mut self, row: usize) -> Option<ObjectId>;
    /// Updates the order key of `row` in O(log n) (used when components on an owner are reordered).
    fn set_key(&mut self, row: usize, new_key: OrderKey);
    /// Keeps the rows for which `keep` returns true and rebuilds the order index.
    fn retain(&mut self, keep: &mut dyn FnMut(ObjectId) -> bool);
    /// Returns the component ids in object order, rebuilding the cached slice only when this column changed.
    fn ordered_ids(&self) -> Ref<'_, [ObjectId]>;
    /// Reorders physical `entries` to match object order if currently unordered. Returns `true` if rows moved.
    fn sync_order(&mut self) -> bool;
    /// Invokes `f(id, row)` for every row in physical storage (for reindexing after `retain` or `sync_order`).
    fn for_each_row(&self, f: &mut dyn FnMut(ObjectId, u32));
    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;
}

pub(crate) struct TypedColumn<T> {
    pub entries: Vec<ComponentEntry<T>>,
    pub keys: Vec<OrderKey>,
    /// Populated lazily only when `entries_ordered` becomes `false` (zero BTree allocations on ordered loads, C-2.3).
    pub order: BTreeMap<OrderKey, u32>,
    pub entries_ordered: bool,
    pub version: u64,
    pub view_cache: RefCell<(u64, Vec<ObjectId>)>,
}

impl<T> TypedColumn<T> {
    pub(crate) fn new() -> Self {
        Self {
            entries: Vec::new(),
            keys: Vec::new(),
            order: BTreeMap::new(),
            entries_ordered: true,
            version: 0,
            view_cache: RefCell::new((0, Vec::new())),
        }
    }

    /// Transitions from ordered slice mode to indexed `BTreeMap` mode on the first out-of-order mutation.
    #[inline]
    fn ensure_order_index(&mut self) {
        if self.entries_ordered {
            self.entries_ordered = false;
            self.order.clear();
            for (row, &key) in self.keys.iter().enumerate() {
                self.order.insert(key, row as u32);
            }
        }
    }

    /// Direct unboxed push into this typed column (avoids `Box::new` in `Scene::add<T>`, backlog C-2.3).
    #[inline]
    pub(crate) fn push_value(&mut self, id: ObjectId, owner: ObjectId, key: OrderKey, data: T) -> u32 {
        let row = self.entries.len() as u32;
        if self.entries_ordered {
            if self.keys.last().is_some_and(|&last| key < last) {
                self.ensure_order_index();
                self.order.insert(key, row);
            }
        } else {
            self.order.insert(key, row);
        }
        self.entries.push(ComponentEntry { id, owner, enabled: true, data });
        self.keys.push(key);
        self.version = self.version.wrapping_add(1);
        row
    }

    pub fn entries_iter(&self) -> Entries<'_, T> {
        if self.entries_ordered { Entries::slice(&self.entries) } else { Entries::ordered(&self.entries, &self.order) }
    }
}

impl<T: Component> Column for TypedColumn<T> {
    fn len(&self) -> usize {
        self.entries.len()
    }
    fn entry(&self, row: usize) -> &ComponentEntry {
        &self.entries[row]
    }
    fn entry_mut(&mut self, row: usize) -> &mut ComponentEntry {
        &mut self.entries[row]
    }
    fn for_each_id(&self, f: &mut dyn FnMut(ObjectId)) {
        for e in &self.entries {
            f(e.id);
        }
    }
    fn for_each_key_id(&self, f: &mut dyn FnMut(OrderKey, ObjectId)) {
        for (&key, e) in self.keys.iter().zip(&self.entries) {
            f(key, e.id);
        }
    }
    fn swap_remove(&mut self, row: usize) -> Option<ObjectId> {
        let last_row = self.entries.len().saturating_sub(1);
        if self.entries_ordered {
            if row == last_row {
                self.keys.pop();
                self.entries.pop();
                self.version = self.version.wrapping_add(1);
                return None;
            }
            // Removing an interior row breaks physical order; materialize the BTreeMap index now.
            self.ensure_order_index();
        }
        let removed_key = self.keys.swap_remove(row);
        self.entries.swap_remove(row);
        self.order.remove(&removed_key);
        self.version = self.version.wrapping_add(1);
        if row < self.entries.len() {
            let moved_key = self.keys[row];
            let moved_id = self.entries[row].id;
            if let Some(slot) = self.order.get_mut(&moved_key) {
                *slot = row as u32;
            }
            Some(moved_id)
        } else {
            None
        }
    }
    fn set_key(&mut self, row: usize, new_key: OrderKey) {
        let old_key = self.keys[row];
        if old_key == new_key {
            return;
        }
        if self.entries_ordered {
            let prev_ok = row == 0 || self.keys[row - 1] <= new_key;
            let next_ok = row + 1 >= self.keys.len() || new_key <= self.keys[row + 1];
            if prev_ok && next_ok {
                self.keys[row] = new_key;
                self.version = self.version.wrapping_add(1);
                return;
            }
            self.ensure_order_index();
        }
        self.order.remove(&old_key);
        self.keys[row] = new_key;
        self.order.insert(new_key, row as u32);
        self.version = self.version.wrapping_add(1);
    }
    fn retain(&mut self, keep: &mut dyn FnMut(ObjectId) -> bool) {
        let mut kept = 0;
        for r in 0..self.entries.len() {
            if keep(self.entries[r].id) {
                if kept != r {
                    self.entries.swap(kept, r);
                    self.keys.swap(kept, r);
                }
                kept += 1;
            }
        }
        self.entries.truncate(kept);
        self.keys.truncate(kept);
        if !self.entries_ordered {
            self.order.clear();
            for (row, &key) in self.keys.iter().enumerate() {
                self.order.insert(key, row as u32);
            }
        }
        self.version = self.version.wrapping_add(1);
    }
    fn ordered_ids(&self) -> Ref<'_, [ObjectId]> {
        {
            let mut cache = self.view_cache.borrow_mut();
            if cache.0 != self.version || (self.version == 0 && cache.1.len() != self.entries.len()) {
                cache.1.clear();
                cache.1.reserve(self.entries.len());
                if self.entries_ordered {
                    cache.1.extend(self.entries.iter().map(|e| e.id));
                } else {
                    cache.1.extend(self.order.values().map(|&row| self.entries[row as usize].id));
                }
                cache.0 = self.version;
            }
        }
        Ref::map(self.view_cache.borrow(), |c| c.1.as_slice())
    }
    fn sync_order(&mut self) -> bool {
        if self.entries_ordered {
            return false;
        }
        let n = self.entries.len();
        let mut old_entries: Vec<Option<ComponentEntry<T>>> = self.entries.drain(..).map(Some).collect();
        let old_keys = std::mem::take(&mut self.keys);
        self.entries.reserve(n);
        self.keys.reserve(n);
        for &old_row in self.order.values() {
            let old_row = old_row as usize;
            if let Some(entry) = old_entries.get_mut(old_row).and_then(Option::take) {
                self.entries.push(entry);
                self.keys.push(old_keys[old_row]);
            }
        }
        self.order.clear();
        self.entries_ordered = true;
        true
    }
    fn for_each_row(&self, f: &mut dyn FnMut(ObjectId, u32)) {
        for (row, e) in self.entries.iter().enumerate() {
            f(e.id, row as u32);
        }
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

/// Moves a boxed component into its type's column. Implemented for every [`Component`].
#[doc(hidden)]
pub trait ComponentStorage {
    fn new_column(&self) -> Box<dyn Column>;
    /// Appends the component into `col` in O(log n) and returns its physical row index.
    fn push_into(self: Box<Self>, col: &mut dyn Column, id: ObjectId, owner: ObjectId, key: OrderKey) -> u32;
    /// Replaces the component data at `row` in-place (O(1), keeping id, owner, and column order).
    fn replace_at(self: Box<Self>, col: &mut dyn Column, row: usize);
}

impl<T: Component> ComponentStorage for T {
    fn new_column(&self) -> Box<dyn Column> {
        Box::new(TypedColumn::<T>::new())
    }
    fn push_into(self: Box<Self>, col: &mut dyn Column, id: ObjectId, owner: ObjectId, key: OrderKey) -> u32 {
        let Some(col) = col.as_any_mut().downcast_mut::<TypedColumn<T>>() else {
            return u32::MAX;
        };
        col.push_value(id, owner, key, *self)
    }
    fn replace_at(self: Box<Self>, col: &mut dyn Column, row: usize) {
        if let Some(col) = col.as_any_mut().downcast_mut::<TypedColumn<T>>()
            && let Some(slot) = col.entries.get_mut(row)
        {
            slot.data = *self;
        }
    }
}
