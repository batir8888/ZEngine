//! Worker threads for parallel work (asset decoding, imports).
//!
//! ```ignore
//! JobSystem::get().parallel_for(items.len(), |i| decode(&items[i]));   // returns when all are done
//! JobSystem::get().submit(|| { ... });                                 // fire and forget
//! ```
//!
//! Jobs must not touch engine state that the main thread uses at the same time (scene, asset caches, GPU device).

use std::any::Any;
use std::cell::Cell;
use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard};
use std::thread::{self, Thread};

type Job = Box<dyn FnOnce() + Send + 'static>;

enum WorkItem {
    Job(Job),
    Parallel(*const ParallelTask),
}

// SAFETY: `ParallelTask` is `Sync` and remains alive on the calling thread's stack until its completion barrier
// reaches zero (even when a task panics).
unsafe impl Send for WorkItem {}

struct QueueState {
    items: VecDeque<WorkItem>,
    idle: usize,
}

struct Queue {
    state: Mutex<QueueState>,
    wake: Condvar,
}

pub struct JobSystem {
    queue: Arc<Queue>,
    workers: usize,
}

static INSTANCE: LazyLock<JobSystem> = LazyLock::new(JobSystem::new);

thread_local! {
    static IS_WORKER: Cell<bool> = const { Cell::new(false) };
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Bit 0: caller stored its thread handle in `waiter` and is waiting for the last worker to unpark it.
const CALLER_WAITING: usize = 1;
/// Bits `1..`: number of worker slots still executing this `ParallelTask`.
const REMAINING_SHIFT: u32 = 1;
const REMAINING_ONE: usize = 1 << REMAINING_SHIFT;

impl JobSystem {
    pub fn get() -> &'static JobSystem {
        &INSTANCE
    }

    fn new() -> JobSystem {
        let hw = thread::available_parallelism().map_or(2, |n| n.get()).max(2);
        // Single-threaded web builds run every job on the calling thread; multithreaded (`+atomics` / `-pthread`)
        // web builds spawn up to 4 worker threads matching the Emscripten pthread pool.
        let n = if cfg!(all(target_os = "emscripten", not(target_feature = "atomics"))) {
            0
        } else if cfg!(target_os = "emscripten") {
            (hw - 1).clamp(1, 4)
        } else {
            (hw - 1).min(15) // the main thread works too
        };
        let queue = Arc::new(Queue {
            state: Mutex::new(QueueState { items: VecDeque::with_capacity(64), idle: 0 }),
            wake: Condvar::new(),
        });
        let mut workers = 0;
        for i in 0..n {
            let q = queue.clone();
            if thread::Builder::new().name(format!("zengine-worker-{i}")).spawn(move || run(&q)).is_ok() {
                workers += 1;
            }
        }
        JobSystem { queue, workers }
    }

    pub fn worker_count(&self) -> usize {
        self.workers
    }

    pub fn submit(&self, job: impl FnOnce() + Send + 'static) {
        if self.workers == 0 {
            job();
            return;
        }
        let wake = {
            let mut st = lock(&self.queue.state);
            st.items.push_back(WorkItem::Job(Box::new(job)));
            st.idle > 0
        };
        if wake {
            self.queue.wake.notify_one();
        }
    }

    /// Runs `f(i)` for every `i` in `0..count` on the workers and the calling thread; returns when every call
    /// returned. A panic in `f` is re-raised on the calling thread.
    pub fn parallel_for<F: Fn(usize) + Sync>(&self, count: usize, f: F) {
        if count == 0 {
            return;
        }
        if count == 1 || self.workers == 0 {
            (0..count).for_each(f);
            return;
        }
        // Every participant takes chunks until none is left.
        let helpers = self.workers.min(count - 1);
        let participants = helpers + 1;
        let chunk = (count / (participants * 4)).max(1);
        let f_dyn: &(dyn Fn(usize) + Sync) = &f;
        // SAFETY: only the lifetime is erased. `f` and `task` outlive every helper because this function blocks
        // until `task.state` reaches zero before returning, also when a call panics.
        let f_ptr = SyncPtr(unsafe {
            std::mem::transmute::<*const (dyn Fn(usize) + Sync + '_), *const (dyn Fn(usize) + Sync + 'static)>(f_dyn)
        });
        let task = ParallelTask {
            f: f_ptr,
            count,
            chunk,
            next: CacheAligned(AtomicUsize::new(0)),
            state: CacheAligned(AtomicUsize::new(helpers << REMAINING_SHIFT)),
            panicked: AtomicBool::new(false),
            panic_payload: Mutex::new(None),
            waiter: Mutex::new(None),
        };
        let task_ptr: *const ParallelTask = &task;
        let wake_count = {
            let mut st = lock(&self.queue.state);
            for _ in 0..helpers {
                st.items.push_back(WorkItem::Parallel(task_ptr));
            }
            st.idle.min(helpers)
        };
        if wake_count == 1 {
            self.queue.wake.notify_one();
        } else if wake_count > 1 {
            self.queue.wake.notify_all();
        }

        let mine = catch_unwind(AssertUnwindSafe(|| work(&f, &task.next.0, count, chunk)));
        if mine.is_err() {
            task.next.0.store(count, Ordering::Relaxed);
        }

        // Fast-path atomic wait: zero allocations and zero syscalls when workers finish promptly.
        if task.state.0.load(Ordering::Acquire) != 0 {
            self.wait_parallel(&task);
        }

        if let Err(p) = mine {
            resume_unwind(p);
        }
        if task.panicked.load(Ordering::Acquire)
            && let Some(p) = lock(&task.panic_payload).take()
        {
            resume_unwind(p);
        }
    }

    fn wait_parallel(&self, task: &ParallelTask) {
        // Short spin handles microsecond-scale frame passes without hitting the OS scheduler.
        for _ in 0..128 {
            if task.state.0.load(Ordering::Acquire) == 0 {
                return;
            }
            std::hint::spin_loop();
        }

        // If called from a worker thread (nested `parallel_for` or `submit` calling `parallel_for`), drain any queued
        // parallel work items rather than parking so workers can never deadlock waiting on each other.
        if IS_WORKER.get() {
            while task.state.0.load(Ordering::Acquire) != 0 {
                let stolen = {
                    let mut st = lock(&self.queue.state);
                    let pos = st.items.iter().position(|it| matches!(it, WorkItem::Parallel(_)));
                    pos.and_then(|i| st.items.remove(i))
                };
                if let Some(WorkItem::Parallel(ptr)) = stolen {
                    // SAFETY: the owning `parallel_for` stays blocked until its `state` reaches 0.
                    run_parallel(unsafe { &*ptr });
                } else {
                    thread::yield_now();
                }
            }
            return;
        }

        // Park cleanly for long-running tasks. Store our handle before setting `CALLER_WAITING` so the last worker
        // observes it via the AcqRel CAS/fetch_sub synchronization on `task.state`.
        *lock(&task.waiter) = Some(thread::current());
        let mut cur = task.state.0.load(Ordering::Acquire);
        loop {
            if (cur >> REMAINING_SHIFT) == 0 {
                while task.state.0.load(Ordering::Acquire) != 0 {
                    std::hint::spin_loop();
                }
                return;
            }
            match task.state.0.compare_exchange_weak(cur, cur | CALLER_WAITING, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => break,
                Err(next) => cur = next,
            }
        }
        while task.state.0.load(Ordering::Acquire) != 0 {
            thread::park();
        }
    }
}

#[repr(align(64))]
struct CacheAligned<T>(T);

struct ParallelTask {
    f: SyncPtr,
    count: usize,
    chunk: usize,
    next: CacheAligned<AtomicUsize>,
    state: CacheAligned<AtomicUsize>,
    panicked: AtomicBool,
    panic_payload: Mutex<Option<Box<dyn Any + Send>>>,
    waiter: Mutex<Option<Thread>>,
}

#[derive(Clone, Copy)]
struct SyncPtr(*const (dyn Fn(usize) + Sync + 'static));
// SAFETY: the pointee is `Sync`, so using it from several threads is sound.
unsafe impl Send for SyncPtr {}
// SAFETY: the pointee is `Sync`, so sharing the wrapper across threads is sound.
unsafe impl Sync for SyncPtr {}

fn work(f: &(dyn Fn(usize) + Sync), next: &AtomicUsize, count: usize, chunk: usize) {
    loop {
        let start = next.fetch_add(chunk, Ordering::Relaxed);
        if start >= count {
            break;
        }
        let end = (start + chunk).min(count);
        for i in start..end {
            f(i);
        }
    }
}

fn run_parallel(task: &ParallelTask) {
    // SAFETY: `task.f` is alive while `task.state >> REMAINING_SHIFT > 0`.
    let f = unsafe { &*task.f.0 };
    if let Err(p) = catch_unwind(AssertUnwindSafe(|| work(f, &task.next.0, task.count, task.chunk))) {
        task.next.0.store(task.count, Ordering::Relaxed);
        if !task.panicked.swap(true, Ordering::AcqRel) {
            *lock(&task.panic_payload) = Some(p);
        }
    }
    let prev = task.state.0.fetch_sub(REMAINING_ONE, Ordering::AcqRel);
    if (prev >> REMAINING_SHIFT) == 1 && (prev & CALLER_WAITING) != 0 {
        let waiter = lock(&task.waiter).take();
        // Release `task` before unparking so the caller may safely return and drop `task` immediately.
        task.state.0.store(0, Ordering::Release);
        if let Some(t) = waiter {
            t.unpark();
        }
    }
}

fn run(q: &Queue) {
    IS_WORKER.set(true);
    loop {
        let item = {
            let mut st = lock(&q.state);
            loop {
                if let Some(it) = st.items.pop_front() {
                    break it;
                }
                st.idle += 1;
                st = q.wake.wait(st).unwrap_or_else(|e| e.into_inner());
                st.idle -= 1;
            }
        };
        match item {
            // A panicking fire-and-forget job must not take the worker down with it.
            WorkItem::Job(job) => {
                let _ = catch_unwind(AssertUnwindSafe(job));
            }
            // SAFETY: the owning `parallel_for` stays blocked until its `state` reaches 0.
            WorkItem::Parallel(ptr) => run_parallel(unsafe { &*ptr }),
        }
    }
}

/// Lets the calling thread give way to the game's and the renderer's: work in the background that only wants what is left.
pub fn lower_thread_priority() {
    #[cfg(windows)]
    // SAFETY: the pseudo handle of the current thread is always valid.
    unsafe {
        use windows_sys::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
        };
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
    #[cfg(target_os = "linux")]
    // SAFETY: only changes the niceness of the calling thread (on Linux it is per thread).
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS, 0, 5);
    }
}
