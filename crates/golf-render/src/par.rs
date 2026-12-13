//! Rows of a picture, worked on by several threads at once.
//!
//! Each loop that goes through here does to a row what it would do to it
//! alone, so which thread takes a row, and when, changes nothing in the
//! picture: it is the same to the bit on one thread and on many.
//!
//! The threads are the renderer's own, started when first needed and kept:
//! one for each processor the machine has, up to four, or as many as the
//! `GOLF_THREADS` environment variable says. The thread that asks always
//! works too, and never waits for a thread that has not started on the
//! work, so a machine whose other processors are busy loses nothing by
//! asking. With one thread, and in a WebAssembly module, everything runs
//! where it is called.

use std::cell::Cell;

/// The least work worth offering to another thread, in samples: below it,
/// the offer costs more than the thread saves.
const WORTH_A_THREAD: usize = 16 * 1024;

thread_local! {
    /// Whether work started from this thread stays on it.
    static ALONE: Cell<bool> = const { Cell::new(false) };
}

/// Runs `work` with everything the renderer does from this thread kept on
/// this thread. The pictures are the same either way; this is for a host
/// that wants the other processors left alone, and for tests.
pub fn on_one_thread<R>(work: impl FnOnce() -> R) -> R {
    let was = ALONE.replace(true);
    let result = work();
    ALONE.set(was);
    result
}

/// How many threads the renderer works on at once, counting the one that
/// asks it to draw.
pub fn threads() -> usize {
    pool::threads()
}

/// How many rows to give a thread at a time, or `None` to stay on this
/// thread: `rows` rows, each `row` samples of work.
fn share(rows: usize, row: usize) -> Option<usize> {
    if ALONE.get() || rows < 2 || rows * row < 2 * WORTH_A_THREAD {
        return None;
    }
    let threads = pool::threads();
    if threads < 2 {
        return None;
    }
    // Two shares a thread, so that a thread whose rows are quick to do
    // takes more of them.
    let even = rows.div_ceil(threads * 2);
    let least = WORTH_A_THREAD.div_ceil(row.max(1));
    Some(even.max(least))
}

/// Calls `each` with bands of whole rows of `data`, `row` samples to a
/// row, and the number of each band's first row. The bands cover the rows
/// once each, and may be worked on at the same time. `cost` is how many
/// samples of work a row is, which may be fewer than it holds.
pub(crate) fn bands<T: Send>(
    data: &mut [T],
    row: usize,
    cost: usize,
    each: impl Fn(usize, &mut [T]) + Sync,
) {
    if row == 0 || data.is_empty() {
        return;
    }
    match share(data.len() / row, cost) {
        Some(rows) => pool::each(data.chunks_mut(rows * row).enumerate(), |(n, band)| {
            each(n * rows, band);
        }),
        None => each(0, data),
    }
}

/// As [`bands`], over two buffers of the same number of rows, band for
/// band: `row_a` samples to a row of the first and `row_b` of the second.
pub(crate) fn bands2<A: Send, B: Send>(
    a: &mut [A],
    row_a: usize,
    b: &mut [B],
    row_b: usize,
    cost: usize,
    each: impl Fn(usize, &mut [A], &mut [B]) + Sync,
) {
    if row_a == 0 || row_b == 0 || a.is_empty() {
        return;
    }
    debug_assert_eq!(a.len() / row_a, b.len() / row_b);
    match share(a.len() / row_a, cost) {
        Some(rows) => {
            let pairs = a.chunks_mut(rows * row_a).zip(b.chunks_mut(rows * row_b));
            pool::each(pairs.enumerate(), |(n, (band_a, band_b))| {
                each(n * rows, band_a, band_b);
            });
        }
        None => each(0, a, b),
    }
}

/// Calls `each` with upright bands of a plane `w` samples wide: a band is
/// its piece of every row, from the top row down. The bands cover the
/// columns once each, and may be worked on at the same time.
pub(crate) fn columns<T: Send>(plane: &mut [T], w: usize, each: impl Fn(&mut [&mut [T]]) + Sync) {
    if w == 0 || plane.is_empty() {
        return;
    }
    let h = plane.len() / w;
    // A band as wide as `share` would make one of a plane on its side.
    let Some(wide) = share(w, h) else {
        let mut whole: Vec<&mut [T]> = plane.chunks_exact_mut(w).collect();
        return each(&mut whole);
    };
    let mut bands: Vec<Vec<&mut [T]>> = (0..w.div_ceil(wide))
        .map(|_| Vec::with_capacity(h))
        .collect();
    for row in plane.chunks_exact_mut(w) {
        for (band, piece) in bands.iter_mut().zip(row.chunks_mut(wide)) {
            band.push(piece);
        }
    }
    pool::each(bands.iter_mut(), |band| each(band));
}

/// With one thread there is nobody to share with.
#[cfg(target_arch = "wasm32")]
mod pool {
    pub(super) fn threads() -> usize {
        1
    }

    pub(super) fn each<I: Send>(items: impl Iterator<Item = I> + Send, work: impl Fn(I) + Sync) {
        items.for_each(work);
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod pool {
    use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
    use std::time::{Duration, Instant};

    /// How many threads at most, when the environment does not say. What
    /// the renderer does to a row is mostly moving memory, which a few
    /// threads already do as fast as the memory allows.
    const MOST: usize = 4;

    /// How long a thread looks for more work before it sleeps. The steps
    /// of drawing a frame follow each other closely, and waking a thread
    /// takes longer than most of them leave between them.
    const LINGER: Duration = Duration::from_micros(200);

    /// Work on offer: a function to call, which returns when there is none
    /// of the work left. The pointer is to a closure on the stack of the
    /// thread that offers it.
    #[derive(Clone, Copy)]
    struct Offer(*const (dyn Fn() + Sync));

    // SAFETY: what is pointed at is `Sync`, so it may be called from any
    // thread, for as long as it lives; `each` keeps it alive for as long as
    // any thread can reach it.
    unsafe impl Send for Offer {}

    #[derive(Default)]
    struct State {
        /// The work on offer, if any.
        offer: Option<Offer>,
        /// How many threads are in the middle of the work offered.
        busy: usize,
        /// Whether one of them panicked.
        panicked: bool,
    }

    #[derive(Default)]
    struct Shared {
        state: Mutex<State>,
        /// Counts the offers made, for a thread to see a new one without
        /// taking the lock.
        offers: AtomicU64,
        /// A thread waits here for an offer.
        offered: Condvar,
        /// The thread that made an offer waits here for those busy with it.
        finished: Condvar,
    }

    impl Shared {
        /// A panic elsewhere leaves the state as good as it was: every
        /// change to it is one step.
        fn state(&self) -> MutexGuard<'_, State> {
            self.state.lock().unwrap_or_else(PoisonError::into_inner)
        }
    }

    struct Pool {
        shared: Arc<Shared>,
        /// The threads, counting the one that asks.
        threads: usize,
    }

    static POOL: OnceLock<Pool> = OnceLock::new();

    fn pool() -> &'static Pool {
        POOL.get_or_init(|| {
            let said = std::env::var("GOLF_THREADS").ok();
            let wanted = said
                .and_then(|n| n.trim().parse::<usize>().ok())
                .filter(|n| *n > 0)
                .unwrap_or_else(|| {
                    std::thread::available_parallelism().map_or(1, |n| n.get().min(MOST))
                });
            let shared = Arc::new(Shared::default());
            let mut threads = 1;
            for n in 1..wanted {
                let shared = Arc::clone(&shared);
                let started = std::thread::Builder::new()
                    .name(format!("golf-render-{n}"))
                    .spawn(move || helper(&shared));
                // A machine that will not start a thread gets fewer.
                threads += usize::from(started.is_ok());
            }
            Pool { shared, threads }
        })
    }

    /// How many threads work at once, counting the one that asks.
    pub(super) fn threads() -> usize {
        pool().threads
    }

    /// What every thread but the one that asks does: take up each offer.
    fn helper(shared: &Shared) {
        let mut seen = 0;
        loop {
            // Look for a new offer for a while, then sleep until there is
            // one.
            let since = Instant::now();
            while shared.offers.load(Ordering::Acquire) == seen && since.elapsed() < LINGER {
                std::hint::spin_loop();
            }
            let mut state = shared.state();
            while shared.offers.load(Ordering::Acquire) == seen {
                state = shared
                    .offered
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
            }
            seen = shared.offers.load(Ordering::Acquire);
            // The offer may be over already: then there is nothing to do.
            let Some(Offer(work)) = state.offer else {
                continue;
            };
            state.busy += 1;
            drop(state);
            // SAFETY: the offer was there and `busy` was raised under one
            // lock. `each` takes the offer away under that lock and then
            // waits for `busy` to reach zero before its closure goes, so
            // the closure is alive until `busy` is lowered below.
            let outcome = catch_unwind(AssertUnwindSafe(|| unsafe { (*work)() }));
            let mut state = shared.state();
            state.busy -= 1;
            state.panicked |= outcome.is_err();
            if state.busy == 0 {
                shared.finished.notify_all();
            }
        }
    }

    /// Takes the offer away and waits for the threads busy with it, however
    /// the thread that made it leaves.
    struct Withdraw<'a>(&'a Shared);

    impl Drop for Withdraw<'_> {
        fn drop(&mut self) {
            let mut state = self.0.state();
            state.offer = None;
            while state.busy > 0 {
                state = self
                    .0
                    .finished
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        }
    }

    /// Calls `work` with every item, on this thread and on whichever of
    /// the others take the work up before it is done.
    pub(super) fn each<I: Send>(items: impl Iterator<Item = I> + Send, work: impl Fn(I) + Sync) {
        let items = Mutex::new(items);
        let drain = || loop {
            let next = items.lock().unwrap_or_else(PoisonError::into_inner).next();
            match next {
                Some(item) => work(item),
                None => break,
            }
        };
        let shared = &*pool().shared;
        {
            let mut state = shared.state();
            if state.offer.is_some() || state.busy > 0 {
                // Another thread's work is on offer: this is done here.
                drop(state);
                return drain();
            }
            let offer: &(dyn Fn() + Sync) = &drain;
            // SAFETY: only the lifetime changes. `Withdraw`, made before
            // any other thread can take the lock, sees to it that no
            // thread can reach the pointer once this function has
            // returned: see `helper`.
            let offer: *const (dyn Fn() + Sync) = unsafe { std::mem::transmute(offer) };
            state.offer = Some(Offer(offer));
            state.panicked = false;
            shared.offers.fetch_add(1, Ordering::Release);
        }
        let withdraw = Withdraw(shared);
        shared.offered.notify_all();
        let outcome = catch_unwind(AssertUnwindSafe(drain));
        drop(withdraw);
        if let Err(panic) = outcome {
            resume_unwind(panic);
        }
        assert!(!shared.state().panicked, "a renderer thread panicked");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every row is worked on once, whoever does it.
    #[test]
    fn every_row_is_done_once() {
        for round in 0..200 {
            let (w, h) = (1024 + round, 257);
            let mut data = vec![0u32; w * h];
            bands(&mut data, w, w, |first, band| {
                for (y, row) in (first..).zip(band.chunks_exact_mut(w)) {
                    for (x, v) in row.iter_mut().enumerate() {
                        *v += (y * w + x) as u32 + 1;
                    }
                }
            });
            assert!(data.iter().enumerate().all(|(i, v)| *v == i as u32 + 1));

            let mut other = vec![0u8; h];
            bands2(&mut data, w, &mut other, 1, w, |first, band, marks| {
                for ((y, row), mark) in (first..).zip(band.chunks_exact_mut(w)).zip(marks) {
                    row[0] = y as u32;
                    *mark += 1;
                }
            });
            assert!(other.iter().all(|m| *m == 1));
            let firsts = data.chunks_exact(w).enumerate();
            assert!({ firsts }.all(|(y, r)| r[0] == y as u32));

            let mut plane = vec![1u32; w * h];
            columns(&mut plane, w, |rows| {
                for y in 1..rows.len() {
                    let (above, below) = rows.split_at_mut(y);
                    for (v, up) in below[0].iter_mut().zip(above[y - 1].iter()) {
                        *v += *up;
                    }
                }
            });
            let rows = plane.chunks_exact(w).enumerate();
            assert!({ rows }.all(|(y, r)| r.iter().all(|v| *v == y as u32 + 1)));
        }
    }

    /// Work started while other work is under way is done all the same.
    #[test]
    fn several_threads_may_ask_at_once() {
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    for _ in 0..100 {
                        let mut data = vec![0u8; 512 * 512];
                        bands(&mut data, 512, 512, |_, band| band.fill(7));
                        assert!(data.iter().all(|v| *v == 7));
                    }
                });
            }
        });
    }

    #[test]
    fn a_panic_in_the_work_comes_back() {
        let caught = std::panic::catch_unwind(|| {
            let mut data = vec![0u8; 512 * 512];
            bands(&mut data, 512, 512, |first, _| {
                assert!(first > 1 << 20, "on purpose");
            });
        });
        assert!(caught.is_err());
        // And the threads still work afterwards.
        let mut data = vec![0u8; 512 * 512];
        bands(&mut data, 512, 512, |_, band| band.fill(1));
        assert!(data.iter().all(|v| *v == 1));
    }
}
