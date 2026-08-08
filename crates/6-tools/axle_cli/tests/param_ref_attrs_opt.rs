//! Miscompile tripwires for the `readonly` / `nocapture` parameter
//! attributes (sema `param_ref_attrs` → codegen).
//!
//! The default sample harness compiles at `-O0`, where a wrong
//! `readonly` is harmless: the store-eliding optimisations that a false
//! `readonly` would unlock only run at `-O2`+. These tests therefore
//! compile the two critical shapes at **both `-O2` and `-O3`** and run
//! the binary:
//!
//! - a method that mutates through its receiver, whose caller reads the
//!   mutated value back — a wrong `readonly` on the receiver would let
//!   `-O2` delete the stores and the read would see the stale value
//!   (wrong exit code);
//! - a read-only helper used correctly — exercises the attribute on a
//!   genuinely clean parameter, proving it does not corrupt a correct
//!   program.
//!
//! A green run at `-O2`/`-O3` is the end-to-end proof the analysis is
//! sound where it matters.

use axle_cli::pipeline::{compile_to_binary_with_opts, PipelineOptions};
use axle_codegen::OptLevel;
use scratch::ScratchExe;
use std::path::Path;

#[path = "integration/scratch.rs"]
mod scratch;

/// Compile `source` at `opt` to a fresh executable, owned by a
/// [`ScratchExe`] so the artefact leaves the temp dir when the caller
/// drops it — including on the panic a failed assertion raises.
fn compile_at(tag: &str, source: &str, opt: OptLevel) -> ScratchExe {
    let out_dir = std::env::temp_dir().join("axle_param_ref_opt");
    let _ = std::fs::create_dir_all(&out_dir);
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let stem = format!("{}_{}_{}", tag, std::process::id(), nonce);
    let exe_name = if cfg!(windows) {
        format!("{stem}.exe")
    } else {
        stem
    };
    let exe = ScratchExe::new(out_dir.join(exe_name));
    let opts = PipelineOptions {
        opt_level: opt,
        ..Default::default()
    };
    compile_to_binary_with_opts(
        source,
        "param_ref_opt.axle",
        &exe.path().to_string_lossy(),
        opts,
    )
    .unwrap_or_else(|_| panic!("compile_to_binary_with_opts failed for {tag}"));
    exe
}

/// Run `exe` and return its process exit code (or `None` on a signal /
/// abnormal termination — a segfault from a double-free shows here).
fn run_exit(exe: &Path) -> Option<i32> {
    std::process::Command::new(exe)
        .output()
        .expect("sample binary runs")
        .status
        .code()
}

/// A `mut self` method mutates the receiver; the caller reads the
/// mutated field back. If the receiver were wrongly stamped `readonly`,
/// `-O2` would delete the `self.n = …` stores and `get()` would return
/// the stale `0`, so `main` would exit non-zero. Both `-O2` and `-O3`
/// must observe the mutation → exit `0`.
#[test]
fn test_mutate_through_receiver_survives_o2_o3() {
    let src = "\
class Counter {
    n : i32,
    constructor() { self.n = 0; }
    fn bump(mut self) { self.n = self.n + 1; }
    fn get(self) : i32 { return self.n; }
}
fn main() : i32 {
    let c : Counter = new Counter();
    c.bump();
    c.bump();
    c.bump();
    if (c.get() != 3) { return 7; }
    return 0;
}
";
    for opt in [OptLevel::O2, OptLevel::O3] {
        let exe = compile_at("mutate_recv", src, opt);
        assert_eq!(
            run_exit(exe.path()),
            Some(0),
            "a mutation through the receiver must be observed at {opt:?} \
             — a wrong `readonly` DCE'd the store"
        );
    }
}

/// A helper writes through an array parameter (`a[0] = 42`, an
/// `Index`-lvalue write); the caller reads the mutated element back
/// (arrays are pass-by-reference). A wrong `readonly` on the array
/// parameter would let `-O2` delete the store, so the read would see the
/// original `1` and `main` would exit non-zero. Both `-O2` and `-O3`
/// must observe the write → exit `0`.
#[test]
fn test_write_through_array_param_survives_o2_o3() {
    let src = "\
fn fill(a : i32[]) { a[0] = 42; }
fn main() : i32 {
    let a : i32[] = [1, 2, 3];
    fill(a);
    if (a[0] != 42) { return 9; }
    return 0;
}
";
    for opt in [OptLevel::O2, OptLevel::O3] {
        let exe = compile_at("array_write", src, opt);
        assert_eq!(
            run_exit(exe.path()),
            Some(0),
            "a write through an array parameter must be observed at {opt:?}"
        );
    }
}

/// A helper that read-modify-writes through its parameter (`p.n = p.n +
/// 1`) both reads and writes the pointee, so it must **not** be stamped
/// `writeonly`. A wrong `writeonly` would let `-O2` treat the callee as
/// never reading `p`, dropping the caller's initial `n = 10` store as
/// dead — the second `incr` would then read undef and the final value
/// would be wrong. Both `-O2` and `-O3` must observe `10 → 12` → exit `0`.
#[test]
fn test_rmw_through_param_not_writeonly_survives_o2_o3() {
    let src = "\
class Box {
    n : i32,
    constructor(v : i32) { self.n = v; }
}
fn incr(p : Box) { p.n = p.n + 1; }
fn main() : i32 {
    let b : Box = new Box(10);
    incr(b);
    incr(b);
    if (b.n != 12) { return 8; }
    return 0;
}
";
    for opt in [OptLevel::O2, OptLevel::O3] {
        let exe = compile_at("rmw_param", src, opt);
        assert_eq!(
            run_exit(exe.path()),
            Some(0),
            "an RMW through a param must not be miscompiled as writeonly at {opt:?}"
        );
    }
}

/// A class out-param writer (`init` writes `p.x` / `p.y`, reads neither)
/// earns `writeonly`. The caller reads the written fields back; the value
/// must be observed at `-O2` / `-O3`. A wrong `writeonly` (claiming the
/// callee never touches `p`'s memory when it in fact reads it, or the
/// caller mis-forwarding around a callee it thinks is write-only) would
/// corrupt the result. Both levels must exit `0`.
#[test]
fn test_writeonly_class_out_param_survives_o2_o3() {
    let src = "\
class Pt {
    x : i32,
    y : i32,
    constructor(x : i32, y : i32) { self.x = x; self.y = y; }
}
fn init(p : Pt) { p.x = 7; p.y = 9; }
fn main() : i32 {
    let p : Pt = new Pt(0, 0);
    init(p);
    if (p.x + p.y != 16) { return 8; }
    return 0;
}
";
    for opt in [OptLevel::O2, OptLevel::O3] {
        let exe = compile_at("writeonly_out", src, opt);
        assert_eq!(
            run_exit(exe.path()),
            Some(0),
            "a writeonly class out-param must be observed by the caller at {opt:?}"
        );
    }
}

/// A read-only helper (`sumxy` only reads `p.x` / `p.y`) is used
/// correctly. Its parameter earns `readonly` + `nocapture`; the program
/// must still compute the right answer at `-O2` / `-O3` and exit `0`.
#[test]
fn test_readonly_helper_stays_correct_o2_o3() {
    let src = "\
class Pt {
    x : i32,
    y : i32,
    constructor(x : i32, y : i32) { self.x = x; self.y = y; }
}
fn sumxy(p : Pt) : i32 { return p.x + p.y; }
fn main() : i32 {
    let p : Pt = new Pt(3, 4);
    if (sumxy(p) != 7) { return 5; }
    return 0;
}
";
    for opt in [OptLevel::O2, OptLevel::O3] {
        let exe = compile_at("readonly_helper", src, opt);
        assert_eq!(
            run_exit(exe.path()),
            Some(0),
            "a read-only helper must stay correct at {opt:?}"
        );
    }
}
