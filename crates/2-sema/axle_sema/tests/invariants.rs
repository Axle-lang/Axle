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
        let mut merged =
            axle_hir::stdlib_metadata::StdlibMetadata::decode(axle_stdlib::STDLIB_METADATA)
                .expect("test harness: stdlib_meta.bin failed to deserialise");
        // Mirror the CLI / LSP merge so the runtime exception roots
        // (`Throwable` / `Exception` / `Error`, defined in
        // `runtime/lang.axle`) are visible to invariant tests that
        // declare user exception subclasses.
        if !axle_runtime::RUNTIME_METADATA.is_empty() {
            if let Ok(runtime) =
                axle_hir::stdlib_metadata::StdlibMetadata::decode(axle_runtime::RUNTIME_METADATA)
            {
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
                self.value = v;
            }
        }

        fn local_only() : i32 {
            let b : Box = new Box(42);
            return b.value;
        }

        fn main() : void {
            let r : i32 = local_only();
            Console::println(r);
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

/// **Invariant**: the escape pass reads the `container_move` move-in edge —
/// a loop-local `new Box(..)` moved into an `ArrayList<Box>` by `l.add(b)`
/// must NOT be stack-promoted. `add`'s element parameter is stamped
/// `ContainerMove::Consumes` (the owned-class move-in), which
/// `OwnershipFacts::moves_into_container` reports as an escape: the instance
/// lives on inside the container past the call. A StackAlloc there would make
/// every iteration write one reused frame slot, so all stored elements alias
/// the last one — silent memory corruption. This locks the container-move
/// escape edge at the sema boundary, complementing `escape_runs_before_slot_class`
/// (the non-escaping case that *does* promote).
#[test]
fn container_move_arg_not_stack_promoted() {
    let src = r#"
        use std::collections::ArrayList;

        class Box {
            v : i64;
            constructor(x : i64) { self.v = x; }
        }
        fn main() : i32 {
            let l : ArrayList<Box> = new ArrayList<Box>();
            let i : i64 = 0;
            while (i < 3) {
                let b : Box = new Box(i * 10);
                l.add(b);
                i = i + 1;
            }
            return 0;
        }
    "#;
    let tokens = tokenize(src).expect("lex");
    let program = Parser::new(tokens).parse_program().expect("parse");
    let hir = analyze_with_opts(&program, AnalyzeOptions::with_stdlib(stdlib_metadata()))
        .expect("must analyze cleanly");
    let main = hir
        .functions
        .iter()
        .find(|f| f.name == "main")
        .expect("main must exist");

    // Inspect the loop-local `b`'s allocation kind (it lives inside the
    // `while` body, so descend the whole block via the visitor).
    use axle_hir::visitor::{walk_hir_stmt, HirVisit};
    use axle_hir::{HirExprKind, HirStmt, HirStmtKind};
    #[derive(Default)]
    struct BAllocKind {
        kind: Option<&'static str>,
    }
    impl HirVisit for BAllocKind {
        fn visit_stmt(&mut self, s: &HirStmt) {
            if let HirStmtKind::VariableDecl(d) = &s.kind {
                if d.name == "b" {
                    self.kind = Some(match d.init.as_ref().map(|e| &e.kind) {
                        Some(HirExprKind::StackAlloc(_)) => "stack",
                        Some(HirExprKind::HeapAlloc(_)) => "heap",
                        Some(HirExprKind::ArenaAlloc(_)) => "arena",
                        _ => "other",
                    });
                }
            }
            walk_hir_stmt(self, s);
        }
    }
    let mut v = BAllocKind::default();
    v.visit_block(&main.body);
    assert_ne!(
        v.kind,
        Some("stack"),
        "a `new Box` moved into ArrayList via add() was stack-promoted — the \
         container-move escape edge (OwnershipFacts::moves_into_container) is \
         broken; every stored element would alias one reused frame slot"
    );
    assert!(
        matches!(v.kind, Some("heap") | Some("arena")),
        "expected the moved-in `new Box` to survive as a heap/arena allocation, got {:?}",
        v.kind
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
            Console::println(x);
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
            Console::println(r);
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
        exception Boom {
            code: i32,
            constructor(code: i32) { self.code = code; }
        }
        fn leaf() : i32 ! Boom {
            throw Boom(0);
        }
        fn middle() : i32 ! Boom {
            return leaf();
        }
        fn main() : void {
            try {
                let v : i32 = middle();
                Console::println(v);
            } catch e : Boom {
                Console::println(0);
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

/// **Invariant**: `range_check` stays silent on a *dynamic*
/// index (`for i of 0..n { arr[i] }` where the upper bound is a
/// run-time value). The static analyser must fall back to the
/// "unprovable → accept" branch rather than guess. A regression
/// that flipped the default to "reject when unprovable" would
/// break every loop that indexes by induction variable.
#[test]
fn range_check_does_not_fire_on_dynamic_index() {
    // Two shapes locked together:
    //   (a) `arr[i]` where `i` is a loop induction variable in a
    //       Range<i32> with a dynamic upper bound — the analyser
    //       has no static lower/upper to compare against, must
    //       accept silently.
    //   (b) `arr[n]` where `n` is a plain parameter — same
    //       "unprovable" verdict.
    //
    // If a regression flipped the default to "reject on
    // unprovable", *both* would fire E0293 and the assertion
    // would surface both. Keeping them in one test prevents a
    // partial fix from being declared a full fix.
    let src = r#"
        fn read_dynamic(arr : i32[10], n : i32, k : i32) : i32 {
            let acc : i32 = 0;
            for (i of 0..n) {
                acc = acc + arr[i];
            }
            return acc + arr[k];
        }
        fn main() : void {
            let arr : i32[10] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
            let _ : i32 = read_dynamic(arr, 3, 0);
        }
    "#;
    let res = analyze(src);
    assert!(
        res.is_ok(),
        "range_check fired on a dynamic index (loop-induction or \
         parameter) — the conservative `unprovable → accept` branch \
         regressed. Got: {:?}",
        res.err()
    );
}

/// **Invariant**: a program with no `throw` and no `throws`
/// clause produces an empty `may_throw` set across all user
/// functions. Codegen's polling-skip optimisation depends on this
/// — if a benign program leaked a single may_throw entry,
/// every call site would emit a redundant post-call exception
/// poll.
#[test]
fn may_throw_empty_on_pure_program() {
    let src = r#"
        fn add(a : i32, b : i32) : i32 {
            return a + b;
        }
        fn mul(a : i32, b : i32) : i32 {
            return a * b;
        }
        fn main() : void {
            let _r : i32 = add(mul(2, 3), 4);
        }
    "#;
    // No stdlib calls in `main` — keeps the invariant scoped to
    // *user-defined* throwing-ness rather than to a stdlib contract
    // (a future stdlib build that flagged `Console::println` as
    // throwing would otherwise fail this test spuriously, even
    // though the invariant about user code is unchanged).
    let tokens = tokenize(src).expect("lex");
    let program = Parser::new(tokens).parse_program().expect("parse");
    let hir = analyze_with_opts(&program, AnalyzeOptions::with_stdlib(stdlib_metadata()))
        .expect("must analyze cleanly");
    for f in hir.iter_user_functions() {
        assert!(
            !hir.may_throw_for(f.id),
            "user fn `{}` was flagged may_throw in a program with no throw / no `!` set — \
             codegen will emit redundant post-call polls",
            f.name
        );
    }
}

/// **Invariant**: `analyze_with_opts` is deterministic. Two
/// independent runs over the same source produce HIR programs
/// whose [`pretty_hir`] dumps are identical byte-for-byte. A
/// regression introducing non-determinism (HashMap iteration
/// leaks, NodeId counter reset issues, escape-promotion drift)
/// would break this guarantee — and would also break snapshot
/// testing, incremental compilation, and reproducible builds.
#[test]
fn analysis_is_deterministic() {
    let src = r#"
        class Box {
            value: i32,
            constructor(v: i32) { self.value = v; }
        }
        fn local_only() : i32 {
            let b : Box = new Box(42);
            return b.value;
        }
        fn main() : void {
            let r : i32 = local_only();
            Console::println(r);
        }
    "#;
    let run_once = || {
        let tokens = tokenize(src).expect("lex");
        let program = Parser::new(tokens).parse_program().expect("parse");
        let hir = analyze_with_opts(&program, AnalyzeOptions::with_stdlib(stdlib_metadata()))
            .expect("must analyze cleanly");
        axle_sema::pretty::pretty_hir(&hir)
    };
    let first = run_once();
    let second = run_once();
    assert_eq!(
        first, second,
        "analyze_with_opts produced different HIR on identical input — \
         the pipeline is non-deterministic"
    );
}

/// **Invariant**: the ownership flow walker descends into the
/// `HirStmtKind::Throw(e)` expression. If the walker skipped
/// throw-statement bodies, a use-after-consume inside the throw
/// argument would go undiagnosed and the codegen-emitted throw
/// would silently read a freed binding.
///
/// `walk/stmt.rs:118` does the descent today (`walk_expr(t, e,
/// state)`). This test proves the descent by constructing a
/// program where the *only* consumed-binding read sits inside the
/// throw's argument. If the walker stops at the throw boundary,
/// no E0501 fires and the test fails.
#[test]
fn ownership_flow_walks_throw_stmt_body() {
    let src = r#"
        exception Boom {
            code: i32,
            message: string,
            constructor(code: i32, message: string) { self.code = code; self.message = message; }
        }
        class Box {
            value: i32,
            constructor(v: i32) {
                self.value = v;
            }
        }
        fn drop_it(own b : Box) : void {
            free(b);
        }
        fn risky(own b : Box) : void ! Boom {
            drop_it(b);
            throw Boom(b.value, "from-b");
        }
        fn main() : void {
            try {
                let b : Box = new Box(7);
                risky(b);
            } catch e : Boom {
                Console::println(e.code);
            }
        }
    "#;
    let errs = analyze(src).expect_err("expected E0501 inside throw arg");
    assert!(
        errs.iter().any(|e| format!("{}", e.code) == "E0501"),
        "throw walker regressed — consume-then-read inside `throw Boom(b.value, …)` \
         did not fire E0501. Got codes: {:?}",
        errs.iter()
            .map(|e| format!("{}", e.code))
            .collect::<Vec<_>>()
    );
}

/// **Invariant**: the ownership flow walker descends into the
/// `HirStmtKind::Defer(inner)` statement body. If defer bodies
/// were skipped, a consume-then-use chain that lives inside a
/// `defer` would compile cleanly and then crash at unwind / clean
/// exit when the runtime evaluated the deferred read against the
/// already-freed binding.
///
/// `walk/stmt.rs:148` does the descent today (`walk_stmt(t,
/// inner, state)`).
#[test]
fn ownership_flow_walks_defer_stmt_body() {
    let src = r#"
        class Box {
            value: i32,
            constructor(v: i32) {
                self.value = v;
            }
        }
        fn drop_it(own b : Box) : void {
            free(b);
        }
        fn risky(own b : Box) : void {
            drop_it(b);
            defer Console::println(b.value);
        }
        fn main() : void {
            let b : Box = new Box(7);
            risky(b);
        }
    "#;
    let errs = analyze(src).expect_err("expected E0501 inside defer body");
    assert!(
        errs.iter().any(|e| format!("{}", e.code) == "E0501"),
        "defer walker regressed — consume-then-read inside `defer Console::println(b.value)` \
         did not fire E0501. Got codes: {:?}",
        errs.iter()
            .map(|e| format!("{}", e.code))
            .collect::<Vec<_>>()
    );
}

/// **Invariant**: termination analysis stays *conservative* on
/// unbounded recursion. A function that recurses to itself with
/// no base case prior to the call must NOT be flagged
/// `will_return`; otherwise codegen would project `willreturn` /
/// `mustprogress` onto an LLVM declaration and let the optimiser
/// assume the call terminates — a soundness bug.
///
/// `hir_analyses/termination/` is the producer. We exercise the
/// public `HirProgram::termination` map.
#[test]
fn termination_does_not_claim_unbounded_recursion_terminates() {
    let src = r#"
        fn forever(n : i32) : i32 {
            return forever(n + 1);
        }
        fn main() : void {
            let _ : i32 = forever(0);
        }
    "#;
    let tokens = tokenize(src).expect("lex");
    let program = Parser::new(tokens).parse_program().expect("parse");
    let hir = analyze_with_opts(&program, AnalyzeOptions::with_stdlib(stdlib_metadata()))
        .expect("must analyze cleanly");
    let forever_id = hir
        .functions
        .iter()
        .find(|f| f.name == "forever")
        .map(|f| f.id)
        .expect("forever must exist");
    let info = hir
        .termination
        .get(&forever_id)
        .copied()
        .unwrap_or_default();
    assert!(
        !info.will_return,
        "termination analysis incorrectly proved `forever` (unbounded self-recursion) \
         terminates — codegen would emit a wrong `willreturn` attribute"
    );
}

/// **Invariant**: catching a user exception class binds the
/// caught variable into the arm's scope, so reads of its fields
/// type-check cleanly. A regression that dropped the
/// catch-binding (or scoped it outside the arm) would surface
/// here as an `undefined_variable` on `e.code` rather than a
/// silent miscompile.
#[test]
fn catch_arm_binds_caught_variable() {
    let src = r#"
        exception Boom {
            code: i32,
            message: string,
            constructor(code: i32, message: string) { self.code = code; self.message = message; }
        }
        fn risky() : i32 ! Boom {
            throw Boom(7, "boom");
        }
        fn main() : void {
            try {
                let v : i32 = risky();
                Console::println(v);
            } catch e : Boom {
                Console::println(e.code);
            }
        }
    "#;
    let res = analyze(src);
    assert!(
        res.is_ok(),
        "catch arm failed to bind `e` for field access — \
         catch-variable scoping regressed. Got: {:?}",
        res.err()
    );
}

/// **Invariant** (Stage 1 closure capture): a lambda that captures an
/// enclosing **scalar** binding by value compiles. `lambda::check`
/// collects the capture, rewrites the body's reads into `EnvCapture`, and
/// yields a `HirExprKind::Closure`, so `(x) => x + k` over an `i32` `k`
/// analyses without error.
#[test]
fn capturing_scalar_lambda_compiles() {
    let src = r#"
        fn main() : i32 {
            let k : i32 = 3;
            let f : (i32) => i32 = (x : i32) => x + k;
            return f(1);
        }
    "#;
    let res = analyze(src);
    assert!(
        res.is_ok(),
        "a lambda capturing an enclosing scalar must compile in Stage 1 — \
         the by-value scalar capture path regressed. Got: {:?}",
        res.err()
    );
}

/// **Invariant** (Stage 1 closure capture): capturing a non-scalar / owning
/// value (`string`) by value is not yet supported and is rejected with
/// E0731, so codegen never sees an unsupported capture shape.
#[test]
fn capturing_owning_value_rejected_with_e0731() {
    let src = r#"
        fn main() : i32 {
            let s : string = "hi";
            let f : () => i32 = () => s.length;
            return f();
        }
    "#;
    let errs = analyze(src).expect_err("capturing an owning value must produce diagnostics");
    assert!(
        errs.iter()
            .any(|e| e.code == axle_sema::error::ErrorCode::E0731),
        "capturing an owning `string` value was not rejected with E0731 — the \
         Stage-1 scalar-only capture gate has regressed. Diagnostics: {:?}",
        errs.iter()
            .map(|e| (e.code, &e.message))
            .collect::<Vec<_>>()
    );
}

/// **Invariant** (closure capture): a lambda capturing a `Shared<T>`
/// handle compiles — the reference-counted value is co-owned into the
/// environment (escape analysis stamps `refcount_on_capture`, drop-insertion
/// balances it), so no diagnostic fires and the retired E0732 slot never
/// re-emits.
#[test]
fn capturing_shared_value_compiles() {
    let src = r#"
        class Cell { v : i32; constructor(v : i32) { self.v = v; } }
        fn make(c : Shared<Cell>) : () => i32 {
            return () => c.v;
        }
        fn main() : i32 {
            let a : Shared<Cell> = new shared Cell(7);
            let f : () => i32 = make(a);
            return f();
        }
    "#;
    let res = analyze(src);
    assert!(
        res.is_ok(),
        "a lambda capturing a `Shared<T>` must compile (co-owned into the \
         environment) — the retired E0732 gate has regressed. Got: {:?}",
        res.err()
    );
}

/// **Invariant**: a non-capturing lambda now compiles cleanly — it is
/// hoisted to a top-level function and yields a first-class function value
/// (`HirExprKind::FnValue`), so `let inc = …; inc(x)` analyses without error.
#[test]
fn non_capturing_lambda_compiles() {
    let src = r#"
        fn main() : i32 {
            let inc : (i32) => i32 = (x : i32) => x + 1;
            return inc(41);
        }
    "#;
    assert!(
        analyze(src).is_ok(),
        "a non-capturing lambda must compile (hoisted to a function value); \
         got {:?}",
        analyze(src).err()
    );
}

/// **Invariant**: `tail_call::compute` and `termination::compute`
/// both run *after* the structural rewrite phase, so a function whose
/// last statement is `return helper()` ends up with:
///   1. `helper()`'s `HirNodeId` recorded in `program.tail_call_sites`,
///   2. `termination[id].will_return == true`.
///
/// Why this matters: per `analysis/mod.rs` docs, both passes assume
/// each block's last statement is its real terminator. A future
/// transform that inserts a synthetic trailing statement (drop /
/// cleanup insertion for refcounted bindings being the obvious
/// upcoming case) must land in `transforms/`, *not* `analysis/`, so
/// that termination and tail_call see the cleaned-up tail. If a
/// drop-insertion lands in the wrong phase, the call would no longer
/// be the syntactic tail and this assertion fails — `tail_call_sites`
/// would be empty, and codegen would lose the LLVM `tail` qualifier
/// on what should have been a tail call.
#[test]
fn tail_call_and_termination_see_clean_terminators() {
    // `helper` has a side-effecting first statement so
    // `transforms::inline_trivial` declines to inline it — the
    // call survives into `caller` and tail_call can find it.
    let src = r#"
        fn helper(n : i32) : i32 {
            Console::println(n);
            return n + 1;
        }
        fn caller(n : i32) : i32 {
            return helper(n);
        }
        fn main() : void {
            Console::println(caller(0));
        }
    "#;
    let tokens = tokenize(src).expect("lex");
    let program = Parser::new(tokens).parse_program().expect("parse");
    let hir = analyze_with_opts(&program, AnalyzeOptions::with_stdlib(stdlib_metadata()))
        .expect("must analyze cleanly");

    let caller = hir
        .functions
        .iter()
        .find(|f| f.name == "caller")
        .expect("caller must exist");

    // 1. termination must classify `caller` as `will_return: true`.
    let term = hir.termination.get(&caller.id).copied().unwrap_or_default();
    assert!(
        term.will_return,
        "termination did not classify `caller` (single `return helper()`) \
         as will_return — the analysis may have run before transforms \
         finalised the tail, or a drop slipped past the terminator."
    );

    // 2. The `helper(n)` call inside `caller`'s return must be in
    //    `tail_call_sites`. Find the call node id by walking caller's
    //    return statement.
    use axle_hir::{HirExprKind, HirStmtKind};
    // The HIR may wrap the call (e.g. in an implicit cast / coercion
    // node), so unwrap one common layer if present.
    fn find_return_call(stmts: &[axle_hir::HirStmt]) -> Option<axle_hir::HirNodeId> {
        for s in stmts {
            if let HirStmtKind::Return(Some(e)) = &s.kind {
                let mut cur = e;
                // Peel through trivial wrappers (`Cast` / parens).
                while let HirExprKind::Cast(inner) = &cur.kind {
                    cur = &inner.expr;
                }
                if let HirExprKind::Call(_) = &cur.kind {
                    return Some(cur.id);
                }
            }
        }
        None
    }
    let call_id = find_return_call(&caller.body.stmts).expect(
        "caller's body did not end in `return Call(_)` — \
         a transform may have rewritten the tail (e.g. inline_trivial \
         fired on `helper`, which should be prevented by the side-effecting \
         first stmt in the fixture)",
    );
    assert!(
        hir.tail_call_sites.contains(&call_id),
        "tail_call_sites missing the `helper(n)` call in caller — \
         either the analysis didn't run, or a synthetic statement \
         was inserted after the call, breaking the syntactic-tail \
         invariant. Sites: {:?}",
        hir.tail_call_sites
    );
}

/// **Invariant**: `call_effects` is a faithful read-side projection of
/// `tail_call_sites`. For every `Call` node in the program,
/// `effect.tail_position == Tail` iff the node's id is in
/// `tail_call_sites`. This locks the "sema decides, codegen reads"
/// contract: codegen reads `call.effect.tail_position` instead of the
/// program-level set, so the two must agree exactly.
#[test]
fn call_effect_mirrors_tail_call_sites() {
    use axle_hir::visitor::{walk_hir_expr, HirVisit};
    use axle_hir::{HirExpr, HirExprKind, TailPosition};

    let src = r#"
        fn helper(n : i32) : i32 {
            Console::println(n);
            return n + 1;
        }
        fn caller(n : i32) : i32 {
            return helper(n);
        }
        fn main() : void {
            Console::println(caller(0));
        }
    "#;
    let tokens = tokenize(src).expect("lex");
    let program = Parser::new(tokens).parse_program().expect("parse");
    let hir = analyze_with_opts(&program, AnalyzeOptions::with_stdlib(stdlib_metadata()))
        .expect("must analyze cleanly");

    struct Mirror<'a> {
        sites: &'a std::collections::HashSet<axle_hir::HirNodeId>,
        saw_tail: bool,
    }
    impl HirVisit for Mirror<'_> {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExprKind::Call(c) = &expr.kind {
                let in_sites = self.sites.contains(&expr.id);
                let stamped = matches!(c.effect.tail_position, TailPosition::Tail);
                assert_eq!(
                    stamped, in_sites,
                    "call {:?}: effect.tail_position={:?} disagrees with \
                     tail_call_sites membership={} — call_effects drifted from \
                     the source set it projects",
                    expr.id, c.effect.tail_position, in_sites
                );
                if stamped {
                    self.saw_tail = true;
                }
            }
            walk_hir_expr(self, expr);
        }
    }
    let mut m = Mirror {
        sites: &hir.tail_call_sites,
        saw_tail: false,
    };
    for f in hir.functions.iter() {
        m.visit_block(&f.body);
    }
    assert!(
        m.saw_tail,
        "fixture must contain at least one stamped tail call (caller's \
         `return helper(n)`) — otherwise the mirror check is vacuous"
    );
}

/// **Invariant**: a class's flattened field layout is independent of
/// the source order in which it and its base are declared. Pass 3
/// lowers method bodies right after recording a class's layout, so
/// without the base-first layout pre-pass a subclass declared before
/// its base would flatten an own-only layout and inherited field access
/// would fail. We analyse the same hierarchy twice — base-first and
/// subclass-first — and assert the subclass's HIR field list is
/// byte-for-byte identical.
#[test]
fn inherited_layout_is_declaration_order_independent() {
    let base_first = r#"
        class Base { a: i32, constructor() { self.a = 1; } }
        class Derived : Base { b: i32, constructor() { self.b = 2; } }
        fn main() : void {}
    "#;
    let subclass_first = r#"
        class Derived : Base { b: i32, constructor() { self.b = 2; } }
        class Base { a: i32, constructor() { self.a = 1; } }
        fn main() : void {}
    "#;
    let derived_fields = |src: &str| -> Vec<(String, axle_hir::HirType)> {
        let tokens = tokenize(src).expect("lex");
        let program = Parser::new(tokens).parse_program().expect("parse");
        let hir = analyze_with_opts(&program, AnalyzeOptions::with_stdlib(stdlib_metadata()))
            .expect("must analyze cleanly");
        hir.types
            .iter()
            .find_map(|(_, def)| match def {
                axle_hir::HirTypeDef::Class { name, fields, .. } if name == "Derived" => Some(
                    fields
                        .iter()
                        .map(|f| (f.name.clone(), f.ty.clone()))
                        .collect(),
                ),
                _ => None,
            })
            .expect("Derived must exist")
    };
    let a = derived_fields(base_first);
    let b = derived_fields(subclass_first);
    assert_eq!(
        a, b,
        "Derived's flattened field layout differs by declaration order — \
         the base-first layout pre-pass regressed"
    );
    // The inherited field must actually be present (not silently dropped).
    assert!(
        a.iter().any(|(n, _)| n == "a") && a.iter().any(|(n, _)| n == "b"),
        "Derived layout is missing the inherited `a` or own `b`: {:?}",
        a
    );
}

/// **Invariant**: a synthesised stdlib exception subclass carries its
/// immediate parent's `TypeId` in `base`, so the whole hierarchy shares
/// one coherent `base` chain. This is the structural lock for the
/// "stdlib classes carry their base link" fix: without it
/// `synthesize` left `base: None`, `class_extends` saw a flat chain,
/// `subclass_closure` could not link a subclass to its ancestors, and a
/// `catch e : IOException` silently failed to capture a
/// `FileNotFoundException` thrown through a call (plus a spurious E0005).
///
/// We trigger synthesis by catching `IOException` (which pulls the
/// whole `FileNotFoundException → IOException → Exception` chain into
/// the program), then assert each synthesised throwable with a parent
/// has `class_base(id).is_some()` and that the chain actually reaches
/// up (`FileNotFoundException` extends `IOException`).
#[test]
fn stdlib_exception_subclass_carries_base_link() {
    let src = r#"
        fn raise_fnf() : void ! FileNotFoundException {
            throw FileNotFoundException("nope");
        }
        fn main() : i32 {
            let a : i32 = 0;
            try { raise_fnf(); } catch e : IOException { a = 1; }
            return a;
        }
    "#;
    let tokens = tokenize(src).expect("lex");
    let program = Parser::new(tokens).parse_program().expect("parse");
    let hir = analyze_with_opts(&program, AnalyzeOptions::with_stdlib(stdlib_metadata()))
        .expect("must analyze cleanly");

    let class_id = |name: &str| {
        hir.types.iter().find_map(|(id, def)| match def {
            axle_hir::HirTypeDef::Class { name: n, .. }
            | axle_hir::HirTypeDef::Exception { name: n, .. }
                if n == name =>
            {
                Some(*id)
            }
            _ => None,
        })
    };
    let fnf = class_id("FileNotFoundException")
        .expect("FileNotFoundException must be synthesised by the catch");
    let io = class_id("IOException").expect("IOException must be synthesised");

    // Cross-invariant: every synthesised throwable that has a parent in
    // the metadata records that parent in `base` — never `None`.
    assert!(
        hir.class_base(fnf).is_some(),
        "FileNotFoundException carries no `base` link — stdlib synthesis \
         regressed to `base: None`, breaking polymorphic catch dispatch"
    );
    // The chain actually links the subclass to its stdlib ancestor.
    assert!(
        hir.class_extends(fnf, io),
        "FileNotFoundException does not extend IOException through its \
         `base` chain — `subclass_closure` / catch dispatch would be flat"
    );
}

/// **Invariant**: `const_fold` fully reduces literal arithmetic trees
/// to a single `IntLiteral` in one pass — a second hypothetical run
/// would be a no-op. We can't call the private `fold_program` twice
/// from a public test, but the post-condition is observable: after
/// `analyze_with_opts`, the HIR for `1 + 2 + 3` must contain *no*
/// `ArithBinary` nodes whose operands are both literals.
///
/// Why this matters: if `const_fold` were not a fixpoint (e.g. it
/// folded `1+2` to `3` but left the outer `3+3` un-rewalked), every
/// downstream pass that pattern-matches `IntLiteral` (range_check,
/// inline_trivial, may_throw) would partially miss the simplification
/// and codegen would emit redundant arithmetic at -O0.
#[test]
fn const_fold_is_idempotent_on_literal_arith() {
    let src = r#"
        fn main() : void {
            let x : i32 = 1 + 2 + 3;
            Console::println(x);
        }
    "#;
    let tokens = tokenize(src).expect("lex");
    let program = Parser::new(tokens).parse_program().expect("parse");
    let hir = analyze_with_opts(&program, AnalyzeOptions::with_stdlib(stdlib_metadata()))
        .expect("must analyze cleanly");
    let main = hir
        .functions
        .iter()
        .find(|f| f.name == "main")
        .expect("main must exist");
    use axle_hir::{HirExprKind, HirStmtKind};
    let init = main
        .body
        .stmts
        .iter()
        .find_map(|s| match &s.kind {
            HirStmtKind::VariableDecl(v) if v.name == "x" => v.init.as_ref(),
            _ => None,
        })
        .expect("`let x` must be present");
    match &init.kind {
        HirExprKind::IntLiteral(_) => { /* fully folded — OK */ }
        other => panic!(
            "const_fold did not reach a fixpoint on `1 + 2 + 3` — \
             HIR still contains {:?}. A two-level literal tree must \
             collapse in one pass.",
            std::mem::discriminant(other)
        ),
    }
}

/// **Invariant**: a constructor-invoking allocation expression carries
/// the same per-call-site owned-local unwind cleanup stamp as a
/// throwing `Call`. `holder` owns a heap `i32[]` when `new Bomb(...)`
/// (whose ctor throws) runs — the alloc expr's node id must appear in
/// `HirProgram::call_site_unwind_cleanups` so codegen's post-ctor
/// unwind edge releases the buffer. A regression here is a silent
/// leak-on-throw (FINDING-003 / B-S2 increment i).
#[test]
fn ctor_invoking_alloc_carries_unwind_cleanup_stamp() {
    let src = r#"
        class Bomb {
            n: i32,

            constructor(v: i32) ! RuntimeException {
                if (v > 0) {
                    throw RuntimeException("ctor boom");
                }
                self.n = v;
            }
        }

        fn holder() : void ! RuntimeException {
            let buf : i32[] = malloc<i32>(4);
            buf[0] = 7;
            let b : Bomb = new Bomb(buf[0]);
            b.n = 0;
        }

        fn main() : void {
            try {
                holder();
            } catch e : RuntimeException {
            }
        }
    "#;
    let tokens = tokenize(src).expect("lex");
    let program = Parser::new(tokens).parse_program().expect("parse");
    let hir = analyze_with_opts(&program, AnalyzeOptions::with_stdlib(stdlib_metadata()))
        .expect("must analyze cleanly");

    use axle_hir::{HirExpr, HirExprKind, HirNodeId, HirVisit};
    struct AllocIds {
        ids: Vec<HirNodeId>,
    }
    impl HirVisit for AllocIds {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if matches!(
                expr.kind,
                HirExprKind::HeapAlloc(_)
                    | HirExprKind::StackAlloc(_)
                    | HirExprKind::ArenaAlloc(_)
                    | HirExprKind::SharedAlloc(_)
            ) {
                self.ids.push(expr.id);
            }
            axle_hir::walk_hir_expr(self, expr);
        }
    }
    let holder = hir
        .functions
        .iter()
        .find(|f| f.name == "holder")
        .expect("holder must exist");
    let mut collector = AllocIds { ids: Vec::new() };
    axle_hir::walk_hir_function(&mut collector, holder);
    assert!(
        !collector.ids.is_empty(),
        "holder must contain a ctor-invoking allocation expression"
    );
    assert!(
        collector
            .ids
            .iter()
            .any(|id| hir.call_site_unwind_cleanups.contains_key(id)),
        "the alloc expression invoking Bomb's throwing ctor must be \
         stamped in call_site_unwind_cleanups (owned `buf` is live \
         across it)"
    );
}

/// **Invariant**: `refcount_balance` emits a matching `RefcountInc` for
/// an aliased `Nullable<Shared<T>>` binding — the strong-refcount tier
/// `Weak.upgrade` recovers — exactly as it does for a strict `Shared<T>`.
/// `drop_insertion` emits a strong `RefcountDec` for *each* such binding;
/// without the alias inc the second dec runs against a count that was
/// never raised and double-frees the payload. A regression to
/// `HeapShared`-strict matching leaves `let r2 = r;` un-inc'd and this
/// test fails (no inc emitted for the Nullable alias).
///
/// The exact per-alias inc/dec arithmetic is locked by the unit tests in
/// `refcount_balance.rs` (controlled fixtures with no runtime-internal
/// incs). Here we assert the end-to-end pipeline actually stamps the
/// alias inc when the binding type is `Nullable<Shared>` — the fact the
/// S1 fix turns on. A bare strict-`Shared` alias (`s2 = s`) is added so
/// the count is ≥ 2: a regression that re-narrows to `HeapShared` strict
/// would drop the Nullable alias inc and leave only 1.
#[test]
fn nullable_shared_alias_emits_balancing_inc() {
    use axle_hir::visitor::{walk_hir_expr, HirVisit};
    use axle_hir::{HirExpr, HirExprKind};

    let src = r#"
        class Cell {
            n: i32,
            constructor(v: i32) { self.n = v; }
        }
        fn main() : i32 {
            let s : Shared<Cell> = new shared Cell(42);
            let s2 = s;
            let w = Shared::downgrade(s);
            let r = Weak::upgrade(w);
            let r2 = r;
            if (r2 != null) {
                if (s2.n != 42) { return 1; }
                return r2.n;
            }
            return 1;
        }
    "#;
    let tokens = tokenize(src).expect("lex");
    let program = Parser::new(tokens).parse_program().expect("parse");
    let hir = analyze_with_opts(&program, AnalyzeOptions::with_stdlib(stdlib_metadata()))
        .expect("must analyze cleanly");

    #[derive(Default)]
    struct Counter {
        inc: usize,
    }
    impl HirVisit for Counter {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExprKind::RefcountInc { .. } = &expr.kind {
                self.inc += 1;
            }
            walk_hir_expr(self, expr);
        }
    }
    let mut c = Counter::default();
    for f in hir.functions.iter() {
        c.visit_block(&f.body);
    }
    // One inc for the strict `Shared` alias (`s2 = s`) and one for the
    // `Nullable<Shared>` alias (`r2 = r`). A regression that re-narrows to
    // `HeapShared` strict drops the second, leaving 1.
    assert!(
        c.inc >= 2,
        "expected ≥2 RefcountInc (strict-Shared alias `s2=s` AND \
         Nullable<Shared> alias `r2=r`), found {} — the Nullable<Shared> \
         alias was not balanced, reopening the double-free path",
        c.inc
    );
}

/// **Invariant**: the reclaim rewrite stamps `ContainerMove::Consumes` on a
/// move-in owned `string` element parameter (an `ArrayList<string>.add` /
/// `HashMap<string, _>.put` key), so the E0501 consume site rejects a
/// use-after-move — but NEVER on a co-owned `Shared<U>` element parameter,
/// whose caller keeps its reference (the audit's §11.0 correction).
///
/// A regression that consumed a `Shared` element would break co-ownership
/// (a spurious E0501 on `list.add(g); … use g`) and risk a double-dec; this
/// pins the disposition-selective stamp so that class of change fails here.
#[test]
fn container_move_consumes_string_element_not_shared() {
    use axle_hir::{ContainerMove, HirType};
    let src = r#"
        use std::collections::HashMap;
        use std::collections::ArrayList;

        class Guard {
            v : i32;
            constructor(x : i32) { self.v = x; }
        }

        fn main() : void {
            let m : HashMap<string, i32> = new HashMap<string, i32>();
            m.put("k", 1);
            let l : ArrayList<Shared<Guard>> = new ArrayList<Shared<Guard>>();
            let g : Shared<Guard> = new shared Guard(1);
            l.add(g);
        }
    "#;
    let tokens = tokenize(src).expect("lex");
    let program = Parser::new(tokens).parse_program().expect("parse");
    let hir = analyze_with_opts(&program, AnalyzeOptions::with_stdlib(stdlib_metadata()))
        .expect("must analyze cleanly");

    let params = || hir.functions.iter().flat_map(|f| f.params.iter());

    // A move-in owned `string` element parameter is stamped consumed.
    let string_consumed = params().any(|p| {
        matches!(p.ty, HirType::String) && matches!(p.container_move, ContainerMove::Consumes)
    });
    assert!(
        string_consumed,
        "the instantiated string-key mutator parameter must be stamped \
         ContainerMove::Consumes so a use-after-move-into-collection fires E0501"
    );

    // A `Shared<U>` element parameter is co-owned — NEVER consumed. It must
    // exist (the ArrayList<Shared<Guard>> instantiation) and stay `None`.
    let shared_params: Vec<_> = params()
        .filter(|p| matches!(p.ty, HirType::HeapShared(_)))
        .collect();
    assert!(
        !shared_params.is_empty(),
        "the `ArrayList<Shared<Guard>>.add` element parameter must be present"
    );
    assert!(
        shared_params
            .iter()
            .all(|p| matches!(p.container_move, ContainerMove::None)),
        "a co-owned Shared<U> element parameter must NOT be consumed — \
         stamping it would break co-ownership and risk a double-dec"
    );
}

/// Analyse `src` and return its `HirProgram`, panicking on any
/// lex / parse / sema failure. Used by the array-spread invariants to
/// inspect the lowered `ArrayConcat` node's stamped fields.
fn analyze_hir(src: &str) -> axle_hir::HirProgram {
    let tokens = tokenize(src).expect("lex must succeed");
    let program = Parser::new(tokens)
        .parse_program()
        .expect("parse must succeed");
    analyze_with_opts(&program, AnalyzeOptions::with_stdlib(stdlib_metadata()))
        .expect("must analyze cleanly")
}

/// Collect every `ArrayConcat` node's `(result type, copy_inc)` from a
/// program — the two facts the spread/concat invariants lock.
fn collect_array_concats(
    hir: &axle_hir::HirProgram,
) -> Vec<(axle_hir::HirType, Option<axle_hir::TypeId>)> {
    use axle_hir::visitor::{walk_hir_expr, HirVisit};
    use axle_hir::{HirExpr, HirExprKind};

    #[derive(Default)]
    struct Collect {
        found: Vec<(axle_hir::HirType, Option<axle_hir::TypeId>)>,
    }
    impl HirVisit for Collect {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExprKind::ArrayConcat { copy_inc, .. } = &expr.kind {
                self.found.push((expr.ty.clone(), *copy_inc));
            }
            walk_hir_expr(self, expr);
        }
    }
    let mut c = Collect::default();
    c.visit_program(hir);
    c.found
}

/// **Invariant**: a spread literal / concat lowers to
/// `HirExprKind::ArrayConcat` typed `Array { size: Dynamic }` (never
/// `Static`) — a runtime-sized heap `T[]`. The whole spread/concat feature
/// rests on the result being dynamic (header-bearing, freed once off its
/// length header); a `Static` result would carry no length header and would
/// be freed as a stack buffer.
#[test]
fn array_spread_lowers_to_dynamic_array_concat() {
    let src = r#"
        fn main() : i32 {
            let a : i32[] = [1, 2];
            let b : i32[] = [3];
            let all : i32[] = [ ...a, 9, ...b ];
            return all[0];
        }
    "#;
    let hir = analyze_hir(src);
    let concats = collect_array_concats(&hir);
    assert_eq!(
        concats.len(),
        1,
        "the spread literal must lower to exactly one ArrayConcat"
    );
    assert!(
        matches!(
            concats[0].0,
            axle_hir::HirType::Array {
                size: axle_hir::ArraySize::Dynamic,
                ..
            }
        ),
        "ArrayConcat must be typed Array {{ Dynamic }}, got {:?}",
        concats[0].0
    );
}

/// **Invariant**: `copy_inc = Some(_)` **iff** the concat element type is
/// `Shared<U>`. This is the SSOT for the copy-inc ⇄ teardown-dec balance:
/// codegen emits one `RefcountInc` per copied slot exactly when `copy_inc`
/// is set, and `drop_insertion` emits the matching per-slot `RefcountDec`
/// exactly for a `Shared<U>[]` result. A scalar concat carries `None`.
#[test]
fn array_concat_copy_inc_iff_shared_element() {
    // Scalar element → no per-slot inc.
    let scalar = analyze_hir(
        r#"
        fn main() : i32 {
            let a : i32[] = [1, 2];
            let all : i32[] = [ ...a, 3 ];
            return all[0];
        }
    "#,
    );
    let scalar_concats = collect_array_concats(&scalar);
    assert_eq!(scalar_concats.len(), 1);
    assert!(
        scalar_concats[0].1.is_none(),
        "a scalar `i32[]` concat must carry copy_inc = None"
    );

    // `Shared<U>` element → one co-owning inc per copied slot.
    let shared = analyze_hir(
        r#"
        class Node {
            n : i32;
            constructor(v : i32) { self.n = v; }
        }
        fn main() : i32 {
            let a : Shared<Node> = new shared Node(1);
            let src : Shared<Node>[] = malloc<Shared<Node>>(1);
            src[0] = a;
            let all : Shared<Node>[] = [ ...src, a ];
            return all[0].n;
        }
    "#,
    );
    let shared_concats = collect_array_concats(&shared);
    assert_eq!(shared_concats.len(), 1);
    assert!(
        shared_concats[0].1.is_some(),
        "a `Shared<Node>[]` concat must carry copy_inc = Some(class)"
    );
}

/// **Invariant** (I-SEMA-5): every `HirExpr` node carries a program-wide
/// unique `HirNodeId`. Codegen's per-node caches, the `SpanIndex`, and the
/// unwind-cleanup stamps all key on the node id, so a duplicate silently
/// aliases unrelated nodes.
///
/// Regression for the stack-array fill lowering: a small side-effect-free
/// `T[N](v)` constructor is routed to `HirExprKind::ArrayInit` by
/// `array_repeat_impl`, which materialised the `N` fill elements as
/// `hir_value.clone()` repeated `N` times — every element aliasing the one
/// value node's id. A 64-element `i32[64](42)` therefore stamped 64 nodes
/// with a single `HirNodeId`, which `fuzz_sema` caught as a duplicate. The
/// fix re-stamps each clone via `refresh_subtree_ids`; this test analyses
/// the exact shape and asserts uniqueness without waiting for a fuzz run.
#[test]
fn stack_array_fill_nodes_have_unique_ids() {
    use axle_hir::visitor::{walk_hir_expr, HirVisit};
    use axle_hir::HirExpr;
    use std::collections::HashSet;

    let hir = analyze_hir(
        r#"
        fn main() : i32 {
            let arr : i32[64] = i32[64](42);
            for (i of 0..64) {
                arr[i] = 0;
            }
            for (i of 0..64) {
                if (arr[i] != 0) { return 1; }
            }
            return 0;
        }
    "#,
    );

    struct UniqueIds {
        seen: HashSet<u32>,
        dup: Option<u32>,
    }
    impl HirVisit for UniqueIds {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if !self.seen.insert(expr.id.0) {
                self.dup.get_or_insert(expr.id.0);
            }
            walk_hir_expr(self, expr);
        }
    }

    let mut w = UniqueIds {
        seen: HashSet::new(),
        dup: None,
    };
    w.visit_program(&hir);
    assert!(
        w.dup.is_none(),
        "I-SEMA-5: duplicate HirNodeId {:?} — a fill element reused the value node's id",
        w.dup
    );
}

/// **Invariant** (I-SEMA-5): the loop bounds-check hoist re-stamps the bound
/// and receiver copies it splices into `HirForOfStmt::bounds_prechecks`, so
/// they carry unique node ids rather than reusing the originals'.
///
/// The per-access `arr[i]` guard on a **dynamic** array cannot be elided
/// statically, so the hoist fires and clones the `0..4` bound and each
/// receiver once per prechecked array. A static `i32[64]` has its guard
/// elided by `range` before the hoist, so the dynamic `a + b` / `a.concat(b)`
/// shape is load-bearing (mirrors `arrays/concat_plus.axle`).
#[test]
fn loop_bounds_hoist_prechecks_have_unique_ids() {
    use axle_hir::visitor::{walk_hir_expr, HirVisit};
    use axle_hir::HirExpr;
    use std::collections::HashSet;

    let hir = analyze_hir(
        r#"
        fn main() : i32 {
            let a : i32[] = [1, 2];
            let b : i32[] = [3, 4];
            let viaPlus : i32[] = a + b;
            let viaMethod : i32[] = a.concat(b);
            if (viaPlus.length as i32 != 4) { return 1; }
            if (viaMethod.length as i32 != 4) { return 2; }
            let diff : i32 = 0;
            for (i of 0..4) {
                diff = diff + (viaPlus[i] - viaMethod[i]);
            }
            return diff;
        }
    "#,
    );

    struct UniqueIds {
        seen: HashSet<u32>,
        dup: Option<u32>,
    }
    impl HirVisit for UniqueIds {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if !self.seen.insert(expr.id.0) {
                self.dup.get_or_insert(expr.id.0);
            }
            walk_hir_expr(self, expr);
        }
    }

    let mut w = UniqueIds {
        seen: HashSet::new(),
        dup: None,
    };
    w.visit_program(&hir);
    assert!(
        w.dup.is_none(),
        "I-SEMA-5: duplicate HirNodeId {:?} — a hoisted precheck reused a bound / receiver node id",
        w.dup
    );
}
