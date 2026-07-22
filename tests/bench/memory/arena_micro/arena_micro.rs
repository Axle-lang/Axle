// Mirror of arena_micro.axle — a real per-iteration allocation.
//
// Each iteration boxes a `Node` and publishes it to `prev`, read back the
// next iteration through `prev.value`. The cross-iteration alias means the
// object's address is observed a step later, so the compiler cannot elide
// the `Box::new` — genuine allocation, the baseline the Axle sibling's
// arena bump-allocator is measured against. Reassigning `prev` drops the
// previous `Box` (freed per iteration), so live memory stays O(1) — the
// arena sibling instead bumps without a per-object free and reclaims the
// whole run at scope exit.

use std::env;

struct Node {
    value: i64,
}

// `#[inline(never)]` keeps the optimiser from folding `run` into `main`
// and reasoning the allocations away.
#[inline(never)]
fn run(n: i64) -> i64 {
    let mut prev = Box::new(Node { value: 0 });
    let mut acc: i64 = 0;
    let mut state: i64 = 88172645463325252;
    let mut i: i64 = 1;
    while i <= n {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let cur = Box::new(Node { value: state });
        acc = acc.wrapping_add(prev.value);
        prev = cur;
        i += 1;
    }
    acc
}

fn main() {
    let argc = env::args().count() as i64;
    println!("{}", run(5_000_000 + argc));
}
