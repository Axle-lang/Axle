// Mirror of arena_micro.axle — per-call nested-ctor allocation.
//
// `one_step` allocates a Pair holding two boxed Wraps. Rust frees
// each Box at the end of the call via the global allocator's Drop.

use std::env;

struct Wrap {
    value: i64,
}

impl Wrap {
    fn new(v: i64) -> Self {
        Wrap { value: v }
    }
}

struct Pair {
    a: Box<Wrap>,
    b: Box<Wrap>,
}

// `#[inline(never)]` keeps the optimiser from folding `one_step`
// into `main`'s loop and trivially eliding both `Box::new` calls.
#[inline(never)]
fn one_step(seed: i64, acc: i64) -> i64 {
    let r1 = seed
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    let r2 = r1
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    let p = Pair {
        a: Box::new(Wrap::new(r1)),
        b: Box::new(Wrap::new(r2)),
    };
    acc.wrapping_add(p.a.value).wrapping_add(p.b.value)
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
