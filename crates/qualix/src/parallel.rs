//! Lightweight, zero-dependency multi-core execution for native CPUs.
//!
//! Uses a lazy persistent worker pool (with brief spin before park) so
//! per-frame tile decoding pays microseconds instead of OS thread-spawn latency.
//! Nested calls run inline to prevent deadlocks and oversubscription on hybrid
//! P/E-core CPUs; dynamic atomic claiming prevents slower cores from straggling.

#[cfg(not(target_arch = "wasm32"))]
mod native {
    #![allow(unsafe_code)]

    use std::cell::Cell;
    use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Condvar, Mutex, OnceLock};

    thread_local! {
        static IN_POOL: Cell<bool> = const { Cell::new(false) };
    }

    pub(crate) fn num_threads() -> usize {
        static THREADS: OnceLock<usize> = OnceLock::new();
        *THREADS.get_or_init(|| {
            if let Ok(val) = std::env::var("QUALIX_THREADS")
                && let Ok(n) = val.trim().parse::<usize>()
            {
                return n.clamp(1, 32);
            }
            std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(1)
                .clamp(1, 16)
        })
    }

    struct ActiveJob {
        func: *const (),
        call: unsafe fn(*const (), usize),
        total: usize,
        next: AtomicUsize,
        pending_workers: AtomicUsize,
        panic: Mutex<Option<Box<dyn std::any::Any + Send + 'static>>>,
    }

    // SAFETY: `ActiveJob` is only shared while the submitting thread is blocked
    // in `Pool::run` waiting for `pending_workers` to reach zero, and `func`
    // points to a `Sync` closure live for that entire duration.
    unsafe impl Sync for ActiveJob {}
    unsafe impl Send for ActiveJob {}

    struct Shared {
        generation: AtomicUsize,
        job_ptr: AtomicUsize,
        mu: Mutex<usize>,
        cv: Condvar,
        done_mu: Mutex<bool>,
        done_cv: Condvar,
    }

    struct Pool {
        workers: usize,
        dispatch_lock: Mutex<()>,
        shared: &'static Shared,
    }

    struct WorkerGuard<'a> {
        job: &'a ActiveJob,
        shared: &'static Shared,
    }

    impl Drop for WorkerGuard<'_> {
        fn drop(&mut self) {
            if self.job.pending_workers.fetch_sub(1, Ordering::AcqRel) == 1 {
                let mut done = self.shared.done_mu.lock().unwrap();
                *done = true;
                self.shared.done_cv.notify_one();
            }
        }
    }

    fn record_panic(job: &ActiveJob, payload: Box<dyn std::any::Any + Send + 'static>) {
        let mut slot = job.panic.lock().unwrap();
        if slot.is_none() {
            *slot = Some(payload);
        }
    }

    fn execute_tasks(job: &ActiveJob) {
        loop {
            let idx = job.next.fetch_add(1, Ordering::Relaxed);
            if idx >= job.total {
                break;
            }
            let res = catch_unwind(AssertUnwindSafe(|| unsafe {
                (job.call)(job.func, idx);
            }));
            if let Err(err) = res {
                job.next.store(job.total, Ordering::Relaxed);
                record_panic(job, err);
                break;
            }
        }
    }

    fn worker_loop(shared: &'static Shared) {
        IN_POOL.with(|flag| flag.set(true));
        let mut seen = 0usize;
        loop {
            // Brief spin to catch back-to-back tile/filter stages in ~1-2 us.
            let mut epoch = shared.generation.load(Ordering::Acquire);
            if epoch == seen {
                for _ in 0..256 {
                    std::hint::spin_loop();
                    epoch = shared.generation.load(Ordering::Acquire);
                    if epoch != seen {
                        break;
                    }
                }
            }
            if epoch == seen {
                let mut guard = shared.mu.lock().unwrap();
                while *guard == seen {
                    guard = shared.cv.wait(guard).unwrap();
                }
                epoch = *guard;
            }
            seen = epoch;
            let ptr = shared.job_ptr.load(Ordering::Acquire) as *const ActiveJob;
            if ptr.is_null() {
                continue;
            }
            // SAFETY: `job_ptr` remains valid until all `pending_workers`
            // have dropped their `WorkerGuard` and notified `done_cv`.
            let job = unsafe { &*ptr };
            let _guard = WorkerGuard { job, shared };
            execute_tasks(job);
        }
    }

    fn pool() -> Option<&'static Pool> {
        static POOL: OnceLock<Option<Pool>> = OnceLock::new();
        POOL.get_or_init(|| {
            let total = num_threads();
            if total <= 1 {
                return None;
            }
            let workers = total - 1;
            let shared: &'static Shared = Box::leak(Box::new(Shared {
                generation: AtomicUsize::new(0),
                job_ptr: AtomicUsize::new(0),
                mu: Mutex::new(0),
                cv: Condvar::new(),
                done_mu: Mutex::new(false),
                done_cv: Condvar::new(),
            }));
            let mut spawned = 0usize;
            for i in 0..workers {
                if std::thread::Builder::new()
                    .name(format!("qlx-w{i}"))
                    .spawn(move || worker_loop(shared))
                    .is_ok()
                {
                    spawned += 1;
                }
            }
            if spawned == 0 {
                return None;
            }
            Some(Pool {
                workers: spawned,
                dispatch_lock: Mutex::new(()),
                shared,
            })
        })
        .as_ref()
    }

    unsafe fn call_closure<F: Fn(usize) + Sync>(ptr: *const (), idx: usize) {
        let f = unsafe { &*(ptr as *const F) };
        f(idx);
    }

    pub(crate) fn for_range<F: Fn(usize) + Sync>(count: usize, f: F) {
        if count <= 1 || num_threads() <= 1 || IN_POOL.with(|c| c.get()) {
            for i in 0..count {
                f(i);
            }
            return;
        }
        if let Some(p) = pool()
            && let Ok(_lock) = p.dispatch_lock.try_lock()
        {
            let job = ActiveJob {
                func: (&raw const f).cast::<()>(),
                call: call_closure::<F>,
                total: count,
                next: AtomicUsize::new(0),
                pending_workers: AtomicUsize::new(p.workers),
                panic: Mutex::new(None),
            };
            {
                let mut done = p.shared.done_mu.lock().unwrap();
                *done = false;
            }
            p.shared
                .job_ptr
                .store((&raw const job) as usize, Ordering::Release);
            {
                let mut g = p.shared.mu.lock().unwrap();
                *g = g.wrapping_add(1);
                p.shared.generation.store(*g, Ordering::Release);
                p.shared.cv.notify_all();
            }
            // Calling thread participates directly as worker 0.
            let prev = IN_POOL.with(|c| c.replace(true));
            execute_tasks(&job);
            IN_POOL.with(|c| c.set(prev));

            // Wait for every pool worker to exit `job` before stack unwind/return.
            let mut done = p.shared.done_mu.lock().unwrap();
            while !*done {
                done = p.shared.done_cv.wait(done).unwrap();
            }
            p.shared.job_ptr.store(0, Ordering::Release);
            if let Some(payload) = job.panic.into_inner().unwrap() {
                resume_unwind(payload);
            }
            return;
        }
        // Fallback if another thread currently holds the pool lock.
        let threads = num_threads().min(count);
        let next = AtomicUsize::new(0);
        let f_ref = &f;
        let next_ref = &next;
        std::thread::scope(|s| {
            for _ in 1..threads {
                s.spawn(move || {
                    loop {
                        let i = next_ref.fetch_add(1, Ordering::Relaxed);
                        if i >= count {
                            break;
                        }
                        f_ref(i);
                    }
                });
            }
            loop {
                let i = next_ref.fetch_add(1, Ordering::Relaxed);
                if i >= count {
                    break;
                }
                f_ref(i);
            }
        });
    }

    pub(crate) fn for_each_mut<T: Send>(items: &mut [T], f: impl Fn(usize, &mut T) + Sync) {
        let count = items.len();
        if count <= 1 || num_threads() <= 1 || IN_POOL.with(|c| c.get()) {
            for (i, item) in items.iter_mut().enumerate() {
                f(i, item);
            }
            return;
        }
        // Wrap raw base pointer; each index `0..count` is claimed by at most one thread.
        struct Ptr<T>(*mut T);
        unsafe impl<T: Send> Sync for Ptr<T> {}
        let base = Ptr(items.as_mut_ptr());
        for_range(count, |i| {
            let ptr = &base;
            // SAFETY: `for_range` invokes each `i in 0..count` at most once.
            let item = unsafe { &mut *ptr.0.add(i) };
            f(i, item);
        });
    }

    #[cfg(feature = "encode")]
    pub(crate) fn join<A: Send, B: Send>(
        fa: impl FnOnce() -> A + Send,
        fb: impl FnOnce() -> B + Send,
    ) -> (A, B) {
        if num_threads() <= 1 || IN_POOL.with(|c| c.get()) {
            return (fa(), fb());
        }
        let out_a: Mutex<Option<A>> = Mutex::new(None);
        let out_b: Mutex<Option<B>> = Mutex::new(None);
        let fa_slot = Mutex::new(Some(fa));
        let fb_slot = Mutex::new(Some(fb));
        for_range(2, |idx| {
            if idx == 0 {
                if let Some(f) = fa_slot.lock().unwrap().take() {
                    let res = f();
                    *out_a.lock().unwrap() = Some(res);
                }
            } else if let Some(f) = fb_slot.lock().unwrap().take() {
                let res = f();
                *out_b.lock().unwrap() = Some(res);
            }
        });
        (
            out_a.into_inner().unwrap().unwrap(),
            out_b.into_inner().unwrap().unwrap(),
        )
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm {
    pub(crate) fn num_threads() -> usize {
        1
    }
    pub(crate) fn for_each_mut<T: Send>(items: &mut [T], f: impl Fn(usize, &mut T) + Sync) {
        for (i, item) in items.iter_mut().enumerate() {
            f(i, item);
        }
    }
    #[cfg(feature = "encode")]
    pub(crate) fn join<A: Send, B: Send>(
        fa: impl FnOnce() -> A + Send,
        fb: impl FnOnce() -> B + Send,
    ) -> (A, B) {
        (fa(), fb())
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use native::{for_each_mut, num_threads};
#[cfg(all(not(target_arch = "wasm32"), feature = "encode"))]
pub(crate) use native::join;
#[cfg(target_arch = "wasm32")]
pub(crate) use wasm::{for_each_mut, num_threads};
#[cfg(all(target_arch = "wasm32", feature = "encode"))]
pub(crate) use wasm::join;
