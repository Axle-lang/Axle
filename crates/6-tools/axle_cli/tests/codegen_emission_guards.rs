//! IR-text and asm guards for shapes the emitter must produce or must not:
//! a tail call to a throwing callee, an in-place child construction's cache
//! invalidation, the return `align` attribute, the or-pattern's per-branch
//! blocks, and the rotated-instruction choice.
//!
//! Every assertion reads the module codegen emitted (`LlvmRaw`) unless the
//! claim is about the assembler, so no LLVM pass can hide a shape the emitter
//! got wrong.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use std::{env, fs};

use axle_cli::pipeline::{compile_emit_with_opts, EmitKind, PipelineOptions};
use axle_codegen::OptLevel;

/// Joined to the clock in a scratch name: two tests of one process can read the
/// same nanosecond, and would then write and read each other's file.
static SCRATCH_SEQUENCE: AtomicU64 = AtomicU64::new(0);

const INLINED_WRITE: &str =
    "tests/samples/compile_pass/types/inlined_field_write_invalidates_parent_cache.axle";
const RETURN_ALIGN: &str =
    "tests/samples/compile_pass/types/return_pointer_states_pointee_alignment.axle";
const OR_PATTERN: &str = "tests/samples/compile_pass/control_flow/match_or_struct.axle";

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .expect("the crate sits three deep under the workspace root")
        .to_path_buf()
}

/// A per-run scratch path, unique so these compile concurrently.
fn scratch_path(tag: &str, ext: &str) -> PathBuf {
    let dir = env::temp_dir().join("axle_codegen_emission_guards");
    let _ = fs::create_dir_all(&dir);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let sequence = SCRATCH_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let nonce = format!("{nanos}_{sequence}");
    dir.join(format!("{tag}_{nonce}.{ext}"))
}

fn extension(kind: EmitKind) -> &'static str {
    match kind {
        EmitKind::Asm => "s",
        _ => "ll",
    }
}

/// Compile `source` at `opt` and return the emitted artefact as text.
fn emit(source: &str, path: &str, emit: EmitKind, opt: OptLevel) -> String {
    let out = scratch_path("probe", extension(emit));
    compile_emit_with_opts(
        source,
        path,
        &out.to_string_lossy(),
        emit,
        PipelineOptions {
            opt_level: opt,
            ..Default::default()
        },
    )
    .unwrap_or_else(|_| panic!("compiling {path} to {emit:?}"));
    let text = fs::read_to_string(&out).expect("the emitted artefact is readable");
    let _ = fs::remove_file(&out);
    text
}

fn emit_sample(rel: &str, kind: EmitKind, opt: OptLevel) -> String {
    let path = workspace_root().join(rel);
    let source = fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("sample {} is readable: {e}", path.display()));
    emit(&source, &path.to_string_lossy(), kind, opt)
}

/// The emitted definition of `name`, from its `define` line to the closing
/// brace, so an assertion cannot pass on another function's instruction.
fn function_body(ir: &str, name: &str) -> String {
    let opening = format!("@{name}(");
    let mut body = String::new();
    let mut inside = false;
    for line in ir.lines() {
        if line.starts_with("define") && line.contains(&opening) {
            inside = true;
        }
        if inside {
            body.push_str(line);
            body.push('\n');
        }
        if inside && line == "}" {
            break;
        }
    }
    assert!(!body.is_empty(), "no definition of `@{name}` in:\n{ir}");
    body
}

/// A callee that may throw leaves an armed exception nothing polls on the tail
/// path, and a `tail call` promises the caller's frame is gone before the poll
/// reads it. The site must therefore be a plain call.
#[test]
fn test_throwing_tail_position_call_is_not_marked_tail() {
    const SOURCE: &str = r#"
extern "C" fn fetch(x : i32) : i32 ! IOException;

fn tail(x : i32) : i32 ! IOException {
    return fetch(x);
}

fn main() : i32 {
    try {
        return tail(1);
    } catch e : IOException {
        return 1;
    }
}
"#;
    let ir = emit(
        SOURCE,
        "throwing_tail_probe.axle",
        EmitKind::LlvmRaw,
        OptLevel::O0,
    );
    let body = function_body(&ir, "tail");
    assert!(
        body.contains("call i32 @fetch"),
        "the sample must actually call the may-throw callee:\n{body}"
    );
    assert!(
        !body.contains("tail call"),
        "a may-throw callee must not be tail-marked:\n{body}"
    );
    assert!(
        body.contains("@axle_has_exception"),
        "the site must still poll the exception slot:\n{body}"
    );
}

/// An in-place construction into an inlined child writes the parent's storage
/// with no `store` the after-store door sees. Both field reads must reach the
/// emitted module: a forwarded second read is the stale-answer miscompile.
#[test]
fn test_inlined_child_write_invalidates_the_parent_cache() {
    let ir = emit_sample(INLINED_WRITE, EmitKind::LlvmRaw, OptLevel::O0);
    let body = function_body(&ir, "main");
    let lines: Vec<&str> = body.lines().collect();
    let write = lines
        .iter()
        .rposition(|line| {
            line.contains("store ptr %new.array") && line.contains("ptr %heap.ptr.load")
        })
        .unwrap_or_else(|| panic!("the in-place child write is not in main:\n{body}"));
    assert!(
        lines[write + 1..]
            .iter()
            .any(|line| line.contains("= load ptr, ptr")),
        "the read after `p.a = new Wrap()` must be a fresh load, not a \
         forwarded pre-write value:\n{body}"
    );
}

/// A non-null pointer return states the pointee's ABI alignment, so an
/// `align 8` lands on the returned pointer beside `nonnull` and
/// `dereferenceable`.
#[test]
fn test_return_pointer_states_the_pointee_alignment() {
    let ir = emit_sample(RETURN_ALIGN, EmitKind::LlvmRaw, OptLevel::O0);
    let definition = ir
        .lines()
        .find(|line| line.starts_with("define") && line.contains("@make("))
        .unwrap_or_else(|| panic!("no definition of `@make` in:\n{ir}"));
    assert!(
        definition.contains("align 8"),
        "the returned class asks for 8-byte alignment: {definition}"
    );
    assert!(
        definition.contains("dereferenceable("),
        "the size claim is the sibling of the alignment claim: {definition}"
    );
}

/// An or-pattern tests one branch per block: the hit and miss paths join behind
/// a φ, so no branch's sub-pattern runs after an earlier branch matched.
#[test]
fn test_or_pattern_tests_each_branch_in_its_own_block() {
    let ir = emit_sample(OR_PATTERN, EmitKind::LlvmRaw, OptLevel::O0);
    for label in ["match.or.hit", "match.or.miss", "match.or.result"] {
        assert!(
            ir.contains(label),
            "the or-pattern must emit `{label}` instead of folding every branch \
             in one block:\n{ir}"
        );
    }
}

/// A field read off a struct stored inline in an array element addresses the
/// element where it sits, through a field chain too, as sema stamped it: the
/// field GEP hangs off the element GEP and nothing is spilled to a temporary.
#[test]
fn test_field_read_of_an_inline_struct_element_is_addressed_in_place() {
    const SOURCE: &str = r#"
struct Inner {
    a : i32;
    b : i32;
}

struct Outer {
    inner : Inner;
    k     : i32;
}

fn pick(cells : Outer[4], i : i32) : i32 {
    return cells[i].inner.b + cells[i].k;
}

fn main() : i32 {
    let cells : Outer[4] = [
        Outer { inner: Inner { a: 1, b: 2 }, k: 3 },
        Outer { inner: Inner { a: 4, b: 5 }, k: 6 },
        Outer { inner: Inner { a: 7, b: 8 }, k: 9 },
        Outer { inner: Inner { a: 10, b: 11 }, k: 12 },
    ];
    return pick(cells, 2) - 13;
}
"#;
    let ir = emit(
        SOURCE,
        "inline_element_field_probe.axle",
        EmitKind::LlvmRaw,
        OptLevel::O0,
    );
    let body = function_body(&ir, "pick");
    assert!(
        body.contains("getelementptr inbounds nuw %T.Inner, ptr %idx,"),
        "the nested field must be addressed off the element GEP:\n{body}"
    );
    assert!(
        !body.contains("recv.tmp"),
        "no element may be spilled to read one member:\n{body}"
    );
}

/// A call whose callee stores only scalars moves no buffer, so the buffer
/// pointer loaded before it still addresses the array after it: the block
/// loads the slot once. Without the stamp the call drops the cached pointer
/// and the second read reloads it. At `-O2`, because the write summary the
/// stamp rests on is an optimisation row the floor leaves out.
#[test]
fn test_call_that_moves_no_buffer_keeps_the_cached_buffer_pointer() {
    const SOURCE: &str = r#"
class Counter {
    pub n : i32;
}

fn bump(mut c : Counter, by : i32) : i32 {
    let mut k = 0;
    while (k < by) {
        c.n = c.n + 1;
        k = k + 1;
    }
    return c.n;
}

fn total(mut c : Counter, n : i32) : i32 {
    let arr = new i32[n];
    let mut s = 0;
    for (i of 0..arr.length) {
        s = s + arr[i];
        s = s + bump(c, i);
        s = s + arr[i];
    }
    return s;
}

fn main() : i32 {
    let c = new Counter();
    return total(c, 4) - total(c, 4);
}
"#;
    let ir = emit(
        SOURCE,
        "call_keeps_buffer_pointer_probe.axle",
        EmitKind::LlvmRaw,
        OptLevel::O2,
    );
    let body = function_body(&ir, "total");
    let loop_body: String = body
        .split("\nfor.body:")
        .nth(1)
        .and_then(|rest| rest.split("\n\n").next())
        .expect("the loop has a body block")
        .to_string();
    assert!(
        loop_body.contains("call fastcc i32 @bump("),
        "the loop body must hold the call:\n{body}"
    );
    assert_eq!(
        loop_body.matches("= load ptr, ptr %arr").count(),
        1,
        "the buffer pointer must be loaded once across the call:\n{body}"
    );
}

/// `x86-64-v2`'s tuning model turns a rotation into a two-register `shld`;
/// on hardware of that level it is one `rol`. The correction is a feature bit,
/// so the assembler is where it is observable.
#[cfg(target_arch = "x86_64")]
#[test]
fn test_baseline_rotation_lowers_to_rol_not_shld() {
    const SOURCE: &str = r#"
fn main() : i32 {
    let mut acc : u64 = (argc() as u64) + 6;
    let n : i64 = ((argc() as i64) % 8) + 1;
    for (i of 0..n) {
        acc = (acc << 7) | (acc >> 57);
    }
    return ((acc ^ (acc >> 32)) as i32);
}
"#;
    let asm = emit(SOURCE, "rotation_probe.axle", EmitKind::Asm, OptLevel::O2);
    // Instruction mnemonics are the first token of a line; a substring test
    // would also read a symbol or a section name.
    let mnemonics = || {
        asm.lines()
            .filter_map(|line| line.split_whitespace().next())
    };
    assert!(
        mnemonics().any(|m| m == "rolq" || m == "rol"),
        "the loop must keep a rotation for this guard to ask anything:\n{asm}"
    );
    assert!(
        !mnemonics().any(|m| m.starts_with("shld") || m.starts_with("shrd")),
        "a rotation on the x86-64-v2 baseline must not become a two-register \
         shift:\n{asm}"
    );
}

/// A transcendental of an `f32` is computed in single precision: the loop
/// calls `sinf`, and neither widens its operand to `f64` nor calls the double
/// routine. Bound to the `f64` method, each sine paid two conversions and the
/// slower of the two routines, to discard half the bits it computed.
#[cfg(target_arch = "x86_64")]
#[test]
fn test_f32_sine_calls_the_single_precision_routine() {
    const SOURCE: &str = r#"
fn main() : i32 {
    let mut a : f32[] = new f32[4096];
    let mut b : f32[] = new f32[4096];
    for (i of 0..4096) { a[i] = (i as f32) * (0.37 as f32); }
    for (i of 0..4096) { b[i] = a[i].sin(); }
    return (b[argc() as i64] as i32) & 127;
}
"#;
    let asm = emit(SOURCE, "f32_sine_probe.axle", EmitKind::Asm, OptLevel::O3);
    let calls = called_routines(&asm);
    assert!(
        calls.contains(&"sinf"),
        "the loop must call the single-precision routine:
{calls:?}"
    );
    assert!(
        !calls.contains(&"sin"),
        "the double-precision routine must not be called for an `f32`:
{calls:?}"
    );
    let widens = asm
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .any(|m| m.starts_with("cvtps2pd") || m.starts_with("cvtss2sd"));
    assert!(
        !widens,
        "an `f32` sine must not widen its operand:
{asm}"
    );
}

/// Every routine `asm` calls, by its bare symbol: the operand of a `call`, or
/// the symbol a `mov` loads from the GOT into the register a later `call`
/// goes through — how a vectorised loop calls one routine once per lane.
#[cfg(target_arch = "x86_64")]
fn called_routines(asm: &str) -> Vec<&str> {
    asm.lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let mnemonic = words.next()?;
            let operands: Vec<&str> = words.collect();
            if mnemonic.starts_with("call") {
                let callee = operands.last()?;
                return Some(callee.trim_end_matches("@PLT"));
            }
            let loaded = operands.first()?;
            loaded.strip_suffix("@GOTPCREL(%rip),")
        })
        .collect()
}

/// Source of a sine and cosine loop over `f32` arrays, in a function whose
/// floating-point mode is `mode`.
#[cfg(target_arch = "x86_64")]
fn wave_source(mode: &str) -> String {
    format!(
        r#"
@float({mode})
fn waves(mut b : f32[], a : f32[]) : void {{
    for (i of 0..4096) {{ b[i] = a[i].sin() + a[i].cos(); }}
}}

fn main() : i32 {{
    let mut a : f32[] = new f32[4096];
    let mut b : f32[] = new f32[4096];
    for (i of 0..4096) {{ a[i] = (i as f32) * (0.37 as f32); }}
    waves(b, a);
    return (b[argc() as i64] as i32) & 127;
}}
"#
    )
}

/// The lines of the optimised IR that call `callee`.
#[cfg(target_arch = "x86_64")]
fn calls_of<'a>(ir: &'a str, callee: &str) -> Vec<&'a str> {
    let needle = format!("@{callee}(");
    ir.lines()
        .filter(|line| line.contains(" call ") && line.contains(&needle))
        .collect()
}

/// A sine in a `@float(fast)` loop is computed four lanes at a time, in the
/// loop itself: the vectoriser calls the runtime's kernel instead of the scalar
/// routine once per lane, and the kernel is then inlined. A kernel call left in
/// the IR is the inlining step missing; no vector multiply is the kernel never
/// offered.
#[cfg(target_arch = "x86_64")]
#[test]
fn test_fast_f32_sine_loop_holds_the_vector_kernel_inline() {
    let ir = emit(
        &wave_source("fast"),
        "fast_sine_kernel_probe.axle",
        EmitKind::Llvm,
        OptLevel::O3,
    );
    for kernel in ["__axle_simd_sin_f32x4", "__axle_simd_cos_f32x4"] {
        assert!(
            calls_of(&ir, kernel).is_empty(),
            "the kernel must be inlined into the loop, not called:\n{ir}"
        );
        assert!(
            !ir.contains(&format!("define <4 x float> @{kernel}")),
            "an inlined kernel must leave no body behind:\n{ir}"
        );
    }
    assert!(
        ir.contains("llvm.x86.sse2.cvttps2dq"),
        "the loop must hold the kernel's octant fold on four lanes:\n{ir}"
    );
}

/// The control: without `@float(fast)` the kernels are not offered, since they
/// round differently from the scalar routine. The loop is still widened, into
/// the intrinsic that code generation undoes into the scalar routine per lane.
#[cfg(target_arch = "x86_64")]
#[test]
fn test_default_mode_f32_sine_loop_keeps_the_scalar_routine() {
    let ir = emit(
        &wave_source("contract"),
        "contract_sine_kernel_probe.axle",
        EmitKind::Llvm,
        OptLevel::O3,
    );
    assert!(
        !ir.contains("llvm.x86.sse2.cvttps2dq") && !ir.contains("__axle_simd_"),
        "no kernel may reach a function that did not relax its floating point:\n{ir}"
    );
    assert!(
        ir.contains("@llvm.sin.v4f32(") || !calls_of(&ir, "sinf").is_empty(),
        "the scalar routine computes the sine, widened or not:
{ir}"
    );
}
