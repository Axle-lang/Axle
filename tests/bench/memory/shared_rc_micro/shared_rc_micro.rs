// Mirror of shared_rc_micro.axle — a genuine per-iteration retain/release
// the optimiser cannot elide, through `Rc<T>` instead of `Arc<T>`.
//
// `Arc<T>` is always atomic, which would make this bench measure
// "atomic vs. non-atomic" rather than language speed. `Rc<T>` is Rust's
// own non-atomic shared pointer — plain increment/decrement, no
// `Ordering` — the same non-atomic shape Axle's thread_locality proof
// gives `Shared<Node>` here.
//
// Each iteration allocates a fresh `Rc<Node>`, clones it (a retain), reads
// both the clone and the outer `prev` the previous iteration published,
// then hands the new node to `prev` (dropping — releasing — the previous
// node). The cross-iteration `prev` keeps the node's address observed a
// step later, so the allocation is real and non-elidable — the same shape
// the Axle and C++ siblings measure.

use std::env;
use std::rc::Rc;

struct Node {
    value: i64,
}

#[inline(never)]
fn run(n: i64) -> i64 {
    let mut prev = Rc::new(Node { value: 0 });
    let mut acc: i64 = 0;
    let mut state: i64 = 88172645463325252;
    let mut i: i64 = 1;
    while i <= n {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let cur = Rc::new(Node { value: state });
        let alias = Rc::clone(&cur);
        acc = acc.wrapping_add(prev.value).wrapping_add(alias.value);
        prev = cur;
        i += 1;
    }
    acc
}

fn main() {
    let argc = env::args().count() as i64;
    let n = 5_000_000 + argc;
    println!("{}", run(n));
}
