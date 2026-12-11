//! Worker threads for parallel work (asset decoding, imports).
//!
//! ```ignore
//! JobSystem::get().parallel_for(items.len(), |i| decode(&items[i]));   // returns when all are done
//! JobSystem::get().submit(|| { ... });                                 // fire and forget
//! ```
//!
//! Jobs must not touch engine state that the main thread uses at the same time (scene, asset caches, GPU device).

use std::any::Any;
use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard};
use std::thread;

type Job = Box<dyn FnOnce() + Send + 'static>;

struct Queue {
    jobs: Mutex<VecDeque<Job>>,
    wake: Condvar,
}

pub struct JobSystem {
    queue: Arc<Queue>,
    workers: usize,
}

static INSTANCE: LazyLock<JobSystem> = LazyLock::new(JobSystem::new);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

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
        let queue = Arc::new(Queue { jobs: Mutex::new(VecDeque::new()), wake: Condvar::new() });
        for i in 0..n {
            let q = queue.clone();
            thread::Builder::new()
                .name(format!("zengine-worker-{i}"))
                .spawn(move || run(&q))
                .expect("failed to start a worker thread");
        }
        JobSystem { queue, workers: n }
    }

    pub fn worker_count(&self) -> usize {
        self.workers
    }

    pub fn submit(&self, job: impl FnOnce() + Send + 'static) {
        if self.workers == 0 {
            job();
            return;
        }
        lock(&self.queue.jobs).push_back(Box::new(job));
        self.queue.wake.notify_one();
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
        let shared = Arc::new(Shared {
            next: CacheAligned(AtomicUsize::new(0)),
            running: Mutex::new(helpers),
            done: Condvar::new(),
            panicked: Mutex::new(None),
        });
        let f_dyn: &(dyn Fn(usize) + Sync) = &f;
        // SAFETY: only the lifetime is erased. `f` outlives every helper because this function blocks until
        // `running` reaches zero before returning, also when a call panics.
        let f_ptr = SyncPtr(unsafe {
            std::mem::transmute::<*const (dyn Fn(usize) + Sync + '_), *const (dyn Fn(usize) + Sync + 'static)>(f_dyn)
        });
        {
            let mut jobs = lock(&self.queue.jobs);
            for _ in 0..helpers {
                let s = shared.clone();
                jobs.push_back(Box::new(move || {
                    let fp = f_ptr;
                    // SAFETY: see above.
                    let f = unsafe { &*fp.0 };
                    if let Err(p) = catch_unwind(AssertUnwindSafe(|| work(f, &s.next.0, count, chunk))) {
                        s.next.0.store(count, Ordering::Relaxed);
                        *lock(&s.panicked) = Some(p);
                    }
                    let mut r = lock(&s.running);
                    *r -= 1;
                    if *r == 0 {
                        s.done.notify_all();
                    }
                }));
            }
        }
        self.queue.wake.notify_all();
        let mine = catch_unwind(AssertUnwindSafe(|| work(&f, &shared.next.0, count, chunk)));
        if mine.is_err() {
            shared.next.0.store(count, Ordering::Relaxed);
        }
        let mut r = lock(&shared.running);
        while *r > 0 {
            r = shared.done.wait(r).unwrap_or_else(|e| e.into_inner());
        }
        drop(r);
        if let Err(p) = mine {
            resume_unwind(p);
        }
        if let Some(p) = lock(&shared.panicked).take() {
            resume_unwind(p);
        }
    }
}

#[repr(align(64))]
struct CacheAligned<T>(T);

struct Shared {
    next: CacheAligned<AtomicUsize>,
    running: Mutex<usize>,
    done: Condvar,
    panicked: Mutex<Option<Box<dyn Any + Send>>>,
}

#[derive(Clone, Copy)]
struct SyncPtr(*const (dyn Fn(usize) + Sync + 'static));
// SAFETY: the pointee is `Sync`, so using it from several threads is sound.
unsafe impl Send for SyncPtr {}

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

fn run(q: &Queue) {
    loop {
        let job = {
            let mut jobs = lock(&q.jobs);
            loop {
                if let Some(j) = jobs.pop_front() {
                    break j;
                }
                jobs = q.wake.wait(jobs).unwrap_or_else(|e| e.into_inner());
            }
        };
        // A panicking fire-and-forget job must not take the worker down with it.
        let _ = catch_unwind(AssertUnwindSafe(job));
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
