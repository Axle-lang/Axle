// Mirror of shared_rc_micro.axle — per-call Arc alloc + clone + drop.
//
// `Arc<T>` is always atomic (Rust has no thread-local-proven fast path),
// so this is the unconditional-atomic-tax baseline the Axle sample's
// thread_locality promotion is measured against.

use std::env;
use std::sync::Arc;

struct Node {
    value: i64,
}

// `#[inline(never)]` keeps the optimiser from folding `one_step` into
// `main`'s loop and trivially eliding the allocation.
#[inline(never)]
fn one_step(seed: i64, acc: i64) -> i64 {
    let n = Arc::new(Node { value: seed });
    let alias = Arc::clone(&n);
    let v = alias.value;
    acc.wrapping_add(v)
}

fn main() {
    let argc = env::args().count() as i64;
    let n = 5_000_000 + argc;
    let mut total: i64 = 0;
    let mut state: i64 = 88172645463325252;
    let mut i: i64 = 0;
    while i < n {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        total = one_step(state, total);
        i += 1;
    }
    println!("{}", total);
}
