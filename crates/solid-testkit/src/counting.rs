//! Counts what one thread or a whole process allocates.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The system's allocator with a count for each thread.
pub struct Allocator;

thread_local! {
    /// Bytes held now and at most, once the count has begun.
    static HELD: Cell<Option<(isize, isize)>> = const { Cell::new(None) };
}

fn change(bytes: isize) {
    // A thread that ends has no count any more.
    let _ = HELD.try_with(|held| {
        if let Some((now, most)) = held.get() {
            held.set(Some((now + bytes, most.max(now + bytes))));
        }
    });
}

#[allow(unsafe_code)]
// SAFETY: every call goes to the system's own allocator unchanged.
unsafe impl GlobalAlloc for Allocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        change(layout.size() as isize);
        // SAFETY: the caller keeps the contract of this same method.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        change(-(layout.size() as isize));
        // SAFETY: the caller keeps the contract of this same method.
        unsafe { System.dealloc(pointer, layout) }
    }
}

/// The most bytes that `work` holds at once beyond what was held before it.
pub fn most<T>(work: impl FnOnce() -> T) -> (T, usize) {
    HELD.set(Some((0, 0)));
    let result = work();
    let most = HELD.take().map_or(0, |(_, most)| most);
    (result, most as usize)
}

/// The system's allocator with a count for the whole process, whose threads share it.
pub struct Whole;

static USED: AtomicUsize = AtomicUsize::new(0);
static MOST: AtomicUsize = AtomicUsize::new(0);

impl Whole {
    /// Counts bytes that come from elsewhere than this allocator, such as a mapping.
    pub fn take(bytes: usize) {
        let used = USED.fetch_add(bytes, Ordering::Relaxed) + bytes;
        MOST.fetch_max(used, Ordering::Relaxed);
    }

    /// Counts them as gone.
    pub fn give_back(bytes: usize) {
        USED.fetch_sub(bytes, Ordering::Relaxed);
    }

    /// Starts to look for a new peak, and returns the bytes that are held now.
    pub fn begin() -> usize {
        let used = USED.load(Ordering::Relaxed);
        MOST.store(used, Ordering::Relaxed);
        used
    }

    /// The most bytes that were held at once since [`Whole::begin`].
    #[must_use]
    pub fn most() -> usize {
        MOST.load(Ordering::Relaxed)
    }
}

#[allow(unsafe_code)]
// SAFETY: every call goes to the system's own allocator unchanged, and the counters hold no pointer.
unsafe impl GlobalAlloc for Whole {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        Self::take(layout.size());
        // SAFETY: the caller keeps the contract of this same method.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        Self::give_back(layout.size());
        // SAFETY: the caller keeps the contract of this same method.
        unsafe { System.dealloc(pointer, layout) }
    }
}
