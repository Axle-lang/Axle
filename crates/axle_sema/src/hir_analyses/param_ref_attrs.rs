//! Stamp the `readonly` / `nocapture` bits of `HirParameter.abi_attrs`.
//!
//! Two sound facts codegen lowers to LLVM parameter attributes, both
//! computed by one read-only walk of each function body:
//!
//! - **`readonly`** — the function never writes to memory *through this
//!   pointer argument*. Proved when a writes-through walk finds no write
//!   lvalue rooted at the parameter (`p.f = …`, `p[i] = …`, `*p = …`,
//!   `p.f++`, an `ArrayFill`/`ArrayCopy` into `p`) **and** the pointer
//!   never escapes: a captured copy could be written through an alias
//!   later in the body (`other.f = p; other.f.x = …`), which *would*
//!   write through `p`, so a captured parameter is never `readonly`.
//! - **`nocapture`** — no copy of the pointer outlives the call. Proved
//!   when the parameter's pointer never reaches an escaping position and
//!   its type is an escapable-ref shape (`is_escapable_ref`); `Array` /
//!   `Function` / `Task` / `Future` / `Ptr` are excluded, their capture
//!   semantics the attribute would misstate.
//!
//! ## Soundness by construction (the miscompile guard)
//!
//! A wrong `readonly` lets `-O2` delete a store; a wrong `nocapture`
//! lets it reuse a still-live allocation — both silent miscompiles. The
//! walk is therefore a conservative over-approximation of "escapes" and
//! "written-through": the **only** parameter use that leaves a pointer
//! provably clean is a load *through* it (a read `Field` / `Index` /
//! `Deref` receiver) or a comparison. *Every other* syntactic occurrence
//! of the bare parameter — a call argument, a store, a return, an
//! aggregate element, a copy into a local, `&p`, a `spawn`, a closure
//! capture — marks it captured (and, for a direct write lvalue rooted at
//! it, written). A parameter reaching the generic descent as a bare
//! reference is captured by the backstop arm, so an unmodelled leak
//! defaults to "captured", never to a false attribute. The bits are
//! **never** derived from `OwnershipKind::Borrowed` (not enforced
//! read-only — `self` is `Borrowed` yet a method writes `this.field`).
//!
//! Native (`@link_name`) and `async`-lowered functions are skipped: a
//! foreign body's behaviour is unknown, and an async body is a coroutine
//! state machine whose parameters are frame fields — the
//! pointer-argument reasoning does not hold there.
//!
//! Entry: the built HIR after drop-insertion / async lowering. Exit:
//! every `HirParameter.abi_attrs.readonly` / `nocapture` stamped.

use super::param_abi_attrs::{param_lowers_to_pointer, pointer_class_ids};
use crate::hir_checks::ownership::borrow_escape::is_escapable_ref;
use axle_hir::naming::SELF_PARAM_NAME;
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{HirExpr, HirExprKind, HirLValue, HirProgram, HirStmt, HirStmtKind};
use std::collections::HashSet;

/// Stamp `abi_attrs.readonly` / `abi_attrs.nocapture` on every parameter
/// of every user function in `program`.
pub(crate) fn run(program: &mut HirProgram) {
    let handle_ids = program.stdlib_handle_classes.clone();
    let class_ptr_ids = pointer_class_ids(program, &handle_ids);
    for f in program.functions.iter_mut() {
        // A foreign body (native FFI) could write through or capture any
        // argument; an async body is a coroutine machine after lowering.
        // Both are unanalysable here — leave the bits false (conservative).
        if f.is_native || f.is_async || f.async_frame.is_some() {
            continue;
        }
        let self_id = f
            .params
            .first()
            .filter(|p| p.name == SELF_PARAM_NAME)
            .map(|p| p.id.0);
        let mut walk = RefWalk {
            written: HashSet::new(),
            captured: HashSet::new(),
            self_id,
        };
        walk.visit_block(&f.body);
        for p in f.params.iter_mut() {
            let is_ptr = param_lowers_to_pointer(&p.ty, &class_ptr_ids, &handle_ids);
            let captured = walk.captured.contains(&p.id.0);
            let written = walk.written.contains(&p.id.0);
            p.abi_attrs.readonly = is_ptr && !captured && !written;
            p.abi_attrs.nocapture = is_ptr && is_escapable_ref(&p.ty) && !captured;
        }
    }
}

/// One body walk collecting, per parameter id, the two disqualifying
/// facts: `written` (a write lvalue rooted at the parameter) and
/// `captured` (the pointer value reaches any position that is not a
/// pure load-through / comparison).
struct RefWalk {
    /// Parameter ids (`ParamId.0`) whose pointee is written through a
    /// direct write lvalue in the body — disqualifies `readonly`.
    written: HashSet<u32>,
    /// Parameter ids whose pointer value reaches an escaping / opaque
    /// position — disqualifies both `nocapture` and `readonly`.
    captured: HashSet<u32>,
    /// The receiver parameter id (`self`), when this function is a
    /// method / constructor — so a bare `SelfExpr` roots like `Param`.
    self_id: Option<u32>,
}

impl RefWalk {
    /// `e` is used in a load-through / comparison position: dereferencing
    /// or comparing the pointer does not leak it. A bare (or cast)
    /// parameter receiver is absorbed; any other shape descends so a
    /// nested leak is still seen.
    fn read_use(&mut self, e: &HirExpr) {
        match &e.kind {
            HirExprKind::Param(_) | HirExprKind::SelfExpr => {}
            HirExprKind::Cast(c) => self.read_use(&c.expr),
            _ => self.visit_expr(e),
        }
    }

    /// A cast reached in a leaking position: if it roots to a parameter
    /// the pointer's identity leaves through the cast (captured); else
    /// descend to find a nested leak.
    fn cast_use(&mut self, inner: &HirExpr) {
        match self.value_root(inner) {
            Some(p) => {
                self.captured.insert(p);
            }
            None => self.visit_expr(inner),
        }
    }

    /// `e` is the base an lvalue writes through. Root it to a parameter
    /// (marking `written`), then treat it as a read receiver so a bare
    /// base is absorbed and a computed base's nested reads/leaks descend.
    fn write_base(&mut self, e: &HirExpr) {
        if let Some(p) = self.write_base_root(e) {
            self.written.insert(p);
        }
        self.read_use(e);
    }

    /// The parameter a bare value expression *is* — peeling only casts,
    /// which preserve the pointer's identity. `None` for any expression
    /// that produces a fresh / projected value.
    fn value_root(&self, e: &HirExpr) -> Option<u32> {
        match &e.kind {
            HirExprKind::Param(id) => Some(id.0),
            HirExprKind::SelfExpr => self.self_id,
            HirExprKind::Cast(c) => self.value_root(&c.expr),
            _ => None,
        }
    }

    /// The parameter an lvalue base writes *through* — peeling the read
    /// projection chain (`p.a.b[i]` roots to `p`). `None` when the write
    /// goes through a computed pointer (a call result, a local), which is
    /// not a write through any parameter.
    fn write_base_root(&self, e: &HirExpr) -> Option<u32> {
        match &e.kind {
            HirExprKind::Param(id) => Some(id.0),
            HirExprKind::SelfExpr => self.self_id,
            HirExprKind::Field(f) | HirExprKind::SafeField(f) => self.write_base_root(&f.receiver),
            HirExprKind::Index(i) => self.write_base_root(&i.receiver),
            HirExprKind::Deref(inner) => self.write_base_root(inner),
            HirExprKind::TupleAccess { base, .. } => self.write_base_root(base),
            HirExprKind::Cast(c) => self.write_base_root(&c.expr),
            _ => None,
        }
    }
}

impl HirVisit for RefWalk {
    fn visit_expr(&mut self, expr: &HirExpr) {
        use HirExprKind as K;
        match &expr.kind {
            // A bare reference read reaching the generic path leaks the
            // pointer through a non-read position → captured (the backstop
            // that keeps the over-approximation sound).
            K::Param(id) => {
                self.captured.insert(id.0);
            }
            K::SelfExpr => {
                if let Some(s) = self.self_id {
                    self.captured.insert(s);
                }
            }
            // Load-through / comparison positions: absorb a bare receiver.
            K::Field(f) | K::SafeField(f) => self.read_use(&f.receiver),
            K::Index(i) => {
                self.read_use(&i.receiver);
                self.read_use(&i.idx);
            }
            K::Deref(inner) => self.read_use(inner),
            K::TupleAccess { base, .. } => self.read_use(base),
            K::ArithBinary(b) => {
                self.read_use(&b.lhs);
                self.read_use(&b.rhs);
            }
            K::CmpBinary(b) => {
                self.read_use(&b.lhs);
                self.read_use(&b.rhs);
            }
            K::LogicBinary(b) => {
                self.read_use(&b.lhs);
                self.read_use(&b.rhs);
            }
            K::BitBinary(b) => {
                self.read_use(&b.lhs);
                self.read_use(&b.rhs);
            }
            K::RangeBinary(r) => {
                self.read_use(&r.lo);
                self.read_use(&r.hi);
            }
            K::Unary(u) => self.read_use(&u.operand),
            K::TypeCheck(t) => self.read_use(&t.expr),
            K::Cast(c) => self.cast_use(&c.expr),
            // Direct writes: root the target base to a parameter
            // (`written`); the RHS descends and leaks like any value.
            K::Assign(a) => {
                self.visit_lvalue(&a.target);
                self.visit_expr(&a.value);
            }
            K::Compound(c) => {
                self.visit_lvalue(&c.target);
                self.visit_expr(&c.value);
            }
            K::IncDec(d) => self.visit_lvalue(&d.target),
            // A capturing closure moves its captured bindings into a heap /
            // stack environment; a captured PARAMETER's pointer escapes the
            // frame, so mark it captured (never readonly / nocapture). A
            // captured local is irrelevant to parameter attributes.
            K::Closure(c) => {
                for cap in &c.captures {
                    match cap.source {
                        axle_hir::CaptureSource::Param(pid) => {
                            self.captured.insert(pid.0);
                        }
                        axle_hir::CaptureSource::SelfRecv => {
                            if let Some(s) = self.self_id {
                                self.captured.insert(s);
                            }
                        }
                        axle_hir::CaptureSource::Local(_) => {}
                    }
                }
            }
            // Leaves carrying no parameter reference: a `Lambda` / `FnValue`
            // is a hoisted-body reference with no enclosing parameter, and an
            // `EnvCapture` reads the closure environment inside the hoisted
            // body — never a parameter of the analysed function.
            K::IntLiteral(_)
            | K::FloatLiteral(_)
            | K::BoolLiteral(_)
            | K::CharLiteral(_)
            | K::StringLiteral(_)
            | K::NullLiteral
            | K::Local(_)
            | K::Global(_)
            | K::ScopedPath { .. }
            | K::Lambda(_)
            | K::FnValue(_)
            | K::EnvCapture(_)
            | K::Error => {}
            // Every other form is a leaking value position: descend
            // generically so a bare / cast parameter in any child is
            // captured by the arms above. Enumerated (no wildcard) so a
            // NEW variant — especially a new write / leak shape — breaks
            // the build and forces a conscious read-vs-leak decision.
            K::EnumCtor { .. }
            | K::Call(_)
            | K::StackAlloc(_)
            | K::ArenaAlloc(_)
            | K::HeapAlloc(_)
            | K::SharedAlloc(_)
            | K::MallocArray(_)
            | K::StructInit(_)
            | K::ArrayInit(_)
            | K::HeapArrayInit { .. }
            | K::ArrayRepeat { .. }
            | K::TupleInit(_)
            | K::StringConcat { .. }
            | K::Block(_)
            | K::AsyncBlock(_)
            | K::Ternary(_)
            | K::Match(_)
            | K::MatchType(_)
            | K::NullCoalesce(_)
            | K::AddrOf(_)
            | K::RefcountInc { .. }
            | K::RefcountDec { .. }
            | K::ShareOwned(_)
            | K::TryUnwrapShared(_)
            | K::Downgrade(_)
            | K::UpgradeWeak(_)
            | K::WeakDec(_)
            | K::Spawn(_)
            | K::Await(_)
            | K::TaskIsAlive(_)
            | K::FutureIsDone(_)
            | K::AwaitTimeout(_)
            | K::CoroCreate(_) => walk_hir_expr(self, expr),
        }
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        match lvalue {
            // A bare slot rebind does not write through a pointee.
            HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error => {}
            HirLValue::Field { receiver, .. } => self.write_base(receiver),
            HirLValue::Index { receiver, idx, .. } => {
                self.write_base(receiver);
                self.read_use(idx);
            }
            HirLValue::Deref(inner) => self.write_base(inner),
        }
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        use HirStmtKind as S;
        match &stmt.kind {
            // A bulk array write: the destination is written through.
            S::ArrayFill(af) => {
                self.write_base(&af.dst);
                self.read_use(&af.range.lo);
                self.read_use(&af.range.hi);
                self.visit_expr(&af.value);
            }
            S::ArrayCopy(ac) => {
                self.write_base(&ac.dst);
                self.read_use(&ac.src);
                self.read_use(&ac.range.lo);
                self.read_use(&ac.range.hi);
            }
            // Every other statement descends generically; a parameter
            // reaching a leaking position inside it is captured via
            // `visit_expr`. Enumerated (no wildcard) so a NEW
            // write-bearing statement breaks the build.
            S::VariableDecl(_)
            | S::Expression(_)
            | S::Return(_)
            | S::If(_)
            | S::While(_)
            | S::DoWhile(_)
            | S::ForLoop(_)
            | S::ForOf(_)
            | S::Break
            | S::Continue
            | S::Throw(_)
            | S::TryCatch(_)
            | S::TryResources(_)
            | S::Synchronized(_)
            | S::Defer(_)
            | S::Free(_)
            | S::FreeArray { .. }
            | S::ReclaimSlot { .. }
            | S::StringFree(_)
            | S::MutexDestroy(_)
            | S::StackDtor { .. }
            | S::DropOwnedObject { .. }
            | S::DropArray { .. }
            | S::DropEnumPayload { .. }
            | S::DropClosureEnv { .. }
            | S::SuperCall(_)
            | S::Block(_)
            | S::NestedItem(_)
            | S::Error => walk_hir_stmt(self, stmt),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{
        FunctionId, HirAssignExpr, HirBlock, HirCallExpr, HirCallTarget, HirFieldExpr,
        HirIncDecExpr, HirNodeId, HirStmt, IncDecOp, LocalId, ParamId, TypeId,
    };

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn ptr_ty() -> axle_hir::HirType {
        axle_hir::HirType::HeapOwned(Box::new(axle_hir::HirType::User(TypeId::new(1))))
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

    fn int(n: i64) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            axle_hir::HirType::I32,
            HirExprKind::IntLiteral(n),
        )
    }

    fn field(recv: HirExpr) -> HirExpr {
        ex(HirExprKind::Field(HirFieldExpr {
            receiver: Box::new(recv),
            index: 0,
            origin: TypeId::new(1),
            load_attrs: Default::default(),
        }))
    }

    fn field_lv(recv: HirExpr) -> HirLValue {
        HirLValue::Field {
            receiver: Box::new(recv),
            index: 0,
            origin: TypeId::new(1),
        }
    }

    fn index_lv(recv: HirExpr) -> HirLValue {
        HirLValue::Index {
            receiver: Box::new(recv),
            idx: Box::new(int(0)),
            idx_signedness: Default::default(),
            check: Default::default(),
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
                target,
                op: IncDecOp::PostInc,
            }))),
            sp(),
        )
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

    /// Run the writes-through / capture walk over `stmts`; parameter 0 is
    /// treated as the `self` receiver.
    fn walk(stmts: Vec<HirStmt>, self_id: Option<u32>) -> RefWalk {
        let mut w = RefWalk {
            written: HashSet::new(),
            captured: HashSet::new(),
            self_id,
        };
        w.visit_block(&HirBlock::new(stmts, sp()));
        w
    }

    // ── writes-through (readonly) negatives, one per write shape ──────────

    #[test]
    fn test_walk_field_store_marks_written_not_captured() {
        // `p.f = 5` writes through `p` (not readonly) but does not
        // capture its pointer (still nocapture-eligible).
        let w = walk(vec![assign(field_lv(param(0)), int(5))], None);
        assert!(w.written.contains(&0));
        assert!(!w.captured.contains(&0));
    }

    #[test]
    fn test_walk_index_store_marks_written() {
        // `p[0] = 5` writes through `p`.
        let w = walk(vec![assign(index_lv(param(0)), int(5))], None);
        assert!(w.written.contains(&0));
    }

    #[test]
    fn test_walk_deref_store_marks_written() {
        // `*p = 5` writes through `p`.
        let w = walk(
            vec![assign(HirLValue::Deref(Box::new(param(0))), int(5))],
            None,
        );
        assert!(w.written.contains(&0));
    }

    #[test]
    fn test_walk_field_incdec_marks_written() {
        // `p.f++` reads-modifies-writes through `p`.
        let w = walk(vec![incdec(field_lv(param(0)))], None);
        assert!(w.written.contains(&0));
    }

    #[test]
    fn test_walk_self_field_store_marks_written() {
        // `self.f = 5` — the receiver `self` (param 0) is written through.
        let w = walk(vec![assign(field_lv(self_ref()), int(5))], Some(0));
        assert!(w.written.contains(&0));
    }

    #[test]
    fn test_walk_nested_field_store_roots_to_param() {
        // `p.a.b = 5` writes through `p` (the root of the projection).
        let w = walk(vec![assign(field_lv(field(param(0))), int(5))], None);
        assert!(w.written.contains(&0));
    }

    // ── capture (nocapture) negatives ────────────────────────────────────

    #[test]
    fn test_walk_return_marks_captured_not_written() {
        // `return p` captures `p` (not nocapture) without writing it.
        let w = walk(vec![ret(param(0))], None);
        assert!(w.captured.contains(&0));
        assert!(!w.written.contains(&0));
    }

    #[test]
    fn test_walk_store_param_into_field_marks_captured() {
        // `q.f = p` stores `p`'s pointer into `q`'s field → `p` captured;
        // `q` (the write base) is the one written through.
        let w = walk(vec![assign(field_lv(param(1)), param(0))], None);
        assert!(w.captured.contains(&0));
        assert!(w.written.contains(&1));
        assert!(!w.written.contains(&0));
    }

    #[test]
    fn test_walk_call_argument_marks_captured() {
        // `foo(p)` — a callee may retain `p`, so it is captured.
        let w = walk(vec![expr_stmt(call_of(vec![param(0)]))], None);
        assert!(w.captured.contains(&0));
    }

    #[test]
    fn test_walk_addrof_marks_captured() {
        // `&p` lets the address escape.
        let w = walk(
            vec![expr_stmt(ex(HirExprKind::AddrOf(Box::new(param(0)))))],
            None,
        );
        assert!(w.captured.contains(&0));
    }

    #[test]
    fn test_walk_copy_into_local_marks_captured() {
        // `q = p` copies the pointer into a local we do not track; the
        // local could later be written through or escape → captured.
        let w = walk(
            vec![assign(HirLValue::Local(LocalId::new(3)), param(0))],
            None,
        );
        assert!(w.captured.contains(&0));
    }

    // ── clean parameter (both bits eligible) ─────────────────────────────

    #[test]
    fn test_walk_field_read_is_clean() {
        // Reading `p.f` loads through `p` — neither written nor captured.
        let w = walk(vec![expr_stmt(field(param(0)))], None);
        assert!(!w.written.contains(&0));
        assert!(!w.captured.contains(&0));
    }

    #[test]
    fn test_walk_field_read_of_self_is_clean() {
        // A getter body `self.f` reads through `self` — clean.
        let w = walk(vec![ret(field(self_ref()))], Some(0));
        assert!(!w.written.contains(&0));
        assert!(!w.captured.contains(&0));
    }

    #[test]
    fn test_walk_local_only_param_is_clean() {
        // A parameter never mentioned stays clean.
        let w = walk(vec![expr_stmt(int(1))], None);
        assert!(w.written.is_empty());
        assert!(w.captured.is_empty());
    }

    // ── end-to-end stamping through the real analyses pipeline ───────────

    fn func_named<'a>(p: &'a HirProgram, name: &str) -> &'a axle_hir::HirFunction {
        p.functions
            .iter()
            .find(|f| f.name == name || f.name.ends_with(name))
            .expect("test function present in lowered program")
    }

    #[test]
    fn test_run_getter_self_is_readonly_and_nocapture() {
        // A method reading only `self.v` earns both bits on `self`.
        let src = "class Box { v : i32,\n  constructor(v : i32) { self.v = v; }\n  fn get(self) : i32 { return self.v; } }";
        let hir = crate::tests::analyze_code(src).expect("getter class compiles");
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
        let src = "class Box { v : i32,\n  constructor(v : i32) { self.v = v; }\n  fn set(mut self, n : i32) { self.v = n; } }";
        let hir = crate::tests::analyze_code(src).expect("mutator class compiles");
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
        let src = "fn sink(p : Box) : i32 { return p.v; }\nfn caller(p : Box) : i32 { return sink(p); }\nclass Box { v : i32, constructor(v : i32) { self.v = v; } }";
        let hir = crate::tests::analyze_code(src).expect("forwarding program compiles");
        let sink = func_named(&hir, "sink");
        assert!(sink.params[0].abi_attrs.readonly);
        assert!(sink.params[0].abi_attrs.nocapture);
        let caller = func_named(&hir, "caller");
        assert!(!caller.params[0].abi_attrs.nocapture);
        assert!(!caller.params[0].abi_attrs.readonly);
    }
}
