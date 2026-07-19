// Bit-twiddling stress test — equivalent to bits_intensive.axle /
// bits_intensive.cpp.
//
// Rust's `u64` bit methods (`count_ones` / `leading_zeros` /
// `trailing_zeros` / `swap_bytes` / `rotate_left` / `reverse_bits`)
// lower to a single instruction on x86-64 (popcnt / lzcnt / tzcnt /
// bswap / rol). Axle's `std::core::bits` counterparts route through
// the matching compiler intrinsic too (see
// `crates/5-stdlib/axle_stdlib/axle/core/bits.axle`), so this bench measures
// three languages hitting the same native instructions, not a
// portable-fallback gap.

fn main() {
    const N: i32 = 5_000_000;
    // Knuth's MMIX LCG constants.
    let mul: u64 = 6364136223846793005;
    let add: u64 = 1442695040888963407;
    let mut state: u64 = 12345;
    let mut acc: i64 = 0;
    for _ in 0..N {
        state = state.wrapping_mul(mul).wrapping_add(add);
        let x: u64 = state;
        // popcount / clz / ctz contribute scalar i32 counts.
        acc = acc.wrapping_add(x.count_ones() as i64);
        acc = acc.wrapping_add(x.leading_zeros() as i64);
        acc = acc.wrapping_add(x.trailing_zeros() as i64);
        // Bit-reordering ops feed back into the i64 acc as XOR mixes.
        acc ^= x.swap_bytes() as i64;
        acc ^= x.rotate_left(17) as i64;
        acc ^= x.reverse_bits() as i64;
    }
    println!("{}", acc);
}
