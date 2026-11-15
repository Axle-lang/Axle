//! The native-IR leaves: the table that declares them and the `rustc` step that
//! compiles each one to standalone LLVM IR.
//!
//! Entry: [`NATIVE_IR_LEAVES`] is the single list; every other step (the empty
//! placeholder files, the compile, the generated registry) iterates it.
//! Exit: each leaf's `.ll` under `$OUT_DIR` is either real, NUL-terminated IR or
//! empty — a skipped leaf costs inlining, never correctness.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs};

/// One self-contained leaf the runtime ships as standalone LLVM IR, so the
/// consumer folds it into the user module instead of crossing the opaque
/// `libaxle_runtime.a` boundary.
///
/// Each module is self-contained — its only external reference is a libc / Rust
/// allocator symbol already resolved from the staticlib — so its IR is a tiny
/// leaf, built `-C panic=abort` so no personality / landing pads leak in.
pub(super) struct NativeIrLeaf {
    /// The module to compile, relative to the crate root.
    pub(super) source: &'static str,
    /// The `.ll` it lands in, under `$OUT_DIR`.
    pub(super) output: &'static str,
    /// The name the generated registry publishes it under.
    pub(super) name: &'static str,
    /// How the consumer's module carries it.
    pub(super) folding: LeafFolding,
}

/// How a native leaf is folded into the consumer's module — the one axis on
/// which two leaves differ.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LeafFolding {
    /// `available_externally`: an inline-only body. The real definition stays
    /// in `libaxle_runtime.a`, so a call LLVM leaves un-inlined resolves there;
    /// the import emits no competing symbol.
    Inline,
    /// `linkonce_odr`: a real, discardable in-module symbol. For a leaf whose
    /// whole value is one call LLVM must hoist out of the caller's loop:
    /// `linkonce_odr` satisfies the reference in-module, so the monolithic
    /// `libaxle_runtime.a` object — which would clash with the folded
    /// `runtime.bc` — is never pulled.
    OutOfLine,
    /// `linkonce_odr`, folded only into a module that names it, and inlined
    /// once the optimiser's loop passes have run. For a vector kernel: it has no
    /// caller until the loop vectoriser makes one, and an inline-only body is
    /// discarded before that.
    LateInline,
}

/// Every native-IR leaf. This is the **single** list declaring one:
/// [`emit_native_ir_leaves`] compiles each row, and
/// [`generate_native_ir_registry`] publishes the matching
/// `RUNTIME_NATIVE_IR` / `RUNTIME_LINKONCE_IR` / `RUNTIME_VECTOR_KERNEL_IR`
/// array `src/embedded.rs`
/// `include!`s — so adding a leaf is one row here, with no second list to keep
/// in sync and no per-leaf `include_bytes!` to hand-write.
///
/// `strength_reduce` is the lone out-of-line row: `#[inline(never)]` keeps its
/// bounded loop out of the caller's hot loop, so it has to be a real call
/// rather than an inline-only body.
pub(super) const NATIVE_IR_LEAVES: &[NativeIrLeaf] = &[
    NativeIrLeaf {
        source: "src/mem/shared/shared_obj.rs",
        output: "runtime_native_alloc.ll",
        name: "runtime-native-alloc",
        folding: LeafFolding::Inline,
    },
    NativeIrLeaf {
        source: "src/ffi/marshal/string_free.rs",
        output: "runtime_native_string.ll",
        name: "runtime-native-string",
        folding: LeafFolding::Inline,
    },
    NativeIrLeaf {
        source: "src/ffi/marshal/string_len.rs",
        output: "runtime_native_string_len.ll",
        name: "runtime-native-string-len",
        folding: LeafFolding::Inline,
    },
    NativeIrLeaf {
        source: "src/ffi/marshal/byte_at.rs",
        output: "runtime_native_string_byte_at.ll",
        name: "runtime-native-string-byte-at",
        folding: LeafFolding::Inline,
    },
    NativeIrLeaf {
        source: "src/simd_dispatch/vmath.rs",
        output: "runtime_native_vmath.ll",
        name: "runtime-native-vmath",
        folding: LeafFolding::LateInline,
    },
    NativeIrLeaf {
        source: "src/strength_reduce.rs",
        output: "runtime_native_sdiv_magic.ll",
        name: "runtime-native-sdiv-magic",
        folding: LeafFolding::OutOfLine,
    },
];

/// The leaves carried the given way, in table order.
pub(super) fn leaves(folding: LeafFolding) -> impl Iterator<Item = &'static NativeIrLeaf> {
    NATIVE_IR_LEAVES
        .iter()
        .filter(move |leaf| leaf.folding == folding)
}

/// Fixed `rustc` flags for the native-IR build: emit textual LLVM IR for a
/// `lib` crate, optimised, `panic=abort` (no landing pads leak in) and
/// assertions off (a clean release-shaped leaf). The `--target` / `-o` pairs
/// carry runtime values and are appended at the call site.
const NATIVE_IR_RUSTC_FLAGS: &[&str] = &[
    "--emit=llvm-ir",
    "--crate-type=lib",
    "--edition=2021",
    "-O",
    "-C",
    "panic=abort",
    "-C",
    "debug-assertions=no",
];

/// `rustc`'s target flag, named rather than spelled at the call site so the
/// triple the leaf is built for reads as what it is. A leaf whose IR came from
/// another target's layout is not foldable into this module.
const RUSTC_TARGET_FLAG: &str = "--target";

/// `rustc`'s output-path flag, paired with the one above.
const RUSTC_OUTPUT_FLAG: &str = "-o";

/// Compile each self-contained native hot leaf in [`NATIVE_IR_LEAVES`] to
/// textual LLVM IR for the **host** target, so `axle_codegen` can fold it in —
/// as `available_externally` for the inline rows, out-of-line for the rest —
/// and inline the free-path fast paths (`axle_shared_free`,
/// `axle_string_free`).
///
/// Best-effort: the empty output written by [`run_pipeline`] is left in place
/// if `rustc` is unavailable or a compile fails, so the build still succeeds —
/// the compiler then keeps that leaf's calls out-of-line (a perf difference,
/// never a correctness one).
pub(super) fn emit_native_ir_leaves() {
    let (Ok(manifest_dir), Ok(out_dir), Ok(target)) = (
        env::var("CARGO_MANIFEST_DIR"),
        env::var("OUT_DIR"),
        env::var("TARGET"),
    ) else {
        return;
    };
    let rustc = env::var("RUSTC").unwrap_or_else(|_| "rustc".to_string());
    for leaf in NATIVE_IR_LEAVES {
        let src = PathBuf::from(&manifest_dir).join(leaf.source);
        let out = PathBuf::from(&out_dir).join(leaf.output);
        emit_one_native_ir(&rustc, &target, &src, &out);
        if leaf.folding == LeafFolding::OutOfLine {
            purify_pure_leaf_ir(&out);
        }
    }
}

/// Rewrite a pure leaf's `.ll` in place so its function attributes advertise
/// the purity LLVM's LICM / GVN need: replace `rustc`'s conservative
/// `memory(inaccessiblemem: …)` summary with `memory(none) speculatable
/// willreturn`. A no-op (leaving the file untouched) when the file is empty
/// (leaf compile skipped). The NUL terminator [`emit_one_native_ir`] appended
/// is preserved.
///
/// Load-bearing and rustc-version-sensitive: if this replacement silently
/// stopped matching (a future `rustc` phrasing the effect differently), the
/// folded leaf definition would keep its impure summary, LLVM would refuse to
/// hoist the loop-invariant `axle_sdiv_magic` call, and **every** affected
/// division would silently become a per-iteration out-of-line call to the
/// magic recurrence — far slower than the `idiv` it replaced, and invisible to
/// the `-O2`-emits-the-call IR guard (the call is present either way).
///
/// So this matches the `memory(inaccessiblemem:` *prefix* (any access kind)
/// rather than one exact string, and `cargo:warning`s loudly if a non-empty
/// leaf yields nothing to purify — the signal to re-check the leaf's real
/// effects.
fn purify_pure_leaf_ir(path: &Path) {
    let Ok(text) = fs::read_to_string(path) else {
        return;
    };

    // `rustc` stamps a conservative `memory(inaccessiblemem: <access>)` on
    // every function in this leaf; all are pure arithmetic, so rewrite each
    // up to its `)` and leave any `memory(none)` group untouched.
    const IMPURE: &str = "memory(inaccessiblemem:";
    let mut out = String::with_capacity(text.len() + 64);
    let mut rest = text.as_str();
    let mut replaced = 0usize;
    while let Some((before, after)) = rest.split_once(IMPURE) {
        out.push_str(before);

        // No closing paren (malformed) — keep the remainder verbatim and stop.
        let Some((_, after_group)) = after.split_once(')') else {
            out.push_str(IMPURE);
            out.push_str(after);
            rest = "";
            break;
        };
        out.push_str("memory(none) speculatable willreturn");
        rest = after_group;
        replaced += 1;
    }
    out.push_str(rest);
    if !text.trim().is_empty() && replaced == 0 {
        println!(
            "cargo:warning=purify_pure_leaf_ir found no `{IMPURE}` in {} — \
             the loop-invariant-divisor magic call will NOT hoist (silent pessimisation). \
             A rustc bump likely changed the effect summary; re-check the leaf's purity.",
            path.display()
        );
    }

    // A write that silently failed would leave the leaf impure — the same
    // silent pessimisation the warning above exists to catch, so it says so too
    // rather than being dropped.
    if let Err(e) = fs::write(path, out) {
        println!(
            "cargo:warning=purify_pure_leaf_ir could not rewrite {} ({}) — \
             the loop-invariant-divisor magic call will NOT hoist (silent pessimisation).",
            path.display(),
            e
        );
    }
}

/// Compile one leaf `src` to textual IR at `out`, then NUL-terminate it.
///
/// Textual LLVM IR (not bitcode): rustc's bitcode encoding — even at the same
/// LLVM version — is rejected by the `parseIR` path inkwell links, whereas
/// textual IR round-trips through `Context::create_module_from_ir` (which
/// asserts a NUL-terminated buffer; rustc's `.ll` ends in a newline, so the
/// terminator is appended once here).
fn emit_one_native_ir(rustc: &str, target: &str, src: &Path, out: &Path) {
    let status = Command::new(rustc)
        .args(NATIVE_IR_RUSTC_FLAGS)
        .arg(RUSTC_TARGET_FLAG)
        .arg(target)
        .arg(RUSTC_OUTPUT_FLAG)
        .arg(out)
        .arg(src)
        .status();

    match status {
        Ok(s) if s.success() => {
            if let Ok(mut ir) = fs::read(out) {
                if ir.last() != Some(&0) {
                    ir.push(0);
                    // The consumer parses this buffer with
                    // `create_module_from_ir`, which asserts the terminator, so a
                    // failed write here surfaces there as a parse failure — say
                    // where it really happened.
                    if let Err(e) = fs::write(out, ir) {
                        println!(
                            "cargo:warning=could not NUL-terminate {} ({}) — its folded body \
                             will fail to parse",
                            out.display(),
                            e
                        );
                    }
                }
            }
        }
        Ok(s) => println!(
            "cargo:warning=native-IR build of {} exited {} — that leaf's \
             inlining is disabled (correctness unaffected)",
            src.display(),
            s
        ),
        Err(e) => println!(
            "cargo:warning=could not run rustc for {} ({}) — that leaf's \
             inlining is disabled (correctness unaffected)",
            src.display(),
            e
        ),
    }
}
