//! Stamp the `readonly` / `writeonly` / `nocapture` bits of
//! `HirParameter.abi_attrs` — three sound facts codegen lowers to LLVM parameter
//! attributes, all computed by one read-only walk of each function body.
//!
//! - **`readonly`** — no write lvalue roots at the parameter (`p.f = …`, `p[i] = …`,
//!   `*p = …`, `p.f++`, an array op into `p`) **and** the pointer never escapes: a
//!   captured copy could be written through an alias later.
//! - **`writeonly`** — the mirror, mutually exclusive with `readonly`: a write roots
//!   at the parameter, no read of its pointee, no capture. Only a **direct** store is
//!   read-free; a deeper write (`p.a.b = …`) may load an intermediate pointer, so it
//!   counts as a read. A **dynamic array `T[]`** is excluded outright — codegen's
//!   `Checked` guard loads the length header *through* the parameter, a read the HIR
//!   does not carry (a static `T[N]` stays eligible).
//! - **`nocapture`** — the pointer reaches no escaping position (returned, thrown,
//!   stored, passed, spawned, captured, `&p`) and its type is an escapable-ref shape;
//!   `Array` / `Function` / `Future` / `Ptr` are excluded, their capture
//!   semantics the attribute would misstate.
//!
//! A wrong bit is a silent miscompile (a deleted store, a dropped load, a
//! reused live allocation), so any unmodelled use defaults to the disqualifying
//! case. The one clean use is a load *through* it or a comparison; `&p.f` /
//! `&p[i]` do not, an interior address carrying the parameter's provenance to a
//! write this walk never sees.
//!
//! The escape half is the shared [`capture_channels`] walk — the same walk as
//! `captured_params`, which `hir_passes::param_rc_convention` reads, so the
//! two cannot drift — and it carries the one call the language writes *without*
//! its receiver: `super(args)`, whose base constructor writes through a `self`
//! no argument list mentions.
//!
//! A write whose base does not root to a single parameter (pointer arithmetic,
//! an indirect receiver) is the write-side mirror — every parameter feeding the
//! base is marked `written` + `read`, so it can only lose a bit, never keep a
//! false one.
//!
//! The bits are **never** derived from `OwnershipKind::Borrowed` (not enforced
//! read-only — `self` is `Borrowed` yet a method writes `this.field`).
//!
//! A struct parameter handed over as [`ParamPassing::ByReadOnlyAddress`] is the
//! one place the verdict is not re-derived from the escape walk: the pointer
//! addresses storage no one writes for the call, and `hir_passes::param_passing`
//! admitted the parameter only after proving the body writes none of it and lends
//! none of it.
//! Here the write walk can only withdraw `readonly`, never grant it.
//!
//! Native (`@link(symbol = …)`) and machines are skipped: a foreign
//! body's behaviour is unknown, and a machine is a resume function whose
//! parameters are frame fields.
//!
//! Every pointer parameter files one decision-journal line per attribute asked
//! of it: the rule that earned the bit, or the first premise it lacked
//! ([`verdict`], [`journal`]). The verdict is one value the stamp and the line
//! both read.
//!
//! Entry: the built HIR after drop-insertion / machine lowering. Exit: every
//! `HirParameter.abi_attrs.{readonly, writeonly, nocapture}` stamped.

use std::collections::HashSet;

use axle_hir::program::HirProgram;
use axle_hir::visitor::HirVisit;

use axle_sema_facts::ownership::param::capture::capture_channels;

use super::param_abi_attrs::{param_lowers_to_pointer, AbiTypeIds};
use super::param_ref_walk::ParamAccessWalk;

use verdict::{ParamSite, ParamUse};

mod journal;
#[cfg(test)]
mod journal_tests;
mod verdict;

/// Stamp `abi_attrs.{readonly, writeonly, nocapture}` on every parameter
/// of every user function in `program`.
pub(crate) fn run(program: &mut HirProgram) {
    let abi_ids = AbiTypeIds::of(program);
    for f in program.functions.iter_mut() {
        // A foreign body (native FFI) could write through or capture any
        // argument; a machine takes its frame as its one parameter.
        // Both are unanalysable here — leave the bits false (conservative).
        if f.is_native || f.is_machine() {
            continue;
        }

        let self_id = f.receiver_param();

        // The capture walk is the source the refcount convention also reads;
        // the walk below computes only `read` / `written`. Its channels are
        // keyed by exactly the captured set.
        let channels = capture_channels(&f.body, self_id);
        let mut walk = ParamAccessWalk {
            written: HashSet::new(),
            read: HashSet::new(),
            self_id,
        };
        walk.visit_block(&f.body);

        for p in f.params.iter_mut() {
            let usage = ParamUse {
                passing: p.passing,
                is_pointer: p.passing.is_through_pointer()
                    || param_lowers_to_pointer(&p.ty, &abi_ids),
                kept_by: channels.get(&p.id).copied(),
                written: walk.written.contains(&p.id),
                read: walk.read.contains(&p.id),
                dynamic_array: p.ty.is_dynamic_array(),
                escapable_ref: p.ty.is_escapable_ref(),
            };
            let claims = usage.claims();
            p.set_abi_attrs(claims.abi_attrs(p.abi_attrs));
            claims.file(&ParamSite {
                function: f.id,
                function_name: &f.name,
                parameter: &p.name,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, ParamId, TypeId};
    use axle_hir_core::ops::{ArithOp, IncDecOp};
    use axle_hir_core::positions::FieldIndex;
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{AccessBytes, HirLenSource, ParamPassing};

    use axle_hir::expr::{
        HirAssignExpr, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirFieldExpr,
        HirIncDecExpr, HirLValue,
    };
    use axle_hir::program::{HirFunction, HirParameter};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use axle_sema_facts::ownership::param::capture::captured_params;

    use super::*;
    use crate::tests::analyze_code;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn ptr_ty() -> axle_hir_core::ty::HirType {
        HirType::HeapOwned(Box::new(HirType::User(TypeId::new(1))))
    }

    fn ex(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), sp(), ptr_ty(), kind)
    }

    fn param(id: u32) -> HirExpr {
        ex(HirExprKind::Param(ParamId::new(id)))
    }

    fn self_ref() -> HirExpr {
        ex(HirExprKind::SelfExpr)
    }

    fn int(n: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::IntLiteral(n),
        )
    }

    fn field(recv: HirExpr) -> HirExpr {
        ex(HirExprKind::Field(HirFieldExpr {
            receiver: Box::new(recv),
            index: FieldIndex::new(0),
            origin: TypeId::new(1),
            load_attrs: Default::default(),
            bytes: AccessBytes::default(),
            receiver_storage: Default::default(),
        }))
    }

    fn field_lv(recv: HirExpr) -> HirLValue {
        HirLValue::Field {
            receiver: Box::new(recv),
            index: FieldIndex::new(0),
            origin: TypeId::new(1),
            bytes: AccessBytes::default(),
        }
    }

    fn index_lv(recv: HirExpr) -> HirLValue {
        HirLValue::Index {
            receiver: Box::new(recv),
            idx: Box::new(int(0)),
            idx_signedness: Default::default(),
            check: Default::default(),
            len_source: HirLenSource::Unknown,
            bytes: AccessBytes::default(),
        }
    }

    fn assign(target: HirLValue, value: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::Expression(ex(HirExprKind::Assign(HirAssignExpr {
                target,
                value: Box::new(value),
            }))),
            sp(),
        )
    }

    fn incdec(target: HirLValue) -> HirStmt {
        HirStmt::new(
            HirStmtKind::Expression(ex(HirExprKind::IncDec(HirIncDecExpr {
                exactness: Default::default(),
                target,
                op: IncDecOp::PostInc,
            }))),
            sp(),
        )
    }

    /// `lhs + rhs` — a computed value that does not root to a single
    /// parameter, standing in for an (untypeable) pointer
    /// arithmetic write base.
    fn arith(lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        ex(HirExprKind::ArithBinary(axle_hir::expr::HirArithBinary {
            div: Default::default(),
            op: ArithOp::Add,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: HirType::I32,
            signedness: Default::default(),
            exactness: Default::default(),
        }))
    }

    fn call_of(args: Vec<HirExpr>) -> HirExpr {
        ex(HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(0)),
            args,
            callee_span: sp(),
            effect: Default::default(),
        }))
    }

    fn ret(e: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Return(Some(e)), sp())
    }

    fn expr_stmt(e: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(e), sp())
    }

    /// The three per-parameter facts `run` reads together: the local
    /// `written` / `read` from [`ParamAccessWalk`] plus the shared `captured` set,
    /// bundled so a test asserts the full picture the pass sees.
    struct WalkResult {
        written: HashSet<ParamId>,
        read: HashSet<ParamId>,
        captured: HashSet<ParamId>,
    }

    /// Run the writes-through walk and the shared capture walk over `stmts`;
    /// `self_id` names the `self` receiver when present.
    fn walk(stmts: Vec<HirStmt>, self_id: Option<ParamId>) -> WalkResult {
        let block = HirBlock::new(stmts, sp());
        let mut w = ParamAccessWalk {
            written: HashSet::new(),
            read: HashSet::new(),
            self_id,
        };
        w.visit_block(&block);
        WalkResult {
            written: w.written,
            read: w.read,
            captured: captured_params(&block, self_id),
        }
    }

    // ── writes-through (readonly) negatives, one per write shape ──────────

    #[test]
    fn test_walk_field_store_marks_written_not_captured() {
        // `p.f = 5` writes through `p` (not readonly) but does not
        // capture its pointer (still nocapture-eligible).
        let w = walk(vec![assign(field_lv(param(0)), int(5))], None);
        assert!(w.written.contains(&ParamId::new(0)));
        assert!(!w.captured.contains(&ParamId::new(0)));
    }

    #[test]
    fn test_walk_index_store_marks_written() {
        // `p[0] = 5` writes through `p`.
        let w = walk(vec![assign(index_lv(param(0)), int(5))], None);
        assert!(w.written.contains(&ParamId::new(0)));
    }

    #[test]
    fn test_walk_deref_store_marks_written() {
        // `*p = 5` writes through `p`.
        let w = walk(
            vec![assign(HirLValue::Deref(Box::new(param(0))), int(5))],
            None,
        );
        assert!(w.written.contains(&ParamId::new(0)));
    }

    #[test]
    fn test_walk_field_incdec_marks_written() {
        // `p.f++` reads-modifies-writes through `p`.
        let w = walk(vec![incdec(field_lv(param(0)))], None);
        assert!(w.written.contains(&ParamId::new(0)));
    }

    #[test]
    fn test_walk_self_field_store_marks_written() {
        // `self.f = 5` — the receiver `self` (param 0) is written through.
        let w = walk(
            vec![assign(field_lv(self_ref()), int(5))],
            Some(ParamId::new(0)),
        );
        assert!(w.written.contains(&ParamId::new(0)));
    }

    #[test]
    fn test_walk_nested_field_store_roots_to_param() {
        // `p.a.b = 5` writes through `p` (the root of the projection).
        let w = walk(vec![assign(field_lv(field(param(0))), int(5))], None);
        assert!(w.written.contains(&ParamId::new(0)));
    }

    // ── computed write base (readonly/writeonly backstop) ────────────────

    #[test]
    fn test_walk_computed_write_base_marks_written_and_read() {
        // `(p + off).f = 5` writes through a COMPUTED base not rooted to a
        // single parameter. `captured_params` absorbs `p` as an arithmetic
        // operand (not captured), so without the write-side backstop `p` is
        // neither `written` nor `captured` → a false `readonly` letting `-O2`
        // delete the store. The backstop marks it both `written` and `read`.
        let base = arith(param(0), int(8));
        let w = walk(vec![assign(field_lv(base), int(5))], None);
        assert!(
            w.written.contains(&ParamId::new(0)),
            "a computed write base must mark its parameter written"
        );
        assert!(
            w.read.contains(&ParamId::new(0)),
            "a computed write base is conservatively read too"
        );
        // The shared capture walk cannot see this leak — it is why the
        // written/read backstop is load-bearing, not redundant with capture.
        assert!(
            !w.captured.contains(&ParamId::new(0)),
            "arithmetic operand is not captured — the backstop is what protects the attribute"
        );
    }

    #[test]
    fn test_walk_computed_write_base_of_self_marks_receiver() {
        // `(self + off).f = 5` — the computed base carries the receiver, which
        // must be poisoned like any other feeding parameter.
        let base = arith(self_ref(), int(8));
        let w = walk(vec![assign(field_lv(base), int(5))], Some(ParamId::new(0)));
        assert!(
            w.written.contains(&ParamId::new(0)),
            "a computed self write base marks the receiver written"
        );
        assert!(
            w.read.contains(&ParamId::new(0)),
            "a computed self write base marks the receiver read"
        );
    }

    // ── capture (nocapture) negatives ────────────────────────────────────

    #[test]
    fn test_walk_return_marks_captured_not_written() {
        // `return p` captures `p` (not nocapture) without writing it.
        let w = walk(vec![ret(param(0))], None);
        assert!(w.captured.contains(&ParamId::new(0)));
        assert!(!w.written.contains(&ParamId::new(0)));
    }

    #[test]
    fn test_walk_store_param_into_field_marks_captured() {
        // `q.f = p` stores `p`'s pointer into `q`'s field → `p` captured;
        // `q` (the write base) is the one written through.
        let w = walk(vec![assign(field_lv(param(1)), param(0))], None);
        assert!(w.captured.contains(&ParamId::new(0)));
        assert!(w.written.contains(&ParamId::new(1)));
        assert!(!w.written.contains(&ParamId::new(0)));
    }

    #[test]
    fn test_walk_call_argument_marks_captured() {
        // `foo(p)` — a callee may retain `p`, so it is captured.
        let w = walk(vec![expr_stmt(call_of(vec![param(0)]))], None);
        assert!(w.captured.contains(&ParamId::new(0)));
    }

    #[test]
    fn test_walk_addrof_marks_captured() {
        // `&p` lets the address escape.
        let w = walk(
            vec![expr_stmt(ex(HirExprKind::AddrOf(Box::new(param(0)))))],
            None,
        );
        assert!(w.captured.contains(&ParamId::new(0)));
    }

    #[test]
    fn test_walk_copy_into_local_marks_captured() {
        // `q = p` copies the pointer into a local we do not track; the
        // local could later be written through or escape → captured.
        let w = walk(
            vec![assign(HirLValue::Local(LocalId::new(3)), param(0))],
            None,
        );
        assert!(w.captured.contains(&ParamId::new(0)));
    }

    // ── clean parameter (both bits eligible) ─────────────────────────────

    #[test]
    fn test_walk_field_read_is_clean() {
        // Reading `p.f` loads through `p` — neither written nor captured.
        let w = walk(vec![expr_stmt(field(param(0)))], None);
        assert!(!w.written.contains(&ParamId::new(0)));
        assert!(!w.captured.contains(&ParamId::new(0)));
    }

    #[test]
    fn test_walk_field_read_of_self_is_clean() {
        // A getter body `self.f` reads through `self` — clean.
        let w = walk(vec![ret(field(self_ref()))], Some(ParamId::new(0)));
        assert!(!w.written.contains(&ParamId::new(0)));
        assert!(!w.captured.contains(&ParamId::new(0)));
    }

    #[test]
    fn test_walk_local_only_param_is_clean() {
        // A parameter never mentioned stays clean.
        let w = walk(vec![expr_stmt(int(1))], None);
        assert!(w.written.is_empty());
        assert!(w.captured.is_empty());
    }

    // ── read set (writeonly) ─────────────────────────────────────────────

    #[test]
    fn test_walk_direct_field_store_is_not_read() {
        // `p.f = 5` writes but does not read `p`'s pointee — writeonly-eligible.
        let w = walk(vec![assign(field_lv(param(0)), int(5))], None);
        assert!(w.written.contains(&ParamId::new(0)));
        assert!(!w.read.contains(&ParamId::new(0)));
    }

    #[test]
    fn test_walk_direct_index_store_is_not_read() {
        // `p[0] = 5` — a direct buffer store, read-free.
        let w = walk(vec![assign(index_lv(param(0)), int(5))], None);
        assert!(w.written.contains(&ParamId::new(0)));
        assert!(!w.read.contains(&ParamId::new(0)));
    }

    #[test]
    fn test_walk_field_read_marks_read() {
        // Reading `p.f` loads `p`'s pointee → read (not writeonly-eligible).
        let w = walk(vec![expr_stmt(field(param(0)))], None);
        assert!(w.read.contains(&ParamId::new(0)));
        assert!(!w.written.contains(&ParamId::new(0)));
    }

    #[test]
    fn test_walk_deep_field_store_marks_read() {
        // `p.a.b = 5` projects through `p.a`, which may load an intermediate
        // pointer → conservatively read, so not writeonly.
        let w = walk(vec![assign(field_lv(field(param(0))), int(5))], None);
        assert!(w.written.contains(&ParamId::new(0)));
        assert!(w.read.contains(&ParamId::new(0)));
    }

    #[test]
    fn test_walk_field_incdec_marks_read() {
        // `p.f++` reads the pointee before writing → read + written.
        let w = walk(vec![incdec(field_lv(param(0)))], None);
        assert!(w.written.contains(&ParamId::new(0)));
        assert!(w.read.contains(&ParamId::new(0)));
    }

    // ── end-to-end stamping through the real analyses pipeline ───────────

    fn func_named<'a>(p: &'a HirProgram, name: &str) -> &'a axle_hir::program::HirFunction {
        p.functions
            .iter()
            .find(|f| f.name == name || f.name.ends_with(name))
            .expect("test function present in lowered program")
    }

    #[test]
    fn test_run_getter_self_is_readonly_and_nocapture() {
        // A method reading only `self.v` earns both bits on `self`.
        let src = "class Box { pub(file) v : i32,\n  Box(v : i32) { self.v = v; }\n  fn get(self) : i32 { return self.v; } }";
        let hir = analyze_code(src).expect("getter class compiles");
        let get = func_named(&hir, "get");
        let recv = &get.params[0].abi_attrs;
        assert!(recv.readonly, "a read-only receiver must be `readonly`");
        assert!(
            recv.nocapture,
            "a non-escaping receiver must be `nocapture`"
        );
    }

    #[test]
    fn test_run_mutator_self_is_not_readonly_but_nocapture() {
        // A method writing `self.v` loses `readonly` but keeps `nocapture`
        // (the receiver pointer never escapes).
        let src = "class Box { pub(file) v : i32,\n  Box(v : i32) { self.v = v; }\n  fn set(mut self, n : i32) { self.v = n; } }";
        let hir = analyze_code(src).expect("mutator class compiles");
        let set = func_named(&hir, "set");
        let recv = &set.params[0].abi_attrs;
        assert!(!recv.readonly, "a written receiver must not be `readonly`");
        assert!(recv.nocapture, "a non-escaping receiver stays `nocapture`");
    }

    #[test]
    fn test_run_passed_param_is_not_nocapture() {
        // `caller` forwards `p` to `sink`; a callee may retain it, so
        // `caller`'s `p` is neither `readonly` nor `nocapture`, while
        // `sink`'s read-only `p` earns both.
        let src = "fn sink(p : Box) : i32 { return p.v; }\nfn caller(p : Box) : i32 { return sink(p); }\nclass Box { pub(file) v : i32, Box(v : i32) { self.v = v; } }";
        let hir = analyze_code(src).expect("forwarding program compiles");
        let sink = func_named(&hir, "sink");
        assert!(sink.params[0].abi_attrs.readonly);
        assert!(sink.params[0].abi_attrs.nocapture);
        let caller = func_named(&hir, "caller");
        assert!(!caller.params[0].abi_attrs.nocapture);
        assert!(!caller.params[0].abi_attrs.readonly);
    }

    #[test]
    fn test_run_dynamic_array_writer_is_not_writeonly() {
        // A dynamic-array writer is written (so not `readonly`) but must
        // NOT be `writeonly`: codegen's `Checked` bounds guard loads the
        // length header through the pointer — a read the HIR never carries.
        let src = "fn fill(mut a : i32[]) { a[0] = 42; }";
        let hir = analyze_code(src).expect("array writer compiles");
        let fill = func_named(&hir, "fill");
        let a = &fill.params[0].abi_attrs;
        assert!(
            !a.writeonly,
            "a dynamic-array param has a hidden length-load, never `writeonly`"
        );
        assert!(!a.readonly, "a written param must not be `readonly`");
    }

    #[test]
    fn test_run_class_out_param_is_writeonly() {
        // A class out-param written field-by-field with no read of its
        // pointee earns `writeonly` — a direct field store computes the
        // address by GEP with no load through the pointer.
        let src = "class Pt {\n  pub(file) x : i32,\n  pub(file) y : i32,\n  Pt(x : i32, y : i32) { self.x = x; self.y = y; }\n}\nfn init(mut p : Pt) { p.x = 1; p.y = 2; }";
        let hir = analyze_code(src).expect("class out-param writer compiles");
        let init = func_named(&hir, "init");
        let p = &init.params[0].abi_attrs;
        assert!(
            p.writeonly,
            "a write-only class out-param must be `writeonly`"
        );
        assert!(!p.readonly, "a written param must not be `readonly`");
    }

    #[test]
    fn test_run_array_reader_is_not_writeonly() {
        // A helper that reads its array parameter is `readonly`, never
        // `writeonly`.
        let src = "fn peek(a : i32[]) : i32 { return a[0]; }";
        let hir = analyze_code(src).expect("array reader compiles");
        let peek = func_named(&hir, "peek");
        let a = &peek.params[0].abi_attrs;
        assert!(!a.writeonly, "a read param must not be `writeonly`");
        assert!(a.readonly, "a read-only param must be `readonly`");
    }

    #[test]
    fn test_run_interior_address_of_param_is_not_readonly() {
        // `&buffer[off]` handed to a callee that stores through it: the write
        // happens in the CALLEE, so no write lvalue roots at `buffer` here and
        // the writes-through walk sees nothing. The address-of is the only
        // evidence, and it must be enough — the `core::bytes::putStr` shape,
        // whose `readonly` reached a `memcpy` destination declaring
        // `writeonly` (`memory(none)`): permission to delete the copy.
        let src = "fn sink(d : ptr<i8>) : void { unsafe { d[0] = 1 as i8; } }\n\
                   pub fn put(buffer : ptr<i8>, off : i64) : void { unsafe { sink((&buffer[off]) as ptr<i8>); } }";
        let hir = analyze_code(src).expect("interior address-of program compiles");
        let put = func_named(&hir, "put");
        let buf = &put.params[0].abi_attrs;
        assert!(
            !buf.readonly,
            "a parameter whose interior address escapes is never `readonly`"
        );
        assert!(
            !buf.writeonly,
            "the same escape withholds `writeonly` — the callee may read too"
        );
    }

    #[test]
    fn test_run_rmw_receiver_is_not_writeonly() {
        // A read-modify-write of `self.n` reads the pointee, so the
        // receiver is neither `readonly` (it writes) nor `writeonly` (it
        // reads).
        let src = "class Box { n : i32,\n  Box() { self.n = 0; }\n  fn bump(mut self) { self.n = self.n + 1; } }";
        let hir = analyze_code(src).expect("rmw class compiles");
        let bump = func_named(&hir, "bump");
        let recv = &bump.params[0].abi_attrs;
        assert!(
            !recv.writeonly,
            "a param whose pointee is read is not `writeonly`"
        );
        assert!(!recv.readonly, "a written receiver is not `readonly`");
    }

    /// Whether the receiver of the function named `name` carries `nocapture`.
    fn receiver_is_nocapture(program: &HirProgram, name: &str) -> bool {
        let function = func_named(program, name);
        let receiver = function
            .receiver_param()
            .expect("a constructor carries its receiver");
        function
            .params
            .iter()
            .find(|p| p.id == receiver)
            .expect("the receiver is one of the parameters")
            .abi_attrs
            .nocapture
    }

    /// `super(x)` writes through the derived constructor's `self`, and no
    /// argument names that `self`, so the derived receiver is captured. Without
    /// the `super` edge in the capture walk the receiver would read `nocapture`.
    #[test]
    fn test_run_super_call_captures_the_derived_receiver() {
        let src = "class Base {\n  n : i32,\n  Base(x : i32) { self.n = x; }\n}\nclass Derived extends Base {\n  m : i32,\n  Derived(x : i32) { super(x); self.m = x; }\n}";
        let hir = crate::tests::analyze_code_uninlined(src);
        assert!(
            !receiver_is_nocapture(&hir, "Derived::__ctor"),
            "the base constructor writes through the derived `self` via `super`, so it is captured"
        );
    }

    /// Run the pass over one function whose parameter is handed over as
    /// `passing`, with `body` as the function's body.
    fn run_read_only_address(passing: ParamPassing, body: Vec<HirStmt>) -> HirProgram {
        let mut program = HirProgram::new();
        program.push_function(HirFunction {
            name: "f".into(),
            params: vec![HirParameter {
                id: ParamId::new(0),
                name: "p".into(),
                ty: ptr_ty(),
                passing,
                ..Default::default()
            }],
            body: HirBlock::new(body, sp()),
            ..Default::default()
        });
        run(&mut program);
        program
    }

    /// A read-only address parameter is granted `readonly` even though its
    /// ownership is not what decides the bit.
    #[test]
    fn test_run_read_only_address_parameter_is_readonly() {
        let program = run_read_only_address(
            ParamPassing::ByReadOnlyAddress,
            vec![expr_stmt(field(param(0)))],
        );
        assert!(program.functions[0].params[0].abi_attrs.readonly);
    }

    /// The write walk can only withdraw `readonly` from a read-only address
    /// parameter: a write rooting at the parameter takes the bit away.
    #[test]
    fn test_run_read_only_address_parameter_written_in_body_is_not_readonly() {
        let program = run_read_only_address(
            ParamPassing::ByReadOnlyAddress,
            vec![assign(field_lv(param(0)), int(5))],
        );
        assert!(!program.functions[0].params[0].abi_attrs.readonly);
    }
}
