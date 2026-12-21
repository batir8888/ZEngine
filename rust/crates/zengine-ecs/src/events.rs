//! Double-buffered zero-copy event bus connecting `GameObject` (`MonoBehaviour`) and `Entities` systems.

use rustc_hash::FxHashMap;

struct EventChannel {
    elem_size: usize,
    /// Events written during the current frame (readable immediately and through the next swap).
    current: Vec<u8>,
    /// Events from the previous frame (cleared on next `step_frame`).
    previous: Vec<u8>,
}

impl EventChannel {
    fn new(elem_size: usize) -> Self {
        Self { elem_size: elem_size.max(1), current: Vec::new(), previous: Vec::new() }
    }

    fn push_raw(&mut self, bytes: &[u8]) {
        debug_assert_eq!(bytes.len(), self.elem_size);
        self.current.extend_from_slice(bytes);
    }

    fn step(&mut self) {
        std::mem::swap(&mut self.previous, &mut self.current);
        self.current.clear();
    }
}

/// Type-erased, double-buffered event bus keyed by component/event `type_index`.
#[derive(Default)]
pub struct EventBus {
    channels: FxHashMap<i32, EventChannel>,
}

impl EventBus {
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends one raw event payload of `elem_size` bytes to `type_index`.
    pub fn send_raw(&mut self, type_index: i32, bytes: &[u8]) {
        let ch = self.channels.entry(type_index).or_insert_with(|| EventChannel::new(bytes.len()));
        if ch.elem_size == bytes.len() {
            ch.push_raw(bytes);
        }
    }

    /// Reads all events written in the current frame for `type_index` as a flat byte slice + count.
    pub fn current_raw(&self, type_index: i32) -> (&[u8], usize) {
        match self.channels.get(&type_index) {
            Some(ch) if ch.elem_size > 0 => (&ch.current, ch.current.len() / ch.elem_size),
            _ => (&[], 0),
        }
    }

    /// Reads all events from the previous frame for `type_index` as a flat byte slice + count.
    pub fn previous_raw(&self, type_index: i32) -> (&[u8], usize) {
        match self.channels.get(&type_index) {
            Some(ch) if ch.elem_size > 0 => (&ch.previous, ch.previous.len() / ch.elem_size),
            _ => (&[], 0),
        }
    }

    /// Typed convenience helper for Rust callers.
    pub fn send<T: Copy>(&mut self, type_index: i32, value: &T) {
        let bytes = unsafe { std::slice::from_raw_parts(value as *const T as *const u8, size_of::<T>()) };
        self.send_raw(type_index, bytes);
    }

    /// Typed convenience reader for current-frame events.
    pub fn current<T: Copy>(&self, type_index: i32) -> &[T] {
        let (bytes, count) = self.current_raw(type_index);
        if count == 0 || size_of::<T>() == 0 {
            return &[];
        }
        unsafe { std::slice::from_raw_parts(bytes.as_ptr() as *const T, count) }
    }

    /// Advances the double buffer (called once per frame at end of frame).
    pub fn step_frame(&mut self) {
        for ch in self.channels.values_mut() {
            ch.step();
        }
    }

    pub fn clear(&mut self) {
        self.channels.clear();
    }
}
