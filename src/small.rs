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
//!
//! The region is behind one lock, which taken for every block cost ~74 cycles each (MEM-026). So the
//! two threads that make and drop documents, the screen's and the loader's, have lists of their own
//! (`Own`), and take the lock only to trade a whole chain of blocks.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

/// The largest block kept in the region. Up to 4 KiB the peak was within the runs' spread, with
/// reloads 2% slower.
const MAX: usize = 1024;

/// Blocks are a multiple of this long, a free list for each length, and aligned to it, as
/// malloc's are.
const STEP: usize = 16;

/// A whole chain is 4 KiB of blocks, in steps, or [`CHAIN`] blocks when that is less. A thread
/// keeps at most two chains of each length to itself.
const CHAIN_STEPS: usize = 4096 / STEP;
const CHAIN: usize = 64;

/// The addresses reserved, of which only what blocks were handed out from is ever touched: small
/// blocks are under a byte a byte of markdown, and past this they come from malloc again. Under
/// Miri, which backs a mapping byte for byte, 16 MiB.
const REGION: usize = if cfg!(miri) { 16 << 20 } else { 256 << 20 };

/// [`Region::base`] while the region is off: no address is within [`REGION`] past it.
const OFF: usize = usize::MAX - REGION;

static SMALL: Region = Region::new();

thread_local! {
    /// This thread's own lists, or null. No destructor, so it can be read whenever a block is
    /// freed, a thread's end included.
    static OWN: Cell<*mut Own> = const { Cell::new(null_mut()) };
}

/// Keep small blocks apart from now on, this thread's in lists of its own ([`own_lists`]). Once is
/// enough; later calls do nothing, nor does any when the addresses can't be reserved.
pub fn apart() {
    SMALL.open();
    own_lists();
}

/// Give this thread lists of its own, once small blocks are kept apart; before that, and when it
/// has them, nothing. For a thread that lives as long as the session: what is in its lists when it
/// ends is lost.
pub fn own_lists() {
    if SMALL.is_on() {
        SMALL.own_lists();
    }
}

/// Whether small blocks are kept apart: a session that loaded a large document, never a print.
pub fn is_apart() -> bool {
    SMALL.is_on()
}

/// The global allocator: the system's, with small blocks in the region once it's on.
pub struct SmallApart;

// SAFETY: each call is the region's, which keeps `GlobalAlloc`'s contract
//
// None of the four is inlined: every allocation and drop in the binary calls one, and the tests
// of the region in each were 61 KB of `.text` for `dealloc` and 69 KB for the other three
// (BIN-009). Nor can they unwind, as the region's code never panics, so their callers need no
// cleanup for them: 11 KB of `.gcc_except_table`.
unsafe impl GlobalAlloc for SmallApart {
    #[inline(never)]
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller's
        unsafe { SMALL.alloc(layout) }
    }

    #[inline(never)]
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller's
        unsafe { SMALL.alloc_zeroed(layout) }
    }

    #[inline(never)]
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: the caller's
        unsafe { SMALL.dealloc(ptr, layout) }
    }

    #[inline(never)]
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        // SAFETY: the caller's
        unsafe { SMALL.realloc(ptr, layout, size) }
    }
}

struct Region {
    /// The region's first address, or [`OFF`]. Set once, under the lock.
    base: AtomicUsize,
    lists: Mutex<Lists>,
}

/// A free block. A step holds one.
struct Free {
    /// The next block of its chain.
    next: *mut Free,
    /// In a chain's first block, while the region has it: the next chain of the same length.
    chain: *mut Free,
}

/// What the region hands out: freed blocks first, then what it never handed out.
struct Lists {
    /// The last chain given back of each length, in steps. A block given back alone is a chain of
    /// one.
    chains: [*mut Free; MAX / STEP + 1],
    /// What no block was handed out from yet, and how many bytes of it there are.
    rest: *mut u8,
    left: usize,
}

// SAFETY: its pointers are to the region's free room, which is no thread's own
unsafe impl Send for Lists {}

// SAFETY of the reads and writes of `Free`: a free block is nobody's but the list's it is on, and
// is aligned for a `Free` and holds one, as blocks are a multiple of a step long and aligned to it.
impl Lists {
    /// A block of `steps` steps, or null when the region is used up.
    fn take(&mut self, steps: usize) -> *mut Free {
        let first = self.chains[steps];
        if first.is_null() {
            return self.cut(steps * STEP).cast();
        }
        // SAFETY: as above
        unsafe {
            let Free { next, chain } = first.read();
            self.chains[steps] = chain;
            if !next.is_null() {
                self.give_chain(next, steps);
            }
        }
        first
    }

    /// Take back `block`, of `steps` steps.
    ///
    /// SAFETY: it was handed out with as many, and nobody uses it any more.
    unsafe fn give(&mut self, block: *mut Free, steps: usize) {
        // SAFETY: the caller's
        unsafe {
            (*block).next = null_mut();
            self.give_chain(block, steps);
        }
    }

    /// A chain of blocks of `steps` steps, a whole one's length at most: one given back, else cut
    /// from what was never handed out. Null when the region is used up.
    fn take_chain(&mut self, steps: usize) -> *mut Free {
        let first = self.chains[steps];
        if !first.is_null() {
            // SAFETY: as above
            self.chains[steps] = unsafe { (*first).chain };
            return first;
        }
        let first = self.cut(steps * STEP).cast::<Free>();
        let mut last = first;
        for _ in 1..whole(steps) {
            if last.is_null() {
                break;
            }
            let next = self.cut(steps * STEP).cast();
            // SAFETY: as above, for a block just cut
            unsafe { (*last).next = next };
            last = next;
        }
        if !last.is_null() {
            // SAFETY: as above
            unsafe { (*last).next = null_mut() };
        }
        first
    }

    /// Take back the chain `first` begins, of blocks of `steps` steps.
    ///
    /// SAFETY: as [`Lists::give`]'s, for each of its blocks.
    unsafe fn give_chain(&mut self, first: *mut Free, steps: usize) {
        // SAFETY: the caller's
        unsafe { (*first).chain = self.chains[steps] };
        self.chains[steps] = first;
    }

    /// `size` bytes never handed out, a multiple of a step, or null when fewer are left.
    fn cut(&mut self, size: usize) -> *mut u8 {
        if size > self.left {
            return null_mut();
        }
        let start = self.rest;
        self.left -= size;
        // SAFETY: `left` bytes lie past `rest` in the mapping, `size` at least
        self.rest = unsafe { start.add(size) };
        start
    }
}

/// The blocks in a whole chain of blocks of `steps` steps.
fn whole(steps: usize) -> usize {
    (CHAIN_STEPS / steps.max(1)).min(CHAIN)
}

/// A thread's own free blocks of one length: a chain it takes from and gives to, and a spare one,
/// so that a thread at a chain's end doesn't go to the region on every other call.
#[derive(Clone, Copy)]
struct Chains {
    first: *mut Free,
    /// A whole chain, or null.
    spare: *mut Free,
    /// How many blocks `first` takes until it counts as whole. A chain can be shorter than it
    /// counts (cut as the region ran out, or begun by a thread without lists), never longer.
    room: usize,
}

/// A thread's own free blocks, of each length in steps.
struct Own([Chains; MAX / STEP + 1]);

impl Own {
    fn new() -> Self {
        Own(std::array::from_fn(|steps| Chains {
            first: null_mut(),
            spare: null_mut(),
            room: whole(steps),
        }))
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
            lists: Mutex::new(Lists {
                chains: [null_mut(); MAX / STEP + 1],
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
        // Miri takes no flags but these two, nor `madvise`
        let reserve = if cfg!(miri) { 0 } else { libc::MAP_NORESERVE };
        // SAFETY: a new private mapping, of no file, at an address the kernel picks
        let start = unsafe {
            libc::mmap(
                null_mut(),
                REGION,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | reserve,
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
        #[cfg(not(miri))]
        unsafe {
            libc::madvise(start, REGION, libc::MADV_NOHUGEPAGE)
        };
        lists.rest = start.cast();
        lists.left = REGION;
        self.base.store(start.addr(), Ordering::Relaxed);
    }

    /// Run `f` on the lists, once no other thread is at them. `f` must not allocate.
    #[inline]
    fn with<R>(&self, f: impl FnOnce(&mut Lists) -> R) -> R {
        f(&mut self.lists.lock().unwrap_or_else(PoisonError::into_inner))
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

    /// [`own_lists`], on a region that is on. The lists are in the region itself.
    fn own_lists(&self) {
        if !OWN.get().is_null() {
            return;
        }
        let size = size_of::<Own>().next_multiple_of(STEP);
        let own = self.with(|lists| lists.cut(size)).cast::<Own>();
        if !own.is_null() {
            // SAFETY: the bytes are nobody else's, as many as an `Own` and aligned to a step
            unsafe { own.write(Own::new()) };
            OWN.set(own);
        }
    }

    /// A block of `steps` steps, or null when the region is used up. While another thread is at
    /// the region it waits: a block from malloc instead would sit between the big ones.
    #[inline(never)]
    fn take(&self, steps: usize) -> *mut u8 {
        // it never is more, but said here, indexing the lists needs no check that could panic,
        // so no allocation can unwind
        let steps = steps.min(MAX / STEP);
        let own = OWN.get();
        if own.is_null() {
            return self.with(|lists| lists.take(steps)).cast();
        }
        // SAFETY: this thread's lists, which only `take` and `give` reach, neither from within
        // the other
        let own = unsafe { &mut (*own).0[steps] };
        if own.first.is_null() {
            own.first = std::mem::replace(&mut own.spare, null_mut());
            if own.first.is_null() {
                own.first = self.with(|lists| lists.take_chain(steps));
            }
            own.room = 0;
            if own.first.is_null() {
                own.room = whole(steps);
                return null_mut();
            }
        }
        let block = own.first;
        // SAFETY: as for `Lists`
        own.first = unsafe { (*block).next };
        own.room += 1;
        block.cast()
    }

    /// SAFETY: as [`Lists::give`]'s.
    #[inline(never)]
    unsafe fn give(&self, block: *mut u8, steps: usize) {
        // as in `take`, so no drop can unwind
        let steps = steps.min(MAX / STEP);
        let (own, block) = (OWN.get(), block.cast::<Free>());
        if own.is_null() {
            // SAFETY: the caller's
            return self.with(|lists| unsafe { lists.give(block, steps) });
        }
        // SAFETY: as in `take`
        let own = unsafe { &mut (*own).0[steps] };
        // SAFETY: as for `Lists`
        unsafe { (*block).next = own.first };
        own.first = block;
        own.room -= 1;
        if own.room == 0 {
            let spare = std::mem::replace(&mut own.spare, own.first);
            own.first = null_mut();
            own.room = whole(steps);
            if !spare.is_null() {
                // SAFETY: the caller's, for each block given since
                self.with(|lists| unsafe { lists.give_chain(spare, steps) });
            }
        }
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

    fn layout(size: usize) -> Layout {
        Layout::from_size_align(size, 8).unwrap()
    }

    /// A region of the test's own, on a thread without lists: those of another test's region, left
    /// on the thread when the tests share one, would serve this one's blocks.
    fn region() -> Region {
        OWN.set(null_mut());
        Region::new()
    }

    /// Unmap `region`'s mapping, of which nothing is used any more: at its first address, with the
    /// provenance of what no block was handed out from, which is the mapping's (no exposed address,
    /// so Miri can check it).
    unsafe fn unmap(region: &Region) {
        let base = region.base.load(Ordering::Relaxed);
        let start = region.with(|lists| lists.rest.with_addr(base));
        // SAFETY: the caller's
        unsafe { libc::munmap(start.cast(), REGION) };
    }

    /// Off, every block is malloc's; on, the small ones are the region's, and blocks from before
    /// go back to malloc.
    #[test]
    fn small_blocks_come_from_the_region_once_it_is_on() {
        let region = region();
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
            unmap(&region);
        }
    }

    /// A block keeps its bytes as it grows out of the region and shrinks back into it.
    #[test]
    fn a_resized_block_moves_between_the_region_and_malloc() {
        let region = region();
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
            unmap(&region);
        }
    }

    /// Used up, the region leaves small blocks to malloc.
    #[test]
    fn a_full_region_leaves_the_rest_to_malloc() {
        let region = region();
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
            unmap(&region);
        }
    }

    /// A thread's own lists trade whole chains with the region, and give back every block: what
    /// one thread frees serves the next, and the region hands out nothing new.
    #[test]
    fn own_lists_trade_chains_with_the_region() {
        for size in [STEP, 3 * STEP, MAX] {
            let region = region();
            region.open();
            region.own_lists();
            let own = OWN.get();
            region.own_lists();
            assert_eq!(OWN.get(), own, "given once");
            let (steps, left) = (size / STEP, || region.with(|lists| lists.left));
            let count = 5 * whole(steps);
            // SAFETY: each block is freed once, with its layout
            unsafe {
                let before = left();
                let blocks: Vec<_> = (0..count).map(|_| region.alloc(layout(size))).collect();
                assert_eq!(before - left(), count * size, "cut a whole chain at a time");
                let mut apart: Vec<_> = blocks.iter().map(|b| b.addr()).collect();
                apart.sort_unstable();
                assert!(apart.windows(2).all(|w| w[1] - w[0] >= size));
                for &block in &blocks {
                    region.dealloc(block, layout(size));
                }
                // all but the two chains this thread keeps
                let cut = left();
                OWN.set(null_mut());
                let others: Vec<_> = (0..count - 2 * whole(steps))
                    .map(|_| region.alloc(layout(size)))
                    .collect();
                assert_eq!(left(), cut, "another thread's blocks are the freed ones");
                assert!(others.iter().all(|b| blocks.contains(b)));
                OWN.set(own);
                let kept: Vec<_> = (0..2 * whole(steps))
                    .map(|_| region.alloc(layout(size)))
                    .collect();
                assert_eq!(left(), cut);
                assert!(
                    kept.iter()
                        .all(|b| blocks.contains(b) && !others.contains(b))
                );
            }
            OWN.set(null_mut());
            // SAFETY: nothing of the region is used any more
            unsafe { unmap(&region) };
        }
    }

    /// A block on its way to another thread: its pointer kept whole, not an address, so Miri
    /// follows its provenance across.
    struct Shared(*mut u8);

    // SAFETY: a block is the list's while it's on it, then the thread's that took it off
    unsafe impl Send for Shared {}

    /// Threads allocating, resizing and freeing each other's blocks never share one, with lists of
    /// their own or without.
    #[test]
    fn threads_never_share_a_block() {
        let region = region();
        region.open();
        let (region, shared) = (&region, &Mutex::new(Vec::<(Shared, usize, u8)>::new()));
        // Miri's threads and the lock are slow: fewer rounds, still past the 64 blocks shared
        let rounds = if cfg!(miri) { 400 } else { 20_000 };
        std::thread::scope(|s| {
            for t in 0..4_u8 {
                s.spawn(move || {
                    if t < 2 {
                        region.own_lists();
                    }
                    let mut seed = u32::from(t) + 1;
                    for _ in 0..rounds {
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
                            list.push((Shared(block), to, mark));
                            let at = seed as usize / 7 % list.len();
                            let taken = (list.len() > 64).then(|| list.swap_remove(at));
                            drop(list);
                            if let Some((Shared(block), size, mark)) = taken {
                                let kept = std::slice::from_raw_parts(block, size);
                                assert!(kept.iter().all(|&b| b == mark));
                                region.dealloc(block, layout(size));
                            }
                        }
                    }
                });
            }
        });
        // SAFETY: the threads are done, and their blocks still on the list are freed
        unsafe {
            for (Shared(block), size, _) in shared.lock().unwrap().drain(..) {
                region.dealloc(block, layout(size));
            }
            unmap(region);
        }
    }
}
