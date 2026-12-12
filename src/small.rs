//! Small blocks kept out of the big blocks' heap (MEM-024, ADR-27): the binary's global allocator
//! on glibc. It is the system's malloc until [`apart`] turns it on, once the TUI loads a large
//! document; from then on blocks up to `MAX` bytes come from a region of their own.
//!
//! A document's small blocks (its lists' vectors, slugs, links' targets) are few bytes but many,
//! and each reload's landed in the holes the last document's big blocks had left, so the next big
//! block no longer fit and the heap grew past them: at a 2 MB document's peak, 12 of the 48 MiB
//! resident was free room (experiment 138).
//!
//! A block is told by its address, so the region can be turned on at any time, and a block goes
//! back to where it came from. Print and small documents never turn it on, and pay one load and
//! compare a call.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::UnsafeCell;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::{hint, thread};

/// The largest block kept in the region. Up to 4 KiB the peak was within the runs' spread, with
/// reloads 2% slower.
const MAX: usize = 1024;

/// Blocks are a multiple of this long, a free list for each length, and aligned to it, as
/// malloc's are.
const STEP: usize = 16;

/// The addresses reserved, of which only what blocks were handed out from is ever touched: small
/// blocks are under a byte a byte of markdown, and past this they come from malloc again.
const REGION: usize = 256 << 20;

/// [`Region::base`] while the region is off: no address is within [`REGION`] past it.
const OFF: usize = usize::MAX - REGION;

static SMALL: Region = Region::new();

/// Keep small blocks apart from now on. Once is enough; later calls do nothing, nor does any
/// when the addresses can't be reserved.
pub fn apart() {
    SMALL.open();
}

/// Whether small blocks are kept apart: a session that loaded a large document, never a print.
pub fn is_apart() -> bool {
    SMALL.is_on()
}

/// The global allocator: the system's, with small blocks in the region once it's on.
pub struct SmallApart;

// SAFETY: each call is the region's, which keeps `GlobalAlloc`'s contract
unsafe impl GlobalAlloc for SmallApart {
    #[inline]
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller's
        unsafe { SMALL.alloc(layout) }
    }

    #[inline]
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller's
        unsafe { SMALL.alloc_zeroed(layout) }
    }

    /// Never inlined: every drop in the binary calls it, and the test of the address in each was
    /// 61 KB of `.text`.
    #[inline(never)]
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: the caller's
        unsafe { SMALL.dealloc(ptr, layout) }
    }

    #[inline]
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        // SAFETY: the caller's
        unsafe { SMALL.realloc(ptr, layout, size) }
    }
}

struct Region {
    /// The region's first address, or [`OFF`]. Set once, under the lock.
    base: AtomicUsize,
    /// Held by the thread at `lists`, for a few instructions. A lock of its own rather than a
    /// `Mutex`, whose unlock is an atomic exchange too: every small block takes it twice.
    locked: AtomicBool,
    lists: UnsafeCell<Lists>,
}

// SAFETY: `lists` is only reached in `with`, by the one thread that holds `locked`, and its
// pointers are to the region's free room, which is no thread's own
unsafe impl Sync for Region {}

/// What the region hands out: freed blocks first, then what it never handed out.
struct Lists {
    /// The last block freed of each length, in steps; a free block's first bytes point to the
    /// one freed before it.
    free: [*mut u8; MAX / STEP + 1],
    /// What no block was handed out from yet, and how many bytes of it there are.
    rest: *mut u8,
    left: usize,
}

impl Lists {
    /// A block of `steps` steps, or null when the region is used up.
    fn take(&mut self, steps: usize) -> *mut u8 {
        let head = self.free[steps];
        if !head.is_null() {
            // SAFETY: a block on a free list holds the next one's address in its first bytes
            // (`give`), is aligned for it, and is nobody's but the list's
            self.free[steps] = unsafe { head.cast::<*mut u8>().read() };
            return head;
        }
        let size = steps * STEP;
        if size > self.left {
            return null_mut();
        }
        let block = self.rest;
        self.left -= size;
        // SAFETY: `left` bytes lie past `rest` in the mapping, `size` at least
        self.rest = unsafe { block.add(size) };
        block
    }

    /// Take back `block`, of `steps` steps.
    ///
    /// SAFETY: `take(steps)` gave it, and nobody uses it any more.
    unsafe fn give(&mut self, block: *mut u8, steps: usize) {
        // SAFETY: the caller's; a step holds a pointer, and blocks are aligned to a step
        unsafe { block.cast::<*mut u8>().write(self.free[steps]) };
        self.free[steps] = block;
    }
}

/// The steps of a block that holds `layout`, if the region keeps such blocks. No `layout` of an
/// allocation is empty, so it's one at least.
#[inline]
fn steps(layout: Layout) -> Option<usize> {
    (layout.size() <= MAX && layout.align() <= STEP).then(|| layout.size().div_ceil(STEP))
}

// SAFETY of the calls on `System`: a block outside the region came from it, with the same layout,
// and the rest of each call's contract is the caller's.
impl Region {
    const fn new() -> Self {
        Region {
            base: AtomicUsize::new(OFF),
            locked: AtomicBool::new(false),
            lists: UnsafeCell::new(Lists {
                free: [null_mut(); MAX / STEP + 1],
                rest: null_mut(),
                left: 0,
            }),
        }
    }

    fn open(&self) {
        self.with(|lists| self.reserve(lists));
    }

    fn reserve(&self, lists: &mut Lists) {
        if self.is_on() {
            return;
        }
        // SAFETY: a new private mapping, of no file, at an address the kernel picks
        let start = unsafe {
            libc::mmap(
                null_mut(),
                REGION,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_NORESERVE,
                -1,
                0,
            )
        };
        if start == libc::MAP_FAILED {
            return;
        }
        // A huge page counts whole however little of it is used: with them the peak was higher
        // than with no region. Where the kernel has none, the call fails and nothing is lost.
        // SAFETY: the mapping just made
        unsafe { libc::madvise(start, REGION, libc::MADV_NOHUGEPAGE) };
        lists.rest = start.cast();
        lists.left = REGION;
        self.base.store(start.addr(), Ordering::Relaxed);
    }

    /// Run `f` on the lists, once no other thread is at them. `f` must not allocate.
    #[inline]
    fn with<R>(&self, f: impl FnOnce(&mut Lists) -> R) -> R {
        while (self.locked)
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            self.wait();
        }
        // SAFETY: `locked` was false and is this thread's now, and `f` doesn't come back here
        let result = f(unsafe { &mut *self.lists.get() });
        self.locked.store(false, Ordering::Release);
        result
    }

    /// Wait for the lock to look free: the thread that holds it is a few instructions from done,
    /// unless it was preempted, when this one gives up its time.
    #[cold]
    fn wait(&self) {
        let mut spins = 0;
        while self.locked.load(Ordering::Relaxed) {
            if spins < 100 {
                spins += 1;
                hint::spin_loop();
            } else {
                thread::yield_now();
            }
        }
    }

    // `base` is read relaxed here and below: who reads it on takes the lock it was set under
    // before it touches the region.
    #[inline]
    fn is_on(&self) -> bool {
        self.base.load(Ordering::Relaxed) != OFF
    }

    #[inline]
    fn holds(&self, ptr: *mut u8) -> bool {
        ptr.addr().wrapping_sub(self.base.load(Ordering::Relaxed)) < REGION
    }

    /// A block of `steps` steps, or null when the region is used up. While another thread is at
    /// the region it waits: a block from malloc instead would sit between the big ones.
    #[inline(never)]
    fn take(&self, steps: usize) -> *mut u8 {
        self.with(|lists| lists.take(steps))
    }

    /// SAFETY: as [`Lists::give`]'s.
    #[inline(never)]
    unsafe fn give(&self, block: *mut u8, steps: usize) {
        // SAFETY: the caller's
        self.with(|lists| unsafe { lists.give(block, steps) });
    }

    #[inline]
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if self.is_on()
            && let Some(steps) = steps(layout)
        {
            let block = self.take(steps);
            if !block.is_null() {
                return block;
            }
        }
        unsafe { System.alloc(layout) }
    }

    #[inline]
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if self.is_on()
            && let Some(steps) = steps(layout)
        {
            let block = self.take(steps);
            if !block.is_null() {
                // SAFETY: the block holds `layout`
                unsafe { block.write_bytes(0, layout.size()) };
                return block;
            }
        }
        unsafe { System.alloc_zeroed(layout) }
    }

    #[inline]
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if self.holds(ptr) {
            // SAFETY: the region gave it, for a layout of as many steps
            unsafe { self.give(ptr, layout.size().div_ceil(STEP)) };
            return;
        }
        unsafe { System.dealloc(ptr, layout) }
    }

    #[inline]
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        if self.is_on() && (self.holds(ptr) || size <= MAX) {
            // SAFETY: the caller's
            return unsafe { self.resize(ptr, layout, size) };
        }
        unsafe { System.realloc(ptr, layout, size) }
    }

    /// `realloc` of a block in the region, or to a size the region keeps: a big block shrunk to
    /// a small one moves in, as left where it is it would hold the hole it was cut from.
    ///
    /// SAFETY: as `realloc`'s.
    #[inline(never)]
    unsafe fn resize(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        if self.holds(ptr) && layout.size().div_ceil(STEP) == size.div_ceil(STEP) {
            return ptr;
        }
        // SAFETY: the caller's: `size` isn't 0, and rounded up to `align` fits an `isize`. Both
        // blocks hold the bytes copied, and are apart, as the old one is still taken
        unsafe {
            let new = self.alloc(Layout::from_size_align_unchecked(size, layout.align()));
            if !new.is_null() {
                new.copy_from_nonoverlapping(ptr, layout.size().min(size));
                self.dealloc(ptr, layout);
            }
            new
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn layout(size: usize) -> Layout {
        Layout::from_size_align(size, 8).unwrap()
    }

    /// Off, every block is malloc's; on, the small ones are the region's, and blocks from before
    /// go back to malloc.
    #[test]
    fn small_blocks_come_from_the_region_once_it_is_on() {
        let region = Region::new();
        // SAFETY: each block is freed once, with the layout it was asked for or resized to
        unsafe {
            let before = region.alloc(layout(48));
            assert!(!region.holds(before) && !region.holds(null_mut()));
            region.open();
            let base = region.base.load(Ordering::Relaxed);
            region.open();
            assert_eq!(region.base.load(Ordering::Relaxed), base, "opened once");

            let (small, big) = (region.alloc(layout(MAX)), region.alloc(layout(MAX + 1)));
            assert!(region.holds(small) && !region.holds(big));
            let wide = Layout::from_size_align(64, 64).unwrap();
            let aligned = region.alloc(wide);
            assert!(!region.holds(aligned) && aligned.addr().is_multiple_of(64));
            region.dealloc(aligned, wide);
            region.dealloc(before, layout(48));
            region.dealloc(big, layout(MAX + 1));

            // a freed block serves the next of its length, zeroed when asked to be
            small.write_bytes(0xff, MAX);
            region.dealloc(small, layout(MAX));
            let again = region.alloc_zeroed(layout(MAX - 3));
            assert_eq!(again, small);
            let bytes = std::slice::from_raw_parts(again, MAX - 3);
            assert!(bytes.iter().all(|&b| b == 0));
            region.dealloc(again, layout(MAX - 3));
            libc::munmap(std::ptr::with_exposed_provenance_mut(base), REGION);
        }
    }

    /// A block keeps its bytes as it grows out of the region and shrinks back into it.
    #[test]
    fn a_resized_block_moves_between_the_region_and_malloc() {
        let region = Region::new();
        region.open();
        // SAFETY: the block is resized and freed with the layout it has
        unsafe {
            let mut block = region.alloc(layout(20));
            for i in 0..20 {
                block.add(i).write(i as u8);
            }
            let first = block;
            let mut size = 20;
            for (to, inside) in [
                (32, true),
                (100, true),
                (5000, false),
                (9000, false),
                (30, true),
            ] {
                block = region.realloc(block, layout(size), to);
                size = to;
                assert_eq!(region.holds(block), inside, "{to} bytes");
                assert_eq!(block == first, to == 32 || to == 30, "{to} bytes");
                let kept = std::slice::from_raw_parts(block, 20);
                assert!(kept.iter().enumerate().all(|(i, &b)| b == i as u8));
            }
            region.dealloc(block, layout(size));
            let base = region.base.load(Ordering::Relaxed);
            libc::munmap(std::ptr::with_exposed_provenance_mut(base), REGION);
        }
    }

    /// Used up, the region leaves small blocks to malloc.
    #[test]
    fn a_full_region_leaves_the_rest_to_malloc() {
        let region = Region::new();
        region.open();
        region.with(|lists| lists.left = 3 * STEP);
        // SAFETY: each block is freed once, with its layout
        unsafe {
            let blocks = [(); 3].map(|()| region.alloc(layout(2 * STEP)));
            assert_eq!(blocks.map(|b| region.holds(b)), [true, false, false]);
            assert!(region.holds(region.alloc(layout(STEP))));
            for block in blocks {
                region.dealloc(block, layout(2 * STEP));
            }
            let base = region.base.load(Ordering::Relaxed);
            libc::munmap(std::ptr::with_exposed_provenance_mut(base), REGION);
        }
    }

    /// Threads allocating, resizing and freeing each other's blocks never share one.
    #[test]
    fn threads_never_share_a_block() {
        let region = Region::new();
        region.open();
        let (region, shared) = (&region, &Mutex::new(Vec::<(usize, usize, u8)>::new()));
        std::thread::scope(|s| {
            for t in 0..4_u8 {
                s.spawn(move || {
                    let mut seed = u32::from(t) + 1;
                    for _ in 0..20_000 {
                        seed ^= seed << 13;
                        seed ^= seed >> 17;
                        seed ^= seed << 5;
                        let (size, to) =
                            (seed as usize % 1500 + 1, seed as usize / 1500 % 1500 + 1);
                        let mark = seed as u8;
                        // SAFETY: a block is one thread's, then the list's, then whoever's takes
                        // it off, who frees it once with the layout it has
                        unsafe {
                            let block = region.alloc(layout(size));
                            block.write_bytes(mark, size);
                            let block = region.realloc(block, layout(size), to);
                            let kept = std::slice::from_raw_parts(block, size.min(to));
                            assert!(kept.iter().all(|&b| b == mark));
                            block.write_bytes(mark, to);
                            let mut list = shared.lock().unwrap();
                            list.push((block.expose_provenance(), to, mark));
                            let at = seed as usize / 7 % list.len();
                            let taken = (list.len() > 64).then(|| list.swap_remove(at));
                            drop(list);
                            if let Some((addr, size, mark)) = taken {
                                let block = std::ptr::with_exposed_provenance_mut::<u8>(addr);
                                let kept = std::slice::from_raw_parts(block, size);
                                assert!(kept.iter().all(|&b| b == mark));
                                region.dealloc(block, layout(size));
                            }
                        }
                    }
                });
            }
        });
    }
}
