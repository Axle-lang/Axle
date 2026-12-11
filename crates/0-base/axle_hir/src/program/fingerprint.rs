//! What a pass changed, hashed once for everyone who has to ask.
use std::fmt::{Debug, Write as _};
use std::hash::{Hash, Hasher};
use std::{fmt, mem};

use super::{FieldPayloadOwnership, HirProgram, OwnershipProofs};
use crate::decision::fields::for_each;
use crate::program::{HirFunction, HirLambda};
use crate::visitor::{walk_hir_expr, walk_hir_function, walk_hir_lambda, HirVisit};
use crate::{visitor, HirExpr, HirStmt};

/// Hash everything a later stage reads off `program`.
///
/// The one entry point: the side tables, then every function and lambda —
/// facts first, body walked.
pub fn hash_program<H: Hasher>(program: &HirProgram, h: &mut H) {
    hash_side_tables(program, h);
    Fingerprint { h }.visit_program(program);
}

/// Byte hashed after every field. It is not valid UTF-8, so no rendered value
/// can contain it.
const FIELD_BOUNDARY: u8 = 0xff;

/// Feed a value's `Debug` rendering straight into the hasher.
///
/// `Debug` rather than `Hash` because these are the types of an L0 HIR: some
/// carry an `f64`, which cannot derive `Hash` at all, and deriving it on the
/// rest would be a second enumeration to keep in step with the first. A
/// derived `Debug` renders every field by construction, so it also cannot go
/// stale the way a hand-written hash would.
///
/// Written through the hasher instead of through a `String`: this runs over
/// the whole program once per scheduled pass, and one allocation per field
/// would be the cost of the whole mechanism.
fn debug_hash(value: &impl Debug, h: &mut impl Hasher) {
    // Infallible: the sink below never errors, and a hasher has nothing to
    // report back.
    let _ = write!(HashSink { hasher: h }, "{value:?}");
    // A boundary, so that two adjacent fields cannot render as one value that
    // a different pair also renders as.
    h.write_u8(FIELD_BOUNDARY);
}

/// A [`std::fmt::Write`] sink that forwards straight into a hasher.
struct HashSink<'a, H: Hasher> {
    hasher: &'a mut H,
}

impl<H: Hasher> fmt::Write for HashSink<'_, H> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.hasher.write(s.as_bytes());
        Ok(())
    }
}

/// Hash a sequence whose order is itself a fact — a reordering is a change.
fn ordered<T: Debug>(items: impl IntoIterator<Item = T>, h: &mut impl Hasher) {
    for item in items {
        debug_hash(&item, h);
    }
}

/// Hash a collection whose iteration order is **not** a fact about the program.
///
/// A `HashMap` / `HashSet` yields its entries in an order the hasher and the
/// insertion history choose. Hashing them as they come would make this number
/// move when the program did not, and every pass would be reported as having
/// changed something — the same tool, broken in the opposite direction.
fn unordered<T: Debug>(items: impl IntoIterator<Item = T>, h: &mut impl Hasher) {
    let mut rendered: Vec<String> = items.into_iter().map(|item| format!("{item:?}")).collect();
    rendered.sort_unstable();
    rendered.hash(h);
}

/// Hash the program-level tables: every decision that is about a *type*, a
/// *call site* or the program as a whole rather than about one expression.
///
/// Taken apart by pattern with no `..`, so a table added to [`HirProgram`]
/// cannot reach the schedule observer as silence.
fn hash_side_tables<H: Hasher>(program: &HirProgram, h: &mut H) {
    let HirProgram {
        // Walked below, facts and body both.
        functions: _,
        types,
        // Lowering scaffolding, not a program fact: a slot is in here only
        // between pass 1 reserving it and pass 3 filling it in, so the set is
        // empty everywhere a fingerprint is taken. Hashing it would hash the
        // constant it is by then.
        reserved_types: _,
        lambdas: _,
        globals,
        strings,
        // Derived from `strings`: an entry here exists because one exists
        // there, so hashing it would restate the line above.
        string_index: _,
        stdlib_handle_classes,
        stdlib_classes,
        type_modules,
        stdlib_handle_teardowns,
        stdlib_opaque_returns,
        stdlib_returned_arguments,
        reraises_captured_exception,
        stdlib_exception_classes,
        // The id allocator's high-water mark. Minting an id is not a decision,
        // and the node that carries it is hashed where it lands.
        node_ids: _,
        // Derived, and held in a map whose iteration order is not stable —
        // hashing it would make two encodings of one program differ.
        errors: _,
        cold_functions,
        cold_if_arms,
        unpredictable_branches,
        purity,
        termination,
        nonneg_values,
        loop_guard_ranges,
        fn_return_bounds,
        discharged_faults,
        class_invariants,
        call_interface_facts,
        subclass_closure,
        trait_dispatch_rows,
        trait_call_dispatchers,
        trait_destroy_fns,
        trait_impl_closure,
        layout_repr,
        field_slots,
        inline_fields,
        requires_zero_init,
        uses_simd,
        uses_hash_key,
        uses_arena,
        uses_exceptions,
        program_weak_free,
        is_stdlib_build,
        // Published by the sema entry point after the schedule this hash
        // brackets, so no pass can have changed it.
        link_libs: _,
        // Stamped before the first pass and never rewritten, so no pass can
        // have changed it between two fingerprints.
        planned_simd: _,
        impl_methods,
        trait_default_impls,
        trait_edge_args,
        class_when_methods,
        trait_box_rows,
        address_taken,
        // The per-analysis has-run bitmask: an analysis flips its own bit from
        // the schedule's `on_ran` hook inside the window this hash brackets, so
        // hashing it would report every analysis as having changed something.
        analyses_run: _,
        owned_string_array_fields,
        thread_local_shared_classes,
        ownership_proofs,
    } = program;
    let OwnershipProofs {
        sharing_witnesses,
        field_payloads,
    } = ownership_proofs;

    // Declarations. The type table carries the layout a class was written
    // with, and an instantiation appended by lowering is a change to it.
    ordered(types, h);
    ordered(globals, h);
    // The bytes, not the count: a rewrite of an interned literal that mints no
    // new entry is still a change.
    ordered(strings, h);

    // Front-end facts about the merged stdlib surface.
    unordered(stdlib_handle_classes, h);
    unordered(stdlib_classes, h);
    unordered(type_modules, h);
    unordered(stdlib_handle_teardowns, h);
    unordered(stdlib_opaque_returns, h);
    unordered(stdlib_returned_arguments, h);
    // A lowering fact that feeds `may_throw`, so it is hashed like one: a
    // verb's registration moves the seed set, and that moves every caller's
    // poll.
    unordered(reraises_captured_exception, h);
    unordered(stdlib_exception_classes, h);

    // Effects and purity.
    unordered(cold_functions, h);
    unordered(cold_if_arms, h);
    unordered(unpredictable_branches, h);
    unordered(purity, h);
    unordered(termination, h);
    unordered(discharged_faults, h);

    // Destruction and ownership.
    unordered(owned_string_array_fields, h);
    unordered(thread_local_shared_classes, h);
    ordered(sharing_witnesses, h);
    field_payloads.is_some().hash(h);
    if let Some(FieldPayloadOwnership {
        owned_strings,
        shared_slots,
    }) = field_payloads
    {
        unordered(owned_strings, h);
        unordered(shared_slots, h);
    }

    // The proof tables: what a guard was allowed to drop, and on what bound.
    unordered(nonneg_values, h);
    unordered(loop_guard_ranges, h);
    unordered(fn_return_bounds, h);
    unordered(class_invariants, h);
    unordered(call_interface_facts, h);

    // Dispatch.
    unordered(subclass_closure, h);
    unordered(trait_dispatch_rows, h);
    unordered(trait_call_dispatchers, h);
    unordered(trait_destroy_fns, h);
    unordered(trait_impl_closure, h);
    unordered(address_taken, h);
    ordered(impl_methods, h);
    ordered(trait_default_impls, h);
    ordered(trait_edge_args, h);
    ordered(class_when_methods, h);
    ordered(trait_box_rows, h);

    // Layout. Whether a class carries an RTTI header, and whether a fresh
    // allocation of it needs its zero-fill — neither is written anywhere else,
    // and both are what codegen emits.
    unordered(requires_zero_init, h);

    // Where a field sits, and whether its child lives inside the parent — the
    // side-table shape this module's header describes (an absent entry means
    // declaration order and a pointer field), so an un-run analysis reads as the
    // authored layout. Neither is stamped on `HirField`; `layout_repr` is the
    // author's refusal of both and what codegen reads to set the packed flag.
    unordered(layout_repr, h);
    unordered(field_slots, h);
    // Flattened to `(type, field)` pairs rather than hashed as entries: the
    // value is a `HashSet`, whose `Debug` order is not a fact about the
    // program, and rendering it whole would move this number when nothing did.
    unordered(
        inline_fields
            .iter()
            .flat_map(|(ty, fields)| fields.iter().map(move |field| (ty, field))),
        h,
    );

    // Whole-program modes.
    debug_hash(uses_simd, h);
    debug_hash(uses_hash_key, h);
    debug_hash(uses_arena, h);
    debug_hash(uses_exceptions, h);
    debug_hash(program_weak_free, h);
    debug_hash(is_stdlib_build, h);
}

/// Hash everything a function carries apart from its body — its own analysis
/// stamps and those of its locals.
///
/// Taken apart by pattern for the reason [`hash_side_tables`] is: a stamp
/// added to [`HirFunction`] that nobody hashes is a pass reported as inert.
fn hash_function_facts(function: &HirFunction, h: &mut impl Hasher) {
    let HirFunction {
        id,
        name,
        crate_id,
        kind,
        params,
        self_abi,
        return_type,
        // The bulk of the program, and the one part with its own walk: its
        // stamps are hashed node by node by the visitor this feeds.
        body: _,
        throws,
        is_async,
        is_native,
        c_export,
        visibility,
        accessor,
        receiver_retention,
        result_alias,
        unwind_owner,
        failure_record,
        call_convention,
        locals,
        next_local_id,
        nonneg_locals,
        span,
        fp_mode,
        returns_owned_string,
        returns_fresh_alloc,
        uses_arena,
        uses_arena_finalizers,
        ctor_inits_all,
        effective_return_type,
        tail_expr_returns,
        inline_hint,
        link_symbol,
        intrinsic,
        atomic_lowering,
        upsert_role,
        async_frame,
        async_frame_drops,
        async_array_drops,
        async_result_drop,
        is_template_body,
        carried_body,
        type_params,
        closure_env,
        expanded_size,
        return_nullability,
        split_from,
        reach,
        heat,
        inline_request,
        wait,
        writes_when_called,
        trait_release_body,
        return_pointer_claim,
        result_window,
        // Ranked by a numbering that belongs to one compilation, so only the
        // decision codegen reads off it is hashed: whether anything escapes.
        escapes,
    } = function;

    debug_hash(id, h);
    debug_hash(name, h);
    debug_hash(crate_id, h);
    debug_hash(kind, h);
    ordered(params, h);
    debug_hash(self_abi, h);
    debug_hash(return_type, h);
    ordered(throws, h);
    debug_hash(is_async, h);
    debug_hash(is_native, h);
    // Which linkage the definition keeps — an export survives the
    // post-link internalisation, an ordinary function does not.
    debug_hash(c_export, h);
    debug_hash(visibility, h);
    debug_hash(accessor, h);
    debug_hash(receiver_retention, h);
    debug_hash(result_alias, h);
    debug_hash(unwind_owner, h);
    debug_hash(failure_record, h);
    debug_hash(call_convention, h);
    // A local is where `slot_class`, the FFI-string ownership stamp and the
    // static element count land. `HirLocal` derives `Debug`, so a stamp added
    // to it reaches this line without anyone editing it.
    ordered(locals, h);
    debug_hash(next_local_id, h);
    unordered(nonneg_locals, h);
    debug_hash(span, h);
    debug_hash(fp_mode, h);
    let may_throw = !escapes.is_empty();
    debug_hash(&may_throw, h);
    debug_hash(returns_owned_string, h);
    debug_hash(returns_fresh_alloc, h);
    debug_hash(uses_arena, h);
    debug_hash(uses_arena_finalizers, h);
    debug_hash(ctor_inits_all, h);
    debug_hash(effective_return_type, h);
    debug_hash(tail_expr_returns, h);
    debug_hash(inline_hint, h);
    debug_hash(link_symbol, h);
    debug_hash(intrinsic, h);
    debug_hash(atomic_lowering, h);
    // The part this method plays in its container's lookup-then-update. Read
    // by `hir_passes::upsert_idiom`, which fuses nothing when it is `None` —
    // so it is a stamp the pipeline acts on, and a pass that sets one is a
    // pass that changed the program.
    debug_hash(upsert_role, h);
    debug_hash(async_frame, h);
    ordered(async_frame_drops, h);
    ordered(async_array_drops, h);
    debug_hash(async_result_drop, h);
    debug_hash(is_template_body, h);
    debug_hash(carried_body, h);
    ordered(type_params, h);
    debug_hash(closure_env, h);
    // The expanded statement count. It steers no emission — only how a
    // program is split across codegen units — but it is a stamp a pass
    // writes, so a run that changes it is a run that changed the program.
    debug_hash(expanded_size, h);
    debug_hash(return_nullability, h);
    debug_hash(split_from, h);
    debug_hash(reach, h);
    debug_hash(heat, h);
    debug_hash(inline_request, h);
    debug_hash(wait, h);
    // A `BTreeSet` of slots, so its rendering is in a stable order.
    debug_hash(writes_when_called, h);
    debug_hash(trait_release_body, h);
    debug_hash(return_pointer_claim, h);
    debug_hash(result_window, h);
}

/// The same for a lambda: everything but the body, which the walk takes.
fn hash_lambda_facts(lambda: &HirLambda, h: &mut impl Hasher) {
    let HirLambda {
        id,
        params,
        return_type,
        body: _,
        is_async,
        span,
    } = lambda;
    debug_hash(id, h);
    ordered(params, h);
    debug_hash(return_type, h);
    debug_hash(is_async, h);
    debug_hash(span, h);
}

/// The body walk: one decision field at a time, plus the shape carrying them.
struct Fingerprint<'a, H: Hasher> {
    h: &'a mut H,
}

impl<H: Hasher> HirVisit for Fingerprint<'_, H> {
    fn visit_function(&mut self, function: &HirFunction) {
        hash_function_facts(function, self.h);
        walk_hir_function(self, function);
    }

    fn visit_lambda(&mut self, lambda: &HirLambda) {
        hash_lambda_facts(lambda, self.h);
        walk_hir_lambda(self, lambda);
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        // The statement shape, so a release the drop pass inserted registers
        // as such rather than only through the expressions it happens to hold.
        mem::discriminant(&stmt.kind).hash(self.h);
        visitor::walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        for_each(expr, |field| {
            field.name.hash(self.h);
            field.value.hash(self.h);
            // The provenance too: a field re-proved by a different pass under a
            // different rule is the same value reached a different way, and a
            // reader asking which pass changed something wants that reported.
            field.provenance.hash(self.h);
        });
        // The shape itself, so a rewrite that adds or removes nodes registers
        // even when every stamp on the survivors is unchanged.
        mem::discriminant(&expr.kind).hash(self.h);
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::hash_map::DefaultHasher;

    use axle_diagnostics::Span;

    use axle_sema_kernel::interval::Interval;

    use super::*;
    use crate::{
        AccessBytes, ArraySize, HirBlock, HirExpr, HirExprKind, HirFunction, HirIndexExpr,
        HirLocal, HirNodeId, HirStmt, HirStmtKind, HirType, LocalId,
    };
    use crate::{
        BoundsCheckPolicy, FunctionId, HirTypeDef, IndexSignedness, InlineHint, LayoutRepr, PassId,
        Reason, Stamped, TypeId,
    };

    fn sp() -> Span {
        Span::dummy()
    }

    fn fingerprint(program: &HirProgram) -> u64 {
        let mut h = DefaultHasher::new();
        hash_program(program, &mut h);
        h.finish()
    }

    fn ex(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), sp(), HirType::I64, kind)
    }

    /// A program with one function whose body indexes an array — the smallest
    /// shape that carries a decision at every level the walk claims to reach.
    fn program() -> HirProgram {
        let idx = ex(HirExprKind::Index(HirIndexExpr {
            receiver: Box::new(ex(HirExprKind::Local(LocalId::new(0)))),
            idx: Box::new(ex(HirExprKind::IntLiteral(0))),
            idx_signedness: Default::default(),
            check: Default::default(),
            len_source: Default::default(),
            bytes: AccessBytes::default(),
        }));
        let f = HirFunction {
            id: FunctionId::new(0),
            name: "main".into(),
            locals: vec![HirLocal {
                id: LocalId::new(0),
                name: "a".into(),
                ty: HirType::Array {
                    elem: Box::new(HirType::I64),
                    size: ArraySize::Static(4),
                },
                ..Default::default()
            }],
            body: HirBlock::new(vec![HirStmt::new(HirStmtKind::Expression(idx), sp())], sp()),
            ..Default::default()
        };
        HirProgram {
            functions: vec![f],
            ..Default::default()
        }
    }

    /// Assert that `edit` moves the fingerprint — that a pass making exactly
    /// that change is not reported as having changed nothing.
    fn moves(what: &str, edit: impl FnOnce(&mut HirProgram)) {
        let base = program();
        let before = fingerprint(&base);
        let mut after = program();
        edit(&mut after);
        assert_ne!(
            before,
            fingerprint(&after),
            "changing {what} left the fingerprint alone — a pass that writes it \
             reads as inert on the very program it changed"
        );
    }

    /// The control: two builds of the same program hash the same, or every
    /// assertion below would pass for free.
    #[test]
    fn test_fingerprint_is_stable_across_two_identical_programs() {
        assert_eq!(fingerprint(&program()), fingerprint(&program()));
    }

    /// And it is stable across repeated calls on one program — the hasher must
    /// not carry state between runs.
    #[test]
    fn test_fingerprint_is_stable_across_repeated_calls() {
        let p = program();
        assert_eq!(fingerprint(&p), fingerprint(&p));
    }

    // ── the expression level ────────────────────────────────────────────────

    /// The bounds verdict is the decision `relational` exists to reach.
    #[test]
    fn test_fingerprint_moves_when_a_bounds_check_is_elided() {
        moves("an index's bounds policy", |p| {
            if let HirStmtKind::Expression(e) = &mut p.functions[0].body.stmts[0].kind {
                if let HirExprKind::Index(i) = &mut e.kind {
                    i.set_check(Stamped::new(
                        BoundsCheckPolicy::Elided,
                        PassId::Range,
                        Reason::StaticRangeBelowLength,
                    ));
                }
            }
        });
    }

    /// The signedness stamp codegen widens against.
    #[test]
    fn test_fingerprint_moves_when_index_signedness_changes() {
        moves("an index's signedness", |p| {
            if let HirStmtKind::Expression(e) = &mut p.functions[0].body.stmts[0].kind {
                if let HirExprKind::Index(i) = &mut e.kind {
                    i.idx_signedness = IndexSignedness::KnownNonNeg;
                }
            }
        });
    }

    /// A rewritten expression is a change even when no decision field moved.
    #[test]
    fn test_fingerprint_moves_when_the_body_is_rewritten() {
        moves("the body's shape", |p| {
            p.functions[0].body.stmts[0].kind =
                HirStmtKind::Expression(ex(HirExprKind::IntLiteral(1)));
        });
    }

    /// A statement removed — what `dce` does.
    #[test]
    fn test_fingerprint_moves_when_a_statement_is_removed() {
        moves("a removed statement", |p| p.functions[0].body.stmts.clear());
    }

    // ── the local level ─────────────────────────────────────────────────────

    /// Where a binding's storage lives is the decision `escape_promote` makes.
    #[test]
    fn test_fingerprint_moves_when_a_local_type_changes() {
        moves("a local's type", |p| {
            p.functions[0].locals[0].ty = HirType::I32;
        });
    }

    /// A local added — what a temp minter does.
    #[test]
    fn test_fingerprint_moves_when_a_local_is_minted() {
        moves("a minted local", |p| {
            p.functions[0].locals.push(HirLocal {
                id: LocalId::new(1),
                name: "t".into(),
                ty: HirType::I64,
                ..Default::default()
            });
        });
    }

    // ── the function level ──────────────────────────────────────────────────

    /// `may_throw` decides whether a call site gets an invoke.
    #[test]
    fn test_fingerprint_moves_when_may_throw_is_stamped() {
        moves("a function's may_throw", |p| {
            p.functions[0].set_escapes(crate::ErrorMask::unnamed());
        });
    }

    /// `uses_arena` decides whether the frame resets an arena at exit.
    #[test]
    fn test_fingerprint_moves_when_uses_arena_is_stamped() {
        moves("a function's uses_arena", |p| {
            p.functions[0].uses_arena = true;
        });
    }

    /// The inline verdict.
    #[test]
    fn test_fingerprint_moves_when_the_inline_hint_changes() {
        moves("a function's inline hint", |p| {
            p.functions[0].inline_hint = InlineHint::Always;
        });
    }

    /// A whole function added — what a monomorphisation or a thunk does.
    #[test]
    fn test_fingerprint_moves_when_a_function_is_added() {
        moves("an added function", |p| {
            p.functions.push(HirFunction {
                id: FunctionId::new(1),
                name: "other".into(),
                ..Default::default()
            });
        });
    }

    // ── the program level: the side tables a body walk cannot see ───────────
    // Each is a decision whose *absence* means the conservative answer, so it
    // lives where no walk over the functions reaches it.

    /// `zero_init`'s table — an allocation that needs no memset.
    #[test]
    fn test_fingerprint_moves_when_the_zero_init_table_changes() {
        moves("the zero-init table", |p| {
            p.requires_zero_init.insert(TypeId::new(1), true);
        });
    }

    /// The non-negativity facts `relational` publishes.
    #[test]
    fn test_fingerprint_moves_when_a_value_is_proven_non_negative() {
        moves("the non-negative table", |p| {
            p.nonneg_values
                .insert(HirNodeId::new(0), Interval::range(0, 7));
        });
    }

    /// The guard intervals `short_trip` reads: a pass that records one has
    /// changed the program as far as the journal is concerned.
    #[test]
    fn test_fingerprint_moves_when_a_loop_guard_is_bounded() {
        moves("the loop-guard table", |p| {
            let operands = crate::GuardOperands {
                lhs: Interval::constant(2),
                rhs: Interval::range(0, 9),
            };
            p.loop_guard_ranges.insert(
                HirNodeId::new(0),
                crate::HirLoopGuardRanges {
                    first_test: operands,
                    every_test: operands,
                },
            );
        });
    }

    /// The layout decision: which owned children live inside their parent.
    #[test]
    fn test_fingerprint_moves_when_a_field_is_inlined() {
        moves("the inlined-field table", |p| {
            p.inline_fields
                .insert(TypeId::new(1), [0u32].into_iter().collect());
        });
    }

    /// A type that declared its layout. The declaration decides both whether
    /// the fields may be permuted and whether the emitted body is packed, so a
    /// cache that reused a build across a change to it would hand the other
    /// side of the boundary a differently-shaped record.
    #[test]
    fn test_fingerprint_moves_when_a_layout_is_declared() {
        moves("the declared-layout table", |p| {
            p.layout_repr.insert(TypeId::new(1), LayoutRepr::C);
        });
    }

    /// And *which* layout it declared: `C` and `CPacked` differ only in the
    /// padding, which is invisible to every Axle-side reader and is exactly
    /// what the other side is counting bytes through.
    #[test]
    fn test_fingerprint_moves_when_a_declared_layout_changes_kind() {
        let with = |repr| {
            let mut p = crate::HirProgram::default();
            p.layout_repr.insert(TypeId::new(1), repr);
            fingerprint(&p)
        };
        assert_ne!(
            with(LayoutRepr::C),
            with(LayoutRepr::CPacked),
            "packed and padded are different records to the other side"
        );
    }

    /// The whole-program flags codegen reads before it emits anything.
    #[test]
    fn test_fingerprint_moves_when_a_program_flag_flips() {
        moves("uses_simd", |p| p.uses_simd = true);
        moves("uses_hash_key", |p| p.uses_hash_key = true);
        moves("uses_arena", |p| p.uses_arena = true);
        moves("uses_exceptions", |p| p.uses_exceptions = true);
    }

    /// A type added to the program.
    #[test]
    fn test_fingerprint_moves_when_a_type_is_registered() {
        moves("a registered type", |p| {
            p.types.push((
                TypeId::new(1),
                HirTypeDef::Alias {
                    name: "A".into(),
                    target: HirType::I64,
                    span: sp(),
                },
            ));
        });
    }

    /// A string interned.
    #[test]
    fn test_fingerprint_moves_when_a_string_is_interned() {
        moves("an interned string", |p| p.strings.push("hello".into()));
    }

    // ── what must NOT move it ───────────────────────────────────────────────

    /// A `HashSet`'s iteration order is not a fact about the program. If it fed
    /// the hasher as it came, every pass would report a change and the tool
    /// would be broken in the opposite direction.
    #[test]
    fn test_fingerprint_ignores_the_iteration_order_of_a_set() {
        let mut a = program();
        let mut b = program();
        for n in [3u32, 1, 2, 9, 4] {
            a.cold_functions.insert(FunctionId::new(n));
        }
        for n in [9u32, 4, 2, 1, 3] {
            b.cold_functions.insert(FunctionId::new(n));
        }
        assert_eq!(
            fingerprint(&a),
            fingerprint(&b),
            "the same set inserted in another order is the same program"
        );
    }

    /// But the *contents* of that set are, or the insensitivity above would be
    /// blindness rather than correctness.
    #[test]
    fn test_fingerprint_still_sees_the_contents_of_a_set() {
        let mut a = program();
        let mut b = program();
        a.cold_functions.insert(FunctionId::new(1));
        b.cold_functions.insert(FunctionId::new(2));
        assert_ne!(fingerprint(&a), fingerprint(&b));
    }

    /// Statement order **is** a fact: two statements swapped is a different
    /// program, and a pass that reorders them changed something.
    #[test]
    fn test_fingerprint_sees_statement_order() {
        let mut a = program();
        a.functions[0]
            .body
            .stmts
            .push(HirStmt::new(HirStmtKind::Break, sp()));
        let mut b = a.clone();
        b.functions[0].body.stmts.reverse();
        assert_ne!(
            fingerprint(&a),
            fingerprint(&b),
            "reordering statements must be visible"
        );
    }

    /// Two adjacent fields must not render as one value another pair also
    /// renders as — the boundary byte `debug_hash` writes is what prevents it.
    #[test]
    fn test_fingerprint_separates_adjacent_fields() {
        let mut a = program();
        let mut b = program();
        a.functions[0].name = "ab".into();
        b.functions[0].name = "a".into();
        b.functions[0].locals[0].name = "b".into();
        assert_ne!(
            fingerprint(&a),
            fingerprint(&b),
            "`ab` and `a` + `b` must not hash alike"
        );
    }

    /// An empty program hashes without panicking, and differs from a non-empty
    /// one.
    #[test]
    fn test_fingerprint_handles_an_empty_program() {
        let empty = HirProgram::default();
        assert_ne!(fingerprint(&empty), fingerprint(&program()));
    }

    /// Rewriting an interned literal in place keeps the count, so only its
    /// bytes can tell the two programs apart.
    #[test]
    fn test_fingerprint_moves_when_a_string_literal_is_rewritten_in_place() {
        let mut a = program();
        let mut b = program();
        a.strings.push("alpha".into());
        b.strings.push("omega".into());
        assert_ne!(fingerprint(&a), fingerprint(&b));
    }
}
