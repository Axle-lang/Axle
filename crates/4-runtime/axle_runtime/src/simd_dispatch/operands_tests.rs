//! Operands that stress a fused multiply-add, shared by the tests of every
//! kernel that computes one: the kernels are held to each other and to the
//! platform's `mul_add` on the same values.

/// How many operands each list holds: the hand-picked extremes first, then
/// generated values up to this count.
const OPERAND_COUNT: usize = 256;

/// The next value of a xorshift64 stream: a fixed sequence, so a failure
/// reproduces.
fn next(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

/// `f64` operands that stress a fused multiply-add: every exponent, signs,
/// zeros, subnormals, the extremes, products that land on a rounding tie.
pub(in crate::simd_dispatch) fn f64_operands() -> Vec<f64> {
    let e = 2f64.powi(-27);
    let mut out = vec![
        0.0,
        -0.0,
        1.0,
        -1.0,
        1.0 + e,
        1.0 - e,
        f64::MIN_POSITIVE,
        f64::MIN_POSITIVE / 3.0,
        5e-324,
        -5e-324,
        f64::MAX,
        -f64::MAX,
        f64::EPSILON,
        0.1,
        3.0,
    ];
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    while out.len() < OPERAND_COUNT {
        let value = f64::from_bits(next(&mut state));
        if value.is_finite() {
            out.push(value);
        }
    }
    out
}

/// The `f32` counterpart of [`f64_operands`].
pub(in crate::simd_dispatch) fn f32_operands() -> Vec<f32> {
    let e = 2f32.powi(-13);
    let mut out = vec![
        0.0,
        -0.0,
        1.0,
        -1.0,
        1.0 + e,
        1.0 - e,
        f32::MIN_POSITIVE,
        f32::MIN_POSITIVE / 3.0,
        1e-45,
        f32::MAX,
        -f32::MAX,
        f32::EPSILON,
        0.1,
        3.0,
    ];
    let mut state = 0xD1B5_4A32_D192_ED03u64;
    while out.len() < OPERAND_COUNT {
        let value = f32::from_bits(next(&mut state) as u32);
        if value.is_finite() {
            out.push(value);
        }
    }
    out
}
