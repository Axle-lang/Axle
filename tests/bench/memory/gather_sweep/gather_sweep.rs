// Mirror of gather_sweep.axle / gather_sweep.cpp — see the .axle file for the
// workload, the five sizes and why `acc` is printed rather than folded in.
//
// The five timing lines *are* the measurement, so they differ across the three
// languages by construction; only the final `sink` line is cross-checkable.

use std::time::Instant;

// Element counts, 8 bytes each: 64 B, 16 KiB, 256 KiB, 4 MiB, 64 MiB.
const SIZE_L1: i64 = 8;
const SIZE_L2: i64 = 2048;
const SIZE_L3: i64 = 32768;
const SIZE_BIG: i64 = 524288;
const SIZE_RAM: i64 = 8388608;

// Held fixed across every size, so picoseconds/element compare directly.
const ITERS: i64 = 20000000;

fn measure(len: i64, seed: i64) -> i64 {
    // `with_capacity` + pushes is `malloc` + fill: one allocation and one write
    // per element, with no zeroing pass the other two do not pay — and no
    // `unsafe` to get it.
    let mut table: Vec<i64> = Vec::with_capacity(len as usize);
    for i in 0..len {
        table.push(i * 2654435761 + 1);
    }

    // `len` is a power of two, so the index wraps with an `and` rather than a
    // division — the loop measures the memory system, not the modulo.
    let mask: i64 = len - 1;
    let mut acc: i64 = 0;
    let mut state: u64 = seed as u64;
    let start = Instant::now();
    for _ in 0..ITERS {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        acc += table[(state & mask as u64) as usize];
    }
    let elapsed = start.elapsed().as_nanos() as i64;

    drop(table);
    println!("{}", elapsed * 1000 / ITERS);
    acc
}

fn main() {
    // `argc` is opaque to the optimiser, so the seed is not a constant and the
    // sweep cannot be evaluated at compile time.
    let seed: i64 = 88172645463325252 + std::env::args().count() as i64;
    let mut sink: i64 = 0;

    // Ascending working-set order: the curve reads top to bottom.
    sink += measure(SIZE_L1, seed);
    sink += measure(SIZE_L2, seed);
    sink += measure(SIZE_L3, seed);
    sink += measure(SIZE_BIG, seed);
    sink += measure(SIZE_RAM, seed);

    println!("{}", sink);
}
