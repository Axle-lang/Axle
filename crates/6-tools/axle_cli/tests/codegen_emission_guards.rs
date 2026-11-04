//! IR-text and asm guards for shapes the emitter must produce or must not:
//! a tail call to a throwing callee, an in-place child construction's cache
//! invalidation, the return `align` attribute, the or-pattern's per-branch
//! blocks, and the rotated-instruction choice.
//!
//! Every assertion reads the module codegen emitted (`LlvmRaw`) unless the
//! claim is about the assembler, so no LLVM pass can hide a shape the emitter
//! got wrong.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use std::{env, fs};

use axle_cli::pipeline::{compile_emit_with_opts, EmitKind, PipelineOptions};
use axle_codegen::OptLevel;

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
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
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
            line.contains("store ptr %malloc.arr") && line.contains("ptr %heap.ptr.load")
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
