//! `axle build --emit=…` artefact checks: each arm writes its artefact
//! to a temp file and asserts the file's shape (textual IR carries
//! `define @main`, bitcode starts with the LLVM magic, the HIR dump
//! opens with the pretty-printer skeleton, a full-init ctor emits no
//! redundant `llvm.memset`).

use std::{env, fs};

use axle_cli::pipeline::{compile_emit_with_opts, EmitKind, PipelineOptions};

const TRIVIAL_SOURCE: &str = r#"
fn main() : i32 {
    return 0;
}
"#;

#[test]
fn emit_llvm_writes_textual_ir() {
    let dir = env::temp_dir().join("axle_emit_llvm");
    let _ = fs::create_dir_all(&dir);
    let out = dir.join("trivial.ll");
    let out_str = out.to_string_lossy().to_string();
    compile_emit_with_opts(
        TRIVIAL_SOURCE,
        "trivial.axle",
        &out_str,
        EmitKind::Llvm,
        PipelineOptions::default(),
    )
    .expect("--emit=llvm must succeed for a trivial program");
    let body = fs::read_to_string(&out).expect("emitted .ll must be readable");
    assert!(
        body.contains("define"),
        "textual IR must contain `define`; got:\n{}",
        body
    );
    assert!(body.contains("@main"), "textual IR must reference @main");
    let _ = fs::remove_file(&out);
}

#[test]
fn emit_bitcode_writes_bitcode_magic() {
    let dir = env::temp_dir().join("axle_emit_bc");
    let _ = fs::create_dir_all(&dir);
    let out = dir.join("trivial.bc");
    let out_str = out.to_string_lossy().to_string();
    compile_emit_with_opts(
        TRIVIAL_SOURCE,
        "trivial.axle",
        &out_str,
        EmitKind::Bitcode,
        PipelineOptions::default(),
    )
    .expect("--emit=bitcode must succeed for a trivial program");
    let bytes = fs::read(&out).expect("emitted .bc must be readable");
    assert!(bytes.len() > 4, "bitcode must be more than 4 bytes");
    assert_eq!(
        &bytes[..4],
        &[0x42, 0x43, 0xC0, 0xDE],
        "bitcode must start with LLVM bitcode magic"
    );
    let _ = fs::remove_file(&out);
}

/// A class whose constructor assigns every field at the top level
/// should not emit a `memset 0` before the ctor invocation. The
/// redundant zero-init was costing `sizeof(T)` writes per
/// `new T(...)` and polluting L1.
///
/// Verified at the IR layer because the optimisation runs in
/// codegen — running the binary wouldn't observe the difference.
#[test]
fn full_init_ctor_skips_memset() {
    let source = r#"
class Point {
    pub(file) x: i32,
    pub(file) y: i32,

    constructor(a: i32, b: i32) {
        self.x = a;
        self.y = b;
    }
}

fn main() {
    var p : Point = new Point(1, 2);
    Console::println(p.x);
}
"#;
    let dir = env::temp_dir().join("axle_full_init_ctor");
    let _ = fs::create_dir_all(&dir);
    let out = dir.join("point.ll");
    let out_str = out.to_string_lossy().to_string();
    compile_emit_with_opts(
        source,
        "point.axle",
        &out_str,
        EmitKind::Llvm,
        PipelineOptions::default(),
    )
    .expect("--emit=llvm must succeed");
    let body = fs::read_to_string(&out).expect("emitted .ll must be readable");
    // The Point ctor writes every field — no memset should land
    // before the call. Any `llvm.memset` in the body would be a
    // regression.
    assert!(
        !body.contains("llvm.memset"),
        "full-init ctor should not emit memset; IR was:\n{}",
        body
    );
    let _ = fs::remove_file(&out);
}

#[test]
fn emit_hir_writes_debug_dump() {
    let dir = env::temp_dir().join("axle_emit_hir");
    let _ = fs::create_dir_all(&dir);
    let out = dir.join("trivial.hir");
    let out_str = out.to_string_lossy().to_string();
    compile_emit_with_opts(
        TRIVIAL_SOURCE,
        "trivial.axle",
        &out_str,
        EmitKind::Hir,
        PipelineOptions::default(),
    )
    .expect("--emit=hir must succeed for a trivial program");
    let body = fs::read_to_string(&out).expect("emitted .hir must be readable");
    assert!(
        body.starts_with("hir_program {"),
        "HIR dump must open with the pretty-printer skeleton; got:\n{}",
        body
    );
    assert!(
        body.contains("main"),
        "HIR dump must reference the user `main` function; got:\n{}",
        body
    );
}

/// The parsed tree is released once the analysis is over, for every artefact
/// but this one: the dump must still carry the declarations the source wrote.
#[test]
fn emit_ast_writes_the_parsed_declarations() {
    let dir = env::temp_dir().join("axle_emit_ast");
    let _ = fs::create_dir_all(&dir);
    let out = dir.join("trivial.ast");
    let out_str = out.to_string_lossy().to_string();
    compile_emit_with_opts(
        TRIVIAL_SOURCE,
        "trivial.axle",
        &out_str,
        EmitKind::Ast,
        PipelineOptions::default(),
    )
    .expect("--emit=ast must succeed for a trivial program");
    let body = fs::read_to_string(&out).expect("emitted .ast must be readable");
    assert!(
        body.contains("main"),
        "the AST dump must carry the user `main` declaration; got:\n{}",
        body
    );
}

/// A plain counted loop leaves the backend's own unroll default in place, which
/// `loop_unroll` files as `TripCountUnknown` — the read-only answer the
/// journalled artefact exists to carry. The point of the test is the *refusal*:
/// a dump that printed only what a pass applied would be indistinguishable from
/// one where the pass never ran.
#[test]
fn emit_decisions_carries_a_refusal_not_only_successes() {
    let source = r#"
fn count(n : i32) : i32 {
    var i : i32 = 0;
    while i < n {
        i = i + 1;
    }
    return i;
}

fn main() : i32 {
    return count(4) - 4;
}
"#;
    let dir = env::temp_dir().join("axle_emit_decisions");
    let _ = fs::create_dir_all(&dir);
    let out = dir.join("loop.decisions");
    let out_str = out.to_string_lossy().to_string();
    compile_emit_with_opts(
        source,
        "loop.axle",
        &out_str,
        EmitKind::Decisions,
        PipelineOptions::default(),
    )
    .expect("--emit=decisions must succeed for a valid program");
    let body = fs::read_to_string(&out).expect("emitted .decisions must be readable");
    assert!(
        body.contains("declined(TripCountUnknown)"),
        "the journal must carry the loop's refusal, not only applied decisions:\n{body}"
    );
    let _ = fs::remove_file(&out);
}
