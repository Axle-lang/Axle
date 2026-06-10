//! Fuzz target for the shared-refcount (Arc-model) FFI surface.
//!
//! Contract: any sequence honouring the compiler-side discipline —
//! `inc` / `downgrade` only on live handles, `dec` paired with
//! `shared_free` on the last strong drop, `weak_decrement` paired
//! with each downgrade — must neither crash nor double-free. The
//! harness tracks logical strong/weak counts per allocation so it
//! never violates the documented preconditions; the fuzzer drives
//! sizes and interleavings, ASan/LSan catch UAF / leaks.

#![no_main]

use libfuzzer_sys::fuzz_target;

const MAX_ALLOC: usize = 1 << 12;

struct Live {
    ptr: *mut u8,
    strong: u32,
    weak_handles: u32,
}

fuzz_target!(|data: &[u8]| {
    let mut live: Vec<Live> = Vec::new();

    let mut bytes = data.iter().copied();
    while let Some(op) = bytes.next() {
        let pick = bytes.next().unwrap_or(0) as usize;
        match op % 5 {
            0 => {
                let size = (pick % MAX_ALLOC).max(1);
                let ptr = axle_runtime::refcount::axle_shared_alloc(size);
                if !ptr.is_null() {
                    // SAFETY: alloc returned `size` writable bytes.
                    unsafe {
                        ptr.write(0xEE);
                        ptr.add(size - 1).write(0xFF);
                    }
                    live.push(Live {
                        ptr,
                        strong: 1,
                        weak_handles: 0,
                    });
                }
            }
            1 => {
                if !live.is_empty() {
                    let idx = pick % live.len();
                    let e = &mut live[idx];
                    axle_runtime::refcount::axle_refcount_increment(e.ptr);
                    e.strong += 1;
                }
            }
            2 => {
                if !live.is_empty() {
                    let idx = pick % live.len();
                    let last = axle_runtime::refcount::axle_refcount_decrement(live[idx].ptr);
                    live[idx].strong -= 1;
                    assert_eq!(
                        last == 1,
                        live[idx].strong == 0,
                        "runtime/model strong-count divergence"
                    );
                    if last == 1 {
                        // Destructor would run here; release the block.
                        axle_runtime::refcount::axle_shared_free(live[idx].ptr);
                        let e = live.swap_remove(idx);
                        // Outstanding weak handles keep the block alive
                        // until each is decremented — drop them now.
                        for _ in 0..e.weak_handles {
                            axle_runtime::refcount::axle_weak_decrement(e.ptr);
                        }
                    }
                }
            }
            3 => {
                if !live.is_empty() {
                    let idx = pick % live.len();
                    let e = &mut live[idx];
                    let w = axle_runtime::refcount::axle_shared_downgrade(e.ptr);
                    assert_eq!(w, e.ptr, "downgrade must alias the block");
                    e.weak_handles += 1;
                }
            }
            _ => {
                if !live.is_empty() {
                    let idx = pick % live.len();
                    if live[idx].weak_handles > 0 {
                        let e = &mut live[idx];
                        let upgraded = axle_runtime::refcount::axle_weak_upgrade(e.ptr);
                        // Strong count is non-zero (the handle is in
                        // `live`), so the upgrade must succeed.
                        assert!(!upgraded.is_null(), "upgrade of live block failed");
                        e.strong += 1;
                    }
                }
            }
        }
    }

    // Tear everything down so each input is leak-neutral under LSan.
    for e in live {
        for _ in 0..e.strong {
            if axle_runtime::refcount::axle_refcount_decrement(e.ptr) == 1 {
                axle_runtime::refcount::axle_shared_free(e.ptr);
            }
        }
        for _ in 0..e.weak_handles {
            axle_runtime::refcount::axle_weak_decrement(e.ptr);
        }
    }
});
