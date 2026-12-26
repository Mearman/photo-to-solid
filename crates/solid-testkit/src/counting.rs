//! Counts what one thread allocates.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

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
