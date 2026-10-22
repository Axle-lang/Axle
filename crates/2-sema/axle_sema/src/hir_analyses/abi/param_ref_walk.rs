//! The read-only body walk behind `param_ref_attrs`: per parameter, whether its
//! pointee is written through and whether it is read.
//!
//! Entry: a function body and its receiver id. Exit: [`ParamAccessWalk::written`]
//! and [`ParamAccessWalk::read`] hold the parameter ids (`ParamId.0`) the body
//! writes through / reads through. Escape is not tracked here: the shared
//! `captured_params` walk owns that verdict, so this pass and the refcount
//! convention cannot drift. Every unmodelled shape lands on the disqualifying
//! side, so a bit can only be lost, never falsely kept.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{HirExpr, HirExprKind, HirLValue, HirStmt, HirStmtKind};

use axle_hir_facts::ownership::param::capture::place_root;

/// One body walk collecting, per parameter id, the two write-facing facts:
/// `written` (a write lvalue rooted at the parameter) and `read` (the
/// pointee is loaded). The third disqualifier — `captured` — is the shared
/// `captured_params` verdict, computed once by the caller and read alongside
/// these, so the escape enumeration lives in exactly one place.
pub(super) struct ParamAccessWalk {
    /// Parameter ids (`ParamId.0`) whose pointee is written through a
    /// direct write lvalue in the body — disqualifies `readonly`.
    pub(super) written: HashSet<u32>,
    /// Parameter ids whose pointee is *read* in the body — a read
    /// `Field` / `Index` / `Deref` / `TupleAccess` receiver, a
    /// read-modify-write target, an `ArrayCopy` source, or a
    /// deep-projection write that may load an intermediate pointer.
    /// Disqualifies `writeonly`.
    pub(super) read: HashSet<u32>,
    /// The receiver parameter id (`self`), when this function is a
    /// method / constructor — so a bare `SelfExpr` roots like `Param`.
    pub(super) self_id: Option<u32>,
}

impl ParamAccessWalk {
    /// `e` is used in a load-through / comparison position: dereferencing
    /// or comparing the pointer reads / writes through no pointee here. A
    /// bare (or cast) parameter receiver is absorbed; any other shape
    /// descends so a nested read / write is still seen.
    fn read_use(&mut self, e: &HirExpr) {
        match &e.kind {
            HirExprKind::Param(_) | HirExprKind::SelfExpr => {}
            HirExprKind::Cast(c) => self.read_use(&c.expr),
            _ => self.visit_expr(e),
        }
    }

    /// A cast reached in a value position. A cast preserves the pointer's
    /// identity, so when it roots to a parameter the pointee is neither read
    /// nor written here; otherwise descend to find a nested read / write.
    fn cast_use(&mut self, inner: &HirExpr) {
        if self.value_root(inner).is_none() {
            self.visit_expr(inner);
        }
    }

    /// `e` is the base an lvalue writes through. Root it to a parameter
    /// (marking `written`), then treat it as a read receiver so a bare
    /// base is absorbed and a computed base's nested reads / writes descend.
    ///
    /// When the base does **not** root to a single parameter (a computed
    /// pointer — pointer arithmetic `(p + off)[i] = …`, an indirect
    /// receiver `foo(p).f = …`), routing it through the plain read path
    /// would leave every parameter feeding it clean → a false `readonly`.
    /// The residual is handed to the conservative backstop instead
    /// ([`Self::mark_computed_write_base`]).
    fn write_base(&mut self, e: &HirExpr) {
        if let Some(p) = self.write_base_root(e) {
            self.written.insert(p);
            // A direct store (`p.f = …`, `p[i] = …`, `*p = …`) computes
            // the target address by GEP with no load of `p`'s pointee, so
            // it is read-free. A deeper base (`p.a.b = …`, base `p.a` is
            // not the bare parameter) may load an intermediate pointer
            // field/element — a read of `p`'s pointee — so mark it read.
            if self.value_root(e).is_none() {
                self.read.insert(p);
            }
            self.read_use(e);
        } else {
            self.mark_computed_write_base(e);
        }
    }

    /// The write lands through a **computed** pointer base — one that does
    /// not root to a single parameter (pointer arithmetic, a conditional /
    /// indirect receiver, a call result). The store may therefore write
    /// through *any* parameter feeding the base, and the address
    /// computation may load through it, so every such parameter is
    /// conservatively marked both `written` (kills `readonly`) and `read`
    /// (kills `writeonly`).
    ///
    /// This is the write-side mirror of the capture backstop
    /// (`captured_params`): a base that does not root cleanly can only
    /// lose bits, never leave a parameter falsely clean — a wrong
    /// `readonly` would let `-O2` delete the store (a miscompile). The
    /// pointer-arithmetic case is latent today (the type system rejects
    /// `ptr + off`), but the backstop keeps the attribute sound if it lands.
    fn mark_computed_write_base(&mut self, e: &HirExpr) {
        let mut collector = ParamCollector {
            params: HashSet::new(),
            saw_self: false,
        };
        collector.visit_expr(e);
        for id in collector.params {
            self.written.insert(id);
            self.read.insert(id);
        }
        if let Some(s) = self.self_id.filter(|_| collector.saw_self) {
            self.written.insert(s);
            self.read.insert(s);
        }
    }

    /// `e` is read *through* (its pointee is loaded): a read `Field` /
    /// `Index` / `Deref` / `TupleAccess` receiver. Root it to a parameter
    /// and mark that parameter `read` (disqualifying `writeonly`).
    /// Rooting peels the whole projection chain, so `p.a.b` roots to `p`.
    fn mark_read(&mut self, e: &HirExpr) {
        if let Some(p) = self.write_base_root(e) {
            self.read.insert(p);
        }
    }

    /// A read-modify-write lvalue (`p.f += …`, `p.f++`) reads the pointee
    /// before writing it. Root the lvalue's base to a parameter and mark
    /// it `read` — even a direct `p.f` RMW reads, unlike a plain store.
    fn mark_read_lvalue(&mut self, lvalue: &HirLValue) {
        let root = match lvalue {
            HirLValue::Field { receiver, .. } => self.write_base_root(receiver),
            HirLValue::Index { receiver, .. } => self.write_base_root(receiver),
            HirLValue::Deref(inner) => self.write_base_root(inner),
            HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error => None,
        };
        if let Some(p) = root {
            self.read.insert(p);
        }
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
    ///
    /// The peel itself lives in
    /// [`place_root`](axle_hir_facts::ownership::param::capture::place_root), shared
    /// with the capture walk so the two cannot disagree about which parameter
    /// a projection addresses.
    fn write_base_root(&self, e: &HirExpr) -> Option<u32> {
        place_root(e, self.self_id)
    }
}

/// Collects every parameter reference reachable in an expression subtree —
/// each `Param` id, plus whether a bare `SelfExpr` receiver appeared. Drives
/// [`ParamAccessWalk::mark_computed_write_base`]: a write through a computed pointer
/// poisons every parameter that feeds its base, so none is left falsely
/// `readonly` / `writeonly`. Rides the shared exhaustive `walk_hir_expr`
/// descent, so a new sub-expression-bearing variant cannot hide a parameter
/// from the backstop.
struct ParamCollector {
    /// Raw `ParamId.0`s found anywhere in the subtree.
    params: HashSet<u32>,
    /// A bare `self` receiver appeared; the caller maps it to the receiver id.
    saw_self: bool,
}

impl HirVisit for ParamCollector {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Param(id) => {
                self.params.insert(id.0);
            }
            HirExprKind::SelfExpr => self.saw_self = true,
            _ => {}
        }
        walk_hir_expr(self, expr);
    }
}

impl HirVisit for ParamAccessWalk {
    fn visit_expr(&mut self, expr: &HirExpr) {
        use HirExprKind as K;
        match &expr.kind {
            // Descent is per-arm, so the hint must ask for it: its address
            // expression names the same buffers the gather it shadows reads,
            // and a missed read wrongly keeps `writeonly`. Relying on the real
            // access to mark them instead is what this arm refuses.
            HirExprKind::Prefetch(_) => walk_hir_expr(self, expr),
            // A bare parameter / receiver value neither reads nor writes
            // through its own pointee — it is a pointer value, its escape
            // tracked by the shared `captured_params` walk, not here.
            K::Param(_) | K::SelfExpr => {}
            // Load-through positions: the receiver's pointee is read, so
            // mark it `read` (kills `writeonly`); `read_use` absorbs a bare
            // receiver / descends a computed one for a nested read / write.
            K::Field(f) | K::SafeField(f) => {
                self.mark_read(&f.receiver);
                self.read_use(&f.receiver);
            }
            K::Index(i) => {
                self.mark_read(&i.receiver);
                self.read_use(&i.receiver);
                self.read_use(&i.idx);
            }
            K::Deref(inner) => {
                self.mark_read(inner);
                self.read_use(inner);
            }
            K::ArrayLen(l) => {
                self.mark_read(&l.receiver);
                self.read_use(&l.receiver);
            }
            K::TupleAccess { base, .. } => {
                self.mark_read(base);
                self.read_use(base);
            }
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
            // (`written`); the RHS descends for any nested read / write.
            K::Assign(a) => {
                self.visit_lvalue(&a.target);
                self.visit_expr(&a.value);
            }
            K::Compound(c) => {
                // Read-modify-write: the target pointee is read before the
                // store, so mark it read in addition to written.
                self.mark_read_lvalue(&c.target);
                self.visit_lvalue(&c.target);
                self.visit_expr(&c.value);
            }
            K::IncDec(d) => {
                self.mark_read_lvalue(&d.target);
                self.visit_lvalue(&d.target);
            }
            // A capturing closure moves a captured parameter's pointer into
            // its environment — an *escape*, tracked by the shared
            // `captured_params` walk. It reads / writes through no pointee in
            // this body, so it records nothing here.
            K::Closure(_) => {}
            // Leaves carrying no parameter reference: a `Lambda` / `FnValue`
            // is a hoisted-body reference with no enclosing parameter, and an
            // `EnvCapture` reads the closure environment inside the hoisted
            // body — never a parameter of the analysed function.
            K::IntLiteral(_)
            | K::LayoutQuery(_)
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
            // Every other form descends generically so a nested read /
            // write through a parameter in any child is still marked.
            // Enumerated (no wildcard) so a NEW variant — especially a new
            // write shape — breaks the build and forces a conscious
            // read-vs-write decision.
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
            | K::ArrayConcat { .. }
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
            | K::HandleIsDone(_)
            | K::HandleIsAlive(_)
            | K::AwaitTimeout(_)
            | K::CoroCreate(_)
            | K::JoinCreate(_) => walk_hir_expr(self, expr),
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
                // The source buffer's pointee is read (copied out).
                self.mark_read(&ac.src);
                self.read_use(&ac.src);
                self.read_use(&ac.range.lo);
                self.read_use(&ac.range.hi);
            }
            S::ArrayMove(am) => {
                self.write_base(&am.dst);
                // The source buffer's pointee is read (copied out from
                // the shifted offset before the destination offset is
                // overwritten).
                self.mark_read(&am.src);
                self.read_use(&am.src);
                self.read_use(&am.range.lo);
                self.read_use(&am.range.hi);
            }
            // Every other statement descends generically; a parameter
            // read / written inside it is marked via `visit_expr`.
            // Enumerated (no wildcard) so a NEW write-bearing statement
            // breaks the build.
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
            | S::Synchronized(_)
            | S::Defer(_)
            | S::Free(_)
            | S::FreeArray { .. }
            | S::ReclaimSlot { .. }
            | S::StringFree(_)
            | S::MutexDestroy(_)
            | S::CloseStdlibHandle { .. }
            | S::CancelFutureHandle { .. }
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
