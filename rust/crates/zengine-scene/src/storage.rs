//! Dense per-type component storage: one [`TypedColumn<T>`] (a plain `Vec` of entries) per component type.

use std::any::Any;

use zengine_core::ObjectId;

use crate::Component;

/// A component and its bookkeeping. Stored inline in its type's column; handed out as
/// `ComponentEntry<dyn Component>` (the default), so `entry.data` is the type-erased component.
pub struct ComponentEntry<C: ?Sized = dyn Component> {
    pub id: ObjectId,
    pub owner: ObjectId,
    pub enabled: bool,
    pub data: C,
}

/// Type-erased access to a column. Rows are kept in object order (owner creation order, then position in
/// the owner), so a column is also the type's view.
#[doc(hidden)]
pub trait Column: Any {
    fn ids(&self) -> &[ObjectId];
    /// Owner creation order (`GameObject::creation_index`) per row.
    fn seqs(&self) -> &[u64];
    fn entry(&self, row: usize) -> &ComponentEntry;
    fn entry_mut(&mut self, row: usize) -> &mut ComponentEntry;
    fn remove(&mut self, row: usize);
    /// Keeps the rows for which `keep` returns true, in order.
    fn retain(&mut self, keep: &mut dyn FnMut(ObjectId) -> bool);
    /// Reorders rows so that new row `i` is old row `order[i]`.
    fn permute(&mut self, order: &[usize]);
    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;
}

pub(crate) struct TypedColumn<T> {
    pub ids: Vec<ObjectId>,
    pub seqs: Vec<u64>,
    pub entries: Vec<ComponentEntry<T>>,
}

impl<T> TypedColumn<T> {
    fn new() -> Self {
        Self { ids: Vec::new(), seqs: Vec::new(), entries: Vec::new() }
    }
}

impl<T: Component> Column for TypedColumn<T> {
    fn ids(&self) -> &[ObjectId] {
        &self.ids
    }
    fn seqs(&self) -> &[u64] {
        &self.seqs
    }
    fn entry(&self, row: usize) -> &ComponentEntry {
        &self.entries[row]
    }
    fn entry_mut(&mut self, row: usize) -> &mut ComponentEntry {
        &mut self.entries[row]
    }
    fn remove(&mut self, row: usize) {
        self.ids.remove(row);
        self.seqs.remove(row);
        self.entries.remove(row);
    }
    fn retain(&mut self, keep: &mut dyn FnMut(ObjectId) -> bool) {
        let mut kept = 0;
        for r in 0..self.ids.len() {
            if keep(self.ids[r]) {
                self.ids.swap(kept, r);
                self.seqs.swap(kept, r);
                self.entries.swap(kept, r);
                kept += 1;
            }
        }
        self.ids.truncate(kept);
        self.seqs.truncate(kept);
        self.entries.truncate(kept);
    }
    fn permute(&mut self, order: &[usize]) {
        let mut slots: Vec<Option<ComponentEntry<T>>> = self.entries.drain(..).map(Some).collect();
        self.entries = order.iter().map(|&i| slots[i].take().expect("permutation")).collect();
        self.ids = order.iter().map(|&i| self.ids[i]).collect();
        self.seqs = order.iter().map(|&i| self.seqs[i]).collect();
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
    /// Inserts at `row`; `col` must be this type's column.
    fn insert_into(self: Box<Self>, col: &mut dyn Column, row: usize, id: ObjectId, owner: ObjectId, seq: u64);
    /// Replaces the component data at `row` in-place (O(1), keeping id, owner, and column order).
    fn replace_at(self: Box<Self>, col: &mut dyn Column, row: usize);
}

impl<T: Component> ComponentStorage for T {
    fn new_column(&self) -> Box<dyn Column> {
        Box::new(TypedColumn::<T>::new())
    }
    fn insert_into(self: Box<Self>, col: &mut dyn Column, row: usize, id: ObjectId, owner: ObjectId, seq: u64) {
        let col = col.as_any_mut().downcast_mut::<TypedColumn<T>>().expect("column of the component's type");
        col.ids.insert(row, id);
        col.seqs.insert(row, seq);
        col.entries.insert(row, ComponentEntry { id, owner, enabled: true, data: *self });
    }
    fn replace_at(self: Box<Self>, col: &mut dyn Column, row: usize) {
        let col = col.as_any_mut().downcast_mut::<TypedColumn<T>>().expect("column of the component's type");
        col.entries[row].data = *self;
    }
}
