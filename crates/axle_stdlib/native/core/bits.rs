//! `std/bits` — integer bit-twiddling.
//!
//! Direct calls to `i32` / `i64` intrinsics so the optimizer can
//! fold them into single instructions where the host CPU has them.

use axle_stdlib_macros::axle_native;

#[axle_native]
fn __axle_stdlib_bits_popcount32(x: i32) -> i32 {
    x.count_ones() as i32
}

#[axle_native]
fn __axle_stdlib_bits_popcount64(x: i64) -> i32 {
    x.count_ones() as i32
}

#[axle_native]
fn __axle_stdlib_bits_leadingZeros32(x: i32) -> i32 {
    x.leading_zeros() as i32
}

#[axle_native]
fn __axle_stdlib_bits_leadingZeros64(x: i64) -> i32 {
    x.leading_zeros() as i32
}

#[axle_native]
fn __axle_stdlib_bits_trailingZeros32(x: i32) -> i32 {
    x.trailing_zeros() as i32
}

#[axle_native]
fn __axle_stdlib_bits_trailingZeros64(x: i64) -> i32 {
    x.trailing_zeros() as i32
}

#[axle_native]
fn __axle_stdlib_bits_byteSwap32(x: i32) -> i32 {
    x.swap_bytes()
}

#[axle_native]
fn __axle_stdlib_bits_byteSwap64(x: i64) -> i64 {
    x.swap_bytes()
}

#[axle_native]
fn __axle_stdlib_bits_rotateLeft32(x: i32, n: i32) -> i32 {
    x.rotate_left((n as u32) & 31)
}

#[axle_native]
fn __axle_stdlib_bits_rotateLeft64(x: i64, n: i32) -> i64 {
    x.rotate_left((n as u32) & 63)
}

#[axle_native]
fn __axle_stdlib_bits_rotateRight32(x: i32, n: i32) -> i32 {
    x.rotate_right((n as u32) & 31)
}

#[axle_native]
fn __axle_stdlib_bits_rotateRight64(x: i64, n: i32) -> i64 {
    x.rotate_right((n as u32) & 63)
}

#[axle_native]
fn __axle_stdlib_bits_bitReverse32(x: i32) -> i32 {
    x.reverse_bits()
}

#[axle_native]
fn __axle_stdlib_bits_bitReverse64(x: i64) -> i64 {
    x.reverse_bits()
}

#[axle_native]
fn __axle_stdlib_bits_isPowerOfTwo32(x: i32) -> bool {
    x > 0 && (x & (x - 1)) == 0
}

#[axle_native]
fn __axle_stdlib_bits_isPowerOfTwo64(x: i64) -> bool {
    x > 0 && (x & (x - 1)) == 0
}

#[axle_native]
fn __axle_stdlib_bits_nextPowerOfTwo32(x: i32) -> i32 {
    // Match Rust's `next_power_of_two` semantics: 0 → 1.
    if x <= 1 {
        return 1;
    }
    let bits = (x as u32 - 1).leading_zeros();
    if bits == 0 {
        return i32::MAX; // saturate; user passed something near i32::MAX
    }
    1i32 << (32 - bits)
}

#[axle_native]
fn __axle_stdlib_bits_nextPowerOfTwo64(x: i64) -> i64 {
    if x <= 1 {
        return 1;
    }
    let bits = (x as u64 - 1).leading_zeros();
    if bits == 0 {
        return i64::MAX;
    }
    1i64 << (64 - bits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn popcount_basic() {
        assert_eq!(__axle_stdlib_bits_popcount32(0), 0);
        assert_eq!(__axle_stdlib_bits_popcount32(0x55), 4);
        assert_eq!(__axle_stdlib_bits_popcount32(-1), 32);
        assert_eq!(__axle_stdlib_bits_popcount64(-1), 64);
    }

    #[test]
    fn byte_swap_round_trip() {
        let x: i32 = 0x12345678;
        assert_eq!(__axle_stdlib_bits_byteSwap32(x), 0x78563412u32 as i32);
        assert_eq!(
            __axle_stdlib_bits_byteSwap32(__axle_stdlib_bits_byteSwap32(x)),
            x
        );
    }

    #[test]
    fn rotate_left_then_right_is_identity() {
        let x: i64 = 0xCAFEBABE_DEADBEEFu64 as i64;
        let r = __axle_stdlib_bits_rotateLeft64(x, 17);
        assert_eq!(__axle_stdlib_bits_rotateRight64(r, 17), x);
    }

    #[test]
    fn power_of_two_classifies_correctly() {
        assert!(__axle_stdlib_bits_isPowerOfTwo32(1));
        assert!(__axle_stdlib_bits_isPowerOfTwo32(1024));
        assert!(!__axle_stdlib_bits_isPowerOfTwo32(0));
        assert!(!__axle_stdlib_bits_isPowerOfTwo32(3));
        assert!(!__axle_stdlib_bits_isPowerOfTwo32(-2));
    }

    #[test]
    fn next_power_of_two_known_values() {
        assert_eq!(__axle_stdlib_bits_nextPowerOfTwo32(0), 1);
        assert_eq!(__axle_stdlib_bits_nextPowerOfTwo32(1), 1);
        assert_eq!(__axle_stdlib_bits_nextPowerOfTwo32(5), 8);
        assert_eq!(__axle_stdlib_bits_nextPowerOfTwo32(1024), 1024);
        assert_eq!(__axle_stdlib_bits_nextPowerOfTwo32(1025), 2048);
    }
}
