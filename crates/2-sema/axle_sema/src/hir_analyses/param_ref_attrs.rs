//! Stamp the `readonly` / `writeonly` / `nocapture` bits of
//! `HirParameter.abi_attrs`.
//!
//! Three sound facts codegen lowers to LLVM parameter attributes, all
//! computed by one read-only walk of each function body:
//!
//! - **`readonly`** — the function never writes to memory *through this
//!   pointer argument*. Proved when a writes-through walk finds no write
//!   lvalue rooted at the parameter (`p.f = …`, `p[i] = …`, `*p = …`,
//!   `p.f++`, an `ArrayFill`/`ArrayCopy`/`ArrayMove` into `p`) **and** the
//!   pointer never escapes: a captured copy could be written through an alias
//!   later in the body (`other.f = p; other.f.x = …`), which *would*
//!   write through `p`, so a captured parameter is never `readonly`.
//! - **`writeonly`** — the mirror: the function writes through the
//!   pointer but never *reads* its pointee. Proved when the walk finds a
//!   write rooted at the parameter, **no** read of its pointee, and no
//!   capture. Only a **direct** store (`p.f = …`, `p[i] = …`, `*p = …`)
//!   is read-free; a deeper write (`p.a.b = …`) may load an intermediate
//!   pointer field/element — a read of `p`'s pointee — so it is marked
//!   read (conservative: loses `writeonly`, never miscompiles). A
//!   **dynamic array `T[]`** is excluded outright: codegen's `Checked`
//!   bounds guard loads the length header *through* the parameter, a read
//!   the HIR does not carry (static `T[N]` uses a compile-time length, so
//!   it stays eligible). Mutually exclusive with `readonly` by
//!   construction (`written` ⇒ not `readonly`).
//! - **`nocapture`** — no copy of the pointer outlives the call. Proved
//!   when the parameter's pointer never reaches an escaping position and
//!   its type is an escapable-ref shape (`is_escapable_ref`); `Array` /
//!   `Function` / `Task` / `Future` / `Ptr` are excluded, their capture
//!   semantics the attribute would misstate.
//!
//! ## Soundness by construction (the miscompile guard)
//!
//! A wrong `readonly` lets `-O2` delete a store; a wrong `writeonly`
//! lets it drop a load; a wrong `nocapture` lets it reuse a still-live
//! allocation — all silent miscompiles. The walk is therefore a
//! conservative over-approximation of "escapes", "written-through", and
//! "read-through": a read of the parameter's pointee (a read `Field` /
//! `Index` / `Deref` / `TupleAccess` receiver, a read-modify-write
//! target, an `ArrayCopy`/`ArrayMove` source, or a deep-projection write) marks it
//! `read` and kills `writeonly`; the **only** parameter use that leaves
//! a pointer provably clean is a load *through* it or a comparison. *Every other* syntactic occurrence
//! of the bare parameter — a call argument, a store, a return, an
//! aggregate element, a copy into a local, `&p` (and `&p.f` / `&p[i]`: an
//! interior address carries the parameter's provenance, so the write a callee
//! performs through it is a write through the parameter this walk never sees),
//! a `spawn`, a closure
//! capture — marks it captured (and, for a direct write lvalue rooted at
//! it, written). The "captured" half is the shared
//! [`captured_params`](axle_hir_facts::ownership::param::capture::captured_params)
//! walk — the same escape enumeration `hir_passes::param_rc_convention`
//! reads in the check phase, so the two passes cannot drift; only the
//! `read` / `written` facts are computed by the local [`RefWalk`]. That walk
//! also carries the one call the language writes down *without* its receiver —
//! `super(args)`, whose base constructor writes through a `self` no argument
//! list mentions. A
//! parameter reaching either walk's generic descent as a bare reference is
//! captured by the backstop arm, so an unmodelled leak defaults to
//! "captured", never to a false attribute. A write whose base does not root
//! to a single parameter (a computed pointer — pointer arithmetic, an
//! indirect receiver) is the write-side mirror: every parameter feeding the
//! base is conservatively marked `written` + `read`
//! ([`RefWalk::mark_computed_write_base`]), so it can only lose a bit, never
//! keep a false `readonly` / `writeonly`. The bits are **never** derived
//! from `OwnershipKind::Borrowed` (not enforced read-only — `self` is
//! `Borrowed` yet a method writes `this.field`).
//!
//! Native (`@link(symbol = …)`) and `async`-lowered functions are skipped: a
//! foreign body's behaviour is unknown, and an async body is a coroutine
//! state machine whose parameters are frame fields — the
//! pointer-argument reasoning does not hold there.
//!
//! Entry: the built HIR after drop-insertion / async lowering. Exit:
//! every `HirParameter.abi_attrs.{readonly, writeonly, nocapture}` stamped.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{HirExpr, HirExprKind, HirLValue, HirProgram, HirStmt, HirStmtKind};

use axle_hir_facts::ownership::param::capture::{captured_params, place_root};

use super::param_abi_attrs::{param_lowers_to_pointer, AbiTypeIds};
use crate::hir_checks::ownership::borrow_escape::is_escapable_ref;

/// Stamp `abi_attrs.{readonly, writeonly, nocapture}` on every parameter
/// of every user function in `program`.
pub(crate) fn run(program: &mut HirProgram) {
    let abi_ids = AbiTypeIds::of(program);
    for f in program.functions.iter_mut() {
        // A foreign body (native FFI) could write through or capture any
        // argument; an async body is a coroutine machine after lowering.
        // Both are unanalysable here — leave the bits false (conservative).
        if f.is_native || f.is_async || f.async_frame.is_some() {
            continue;
        }
        let self_id = f.receiver_param().map(|id| id.0);
        // The capture / escape verdict is the shared source read by both this
        // pass and the check-phase refcount convention, so the two cannot
        // drift. `RefWalk` computes only the local `read` / `written` facts.
        let captured_set = captured_params(&f.body, self_id);
        let mut walk = RefWalk {
            written: HashSet::new(),
            read: HashSet::new(),
            self_id,
        };
        walk.visit_block(&f.body);
        for p in f.params.iter_mut() {
            let is_ptr = param_lowers_to_pointer(&p.ty, &abi_ids);
            let captured = captured_set.contains(&p.id.0);
            let written = walk.written.contains(&p.id.0);
            let read = walk.read.contains(&p.id.0);
            p.abi_attrs.readonly = is_ptr && !captured && !written;
            // Written through, pointee never read, never captured — and not
            // a dynamic `T[]` (its bounds guard loads the length header
            // through the pointer, a read the HIR cannot show). Mutually
            // exclusive with `readonly` (`written` is true here). See `//!`.
            p.abi_attrs.writeonly =
                is_ptr && written && !read && !captured && !p.ty.is_dynamic_array();
            p.abi_attrs.nocapture = is_ptr && is_escapable_ref(&p.ty) && !captured;
        }
    }
}

/// One body walk collecting, per parameter id, the two write-facing facts:
/// `written` (a write lvalue rooted at the parameter) and `read` (the
/// pointee is loaded). The third disqualifier — `captured` — is the shared
/// [`captured_params`] verdict, computed once in [`run`] and read alongside
/// these, so the escape enumeration lives in exactly one place.
struct RefWalk {
    /// Parameter ids (`ParamId.0`) whose pointee is written through a
    /// direct write lvalue in the body — disqualifies `readonly`.
    written: HashSet<u32>,
    /// Parameter ids whose pointee is *read* in the body — a read
    /// `Field` / `Index` / `Deref` / `TupleAccess` receiver, a
    /// read-modify-write target, an `ArrayCopy` source, or a
    /// deep-projection write that may load an intermediate pointer.
    /// Disqualifies `writeonly`.
    read: HashSet<u32>,
    /// The receiver parameter id (`self`), when this function is a
    /// method / constructor — so a bare `SelfExpr` roots like `Param`.
    self_id: Option<u32>,
}

impl RefWalk {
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
    /// ([`captured_params`]): a base that does not root cleanly can only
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
/// [`RefWalk::mark_computed_write_base`]: a write through a computed pointer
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

impl HirVisit for RefWalk {
    fn visit_expr(&mut self, expr: &HirExpr) {
        use HirExprKind as K;
        match &expr.kind {
            // Descent is per-arm here, so the hint has to ask for it. Its
            // address expression names the same buffers the gather it shadows
            // reads, and *reading* is what kills `writeonly` — the direction a
            // missed use gets wrong. Today the real access marks them anyway;
            // resting a parameter attribute on that coincidence is what this
            // arm refuses to do.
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
            | K::TaskIsAlive(_)
            | K::FutureIsDone(_)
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
            | S::TryResources(_)
            | S::Synchronized(_)
            | S::Defer(_)
            | S::Free(_)
            | S::FreeArray { .. }
            | S::ReclaimSlot { .. }
            | S::StringFree(_)
            | S::MutexDestroy(_)
            | S::CloseStdlibHandle { .. }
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
    use axle_diagnostics::Span;
    use axle_hir::{
        AccessBytes, ArithOp, FunctionId, HirAssignExpr, HirBlock, HirCallExpr, HirCallTarget,
        HirFieldExpr, HirIncDecExpr, HirLenSource, HirNodeId, HirStmt, HirType, IncDecOp, LocalId,
        ParamId, TypeId,
    };

    use super::*;
    use crate::tests::analyze_code;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn ptr_ty() -> axle_hir::HirType {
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
            index: 0,
            origin: TypeId::new(1),
            load_attrs: Default::default(),
            bytes: AccessBytes::default(),
        }))
    }

    fn field_lv(recv: HirExpr) -> HirLValue {
        HirLValue::Field {
            receiver: Box::new(recv),
            index: 0,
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
                target,
                op: IncDecOp::PostInc,
            }))),
            sp(),
        )
    }

    /// `lhs + rhs` — a computed value that does not root to a single
    /// parameter, standing in for a (currently untypeable) pointer
    /// arithmetic write base.
    fn arith(lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        ex(HirExprKind::ArithBinary(axle_hir::HirArithBinary {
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
    /// `written` / `read` from [`RefWalk`] plus the shared `captured` set,
    /// bundled so a test asserts the full picture the pass sees.
    struct WalkResult {
        written: HashSet<u32>,
        read: HashSet<u32>,
        captured: HashSet<u32>,
    }

    /// Run the writes-through walk and the shared capture walk over `stmts`;
    /// `self_id` names the `self` receiver when present.
    fn walk(stmts: Vec<HirStmt>, self_id: Option<u32>) -> WalkResult {
        let block = HirBlock::new(stmts, sp());
        let mut w = RefWalk {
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

    // ── computed write base (readonly/writeonly backstop) ────────────────

    #[test]
    fn test_walk_computed_write_base_marks_written_and_read() {
        // `(p + off).f = 5` writes through a COMPUTED pointer that does not
        // root to a single parameter. `captured_params` absorbs `p` as an
        // arithmetic operand (not captured), so without the write-side
        // backstop `p` would be neither `written` nor `captured` → a false
        // `readonly` that lets `-O2` delete the store. The backstop marks it
        // both `written` (kills `readonly`) and `read` (kills `writeonly`).
        let base = arith(param(0), int(8));
        let w = walk(vec![assign(field_lv(base), int(5))], None);
        assert!(
            w.written.contains(&0),
            "a computed write base must mark its parameter written"
        );
        assert!(
            w.read.contains(&0),
            "a computed write base is conservatively read too"
        );
        // The shared capture walk cannot see this leak — it is why the
        // written/read backstop is load-bearing, not redundant with capture.
        assert!(
            !w.captured.contains(&0),
            "arithmetic operand is not captured — the backstop is what protects the attribute"
        );
    }

    #[test]
    fn test_walk_computed_write_base_of_self_marks_receiver() {
        // `(self + off).f = 5` — the computed base carries the receiver, which
        // must be poisoned like any other feeding parameter.
        let base = arith(self_ref(), int(8));
        let w = walk(vec![assign(field_lv(base), int(5))], Some(0));
        assert!(
            w.written.contains(&0),
            "a computed self write base marks the receiver written"
        );
        assert!(
            w.read.contains(&0),
            "a computed self write base marks the receiver read"
        );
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

    // ── read set (writeonly) ─────────────────────────────────────────────

    #[test]
    fn test_walk_direct_field_store_is_not_read() {
        // `p.f = 5` writes but does not read `p`'s pointee — writeonly-eligible.
        let w = walk(vec![assign(field_lv(param(0)), int(5))], None);
        assert!(w.written.contains(&0));
        assert!(!w.read.contains(&0));
    }

    #[test]
    fn test_walk_direct_index_store_is_not_read() {
        // `p[0] = 5` — a direct buffer store, read-free.
        let w = walk(vec![assign(index_lv(param(0)), int(5))], None);
        assert!(w.written.contains(&0));
        assert!(!w.read.contains(&0));
    }

    #[test]
    fn test_walk_field_read_marks_read() {
        // Reading `p.f` loads `p`'s pointee → read (not writeonly-eligible).
        let w = walk(vec![expr_stmt(field(param(0)))], None);
        assert!(w.read.contains(&0));
        assert!(!w.written.contains(&0));
    }

    #[test]
    fn test_walk_deep_field_store_marks_read() {
        // `p.a.b = 5` projects through `p.a`, which may load an intermediate
        // pointer → conservatively read, so not writeonly.
        let w = walk(vec![assign(field_lv(field(param(0))), int(5))], None);
        assert!(w.written.contains(&0));
        assert!(w.read.contains(&0));
    }

    #[test]
    fn test_walk_field_incdec_marks_read() {
        // `p.f++` reads the pointee before writing → read + written.
        let w = walk(vec![incdec(field_lv(param(0)))], None);
        assert!(w.written.contains(&0));
        assert!(w.read.contains(&0));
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
        let src = "class Box { pub(file) v : i32,\n  constructor(v : i32) { self.v = v; }\n  fn get(self) : i32 { return self.v; } }";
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
        let src = "class Box { pub(file) v : i32,\n  constructor(v : i32) { self.v = v; }\n  fn set(mut self, n : i32) { self.v = n; } }";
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
        let src = "fn sink(p : Box) : i32 { return p.v; }\nfn caller(p : Box) : i32 { return sink(p); }\nclass Box { pub(file) v : i32, constructor(v : i32) { self.v = v; } }";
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
        let src = "fn fill(a : i32[]) { a[0] = 42; }";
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
        let src = "class Pt {\n  pub(file) x : i32,\n  pub(file) y : i32,\n  constructor(x : i32, y : i32) { self.x = x; self.y = y; }\n}\nfn init(p : Pt) { p.x = 1; p.y = 2; }";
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
        // happens in the CALLEE, so no write lvalue roots at `buffer` in this
        // body and the writes-through walk sees nothing. The address-of is the
        // only evidence there is, and it has to be enough — this is the
        // `core::bytes::putStr` shape, whose `readonly` reached the
        // destination operand of a `memcpy` whose declaration says
        // `writeonly`, i.e. `memory(none)`: permission to delete the copy.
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
        let src = "class Box { n : i32,\n  constructor() { self.n = 0; }\n  fn bump(mut self) { self.n = self.n + 1; } }";
        let hir = analyze_code(src).expect("rmw class compiles");
        let bump = func_named(&hir, "bump");
        let recv = &bump.params[0].abi_attrs;
        assert!(
            !recv.writeonly,
            "a param whose pointee is read is not `writeonly`"
        );
        assert!(!recv.readonly, "a written receiver is not `readonly`");
    }
}
