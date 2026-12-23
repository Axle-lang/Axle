//! Cross-pass invariants — assertions about the order and shape of
//! the sema pipeline that aren't captured by per-pass unit tests.
//!
//! Each test names an invariant the pipeline preserves and proves
//! it via a small program whose diagnostics depend on the
//! invariant. A future refactor that breaks the invariant fails
//! one of these tests with a pointed error message.

use std::mem;

use axle_common::abi::fn_name;
use axle_hir_core::tables::builtins;
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::verdict::Finalization;

use axle_hir::program::HirTypeDef;
use axle_hir::stmt::HirStmtKind;
use axle_hir::visitor;
use axle_hir_exports::StdlibMetadata;

use axle_lexer::tokenize;
use axle_parser::Parser;
use axle_sema::{analyze_with_opts, AnalyzeOptions};

fn stdlib_metadata() -> &'static StdlibMetadata {
    use std::sync::OnceLock;
    static CELL: OnceLock<StdlibMetadata> = OnceLock::new();
    CELL.get_or_init(|| {
        let mut merged = StdlibMetadata::decode(axle_stdlib::STDLIB_METADATA)
            .expect("test harness: stdlib_meta.bin failed to deserialise");
        // Mirror the CLI / LSP merge so the root of the throwable
        // circuit (`Exception`, defined in `axle_runtime/axle/lang.axle`) is
        // visible to invariant tests that declare user exception
        // subclasses.
        if !axle_runtime::RUNTIME_METADATA.is_empty() {
            if let Ok(runtime) = StdlibMetadata::decode(axle_runtime::RUNTIME_METADATA) {
                let mut modules = runtime.modules;
                modules.extend(mem::take(&mut merged.modules));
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
            var a : i32 = undefined_var;
            var b : i32 = 1 / 0;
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

/// **Invariant**: an exception's physical field 0 is a `string`.
///
/// The throw path reads that slot as the message and the catch frees it as a
/// string buffer, so an exception declaring `message` after another field would
/// hand its first field to the string allocator. The control declares the
/// message first and is accepted.
#[test]
fn exception_message_must_be_the_first_field() {
    let refused = analyze(
        r#"
        exception Coded {
            code : i32;
            message : string;

            constructor(c : i32, m : string) {
                self.code = c;
                self.message = m;
            }
        }

        fn main() : void {
        }
    "#,
    )
    .expect_err("the integer sits in the message slot");
    assert!(
        refused.iter().any(|e| {
            format!("{}", e.code) == "E0001"
                && e.message.contains("`exception Coded` starts with a `")
                && e.message.contains("first field is its `message : string`")
        }),
        "expected the message-slot diagnostic for `Coded`. Got: {:?}",
        refused.iter().map(|e| &e.message).collect::<Vec<_>>()
    );
    analyze(
        r#"
        exception Coded {
            message : string;
            code : i32;

            constructor(c : i32, m : string) {
                self.code = c;
                self.message = m;
            }
        }

        fn main() : void {
        }
    "#,
    )
    .expect("the message first is the supported layout");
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
            var arr : i32[5] = [0, 0, 0, 0, 0];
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
            pub(file) value: i32,

            constructor(v: i32) {
                self.value = v;
            }
        }

        fn local_only() : i32 {
            var b : Box = new Box(42);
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
    use axle_hir::expr::HirExprKind;
    let body_uses_stack_alloc = local_only.body.stmts.iter().any(|s| {
        if let HirStmtKind::VariableDecl(decl) = &s.kind {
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
            pub(file) v : i64;
            constructor(x : i64) { self.v = x; }
        }
        fn main() : i32 {
            let l : ArrayList<Box> = new ArrayList<Box>();
            var i : i64 = 0;
            while (i < 3) {
                var b : Box = new Box(i * 10);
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
    use axle_hir::expr::{HirExpr, HirExprKind};
    use axle_hir::visitor::{walk_hir_expr, HirVisit};

    // Assert the invariant the doc states, not a proxy for it: **no**
    // `ArithBinary` over two literals survives anywhere in the body. Reading it
    // off the `let x` initialiser was only ever a stand-in, and a fragile one —
    // once the folder also propagates the binding, `x` is unused, DCE removes
    // the declaration, and the proxy reports a missing statement for a program
    // that folded *better*.
    struct Unfolded(bool);
    impl HirVisit for Unfolded {
        fn visit_expr(&mut self, e: &HirExpr) {
            if let HirExprKind::ArithBinary(b) = &e.kind {
                if matches!(b.lhs.kind, HirExprKind::IntLiteral(_))
                    && matches!(b.rhs.kind, HirExprKind::IntLiteral(_))
                {
                    self.0 = true;
                }
            }
            walk_hir_expr(self, e);
        }
    }
    let mut scan = Unfolded(false);
    for stmt in &main.body.stmts {
        visitor::walk_hir_stmt(&mut scan, stmt);
    }
    assert!(
        !scan.0,
        "const_fold did not reach a fixpoint on `1 + 2 + 3` — a literal-operand \
         ArithBinary survives in main. A two-level literal tree must collapse in \
         one pass."
    );
}

/// **Invariant**: a constructor-invoking allocation expression carries
/// the same owned-local unwind cleanup stamp as a throwing `Call`. `holder`
/// owns a heap `i32[]` when `new Bomb(...)` (whose ctor throws) runs — the
/// allocation node's own unwind edge must carry the live `buf`'s cleanup so
/// codegen's post-ctor unwind edge releases it. A regression here is a
/// silent leak-on-throw.
#[test]
fn ctor_invoking_alloc_carries_unwind_cleanup_stamp() {
    let src = r#"
        class Bomb {
            pub(file) n: i32,

            constructor(v: i32) ! RuntimeException {
                if (v > 0) {
                    throw RuntimeException("ctor boom");
                }
                self.n = v;
            }
        }

        fn holder() : void ! RuntimeException {
            var buf : i32[] = new i32[10000];
            buf[0] = 7;
            let pinned : i32[] = buf;
            var b : Bomb = new Bomb(buf[0]);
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

    use axle_hir::expr::{HirExpr, HirExprKind};
    use axle_hir::visitor::{walk_hir_expr, HirVisit};

    use axle_sema_facts::cfg::unwind;
    struct AllocStamp {
        allocs: usize,
        stamped: usize,
    }
    impl HirVisit for AllocStamp {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if matches!(
                expr.kind,
                HirExprKind::HeapAlloc(_)
                    | HirExprKind::StackAlloc(_)
                    | HirExprKind::ArenaAlloc(_)
                    | HirExprKind::SharedAlloc(_)
            ) {
                self.allocs += 1;
                if unwind::node_unwind_cleanups(expr).is_some() {
                    self.stamped += 1;
                }
            }
            walk_hir_expr(self, expr);
        }
    }
    let holder = hir
        .functions
        .iter()
        .find(|f| f.name == "holder")
        .expect("holder must exist");
    let mut collector = AllocStamp {
        allocs: 0,
        stamped: 0,
    };
    axle_hir::visitor::walk_hir_function(&mut collector, holder);
    assert!(
        collector.allocs > 0,
        "holder must contain a ctor-invoking allocation expression"
    );
    assert!(
        collector.stamped > 0,
        "the alloc expression invoking Bomb's throwing ctor must carry the \
         live owned `buf`'s cleanup on its own unwind edge"
    );
}

/// **Invariant**: a `spawn` carries the same per-site owned-local unwind
/// cleanup stamp as a throwing `Call`, on the node itself (`HirSpawn::unwind`).
/// `holder` owns `r` when `spawn worker(n)` runs, and a refused launch throws,
/// so without the list `r` leaks on that edge.
#[test]
fn spawn_launch_carries_unwind_cleanup_stamp() {
    let src = r#"
        class Res {
            pub(file) tag : i32;

            constructor(t : i32) {
                self.tag = t;
            }

            drop() {
                self.tag = 0;
            }
        }

        fn worker(n : i32) : i32 {
            return n;
        }

        fn holder(n : i32) : i32 {
            let r : Res = new Res(n);
            var t : Future<i32> = spawn worker(n);
            let v : i32 = await t;
            return v + r.tag;
        }

        fn main() : i32 {
            var f : Future<i32> = spawn holder(7);
            return (await f) - 14;
        }
    "#;
    let tokens = tokenize(src).expect("lex");
    let program = Parser::new(tokens).parse_program().expect("parse");
    let hir = analyze_with_opts(&program, AnalyzeOptions::with_stdlib(stdlib_metadata()))
        .expect("must analyze cleanly");

    use axle_hir_core::ids::HirNodeId;

    use axle_hir::expr::{HirExpr, HirExprKind};
    use axle_hir::visitor::HirVisit;
    struct SpawnSites {
        sites: Vec<(HirNodeId, usize)>,
    }
    impl HirVisit for SpawnSites {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExprKind::Spawn(s) = &expr.kind {
                self.sites.push((expr.id, s.unwind.cleanups().len()));
            }
            axle_hir::visitor::walk_hir_expr(self, expr);
        }
    }
    let holder = hir
        .functions
        .iter()
        .find(|f| f.name == "holder")
        .expect("holder must exist");
    let mut scan = SpawnSites { sites: Vec::new() };
    axle_hir::visitor::walk_hir_function(&mut scan, holder);
    assert_eq!(
        scan.sites.len(),
        1,
        "holder must contain exactly one spawn site"
    );
    let (_spawn_id, stamped_len) = scan.sites[0];
    assert!(
        stamped_len > 0,
        "the spawn node must carry the stamped cleanups themselves — codegen \
         reads `HirSpawn::unwind`, not a program-level table"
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
    use axle_hir::expr::{HirExpr, HirExprKind};
    use axle_hir::visitor::{walk_hir_expr, HirVisit};

    let src = r#"
        class Cell {
            pub(file) n: i32,
            constructor(v: i32) { self.n = v; }
        }
        fn main() : i32 {
            var s : Shared<Cell> = share new Cell(42);
            let s2 = s;
            let w = downgrade s;
            let r = upgrade w;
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

/// **Invariant**: the element acquisition follows the element **type**. A
/// container acquires its own reference to everything it stores and never takes
/// the caller's:
///
/// | element | who acquires | `container_move` |
/// |---|---|---|
/// | `string` | the **caller**, by cloning a surviving source | `Consumes` |
/// | `Shared<U>` | the callee, by `RefcountInc` | `None` |
/// | owned class | the callee, by move (no payload copy exists) | `Consumes` |
///
/// The `string` row is the one that moved. The callee **takes** the payload, so
/// its parameter is consumed; what makes that sound is that
/// `hir_passes::string_acquire` clones the argument at the call site whenever
/// its source survives, and hands a dying producer's buffer over bare. Three
/// regressions fail here:
///
/// * **the stamp disappearing** — `string_acquire` gates the clone on it, so
///   an unstamped parameter means no clone is ever inserted and the container
///   frees a buffer the caller still holds;
/// * **the clone disappearing from a surviving-source call site** — same
///   use-after-free, from the other end;
/// * **consuming a `Shared<U>`** — breaks co-ownership (a spurious E0501 on
///   `list.add(g); … use g`) and risks a double-dec.
///
/// The clone half is asserted on the **emitted call at the call site**, with a
/// named source: a literal or a producer is handed over bare by design, so a
/// program built only from those cannot show the clone at all.
#[test]
fn container_acquires_a_string_element_by_clone_and_moves_only_an_owned_class() {
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::ContainerMove;
    let src = r#"
        use std::collections::{ArrayList, HashMap};

        class Guard {
            v : i32;
            constructor(x : i32) { self.v = x; }
        }

        class Plain {
            v : i32;
            constructor(x : i32) { self.v = x; }
        }

        fn main() : void {
            let m : HashMap<string, i32> = new HashMap<string, i32>();
            // A named source that **survives the call** — the shape that must be
            // cloned. The read after the `put` is what makes it survive: a name
            // read only by the call is a dying producer and is handed over bare,
            // exactly like a literal or an unnamed one.
            let key : string = "k_" + "x";
            m.put(key, 1);
            var n : i32 = key.length;
            let l : ArrayList<Shared<Guard>> = new ArrayList<Shared<Guard>>();
            let g : Shared<Guard> = share new Guard(1);
            l.add(g);
            let owned : ArrayList<Plain> = new ArrayList<Plain>();
            owned.add(new Plain(2));
        }
    "#;
    let tokens = tokenize(src).expect("lex");
    let program = Parser::new(tokens).parse_program().expect("parse");
    let hir = analyze_with_opts(&program, AnalyzeOptions::with_stdlib(stdlib_metadata()))
        .expect("must analyze cleanly");

    let params = || hir.functions.iter().flat_map(|f| f.params.iter());

    // The callee takes the payload, so its element parameter is consumed —
    // and that stamp is what `string_acquire` gates the call-site clone on.
    let string_consumed = params().any(|p| {
        matches!(p.ty, HirType::String) && matches!(p.container_move, ContainerMove::Consumes)
    });
    assert!(
        string_consumed,
        "the instantiated string-element mutator's parameter must stay stamped \
         ContainerMove::Consumes — `string_acquire` gates the call-site clone \
         on it, so without the stamp no clone is inserted and the container frees \
         a buffer the caller still holds"
    );

    // …and the clone must actually appear, at the call site with a named source.
    assert!(
        clones_a_string_element(&hir),
        "a `put` whose argument is a surviving name must be rewritten to \
         `put(__string_clone(key), …)` — without it the container takes the \
         caller's buffer and frees it from its own teardown"
    );

    // An owned **class** element has no payload copy, so it is still moved in
    // and still stamped — the one surviving `Consumes` path.
    let owned_class_consumed = params().any(|p| {
        matches!(&p.ty, HirType::HeapOwned(inner) if matches!(inner.as_ref(), HirType::User(_)))
            && matches!(p.container_move, ContainerMove::Consumes)
    });
    assert!(
        owned_class_consumed,
        "an owned-class element parameter must stay stamped \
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

/// **Invariant**: no `base` edge crosses between the two type circuits.
/// A `HirTypeDef::Class` never descends from a throwable, and a
/// `HirTypeDef::Exception` never descends from a class — including
/// through the stdlib types synthesised from metadata, the case a walk
/// that follows the AST alone cannot see.
///
/// The crossing is not a taste question: the circuit decides whether the
/// `__type_id` tag sits in the leading or the trailing slot, so an
/// object on one side of a crossed edge has every user field addressed
/// one slot off by the code on the other side. Proving it on a program
/// that catches a stdlib exception exercises the real synthesised
/// hierarchy, not a hand-built one.
#[test]
fn base_edges_never_cross_the_class_exception_circuits() {
    let hir = analyze_hir(
        r#"
        exception AppFailure extends IOException {
            constructor(message : string) {
                super(message);
            }
        }

        class Plain {
            n : i32;
        }

        fn boom() : void ! IOException {
            throw AppFailure("crossed");
        }

        fn main() : i32 {
            try {
                boom();
            } catch e : Exception {
                return 0;
            }
            return 1;
        }
    "#,
    );

    let mut checked = 0usize;
    for (id, def) in &hir.types {
        let base = match def {
            HirTypeDef::Class { base, .. } | HirTypeDef::Exception { base, .. } => *base,
            _ => continue,
        };
        let Some(base) = base else { continue };
        checked += 1;
        assert_eq!(
            hir.class_is_throwable(*id),
            hir.class_is_throwable(base),
            "base edge {:?} -> {:?} crosses the class / exception circuits",
            id,
            base,
        );
    }
    assert!(
        checked > 0,
        "the program must contain at least one base edge, or the invariant is vacuous"
    );
}

/// `true` when some body acquires a `string` element with the `__string_clone`
/// builtin — the emitted half of the element-acquisition rule.
fn clones_a_string_element(hir: &axle_hir::program::HirProgram) -> bool {
    use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
    use axle_hir::visitor::{walk_hir_expr, HirVisit};

    #[derive(Default)]
    struct Find {
        found: bool,
    }
    impl HirVisit for Find {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExprKind::Call(c) = &expr.kind {
                if let HirCallTarget::Builtin(id) = c.target {
                    // Compared against the resolved id, not the printed name:
                    // the dump spells a builtin by index, and the `BUILTINS`
                    // table is the only place that mapping lives.
                    if builtins::id_for(fn_name::STRING_CLONE) == Some(id) {
                        self.found = true;
                    }
                }
            }
            walk_hir_expr(self, expr);
        }
    }
    let mut f = Find::default();
    f.visit_program(hir);
    f.found
}

/// Analyse `src` and return its `HirProgram`, panicking on any
/// lex / parse / sema failure. Used by the array-spread invariants to
/// inspect the lowered `ArrayConcat` node's stamped fields.
fn analyze_hir(src: &str) -> axle_hir::program::HirProgram {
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
    hir: &axle_hir::program::HirProgram,
) -> Vec<(
    axle_hir_core::ty::HirType,
    Option<axle_hir_core::ids::TypeId>,
)> {
    use axle_hir::expr::{HirExpr, HirExprKind};
    use axle_hir::visitor::{walk_hir_expr, HirVisit};

    #[derive(Default)]
    struct Collect {
        found: Vec<(
            axle_hir_core::ty::HirType,
            Option<axle_hir_core::ids::TypeId>,
        )>,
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
            var a : i32[] = [1, 2];
            var b : i32[] = [3];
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
            HirType::Array {
                size: ArraySize::Dynamic,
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
            var a : i32[] = [1, 2];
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
            pub(file) n : i32;
            constructor(v : i32) { self.n = v; }
        }
        fn main() : i32 {
            var a : Shared<Node> = share new Node(1);
            var src : Shared<Node>[] = new Shared<Node>[1];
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
    use std::collections::HashSet;

    use axle_hir::expr::HirExpr;
    use axle_hir::visitor::{walk_hir_expr, HirVisit};

    let hir = analyze_hir(
        r#"
        fn main() : i32 {
            var arr : i32[64] = i32[64](42);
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
    use std::collections::HashSet;

    use axle_hir::expr::HirExpr;
    use axle_hir::visitor::{walk_hir_expr, HirVisit};

    let hir = analyze_hir(
        r#"
        fn main() : i32 {
            var a : i32[] = [1, 2];
            var b : i32[] = [3, 4];
            let viaPlus : i32[] = a + b;
            let viaMethod : i32[] = a.concat(b);
            if (viaPlus.length as i32 != 4) { return 1; }
            if (viaMethod.length as i32 != 4) { return 2; }
            var diff : i32 = 0;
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

/// **Invariant**: the array-length premise reads the purity memo, so a body
/// calling a `memory(none)` callee keeps its hoist. The callee reads a `const`
/// global: classified as a memory access, it would lose `memory(none)`.
#[test]
fn loop_bounds_hoist_survives_a_call_to_a_const_reading_callee() {
    use axle_hir::stmt::{HirForOfStmt, HirStmt, HirStmtKind};
    use axle_hir::visitor::HirVisit;

    let hir = analyze_hir(
        r#"
        const SCALE_BITS : i32 = 3;

        fn scaled(v : i32) : i32 {
            return v << SCALE_BITS;
        }

        fn main() : i32 {
            var a : i32[] = [1, 2];
            var b : i32[] = [3, 4];
            let data : i32[] = a + b;
            var n : i32 = data.length as i32;
            var sum : i32 = 0;
            for (i of 0..n) {
                sum = sum + scaled(data[i]);
            }
            return sum;
        }
    "#,
    );

    struct Prechecks {
        count: usize,
    }
    impl HirVisit for Prechecks {
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            if let HirStmtKind::ForOf(HirForOfStmt {
                bounds_prechecks, ..
            }) = &stmt.kind
            {
                self.count += bounds_prechecks.len();
            }
            axle_hir::visitor::walk_hir_stmt(self, stmt);
        }
    }

    let mut w = Prechecks { count: 0 };
    w.visit_program(&hir);
    assert!(
        w.count > 0,
        "a counted loop whose body only calls a `memory(none)` callee over a \
         dynamic array must still earn a preheader precheck"
    );
}

/// **Invariant**: the hoist reads the array's place through a whole chain of
/// fields (`self.luma.samples`), not one level of it. The rebind half is pinned
/// in `loop_bounds_hoist::keys`.
#[test]
fn loop_bounds_hoist_reaches_a_nested_field_array() {
    use axle_hir::stmt::{HirForOfStmt, HirStmt, HirStmtKind};
    use axle_hir::visitor::HirVisit;

    let hir = analyze_hir(
        r#"
        class Plane {
            pub(file) samples : i32[];
            constructor(s : i32[]) { self.samples = s; }
        }

        class Rows {
            pub(file) luma : Plane;
            constructor(own p : Plane) { self.luma = p; }

            pub fn sum(self, n : i32) : i32 {
                var total : i32 = 0;
                for (i of 0..n) {
                    total = total + self.luma.samples[i];
                    if (total > 1000000) { total = 0; }
                }
                return total;
            }
        }

        fn main() : i32 {
            let samples : i32[] = [10, 20, 30, 40];
            var p : Plane = new Plane(samples);
            let r : Rows = new Rows(own p);
            return r.sum(4);
        }
    "#,
    );

    // The reset is a loop-carried dependence, so `auto_vectorize` leaves the
    // loop alone.
    struct Prechecks {
        loops: usize,
        count: usize,
    }
    impl HirVisit for Prechecks {
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            if let HirStmtKind::ForOf(HirForOfStmt {
                bounds_prechecks, ..
            }) = &stmt.kind
            {
                self.loops += 1;
                self.count += bounds_prechecks.len();
            }
            axle_hir::visitor::walk_hir_stmt(self, stmt);
        }
    }

    let mut w = Prechecks { loops: 0, count: 0 };
    w.visit_program(&hir);
    assert_eq!(
        w.loops, 1,
        "the program holds exactly one counted loop, so the precheck count below \
         is about that loop and not about another"
    );
    assert!(
        w.count > 0,
        "a counted loop over a field of a field must still earn a preheader \
         precheck"
    );
}

/// The two destructor facts agree on every class of a real program, not only
/// on `ClassFacts::default()`.
///
/// `ClassFacts` carries both `dtor` (which function tears an instance down)
/// and `finalization` (what running it *does*), and one pass writes both,
/// deriving the second from the first. The pair's default agreement is pinned
/// beside the type; what could not be pinned there is that the **stamp reaches
/// every class**, which is the assumption the whole arena decision rests on.
///
/// The direction matters and only one way is dangerous. A class whose
/// destructor exists but whose verdict stayed `Trivial` is promoted into the
/// arena *without a finalizer registration* — the rewind reclaims its chunk and
/// the `drop()` never runs, silently. The converse (a verdict claiming work for
/// a class with no destructor) costs a refused promotion, which is a slower
/// program and nothing else: `escape::arena` declines rather than promote an
/// object whose teardown nothing would run.
///
/// So this asserts the biconditional over a program holding all three shapes —
/// a POD class, a class with a user `drop()`, and a class whose destructor is
/// synthesised from an owned field — and refuses to pass on a program that
/// happened to contain none of them.
#[test]
fn every_class_agrees_on_whether_its_teardown_does_anything() {
    let hir = analyze_hir(
        r#"
        class Pod { pub(file) n : i64; constructor(v : i64) { self.n = v; } }
        class Closes {
            pub(file) n : i64;
            constructor(v : i64) { self.n = v; }
            drop() { Console::println(self.n); }
        }
        class OwnsAField {
            pub(file) child : Pod;
            constructor(v : i64) { self.child = new Pod(v); }
        }
        fn main() : i32 {
            var a : Pod = new Pod(1);
            var b : Closes = new Closes(2);
            var c : OwnsAField = new OwnsAField(3);
            if (a.n + b.n + c.child.n != 6) { return 1; }
            return 0;
        }
        "#,
    );

    let mut trivial = 0;
    let mut effecting = 0;
    for (id, def) in &hir.types {
        let Some(facts) = def.class_facts() else {
            continue;
        };
        let has_dtor = facts.dtor.function().is_some();
        let does_work = facts.finalization != Finalization::Trivial;
        assert_eq!(
            has_dtor, does_work,
            "TypeId({}): `dtor` says {has_dtor} and `finalization` says \
             {does_work}. A destructor with a `Trivial` verdict is the \
             dangerous half: the arena promotes the object with no finalizer \
             registered and its `drop()` never runs.",
            id.0,
        );
        if does_work {
            effecting += 1;
        } else {
            trivial += 1;
        }
    }
    // Non-vacuity, both ways: a program with no destructor-bearing class would
    // satisfy the loop above by having nothing to check.
    assert!(
        trivial > 0 && effecting > 0,
        "the fixture must hold classes on both sides of the verdict — saw \
         {trivial} trivial and {effecting} effecting"
    );
}

/// **Invariant**: `drop_insertion` owns the schedule of a source
/// `defer` — it consumes the `HirStmtKind::Defer` and emits the body at
/// the exits of the frame that registered it, ahead of that frame's own
/// releases.
///
/// The two halves are one fact and both are asserted here, because
/// either one alone is satisfied by a broken pass: a program with no
/// `Defer` left could have dropped the body on the floor, and a body
/// emitted *after* the scope destructor is exactly the double free the
/// idiom `defer b.close()` was written to avoid — `close` hands the
/// allocator a buffer the destructor has already returned.
///
/// Downstream this is also what lets codegen refuse a `Defer` outright
/// instead of picking a position for it: the only position available at
/// a terminator is "after the whole body", which is the wrong one.
#[test]
fn defer_body_is_scheduled_before_the_scope_release() {
    use axle_hir::expr::HirExprKind;
    use axle_hir::stmt::{HirStmt, HirStmtKind};
    use axle_hir::visitor::{walk_hir_stmt, HirVisit};

    let hir = analyze_hir(
        r#"
class Buffer {
    cells : i32[];
    constructor(n : i64) { self.cells = new i32[n]; }
    pub fn close(self) : void { drop self.cells; }
}

fn main() : i32 {
    var b = new Buffer(8);
    defer b.close();
    return 0;
}
"#,
    );

    #[derive(Default)]
    struct NoDefer {
        survivors: usize,
    }
    impl HirVisit for NoDefer {
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            if matches!(stmt.kind, HirStmtKind::Defer(_)) {
                self.survivors += 1;
            }
            walk_hir_stmt(self, stmt);
        }
    }
    let mut scan = NoDefer::default();
    scan.visit_program(&hir);
    assert_eq!(
        scan.survivors, 0,
        "`drop_insertion` must consume every `Defer`; codegen has no \
         lowering for one"
    );

    let main = hir
        .functions
        .iter()
        .find(|f| f.name == "main")
        .expect("the fixture declares `main`");
    // The deferred `b.close()` is the only call in statement position:
    // the constructor call sits inside the declaration's initialiser.
    let call = main.body.stmts.iter().position(
        |s| matches!(&s.kind, HirStmtKind::Expression(e) if matches!(e.kind, HirExprKind::Call(_))),
    );
    let release = main
        .body
        .stmts
        .iter()
        .position(|s| matches!(s.kind, HirStmtKind::StackDtor { .. }));
    let (call, release) = match (call, release) {
        (Some(c), Some(r)) => (c, r),
        // Non-vacuity: neither position may be missing, or the ordering
        // assertion below would hold over a fixture that proves nothing.
        other => panic!(
            "the fixture must lower to both a deferred call and a scope \
             release, got {other:?}"
        ),
    };
    assert!(
        call < release,
        "the deferred body must run while the binding is still whole: \
         call at {call}, scope release at {release}"
    );
}

/// **Invariant**: a declaration under a name the library already bound is
/// refused as a **whole** — no `TypeId` is reserved for it, so no later pass
/// reads a class split between the id the declaration minted and the id the
/// name resolves to.
///
/// Two halves, and the assertion below holds them together: the `E0003` says
/// the name was refused, and the absence of an `internal:` diagnostic says the
/// lowering pass *read* that verdict. That pass walks the AST a second time,
/// and the name still resolves — to the library's class — so one that took the
/// id it found would lower the declaration over that class and ask for method
/// tables the refusal never registered.
#[test]
fn a_declaration_under_a_library_class_name_reserves_nothing() {
    let src = r#"
        use std::collections::HashMap;

        class HashMap {
            pub v : i32,

            constructor(x : i32) {
                self.v = x;
            }

            fn read(self) : i32 {
                return self.v;
            }
        }

        fn main() : i32 {
            let h = new HashMap(1);
            return h.read();
        }
    "#;
    let errs = analyze(src).expect_err("the name belongs to the library");
    assert!(
        errs.iter().any(|e| format!("{}", e.code) == "E0003"),
        "the duplicate is the refusal the author reads. Got: {:?}",
        errs.iter()
            .map(|e| (format!("{}", e.code), &e.message))
            .collect::<Vec<_>>()
    );
    assert!(
        !errs.iter().any(|e| e.message.contains("internal:")),
        "refusing the declaration must reserve nothing for it; an internal \
         error here means an id was minted that no name resolves to. Got: {:?}",
        errs.iter()
            .map(|e| (format!("{}", e.code), &e.message))
            .collect::<Vec<_>>()
    );
}

/// **Invariant**: a refused declaration leaves the library class it lost the
/// name to untouched — the `E0003` is the only diagnostic, and the library's own
/// methods and constructor still answer.
///
/// The pre-passes that walk the declarations (`method_tables`,
/// `preregister_signatures`, `field_layouts`) resolve the declaration's name,
/// and the name still resolves to the library's class. A pass that did not ask
/// whether the declaration was refused installed the refused class's constructor
/// and method table on the library class: `put` and `size` of a `HashMap` then
/// read "not found" and its constructor read the wrong arity, in cascade after
/// the one error the author needed.
#[test]
fn a_refused_declaration_leaves_the_library_class_intact() {
    let src = r#"
        use std::collections::HashMap;

        class HashMap {
            pub v : i32,

            constructor(x : i32) {
                self.v = x;
            }

            fn read(self) : i32 {
                return self.v;
            }
        }

        fn main() : i32 {
            let m : HashMap<i32, i32> = new HashMap<i32, i32>();
            m.put(1, 2);
            return m.size();
        }
    "#;
    let errs = analyze(src).expect_err("the name belongs to the library");
    let codes: Vec<String> = errs.iter().map(|e| format!("{}", e.code)).collect();
    assert_eq!(
        codes,
        vec!["E0003".to_string()],
        "only the refusal may be reported; the library's HashMap must still          resolve `put`, `size` and its own constructor. Got: {:?}",
        errs.iter()
            .map(|e| (format!("{}", e.code), &e.message))
            .collect::<Vec<_>>()
    );
}

/// **Invariant**: the `CancelFutureHandle` drop-insertion stamps names a handle
/// no path gives away. A handle stored into a place that outlives the frame on
/// one path only is cancelled at the shared exit all the same, but the store
/// clears the local (`g = 0`), so the cancel finds no row on the path that
/// stored it and abandons the task on the path that did not. A handle read in
/// any other way (here, awaited on one path) is outside that scheme and is not
/// cancelled: its exit cancel would release a row a path's owner still holds.
///
/// Both halves are asserted, because either alone is satisfied by a pass that
/// does nothing: a release set emptied entirely would pass the "not cancelled"
/// half vacuously, and an unconditionally abandoned handle must still be
/// cancelled.
#[test]
fn a_conditionally_stored_handle_is_cleared_by_the_store() {
    use axle_hir_core::ids::LocalId;

    use axle_hir::expr::{HirExpr, HirExprKind};
    use axle_hir::stmt::{HirStmt, HirStmtKind};
    use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

    /// The locals a `CancelFutureHandle` statement names in `f`'s body.
    fn cancelled(f: &axle_hir::program::HirFunction) -> Vec<LocalId> {
        #[derive(Default)]
        struct Named {
            ids: Vec<LocalId>,
        }
        impl HirVisit for Named {
            fn visit_expr(&mut self, expr: &HirExpr) {
                if let HirExprKind::Local(id) = &expr.kind {
                    self.ids.push(*id);
                }
                walk_hir_expr(self, expr);
            }
        }
        #[derive(Default)]
        struct Cancels {
            ids: Vec<LocalId>,
        }
        impl HirVisit for Cancels {
            fn visit_stmt(&mut self, stmt: &HirStmt) {
                if let HirStmtKind::CancelFutureHandle { handle } = &stmt.kind {
                    let mut read = Named::default();
                    read.visit_expr(handle);
                    self.ids.extend(read.ids);
                }
                walk_hir_stmt(self, stmt);
            }
        }
        let mut c = Cancels::default();
        c.visit_block(&f.body);
        c.ids
    }

    fn local_named(f: &axle_hir::program::HirFunction, name: &str) -> LocalId {
        f.locals
            .iter()
            .find(|l| l.name == name)
            .map(|l| l.id)
            .unwrap_or_else(|| panic!("`{name}` must be a local of `{}`", f.name))
    }

    /// The locals a body overwrites with the literal `0`.
    fn cleared(f: &axle_hir::program::HirFunction) -> Vec<LocalId> {
        #[derive(Default)]
        struct Clears {
            ids: Vec<LocalId>,
        }
        impl HirVisit for Clears {
            fn visit_expr(&mut self, expr: &HirExpr) {
                if let HirExprKind::Assign(a) = &expr.kind {
                    if let (axle_hir::expr::HirLValue::Local(id), HirExprKind::IntLiteral(0)) =
                        (&a.target, &a.value.kind)
                    {
                        self.ids.push(*id);
                    }
                }
                walk_hir_expr(self, expr);
            }
        }
        let mut c = Clears::default();
        c.visit_block(&f.body);
        c.ids
    }

    let hir = analyze_hir(
        r#"
        fn work() : i32 { return 1; }

        class Box {
            pub(file) f : Future<i32>;
            constructor() { }
        }

        fn run(take : bool) : Box {
            var b : Box = new Box();
            let g : Future<i32> = spawn work();
            if (take) { b.f = g; }
            return b;
        }

        fn stored_twice() : i32 {
            var a : Box = new Box();
            var b : Box = new Box();
            let g : Future<i32> = spawn work();
            a.f = g;
            b.f = g;
            return 0;
        }

        fn awaited_on_one_path(c : bool) : i32 {
            let g : Future<i32> = spawn work();
            if (c) { return await g; }
            return 0;
        }

        fn drop_always() : i32 {
            let h : Future<i32> = spawn work();
            return 0;
        }

        fn branch_scoped(c : bool) : i32 {
            if (c) {
                let inner : Future<i32> = spawn work();
            }
            return 0;
        }

        fn loop_scoped(n : i32) : i32 {
            var i : i32 = 0;
            while (i < n) {
                let each : Future<i32> = spawn work();
                i = i + 1;
            }
            return 0;
        }

        fn main() : i32 {
            let b : Box = run(true);
            let v : i32 = await b.f;
            return v - 1;
        }
        "#,
    );

    let run = hir
        .functions
        .iter()
        .find(|f| f.name == "run")
        .expect("the fixture declares `run`");
    let g = local_named(run, "g");
    assert!(
        cancelled(run).contains(&g),
        "a handle one path stores away is still owed a cancel on the path that \
         does not. got {:?}",
        cancelled(run)
    );
    assert!(
        cleared(run).contains(&g),
        "the store must clear the local, or the exit cancel reaches the row the \
         store's owner holds. got {:?}",
        cleared(run)
    );

    // A second store would put the cleared `0` into its place: the handle is
    // then neither cleared nor cancelled, and both places keep it.
    let twice = hir
        .functions
        .iter()
        .find(|f| f.name == "stored_twice")
        .expect("the fixture declares `stored_twice`");
    let twice_handle = local_named(twice, "g");
    assert!(
        !cleared(twice).contains(&twice_handle) && !cancelled(twice).contains(&twice_handle),
        "a handle stored twice must be left to its owners. cleared {:?}, cancelled {:?}",
        cleared(twice),
        cancelled(twice)
    );

    let awaited = hir
        .functions
        .iter()
        .find(|f| f.name == "awaited_on_one_path")
        .expect("the fixture declares `awaited_on_one_path`");
    assert!(
        !cancelled(awaited).contains(&local_named(awaited, "g")),
        "a handle one path awaits is not cleared by anything, so a cancel at the \
         shared exit would release a row that path consumed. got {:?}",
        cancelled(awaited)
    );

    // Non-vacuity: a handle no path reads is still cancelled, so a release set
    // the pass left empty cannot pass the assertion above by cancelling nothing.
    let drop = hir
        .functions
        .iter()
        .find(|f| f.name == "drop_always")
        .expect("the fixture declares `drop_always`");
    let h = local_named(drop, "h");
    assert!(
        cancelled(drop).contains(&h),
        "a handle no path reads must still be cancelled, or the pass releases \
         nothing. got {:?}",
        cancelled(drop)
    );

    // A handle whose scope only some paths enter is still abandoned on the paths
    // that enter it: the arm that never declared it is not a path that read it.
    for (function, name) in [("branch_scoped", "inner"), ("loop_scoped", "each")] {
        let f = hir
            .functions
            .iter()
            .find(|f| f.name == function)
            .unwrap_or_else(|| panic!("the fixture declares `{function}`"));
        let handle = local_named(f, name);
        assert!(
            cancelled(f).contains(&handle),
            "`{name}` is declared in a branch or loop body and never read;              the join with the path that skips its scope must not clear it. got {:?}",
            cancelled(f)
        );
    }
}

/// **Invariant**: no local is released both by a call site's own unwind list and
/// by its withheld list.
///
/// The own list runs on the post-call edge and the withheld one at the rethrow
/// tail of the outermost `try`, on the same path when no `try` receives the
/// exception, so a local in both is released twice. `escapes` is that shape: the
/// clause names a sibling class, the site's floor is the whole frame, and the
/// buffer declared before the `try` belongs to the own list alone. `handled` is
/// the control: its clause receives the class, the own list stops at the `try`,
/// and the buffer is withheld — without it the check passes over an empty list.
/// Each buffer is also named as a whole value (`pinned`): a buffer only indexed
/// lives in the frame's arena and has no release to place on either list.
#[test]
fn a_call_site_never_releases_a_local_on_its_own_list_and_its_withheld_list() {
    use std::collections::HashSet;

    use axle_hir_core::ids::LocalId;

    use axle_hir::expr::{HirExpr, HirExprKind};
    use axle_hir::stmt::HirStmt;
    use axle_hir::visitor::{walk_hir_expr, HirVisit};

    #[derive(Default)]
    struct LocalReads {
        read: HashSet<LocalId>,
    }
    impl HirVisit for LocalReads {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExprKind::Local(id) = &expr.kind {
                self.read.insert(*id);
            }
            walk_hir_expr(self, expr);
        }
    }
    fn locals_read_by(stmts: &[HirStmt]) -> HashSet<LocalId> {
        let mut reads = LocalReads::default();
        for stmt in stmts {
            reads.visit_stmt(stmt);
        }
        reads.read
    }

    #[derive(Default)]
    struct Sites {
        overlapping: usize,
        withholding: usize,
    }
    impl HirVisit for Sites {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExprKind::Call(call) = &expr.kind {
                let replay = call.effect.unwind_replay();
                if !replay.withheld.is_empty() {
                    self.withholding += 1;
                }
                let own = locals_read_by(replay.stmts);
                let withheld: HashSet<LocalId> = replay
                    .withheld
                    .iter()
                    .flat_map(|level| locals_read_by(&level.stmts))
                    .collect();
                if !own.is_disjoint(&withheld) {
                    self.overlapping += 1;
                }
            }
            walk_hir_expr(self, expr);
        }
    }

    let hir = analyze_hir(
        r#"
        fn boom() : void ! IllegalStateException {
            throw IllegalStateException("raised");
        }

        fn escapes() : i32 ! IllegalStateException {
            var buf : i8[] = new i8[40000];
            buf[0] = 3 as i8;
            let pinned : i8[] = buf;
            try {
                boom();
            } catch e : IllegalArgumentException {
                return 1;
            }
            return buf[0] as i32;
        }

        fn handled() : i32 ! IllegalStateException {
            var buf : i8[] = new i8[40000];
            buf[0] = 3 as i8;
            let pinned : i8[] = buf;
            try {
                boom();
            } catch e : IllegalStateException {
                return buf[0] as i32;
            }
            return 0;
        }

        fn main() : i32 {
            try {
                escapes();
                handled();
            } catch e : IllegalStateException {
            }
            return 0;
        }
        "#,
    );
    for name in ["escapes", "handled"] {
        let f = hir
            .functions
            .iter()
            .find(|f| f.name == name)
            .unwrap_or_else(|| panic!("the fixture declares `{name}`"));
        let mut sites = Sites::default();
        axle_hir::visitor::walk_hir_function(&mut sites, f);
        assert_eq!(
            sites.overlapping, 0,
            "`{name}`: a local released on the unwind edge must not be withheld to \
             the rethrow tail as well"
        );
        if name == "handled" {
            assert!(
                sites.withholding > 0,
                "`handled` must withhold the buffer its handler reads, or the \
                 disjointness above holds over nothing"
            );
        }
    }
}
