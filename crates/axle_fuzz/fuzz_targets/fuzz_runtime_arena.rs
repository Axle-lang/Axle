//! Fuzz target for the arena allocator FFI surface.
//!
//! Contract: any *well-formed* sequence of `allocate` / `mark` /
//! `reset_to_mark` / `reset` / `free_all` calls must neither crash nor
//! hand out unwritable memory. The harness models the caller-side
//! invariants the compiler upholds (marks come from `axle_arena_mark`
//! on the same thread, the legacy cursor triple points at real
//! storage) and lets the fuzzer drive sizes and interleavings; ASan
//! catches a bad pointer the moment the harness writes through it.

#![no_main]

use libfuzzer_sys::fuzz_target;

/// Cap a fuzzed size so a single op can't OOM the harness; large
/// requests still cross the chunk-overflow and big-alloc paths.
const MAX_ALLOC: usize = 1 << 18;

fuzz_target!(|data: &[u8]| {
    let mut marks: Vec<u64> = Vec::new();
    // Caller-side legacy cursor triple the reset entry points write
    // through — mirrors the thread-local globals codegen passes.
    let mut cursor: i64 = 0;
    let mut base: *mut u8 = std::ptr::null_mut();
    let mut end: i64 = 0;

    let mut bytes = data.iter().copied();
    while let Some(op) = bytes.next() {
        match op % 5 {
            0 => {
                let lo = bytes.next().unwrap_or(1) as usize;
                let hi = bytes.next().unwrap_or(0) as usize;
                let size = ((hi << 8) | lo) % MAX_ALLOC;
                let ptr = axle_runtime::arena::axle_arena_allocate(size);
                if !ptr.is_null() && size > 0 {
                    // Touch both ends so ASan validates the whole span.
                    // SAFETY: the arena just handed out `size` bytes.
                    unsafe {
                        ptr.write(0xAB);
                        ptr.add(size - 1).write(0xCD);
                    }
                }
            }
            // The mark carries the caller's live bump cursor, exactly as
            // codegen's entry-block `@axle_arena_cursor` load does.
            1 => marks.push(axle_runtime::arena::axle_arena_mark(cursor)),
            2 => {
                // Only marks obtained from `axle_arena_mark` on this
                // thread are valid — a foreign value is documented UB,
                // not a bug the fuzzer should report. LIFO pop matches
                // the scope-nesting discipline codegen emits.
                if let Some(mark) = marks.pop() {
                    // SAFETY: mark from this thread; out params are
                    // valid distinct locals.
                    unsafe {
                        axle_runtime::arena::axle_arena_reset_to_mark(
                            mark,
                            &mut cursor,
                            &mut base,
                            &mut end,
                            // This harness snapshots via `axle_arena_mark`
                            // (which reads the live counts off the state), so
                            // it doesn't drive the inlined count globals — skip
                            // the writeback.
                            std::ptr::null_mut(),
                            std::ptr::null_mut(),
                        );
                    }
                }
            }
            3 => {
                // A full reset invalidates every outstanding mark.
                marks.clear();
                // SAFETY: out params are valid distinct locals.
                unsafe {
                    axle_runtime::arena::axle_arena_reset(&mut cursor, &mut base, &mut end);
                }
            }
            _ => {
                marks.clear();
                axle_runtime::arena::axle_arena_free_all();
            }
        }
    }
    // Leave a clean arena for the next input.
    axle_runtime::arena::axle_arena_free_all();
});
