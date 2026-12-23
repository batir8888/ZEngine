//! Bounded lock-free single-producer single-consumer queue: how the main thread, the streaming worker and the output
//! callback talk without locks. Pushing and popping never allocate, block or free (the slots are allocated once);
//! values left in the queue are dropped with its last handle.

use std::cell::UnsafeCell;
use std::mem::MaybeUninit;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Keeps the two indices on separate cache lines.
#[repr(align(64))]
struct Padded(AtomicUsize);

struct Shared<T> {
    slots: Box<[UnsafeCell<MaybeUninit<T>>]>,
    /// Next index to read (written by the consumer only). Indices grow forever; the slot is `index & mask`.
    head: Padded,
    /// Next index to write (written by the producer only).
    tail: Padded,
}

// The slots between head and tail belong to the consumer, the others to the producer.
unsafe impl<T: Send> Send for Shared<T> {}
unsafe impl<T: Send> Sync for Shared<T> {}

impl<T> Shared<T> {
    fn mask(&self) -> usize {
        self.slots.len() - 1
    }
}

impl<T> Drop for Shared<T> {
    fn drop(&mut self) {
        let (mut i, tail) = (*self.head.0.get_mut(), *self.tail.0.get_mut());
        let mask = self.mask();
        while i != tail {
            // SAFETY: the slots between head and tail hold values that were never popped.
            unsafe { self.slots[i & mask].get_mut().assume_init_drop() };
            i = i.wrapping_add(1);
        }
    }
}

pub struct Producer<T> {
    shared: Arc<Shared<T>>,
    tail: usize,
    /// Last head seen (refreshed only when the queue looks full).
    head: usize,
}

pub struct Consumer<T> {
    shared: Arc<Shared<T>>,
    head: usize,
    /// Last tail seen (refreshed only when the queue looks empty).
    tail: usize,
}

/// A queue holding at least `capacity` values (rounded up to a power of two).
pub fn ring<T>(capacity: usize) -> (Producer<T>, Consumer<T>) {
    let cap = capacity.max(2).next_power_of_two();
    let shared = Arc::new(Shared {
        slots: (0..cap).map(|_| UnsafeCell::new(MaybeUninit::uninit())).collect(),
        head: Padded(AtomicUsize::new(0)),
        tail: Padded(AtomicUsize::new(0)),
    });
    (Producer { shared: shared.clone(), tail: 0, head: 0 }, Consumer { shared, head: 0, tail: 0 })
}

impl<T> Producer<T> {
    pub fn capacity(&self) -> usize {
        self.shared.slots.len()
    }

    /// Free slots (at least this many pushes succeed).
    pub fn free(&mut self) -> usize {
        let cap = self.capacity();
        if self.tail.wrapping_sub(self.head) == cap {
            self.head = self.shared.head.0.load(Ordering::Acquire);
        }
        cap - self.tail.wrapping_sub(self.head)
    }

    pub fn push(&mut self, value: T) -> Result<(), T> {
        if self.free() == 0 {
            return Err(value);
        }
        // SAFETY: the slot at tail is free (checked above) and only the producer writes free slots.
        unsafe { (*self.shared.slots[self.tail & self.shared.mask()].get()).write(value) };
        self.tail = self.tail.wrapping_add(1);
        self.shared.tail.0.store(self.tail, Ordering::Release);
        Ok(())
    }

    /// Approximate number of elements currently queued in the ring (producer side).
    pub fn buffered(&mut self) -> usize {
        self.head = self.shared.head.0.load(Ordering::Acquire);
        self.tail.wrapping_sub(self.head)
    }

    /// The consumer was dropped: nobody reads what is pushed any more.
    pub fn is_abandoned(&self) -> bool {
        Arc::strong_count(&self.shared) == 1
    }
}

impl<T: Copy> Producer<T> {
    /// Pushes as many values of `values` as fit; returns how many (single Release for the whole batch).
    pub fn push_slice(&mut self, values: &[T]) -> usize {
        let n = values.len().min(self.free());
        if n == 0 {
            return 0;
        }
        let cap = self.capacity();
        let start = self.tail & self.shared.mask();
        let first = n.min(cap - start);
        for (i, v) in values[..first].iter().enumerate() {
            // SAFETY: slots in `tail..tail+n` belong exclusively to the producer.
            unsafe { (*self.shared.slots[start + i].get()).write(*v) };
        }
        for (i, v) in values[first..n].iter().enumerate() {
            // SAFETY: wrapped portion of `tail..tail+n` belongs exclusively to the producer.
            unsafe { (*self.shared.slots[i].get()).write(*v) };
        }
        self.tail = self.tail.wrapping_add(n);
        self.shared.tail.0.store(self.tail, Ordering::Release);
        n
    }
}

impl<T> Consumer<T> {
    /// Values ready to pop.
    pub fn len(&mut self) -> usize {
        self.tail = self.shared.tail.0.load(Ordering::Acquire);
        self.tail.wrapping_sub(self.head)
    }

    pub fn capacity(&self) -> usize {
        self.shared.slots.len()
    }

    pub fn pop(&mut self) -> Option<T> {
        if self.head == self.tail && self.len() == 0 {
            return None;
        }
        // SAFETY: the slot at head was written by the producer (tail was loaded with Acquire after its Release).
        let v = unsafe { (*self.shared.slots[self.head & self.shared.mask()].get()).assume_init_read() };
        self.head = self.head.wrapping_add(1);
        self.shared.head.0.store(self.head, Ordering::Release);
        Some(v)
    }
}

impl<T: Copy> Consumer<T> {
    /// Pops up to `out.len()` values in one batch with a single Release; returns how many were read.
    pub fn pop_slice(&mut self, out: &mut [T]) -> usize {
        let mut avail = self.tail.wrapping_sub(self.head);
        if avail < out.len() {
            avail = self.len();
        }
        let n = out.len().min(avail);
        if n == 0 {
            return 0;
        }
        let cap = self.capacity();
        let start = self.head & self.shared.mask();
        let first = n.min(cap - start);
        for (i, o) in out[..first].iter_mut().enumerate() {
            // SAFETY: slots in `head..head+n` were published by the producer before `tail` Release.
            *o = unsafe { (*self.shared.slots[start + i].get()).assume_init_read() };
        }
        for (i, o) in out[first..n].iter_mut().enumerate() {
            // SAFETY: wrapped portion of `head..head+n` was published by the producer.
            *o = unsafe { (*self.shared.slots[i].get()).assume_init_read() };
        }
        self.head = self.head.wrapping_add(n);
        self.shared.head.0.store(self.head, Ordering::Release);
        n
    }

    /// Pops exactly `out.len()` values, or nothing (false) when fewer are queued.
    #[cfg(test)]
    pub fn pop_exact(&mut self, out: &mut [T]) -> bool {
        if self.tail.wrapping_sub(self.head) < out.len() && self.len() < out.len() {
            return false;
        }
        self.pop_slice(out) == out.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;

    #[test]
    fn wraps_and_bounds() {
        let (mut tx, mut rx) = ring::<u32>(3);
        assert_eq!(tx.capacity(), 4);
        for round in 0..10u32 {
            assert_eq!(tx.push_slice(&[round, round + 1, round + 2]), 3);
            assert!(tx.push(99).is_ok() && tx.push(100).is_err());
            let mut f = [0; 2];
            assert!(rx.pop_exact(&mut f) && f == [round, round + 1]);
            assert_eq!((rx.pop(), rx.pop(), rx.pop()), (Some(round + 2), Some(99), None));
            assert!(!rx.pop_exact(&mut f));
        }
    }

    #[test]
    fn drops_unread_values_and_tracks_abandonment() {
        struct Counted(#[allow(dead_code)] Rc<()>);
        // Rc is not Send; the queue only needs Send for cross-thread use, single-thread tests are fine.
        let rc = Rc::new(());
        let (mut tx, rx) = ring::<Counted>(4);
        assert!(tx.push(Counted(rc.clone())).is_ok() && tx.push(Counted(rc.clone())).is_ok());
        assert_eq!(Rc::strong_count(&rc), 3);
        assert!(!tx.is_abandoned());
        drop(rx);
        assert!(tx.is_abandoned());
        drop(tx);
        assert_eq!(Rc::strong_count(&rc), 1);
    }

    #[test]
    fn crosses_threads_in_order() {
        let (mut tx, mut rx) = ring::<u64>(64);
        let t = std::thread::spawn(move || {
            let mut next = 0u64;
            while next < 100_000 {
                if tx.push(next).is_ok() {
                    next += 1;
                }
            }
        });
        let mut expect = 0u64;
        while expect < 100_000 {
            if let Some(v) = rx.pop() {
                assert_eq!(v, expect);
                expect += 1;
            }
        }
        t.join().unwrap();
    }
}
