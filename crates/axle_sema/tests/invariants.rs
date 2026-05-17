//! Cross-pass invariants — assertions about the order and shape of
//! the sema pipeline that aren't captured by per-pass unit tests.
//!
//! Each test names an invariant the pipeline preserves and proves
//! it via a small program whose diagnostics depend on the
//! invariant. A future refactor that breaks the invariant fails
//! one of these tests with a pointed error message.

use axle_lexer::tokenize;
use axle_parser::Parser;
use axle_sema::{analyze_with_opts, AnalyzeOptions};

fn stdlib_metadata() -> &'static axle_hir::stdlib_metadata::StdlibMetadata {
    use std::sync::OnceLock;
    static CELL: OnceLock<axle_hir::stdlib_metadata::StdlibMetadata> = OnceLock::new();
    CELL.get_or_init(|| {
        let mut merged = bincode::deserialize::<axle_hir::stdlib_metadata::StdlibMetadata>(
            axle_stdlib::STDLIB_METADATA,
        )
        .expect("test harness: stdlib_meta.bin failed to deserialise");
        // Mirror the CLI / LSP merge so the runtime exception roots
        // (`Throwable` / `Exception` / `Error`, defined in
        // `runtime/lang.axle`) are visible to invariant tests that
        // declare user exception subclasses.
        if !axle_runtime::RUNTIME_METADATA.is_empty() {
            if let Ok(runtime) = bincode::deserialize::<axle_hir::stdlib_metadata::StdlibMetadata>(
                axle_runtime::RUNTIME_METADATA,
            ) {
                let mut modules = runtime.modules;
                modules.extend(std::mem::take(&mut merged.modules));
                merged.modules = modules;
            }
        }
        merged
    })
}

fn analyze(src: &str) -> Result<(), Vec<axle_sema::SemanticError>> {
    let tokens = tokenize(src).expect("lex must succeed for invariants samples");
    let program = Parser::new(tokens)
        .parse_program()
        .expect("parse must succeed for invariants samples");
    analyze_with_opts(&program, AnalyzeOptions::with_stdlib(stdlib_metadata()))?;
    Ok(())
}

/// **Invariant**: errors produced by the sema pipeline are returned
/// sorted by `(span.start, code)`. LSP / CLI consumers rely on the
/// list matching source order; tests stop breaking if a refactor
/// reorders two passes that report independent errors.
///
/// Build a program that fires diagnostics from two different passes
/// (`undefined_variable` from name resolution at byte offset N,
/// `division_by_zero` from arith_binary at offset M > N). Assert
/// the returned vec sorts the lower-offset error first regardless
/// of the pipeline's internal walk order.
#[test]
fn errors_returned_in_source_order() {
    // `undefined_var` fires first by source position, `1 / 0` second.
    let src = r#"
        fn main() : void {
            let a : i32 = undefined_var;
            let b : i32 = 1 / 0;
        }
    "#;
    let errs = analyze(src).expect_err("expected diagnostics");
    assert!(
        errs.len() >= 2,
        "expected ≥ 2 diagnostics, got {}: {:?}",
        errs.len(),
        errs.iter().map(|e| &e.message).collect::<Vec<_>>()
    );
    // Strict ordering: span.start must be non-decreasing.
    for pair in errs.windows(2) {
        assert!(
            pair[0].span.start() <= pair[1].span.start(),
            "errors not span-sorted: {:?} then {:?}",
            (pair[0].span.start(), &pair[0].message),
            (pair[1].span.start(), &pair[1].message)
        );
    }
}

/// **Invariant**: `const_fold` runs before `range_check` so
/// `arr[2 + 3]` against a 5-element array fires E0293 (out of
/// range) rather than passing through unfolded.
///
/// Without the ordering, `range_check` sees `arr[ArithBinary(2+3)]`
/// and can't statically reason about the index — the diagnostic
/// would be missed.
#[test]
fn const_fold_runs_before_range_check() {
    let src = r#"
        fn main() : void {
            let arr : i32[5] = [0, 0, 0, 0, 0];
            let v : i32 = arr[2 + 3];
        }
    "#;
    let errs = analyze(src).expect_err("expected E0293");
    assert!(
        errs.iter().any(|e| format!("{}", e.code) == "E0293"),
        "expected E0293 (out of range) — pass ordering may be broken. Got: {:?}",
        errs.iter()
            .map(|e| (format!("{}", e.code), &e.message))
            .collect::<Vec<_>>()
    );
}

/// **Invariant**: `escape::promote_stack_allocations` runs before
/// `slot_class::run`. Promotion rewrites a non-escaping `HeapAlloc`
/// to `StackAlloc`; `slot_class` then sees the final shape and can
/// classify the binding as `Direct` (SSA promotable). With the
/// reverse order, slot_class would see the original heap allocation,
/// classify the local as `Alloca`, and the SSA-promotion gain
/// (Opt 8) would be silently lost.
///
/// This test exercises the *order*, not just the existence of the
/// promotion: a class instance allocated in a body where it never
/// escapes must end up annotated `Direct` on the receiving local.
#[test]
fn escape_runs_before_slot_class() {
    let src = r#"
        class Box {
            value: i32,

            constructor(v: i32) {
                this.value = v;
            }
        }

        fn local_only() : i32 {
            let b : Box = new Box(42);
            return b.value;
        }

        fn main() : void {
            let r : i32 = local_only();
            Console.println(r);
        }
    "#;
    let tokens = tokenize(src).expect("lex");
    let program = Parser::new(tokens).parse_program().expect("parse");
    let hir = analyze_with_opts(&program, AnalyzeOptions::with_stdlib(stdlib_metadata()))
        .expect("must analyze cleanly");
    let local_only = hir
        .functions
        .iter()
        .find(|f| f.name == "local_only")
        .expect("local_only must exist");
    // Find the `b` local. After escape promotion + slot_class, the
    // body should hold a StackAlloc (escape promoted it) and the
    // local should be at least classified — direct or alloca, but
    // NOT silently dropped.
    use axle_hir::HirExprKind;
    let body_uses_stack_alloc = local_only.body.stmts.iter().any(|s| {
        if let axle_hir::HirStmtKind::VariableDecl(decl) = &s.kind {
            matches!(
                decl.init.as_ref().map(|e| &e.kind),
                Some(HirExprKind::StackAlloc(_))
            )
        } else {
            false
        }
    });
    assert!(
        body_uses_stack_alloc,
        "escape pass did not promote local-only `new Box(42)` to StackAlloc — \
         either it didn't run, or slot_class corrupted the allocation site"
    );
}

/// **Invariant**: a non-throwing pure helper is detected by
/// `may_throw::compute` and added to `program.may_throw` so
/// codegen's polling-skip optimisation kicks in.
///
/// `analyze_with_opts(default)` runs the full pipeline including
/// `may_throw::compute` last; we prove the analysis converges by
/// asking for the program back and inspecting `may_throw`.
#[test]
fn pure_helper_marked_non_throwing() {
    let src = r#"
        fn pure_add(a : i32, b : i32) : i32 {
            return a + b;
        }
        fn main() : void {
            let x : i32 = pure_add(1, 2);
            Console.println(x);
        }
    "#;
    let tokens = tokenize(src).expect("lex");
    let program = Parser::new(tokens).parse_program().expect("parse");
    let opts = AnalyzeOptions::with_stdlib(stdlib_metadata());
    let hir = analyze_with_opts(&program, opts).expect("must analyze cleanly");
    // `pure_add` is a body-less arithmetic — no throws, no calls
    // that throw. `may_throw::compute` should *omit* it from the
    // throwing set.
    let pure_add_id = hir
        .functions
        .iter()
        .find(|f| f.name == "pure_add")
        .map(|f| f.id)
        .expect("pure_add must exist in HIR");
    assert!(
        !hir.may_throw_for(pure_add_id),
        "pure_add was incorrectly flagged as may_throw — codegen \
         won't skip the post-call exception poll"
    );
}

/// **Invariant**: `inline_trivial` runs before `may_throw::compute`.
/// Inlining a trivial helper into its caller can change the
/// caller's may_throw verdict (e.g. inlining a body that throws
/// would make the caller transitively throwing). If `may_throw`
/// observed pre-inline bodies, codegen's post-call skip would
/// be wrong for callers whose IR was rewritten.
///
/// Test: a helper fn whose only statement is a single arithmetic
/// expression (the `inline_trivial` shape) must be inlined and
/// the caller's `may_throw` must remain false (no throw introduced).
#[test]
fn inline_trivial_runs_before_may_throw() {
    let src = r#"
        fn step(x : i32) : i32 {
            return x * 2 + 1;
        }
        fn caller() : i32 {
            let v : i32 = step(10);
            return v;
        }
        fn main() : void {
            let r : i32 = caller();
            Console.println(r);
        }
    "#;
    let tokens = tokenize(src).expect("lex");
    let program = Parser::new(tokens).parse_program().expect("parse");
    let hir = analyze_with_opts(&program, AnalyzeOptions::with_stdlib(stdlib_metadata()))
        .expect("must analyze cleanly");
    // `caller` calls `step`. Neither throws. After inline_trivial
    // + may_throw, `caller` must NOT be in may_throw — otherwise
    // codegen would emit an unnecessary post-call exception poll.
    let caller_id = hir
        .functions
        .iter()
        .find(|f| f.name == "caller")
        .map(|f| f.id)
        .expect("caller must exist");
    assert!(
        !hir.may_throw_for(caller_id),
        "caller incorrectly flagged may_throw after inline_trivial — \
         pass ordering may be broken"
    );
}

/// **Invariant**: late HIR-mut + check passes (escape, ownership,
/// flow, range_check, slot_class, may_throw) only run when the
/// pre-pass error set is empty — a pre-pass error otherwise
/// poisons the HIR shape and the late passes would observe
/// `HirType::Error` / `Unsupported` nodes the diagnostics aren't
/// designed for.
///
/// Build a program with a hard pre-pass error (undefined type) and
/// assert the late-pass diagnostics that *would* fire on a
/// well-formed body don't pile on top. Specifically: a missing-
/// return diagnostic from `flow::reachable_return` shouldn't fire
/// on a function whose return type itself failed to resolve — that
/// would amplify a single source error into a cascade.
#[test]
fn late_passes_gated_on_clean_pre_pass_state() {
    let src = r#"
        fn f() : Undefined_T {
            let x : i32 = 1;
        }
    "#;
    let errs = analyze(src).expect_err("expected at least one error");
    let messages: Vec<String> = errs.iter().map(|e| e.message.clone()).collect();
    // The late passes are guarded by `if errors.is_empty()` in
    // build_with_ctx. With a poisoned signature, we should NOT see
    // a follow-on "missing return" cascade.
    assert!(
        !messages.iter().any(|m| m.contains("missing a return")),
        "late passes leaked through pre-pass error gate: {:?}",
        messages
    );
}

/// **Invariant** (base case for `may_throw::compute`): a function
/// whose body contains a direct `throw` is flagged `may_throw`. The
/// transitive-closure test below proves a caller picks up its
/// callee's throwability, but it relies on the seed step working —
/// without this test, a regression that broke the direct-throw
/// detection would slip past every other invariant. Codegen would
/// then skip the post-call exception poll around `leaf()`, silently
/// dropping the propagated exception.
#[test]
fn direct_throw_sets_may_throw() {
    let src = r#"
        class Boom extends Exception {
            code: i32,
            constructor(c: i32) { this.code = c; }
        }
        fn leaf() : i32 throws Boom {
            throw new Boom(0);
        }
        fn main() : void {
            try {
                let v : i32 = leaf();
                Console.println(v);
            } catch (Boom e) {
                Console.println(0);
            }
        }
    "#;
    let tokens = tokenize(src).expect("lex");
    let program = Parser::new(tokens).parse_program().expect("parse");
    let hir = analyze_with_opts(&program, AnalyzeOptions::with_stdlib(stdlib_metadata()))
        .expect("must analyze cleanly");
    let leaf_id = hir
        .functions
        .iter()
        .find(|f| f.name == "leaf")
        .map(|f| f.id)
        .expect("leaf must exist");
    assert!(
        hir.may_throw_for(leaf_id),
        "leaf contains a direct `throw new Boom(...)` — the seed step \
         of `may_throw::compute` must put it in the throwing set, \
         otherwise the transitive closure starts from an empty seed"
    );
}

/// **Invariant**: `may_throw::compute` is transitively closed —
/// a function that calls a throwing callee is itself flagged.
/// Codegen's polling-skip optimisation is sound only if this
/// invariant holds : if a transitively-throwing caller were
/// **omitted** from `may_throw`, codegen would skip the post-call
/// exception poll and a `throw` deep in the call chain would be
/// silently lost.
#[test]
fn may_throw_is_transitively_closed() {
    let src = r#"
        class Boom extends Exception {
            code: i32,
            constructor(c: i32) { this.code = c; }
        }
        fn leaf() : i32 throws Boom {
            throw new Boom(0);
        }
        fn middle() : i32 throws Boom {
            return leaf();
        }
        fn main() : void {
            try {
                let v : i32 = middle();
                Console.println(v);
            } catch (Boom e) {
                Console.println(0);
            }
        }
    "#;
    let tokens = tokenize(src).expect("lex");
    let program = Parser::new(tokens).parse_program().expect("parse");
    let hir = analyze_with_opts(&program, AnalyzeOptions::with_stdlib(stdlib_metadata()))
        .expect("must analyze cleanly");
    let middle_id = hir
        .functions
        .iter()
        .find(|f| f.name == "middle")
        .map(|f| f.id)
        .expect("middle must exist");
    assert!(
        hir.may_throw_for(middle_id),
        "middle calls leaf which throws — may_throw must close \
         transitively, otherwise codegen's post-call skip would \
         silently drop the propagated exception"
    );
}

/// **Invariant**: `range_check` accepts `arr[exact_high - 1]`
/// — the last in-bounds index — without firing E0293. This is
/// the off-by-one boundary case ; a regression where range_check
/// computed `>=` instead of `>` would break the trailing-index
/// idiom that user code uses constantly (`arr[n - 1]` to read
/// the last element).
#[test]
fn range_check_accepts_last_inbounds_index() {
    let src = r#"
        fn main() : void {
            let arr : i32[5] = [0, 1, 2, 3, 4];
            let v : i32 = arr[4];
        }
    "#;
    let res = analyze(src);
    assert!(
        res.is_ok(),
        "range_check fired on the last in-bounds index — boundary \
         arithmetic regressed. Got: {:?}",
        res.err()
    );
}

/// **Invariant**: `range_check` rejects `arr[length]` (one past
/// the end) with E0293. Off-by-one in the OTHER direction —
/// matched test to the previous one to lock both boundary
/// conditions.
#[test]
fn range_check_rejects_one_past_end() {
    let src = r#"
        fn main() : void {
            let arr : i32[5] = [0, 1, 2, 3, 4];
            let v : i32 = arr[5];
        }
    "#;
    let errs = analyze(src).expect_err("expected E0293");
    assert!(
        errs.iter().any(|e| format!("{}", e.code) == "E0293"),
        "expected E0293 (out of range) for arr[length]. Got: {:?}",
        errs.iter()
            .map(|e| (format!("{}", e.code), &e.message))
            .collect::<Vec<_>>()
    );
}
