//! A call placed after long guarded loops is as hot as the call placed before
//! them: the abort edge of a runtime guard must not drain the flow the code
//! after the loop is weighed by.
//!
//! LLVM sizes a call site against its caller's entry. A guard whose abort edge
//! is only a thousand times rarer than the loop's own back-edge makes a loop
//! of that many iterations leave through the abort more often than not, so
//! every call after it falls under the cold-call-site threshold and a small
//! `inlinehint` callee stays out of line, in a way that depends on how many
//! loops precede the call. The tripwire reads the optimised IR: a callee small
//! enough to inline anywhere must be inlined at every one of its call sites.

use std::{env, fs, process};

use axle_cli::pipeline::{compile_emit_with_opts, EmitKind, PipelineOptions};
use axle_codegen::OptLevel;

// Shared for its scratch-name nonce; this suite writes IR, never a binary, so
// the executable guard beside it goes unused.
#[allow(dead_code)]
#[path = "integration/scratch.rs"]
mod scratch;

/// The callee is a straight run of float arithmetic past the size sema inlines
/// by itself, and it is called three times, so no call is the last use of an
/// internal function, which LLVM inlines whatever the call site weighs. Each
/// call follows a sweep whose index guard is kept: `n` is not the array's
/// length as far as the callee's caller can tell.
const SOURCE: &str = "
fn blend(a : f32, b : f32) : f32 {
    let c : f32 = a * b + a;
    let d : f32 = c * c - b;
    let e : f32 = d * a + c;
    let f : f32 = e * e - d;
    let g : f32 = f * c + e;
    let h : f32 = g * g - f;
    let i : f32 = h * e + g;
    let j : f32 = i * i - h;
    let k : f32 = j * g + i;
    let l : f32 = k * k - j;
    let m : f32 = l * i + k;
    let n : f32 = m * m - l;
    let o : f32 = n * k + m;
    let p : f32 = o * o - n;
    let q : f32 = p * m + o;
    let r : f32 = q * q - p;
    let s : f32 = r * o + q;
    let t : f32 = s * s - r;
    return t * q + s;
}

fn drive(data : f32[], n : i32) : f32 {
    var total : f32 = 0.0;
    for (round of 0..16) {
        for (i of 0..n) {
            let at : i32 = (i * 31 + 7) % n;
            total += data[at];
        }
    }
    total += blend(data[1], data[2]);
    for (round of 0..16) {
        for (i of 0..n) {
            let at : i32 = (i * 17 + 3) % n;
            total += data[at];
        }
    }
    total += blend(data[3], data[4]);
    for (round of 0..16) {
        for (i of 0..n) {
            let at : i32 = (i * 13 + 5) % n;
            total += data[at];
        }
    }
    total += blend(data[5], data[6]);
    return total;
}

fn main() : i32 {
    let data : f32[] = new f32[1000];
    let first : f32 = drive(data, 1000);
    if (first == 7.0) { return 1; }
    return 0;
}
";

/// The pass pipeline's text for `SOURCE` at `opt`.
fn optimised_ir(opt: OptLevel) -> String {
    let out_dir = env::temp_dir().join("axle_guarded_loop_call_site");
    let _ = fs::create_dir_all(&out_dir);
    let out = out_dir.join(format!("{}_{}.ll", process::id(), scratch::unique_nonce()));
    let opts = PipelineOptions {
        opt_level: opt,
        ..Default::default()
    };
    compile_emit_with_opts(
        SOURCE,
        "guarded_loop_call_site.axle",
        &out.to_string_lossy(),
        EmitKind::Llvm,
        opts,
    )
    .unwrap_or_else(|_| panic!("compile_emit_with_opts failed at {opt:?}"));
    let ir = fs::read_to_string(&out).expect("emitted IR is readable");
    let _ = fs::remove_file(&out);
    ir
}

/// The call instructions that still target `blend`.
fn calls_to_blend(ir: &str) -> Vec<&str> {
    ir.lines()
        .map(str::trim)
        .filter(|line| line.contains("call") && line.contains("@blend"))
        .collect()
}

#[test]
fn test_guarded_loops_leave_every_call_site_inlined_at_o2_and_o3() {
    for opt in [OptLevel::O2, OptLevel::O3] {
        let ir = optimised_ir(opt);
        let left = calls_to_blend(&ir);
        assert!(
            left.is_empty(),
            "a call after guarded loops stayed out of line at {opt:?}: {left:?}"
        );
    }
}
