// Mirror of shared_rc_micro.axle — per-call alloc + alias + drop, but
// through `Rc<T>` instead of `Arc<T>`.
//
// `Arc<T>` is always atomic, which would make this bench measure
// "atomic vs. non-atomic" rather than language speed. `Rc<T>` is Rust's
// own non-atomic shared pointer — plain increment/decrement, no
// `Ordering` — the same non-atomic shape Axle's thread_locality proof
// gives `Shared<Node>` here.

use std::env;
use std::rc::Rc;

struct Node {
    value: i64,
}

// `#[inline(never)]` keeps the optimiser from folding `one_step` into
// `main`'s loop and trivially eliding the allocation.
#[inline(never)]
fn one_step(seed: i64, acc: i64) -> i64 {
    let n = Rc::new(Node { value: seed });
    let alias = Rc::clone(&n);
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
