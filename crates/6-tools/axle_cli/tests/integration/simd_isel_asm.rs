//! Assembly guard: the integer lane operations select the instructions an
//! integer image kernel is written in.
//!
//! The operations are lowered as target-free patterns — `mulHigh` as "extend,
//! multiply, keep the high half", `dotPairs` as "extend, multiply, add the even
//! lanes to the odd ones", `saturate` as "clamp, then truncate" — and the claim
//! that makes them worth having is that x86 selects one instruction for each:
//! `pmulhw`, `pmaddwd`, a saturating pack. That claim lives in LLVM's
//! instruction selection, which a change to the pattern (or to what the
//! optimiser does to it first) can quietly lose, so it is read here in the
//! assembly, per CPU level.
//!
//! The same file doubles as the guard that `--emit=asm` honours
//! `--target-cpu`, read in both directions so no host can pass it with the
//! target ignored: a CPU above the host must reach its instructions (the
//! `znver5` test, red on a host without AVX-512), and one below it must not
//! borrow the host's — no `zmm` in an AVX2 build, no `ymm` in a baseline
//! `x86-64` one, red on any host with AVX2.

use axle_codegen::OptLevel;

use super::support::{emit_asm_for_cpu, workspace_root};

const SAMPLE: &str = "tests/samples/compile_pass/simd/integer_kernel_isel.axle";

fn asm_for(cpu: &str) -> String {
    emit_asm_for_cpu(&workspace_root().join(SAMPLE), OptLevel::O3, cpu)
        .unwrap_or_else(|e| panic!("-O3 asm of the isel sample for {cpu}: {e}"))
}

/// `true` when `asm` holds `mnemonic` as an instruction, not as a prefix of a
/// longer one (`vpmulhw` inside `vpmulhwrs`).
fn selects(asm: &str, mnemonic: &str) -> bool {
    asm.lines()
        .filter_map(|line| line.split_whitespace().next())
        .any(|first| first == mnemonic)
}

fn assert_selects(asm: &str, cpu: &str, wanted: &[(&str, &str)]) {
    for (mnemonic, what) in wanted {
        assert!(
            selects(asm, mnemonic),
            "{cpu}: {what} no longer selects `{mnemonic}`"
        );
    }
}

#[cfg(target_arch = "x86_64")]
#[test]
fn test_simd_isel_avx512_selects_the_integer_kernel_instructions() {
    let asm = asm_for("znver5");
    assert_selects(
        &asm,
        "znver5",
        &[
            ("vpmaddwd", "`dotPairs`"),
            ("vpmulhw", "signed `mulHigh`"),
            ("vpmulhuw", "unsigned `mulHigh`"),
            ("vpmovsdw", "`i16x8.saturate` of `i32x8`"),
            ("vpmovzxbw", "`i16x32.convert` of `u8x32`"),
            ("vplzcntd", "`leadingZeros` on `i32x16`"),
            ("vpcompressw", "`storeCompressed` on `i16x32`"),
        ],
    );
    assert!(
        selects(&asm, "vpermt2w") || selects(&asm, "vpermi2w"),
        "znver5: the two-source `i16x32` shuffle no longer selects a two-table permute"
    );
}

#[cfg(target_arch = "x86_64")]
#[test]
fn test_simd_isel_avx2_selects_the_integer_kernel_instructions_and_no_avx512() {
    let asm = asm_for("x86-64-v3");
    assert_selects(
        &asm,
        "x86-64-v3",
        &[
            ("vpmaddwd", "`dotPairs`"),
            ("vpmulhw", "signed `mulHigh`"),
            ("vpmulhuw", "unsigned `mulHigh`"),
            ("vpackssdw", "`i16x8.saturate` of `i32x8`"),
            ("vpmovzxbw", "`i16x32.convert` of `u8x32`"),
        ],
    );
    for avx512 in [
        "vpcompressw",
        "vplzcntd",
        "vpmovsdw",
        "vpermt2w",
        "vpermi2w",
    ] {
        assert!(
            !selects(&asm, avx512),
            "x86-64-v3: `{avx512}` is AVX-512 — the build did not honour `--target-cpu`"
        );
    }
    assert!(
        !asm.contains("%zmm"),
        "x86-64-v3: a `zmm` register — the build did not honour `--target-cpu`"
    );
}

#[cfg(target_arch = "x86_64")]
#[test]
fn test_simd_isel_baseline_x86_64_uses_no_avx_register() {
    let asm = asm_for("x86-64");
    for wide in ["%ymm", "%zmm"] {
        assert!(
            !asm.contains(wide),
            "x86-64: a `{wide}` register — the build did not honour `--target-cpu`"
        );
    }
}
