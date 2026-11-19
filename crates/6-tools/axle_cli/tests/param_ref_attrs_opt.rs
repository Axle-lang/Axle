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
//!
//! One tripwire reads the emitted IR instead of running a binary:
//! `readonly` on a `memcpy` **destination** meets the intrinsic's own
//! `writeonly` declaration as `memory(none)`, so LLVM is entitled to delete
//! the copy — but whether it does on any given day is a pass-pipeline
//! accident, which makes the behavioural form of that test green on broken
//! code. The attribute's presence is the fact worth asserting.

use std::path::Path;
use std::process::{self, Command};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{self, SystemTime};
use std::{env, fs};

use axle_cli::pipeline::{
    compile_emit_with_opts, compile_to_binary_with_opts, EmitKind, PipelineOptions,
};
use axle_codegen::OptLevel;

use scratch::ScratchExe;

#[path = "integration/scratch.rs"]
mod scratch;

/// Joined to the clock in a scratch name: two tests of one process can read the
/// same nanosecond, and would then write and read each other's file.
static SCRATCH_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Compile `source` at `opt` to a fresh executable, owned by a
/// [`ScratchExe`] so the artefact leaves the temp dir when the caller
/// drops it — including on the panic a failed assertion raises.
fn compile_at(tag: &str, source: &str, opt: OptLevel) -> ScratchExe {
    let out_dir = env::temp_dir().join("axle_param_ref_opt");
    let _ = fs::create_dir_all(&out_dir);
    let nanos = SystemTime::now()
        .duration_since(time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let sequence = SCRATCH_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let nonce = format!("{nanos}_{sequence}");
    let stem = format!("{}_{}_{}", tag, process::id(), nonce);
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
    Command::new(exe)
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
    pub(file) n : i32,
    constructor() { self.n = 0; }
    pub fn bump(mut self) { self.n = self.n + 1; }
    pub fn get(self) : i32 { return self.n; }
}
fn main() : i32 {
    let mut c : Counter = new Counter();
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
fn fill(mut a : i32[]) { a[0] = 42; }
fn main() : i32 {
    let mut a : i32[] = [1, 2, 3];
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
    pub(file) n : i32,
    constructor(v : i32) { self.n = v; }
}
fn incr(mut p : Box) { p.n = p.n + 1; }
fn main() : i32 {
    let mut b : Box = new Box(10);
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
    pub(file) x : i32,
    pub(file) y : i32,
    constructor(x : i32, y : i32) { self.x = x; self.y = y; }
}
fn init(mut p : Pt) { p.x = 7; p.y = 9; }
fn main() : i32 {
    let mut p : Pt = new Pt(0, 0);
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
    pub(file) x : i32,
    pub(file) y : i32,
    constructor(x : i32, y : i32) { self.x = x; self.y = y; }
}
fn sumxy(p : Pt) : i32 { return p.x + p.y; }
fn main() : i32 {
    let mut p : Pt = new Pt(3, 4);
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

/// Compile `source` to textual IR and return it. `emit` picks the stage:
/// [`EmitKind::LlvmRaw`] is what codegen produced, [`EmitKind::Llvm`] is
/// what the pass pipeline left.
fn compile_ir(tag: &str, source: &str, opt: OptLevel, emit: EmitKind) -> String {
    let out_dir = env::temp_dir().join("axle_param_ref_opt");
    let _ = fs::create_dir_all(&out_dir);
    let nanos = SystemTime::now()
        .duration_since(time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let sequence = SCRATCH_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let nonce = format!("{nanos}_{sequence}");
    let out = out_dir.join(format!("{}_{}_{}.ll", tag, process::id(), nonce));
    let opts = PipelineOptions {
        opt_level: opt,
        ..Default::default()
    };
    compile_emit_with_opts(
        source,
        "param_ref_ir.axle",
        &out.to_string_lossy(),
        emit,
        opts,
    )
    .unwrap_or_else(|_| panic!("compile_emit_with_opts failed for {tag}"));
    let ir = fs::read_to_string(&out).expect("emitted IR is readable");
    let _ = fs::remove_file(&out);
    ir
}

/// Every `memcpy`-family call whose destination operand carries `readonly`,
/// as `file:line`-free text — one entry per offending call site.
fn memcpy_readonly_destinations(ir: &str) -> Vec<&str> {
    ir.lines()
        .map(str::trim)
        .filter(|l| l.contains("call") && l.contains("@llvm.mem"))
        .filter(|l| {
            // The destination is the first operand: everything between the
            // opening paren and the first comma.
            l.split_once('(')
                .and_then(|(_, rest)| rest.split(',').next())
                .is_some_and(|dst| dst.contains("readonly"))
        })
        .collect()
}

/// `readonly` on the destination of a `memcpy` is `memory(none)` against the
/// intrinsic's own `writeonly` declaration — a standing permission for LLVM to
/// delete the copy. It reached that operand because a parameter whose
/// *interior* address was handed to a writing callee kept `readonly`
/// (`core::bytes::putStr`), and the inliner propagated the lie inward.
///
/// Asserted on both stages: `LlvmRaw` is where the stdlib's own pre-inlined
/// bitcode carries it, `Llvm` is where this program's inlining would.
#[test]
fn test_memcpy_destination_never_readonly() {
    // A `StringBuilder` append is the shortest route to a stdlib `memcpy`
    // through an interior address.
    let src = "\
use std::text::StringBuilder;
fn main() : i32 {
    let mut b : StringBuilder = new StringBuilder();
    b.append(\"abc\");
    b.append(\"de\");
    if (b.toString().length != 5) { return 3; }
    return 0;
}
";
    for emit in [EmitKind::LlvmRaw, EmitKind::Llvm] {
        let ir = compile_ir("memcpy_ro", src, OptLevel::O0, emit);
        assert!(
            ir.contains("@llvm.memcpy"),
            "the fixture must actually emit a memcpy, or it guards nothing"
        );
        let bad = memcpy_readonly_destinations(&ir);
        assert!(
            bad.is_empty(),
            "a memcpy destination carries `readonly` ({emit:?}): {bad:#?}"
        );
    }
}

/// The behavioural half: a helper hands the *interior* address of its buffer
/// parameter to a callee that stores through it, and the caller reads the byte
/// back. A wrong `readonly` on that parameter lets `-O2` drop the store.
#[test]
fn test_write_through_interior_address_survives_o2_o3() {
    let src = "\
use std::text::bufferPtr;
fn poke(d : ptr<i8>) : void { unsafe { d[0] = 42 as i8; } }
pub fn put(buffer : ptr<i8>, off : i64) : void { unsafe { poke((&buffer[off]) as ptr<i8>); } }
fn main() : i32 {
    let mut a : i8[] = [0 as i8, 0 as i8, 0 as i8, 0 as i8];
    unsafe { put(bufferPtr(a), 2); }
    if (a[2] != 42 as i8) { return 9; }
    return 0;
}
";
    for opt in [OptLevel::O2, OptLevel::O3] {
        let exe = compile_at("interior_addr", src, opt);
        assert_eq!(
            run_exit(exe.path()),
            Some(0),
            "a write through an interior address must be observed at {opt:?}"
        );
    }
}

/// A helper with a `mut` struct parameter writes it, by field and as a whole
/// value, and the caller reads the result back through every other access. The
/// parameter is the caller's own storage, so `-O2` / `-O3` must keep both
/// stores: a callee read as writing a copy, or a pointer stamped `readonly` or
/// `writeonly`, would let the optimiser drop them and the exit code would show
/// the stale value.
#[test]
fn test_write_through_mut_struct_param_survives_o2_o3() {
    let src = "\
struct P { x : i32; y : i32; }
@inline(never)
fn bump(mut p : P) : void { p.x = p.x + 1; }
@inline(never)
fn reset(mut p : P) : void { p = P { x : 20, y : 30 }; }
fn main() : i32 {
    let mut a = P { x : 1, y : 2 };
    bump(a);
    bump(a);
    if (a.x != 3 || a.y != 2) { return 3; }
    reset(a);
    if (a.x != 20 || a.y != 30) { return 4; }
    return 0;
}
";
    for opt in [OptLevel::O2, OptLevel::O3] {
        let exe = compile_at("mut_struct_param", src, opt);
        assert_eq!(
            run_exit(exe.path()),
            Some(0),
            "a write through a `mut` struct parameter must reach the caller at {opt:?}"
        );
    }
}

/// The signature of a `mut` struct parameter is the caller's address, and no
/// pointee claim is made about it: `readonly` or `writeonly` there is the
/// permission to delete the store the parameter exists for.
#[test]
fn test_mut_struct_param_is_a_pointer_with_no_pointee_claim() {
    let src = "\
struct P { x : i32; }
@inline(never)
fn bump(mut p : P) : void { p.x = p.x + 1; }
fn main() : i32 {
    let mut a = P { x : 1 };
    bump(a);
    return a.x;
}
";
    for (opt, emit) in [
        (OptLevel::O0, EmitKind::LlvmRaw),
        (OptLevel::O2, EmitKind::Llvm),
    ] {
        let ir = compile_ir("mut_struct_sig", src, opt, emit);
        let define = ir
            .lines()
            .find(|l| l.starts_with("define") && l.contains("@bump("))
            .unwrap_or_else(|| panic!("`bump` stays out of line at {opt:?}:\n{ir}"));
        assert!(
            define.contains("(ptr"),
            "the parameter is a pointer, not the aggregate, at {opt:?}: {define}"
        );
        assert!(
            !define.contains("readonly") && !define.contains("writeonly"),
            "a `mut` parameter carries no pointee claim at {opt:?}: {define}"
        );
    }
}
