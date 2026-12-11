//! `GenericBodyRefs` collection for a carried generic-class method body.
//!
//! A generic stdlib class (`HashMap`, `ArrayList`, …) ships the full lowered
//! body of each method in the metadata so a user compilation can monomorphise
//! it locally.
//!
//! The body's ids (`TypeId` / `FunctionId` / `StringId`) are relative to the
//! *stdlib build* `HirProgram`; this walker records each reachable id's
//! **name** so user-side synthesis can re-map them by name — names are the only
//! stable key across the two independent programs.
//!
//! This is the read-only mirror of the shared `axle_hir::build::HirTypeIdRewrite`
//! walker (driven by `axle_sema`'s `stdlib_class::body_remap`): the set of
//! id-bearing sites noted here MUST equal the set it rewrites, or a stdlib id
//! leaks into the user program. Both walkers are exhaustive (no
//! `_` arm), so a new id-bearing variant breaks the build on both sides
//! simultaneously.

use std::collections::BTreeMap;

use axle_hir_core::verdict::ArrayElementCleanup;

use axle_hir::expr::{HirLValue, HirMatchTypePattern};
use axle_hir::stmt::HirCatchClause;
use axle_hir::visitor;
use axle_hir::visitor::HirVisit;
use axle_hir_exports::GenericBodyRefs;

use super::metadata::type_name_of;

/// Collect the names of every stdlib-build id reachable from a generic
/// method body, so user-compilation synthesis can re-map the body's
/// `User(TypeId)` / call-target / free-fn ids onto the user program by name.
///
///
/// Panics (failing the build) when the body reaches an id the name table
/// cannot portably carry — a `LambdaId` (the lambda subprogram lives in a
/// separate table, not in the carried body) or a `GlobalId` (program-relative,
/// absent from [`GenericBodyRefs`]). The guard turns what would be a silent
/// mis-remap into an actionable build error.
pub(crate) fn collect_generic_body_refs(
    hir: &axle_hir::program::HirProgram,
    f: &axle_hir::program::HirFunction,
) -> GenericBodyRefs {
    use std::collections::BTreeMap;
    let mut c = BodyRefCollector {
        hir,
        types: BTreeMap::new(),
        fns: BTreeMap::new(),
        strings: BTreeMap::new(),
        unportable: Vec::new(),
    };
    // Signature + local annotations the body walk doesn't reach.
    for p in &f.params {
        c.note_type(&p.ty);
    }
    c.note_type(&f.return_type);
    for t in &f.throws {
        c.note_type(t);
    }
    for l in &f.locals {
        c.note_type(&l.ty);
    }
    if let Some(class) = f.kind.class() {
        c.note_tid(class);
    }
    HirVisit::visit_block(&mut c, &f.body);
    if !c.unportable.is_empty() {
        panic!(
            "generic stdlib method `{}` carries a body the user-side id remapper \
             cannot portably relocate: {}. Carry the missing id table in \
             `GenericBodyRefs` (mirrored by `HirTypeIdRewrite`) before a generic \
             stdlib class uses one, or keep it out of generic class bodies.",
            f.name,
            c.unportable.join(", ")
        );
    }
    GenericBodyRefs {
        types: c.types.into_iter().collect(),
        fns: c.fns.into_iter().collect(),
        strings: c.strings.into_iter().collect(),
    }
}

/// Accumulator for [`collect_generic_body_refs`]. [`BTreeMap`] dedups by id
/// and keeps a deterministic order so the blob is reproducible.
struct BodyRefCollector<'a> {
    hir: &'a axle_hir::program::HirProgram,
    types: BTreeMap<u32, String>,
    fns: BTreeMap<u32, String>,
    strings: BTreeMap<u32, String>,
    /// Id sites with no portable name representation (lambda / global). A
    /// non-empty list fails the build via [`collect_generic_body_refs`].
    unportable: Vec<&'static str>,
}

impl<'a> BodyRefCollector<'a> {
    fn note_tid(&mut self, id: axle_hir_core::ids::TypeId) {
        if let Some(name) = type_name_of(self.hir, id) {
            self.types.insert(id.0, name);
        }
    }

    fn note_string(&mut self, id: axle_hir_core::ids::StringId) {
        self.strings.insert(id.0, self.hir.string(id).to_string());
    }

    fn note_type(&mut self, ty: &axle_hir_core::ty::HirType) {
        let hir = self.hir;
        let types = &mut self.types;
        collect_user_ids(ty, &mut |id| {
            if let Some(name) = type_name_of(hir, id) {
                types.insert(id.0, name);
            }
        });
    }

    fn note_fid(&mut self, id: axle_hir_core::ids::FunctionId) {
        if let Some(f) = self.hir.functions.get(id.0 as usize) {
            self.fns.insert(id.0, f.name.clone());
        }
    }

    fn note_tid_opt(&mut self, id: Option<axle_hir_core::ids::TypeId>) {
        if let Some(t) = id {
            self.note_tid(t);
        }
    }

    fn note_array_cleanup(&mut self, cleanup: &ArrayElementCleanup) {
        use axle_hir_core::verdict::ArrayElementCleanup as A;
        match cleanup {
            A::RefcountDec(t, _) => self.note_tid_opt(*t),
            A::DtorThenFree(t) | A::TraitObject(t) | A::ValueDtor(t) => self.note_tid(*t),
            // `FreeString` (a bare `string`), `WeakDec` (a non-owning weak
            // decrement) and `FreeBuffer` (an inner buffer) reference no class
            // id.
            A::None | A::FreeString | A::WeakDec | A::FreeBuffer => {}
        }
    }

    fn note_pattern(&mut self, pattern: &axle_hir::pattern::HirPattern) {
        use axle_hir::pattern::HirPattern as P;
        match pattern {
            P::Struct { class_id, fields } => {
                self.note_tid(*class_id);
                fields.iter().for_each(|(_, sub)| self.note_pattern(sub));
            }
            P::EnumVariant { enum_ty, .. } => self.note_tid(*enum_ty),
            P::Or(subs) => subs.iter().for_each(|s| self.note_pattern(s)),
            // A `StringId` indexes the stdlib build's interner, so the text
            // must travel for `type_id_rewrite` to have something to remap it
            // to. Unrecorded, `map_sid` is the identity and the arm compares
            // whichever string inherited the slot in the user's interner.
            P::StringLiteral { value, .. } => self.note_string(*value),
            P::Wildcard
            | P::Binding(_)
            | P::IntLiteral(_)
            | P::BoolLiteral(_)
            | P::CharLiteral(_)
            | P::NullLiteral
            | P::IntRange { .. }
            | P::ConstEq { .. }
            | P::Unsupported(_) => {}
        }
    }
}

impl<'a> HirVisit for BodyRefCollector<'a> {
    fn visit_expr(&mut self, expr: &axle_hir::expr::HirExpr) {
        use axle_hir::expr::HirExprKind as K;
        self.note_type(&expr.ty);
        match &expr.kind {
            // No embedded name of its own; the address expression is walked
            // like any other child. The stdlib build does run the minting
            // pass, so this arm is deliberately nothing to collect.
            K::Prefetch(_) => {}
            K::Field(f) | K::SafeField(f) => self.note_tid(f.origin),
            K::HeapAlloc(a) | K::StackAlloc(a) | K::SharedAlloc(a) => self.note_tid(a.ty),
            K::ArenaAlloc(a) => self.note_tid(a.ty),
            K::StructInit(s) => self.note_tid(s.ty),
            K::NewArray(m) => self.note_type(&m.elem),

            // Both binaries carry the type their operands were unified at,
            // and the rewriter retargets it: a body adding two `T`s names
            // `T` here or the instantiation is handed the template's id.
            K::CmpBinary(c) => self.note_type(&c.unified_ty),
            K::ArithBinary(b) => self.note_type(&b.unified_ty),
            K::EnumCtor { enum_ty, .. } => self.note_tid(*enum_ty),
            K::ScopedPath { namespace, .. } => self.note_tid(*namespace),
            K::Cast(c) => self.note_type(&c.to),

            // A measurement names the type it measures, and that name is a
            // reference like any other: a generic body measuring `T` must
            // carry `T` into the instantiation set, or the clone would be
            // asked for a size nobody registered.
            K::LayoutQuery(q) => self.note_type(&q.ty),
            K::TypeCheck(t) => self.note_tid(t.against),
            K::StringLiteral(sid) => self.note_string(*sid),
            K::MatchType(mt) => {
                self.note_type(&mt.scrutinee_ty);
                for arm in &mt.arms {
                    match &arm.pattern {
                        HirMatchTypePattern::Exact(p) => self.note_type(p),

                        // An alternation names one type per branch, each
                        // rewritten like an `Exact` — so each is noted.
                        HirMatchTypePattern::AnyOf(ps) => {
                            ps.iter().for_each(|p| self.note_type(p));
                        }
                        HirMatchTypePattern::Wildcard => {}
                    }
                }
            }
            K::RefcountInc { class_id, .. } | K::RefcountDec { class_id, .. } => {
                self.note_tid_opt(*class_id)
            }

            // The per-slot copy-inc class id is a portable class reference —
            // note it so a generic stdlib body carrying an `ArrayConcat`
            // remaps it on instantiation.
            K::ArrayConcat { copy_inc, .. } => self.note_tid_opt(*copy_inc),
            K::CoroCreate(cc) => {
                self.note_tid(cc.frame_type);
                self.note_fid(cc.resume);
            }

            // The join's element result type is a portable type reference —
            // note it so a generic stdlib body carrying a `JoinCreate`
            // remaps it on instantiation.
            K::JoinCreate(jc) => self.note_type(&jc.elem_result),

            // A function value references a top-level function by id — a
            // portable reference, remapped like `CoroCreate.resume`.
            K::FnValue(fid) => self.note_fid(*fid),

            // A capturing closure references its hoisted body by id (portable)
            // and carries the captured field types.
            K::Closure(c) => {
                self.note_fid(c.fid);
                for capture in &c.captures {
                    self.note_type(&capture.ty);
                }
            }

            // No portable name: a `GlobalId` is program-relative and a
            // `LambdaId` indexes a separate subprogram table — neither is
            // carried in `GenericBodyRefs`. Fail the build rather than leak
            // a stale build-relative id (see the module doc).
            K::Global(_) => self.unportable.push("a module-level global (GlobalId)"),
            K::Lambda(_) => self.unportable.push("a lambda / closure (LambdaId)"),
            K::IntLiteral(_)
            | K::FloatLiteral(_)
            | K::BoolLiteral(_)
            | K::CharLiteral(_)
            | K::NullLiteral
            | K::Local(_)
            | K::Param(_)
            | K::Index(_)
            | K::ArrayLen(_)
            | K::SelfExpr
            | K::LogicBinary(_)
            | K::BitBinary(_)
            | K::RangeBinary(_)
            | K::StringConcat { .. }
            | K::Unary(_)
            | K::Call(_)
            | K::ArrayInit(_)
            | K::HeapArrayInit { .. }
            | K::ArrayRepeat { .. }
            | K::TupleInit(_)
            | K::TupleAccess { .. }
            | K::Block(_)
            | K::Ternary(_)
            | K::Match(_)
            | K::NullCoalesce(_)
            | K::Assign(_)
            | K::Compound(_)
            | K::IncDec(_)
            | K::Deref(_)
            | K::AddrOf(_)
            | K::ShareOwned(_)
            | K::TryUnwrapShared(_)
            | K::Downgrade(_)
            | K::UpgradeWeak(_)
            | K::WeakDec(_)
            | K::Spawn(_)
            | K::AsyncBlock(_)
            | K::Await(_)
            | K::HandleIsDone(_)
            | K::HandleIsAlive(_)
            | K::AwaitTimeout(_)
            | K::EnvCapture(_)
            | K::Error => {}
        }
        visitor::walk_hir_expr(self, expr);
    }

    fn visit_call_target(&mut self, target: &axle_hir::expr::HirCallTarget) {
        use axle_hir::expr::HirCallTarget as T;
        match target {
            T::Method { class, .. } => self.note_tid(*class),
            T::Constructor(class) => self.note_tid(*class),
            T::TraitMethod { trait_id, .. } => self.note_tid(*trait_id),
            T::Function(fid) => self.note_fid(*fid),
            // The callee of an indirect call is a sub-expression walked
            // separately, so nothing to note on the target itself.
            T::Indirect(_) => {}
            T::Builtin(_) | T::VectorBuiltin { .. } | T::Import(_) => {}
        }
    }

    fn visit_lvalue(&mut self, lvalue: &axle_hir::expr::HirLValue) {
        if let HirLValue::Field { origin, .. } = lvalue {
            self.note_tid(*origin);
        }
        visitor::walk_hir_lvalue(self, lvalue);
    }

    fn visit_stmt(&mut self, stmt: &axle_hir::stmt::HirStmt) {
        use axle_hir::stmt::HirStmtKind as S;
        match &stmt.kind {
            S::VariableDecl(d) => self.note_type(&d.ty),
            S::StackDtor { class, .. } => self.note_tid(*class),
            S::DropOwnedObject { class_id, .. } => self.note_tid_opt(*class_id),
            S::DropTraitObject { trait_id, .. } => self.note_tid(*trait_id),
            S::DropEnumPayload { enum_ty, .. } => self.note_tid(*enum_ty),
            S::FreeArray {
                element_cleanup, ..
            } => self.note_array_cleanup(element_cleanup),
            S::ArrayFill(af) => self.note_type(&af.elem_ty),
            S::ArrayCopy(ac) => self.note_type(&ac.elem_ty),
            S::ArrayMove(am) => self.note_type(&am.elem_ty),
            S::Throw(t) => self.note_tid_opt(t.thrown_class),
            S::SuperCall(sc) => {
                if let Some(fid) = sc.base_ctor {
                    self.note_fid(fid);
                }
            }
            S::Expression(_)
            | S::Return(_)
            | S::If(_)
            | S::While(_)
            | S::DoWhile(_)
            | S::ForLoop(_)
            | S::ForOf(_)
            | S::Break
            | S::Continue
            | S::TryCatch(_)
            | S::Synchronized(_)
            | S::Defer(_)
            | S::Free(_)

            // Inserted only at instantiation; a template body never carries it.
            | S::ReclaimSlot { .. }
            | S::StringFree(_)
            | S::MutexDestroy(_)
            | S::CloseStdlibHandle { .. }

            // Inserted only at instantiation; a template body never carries it.
            | S::CancelFutureHandle { .. }
            | S::DropArray { .. }

            // Inserted only at instantiation; a template body never carries it.
            | S::DropClosureEnv { .. }
            | S::Block(_)
            | S::NestedItem(_)
            | S::Error => {}
        }
        visitor::walk_hir_stmt(self, stmt);
    }

    fn visit_match_arm(&mut self, arm: &axle_hir::expr::HirMatchArm) {
        self.note_pattern(&arm.pattern);
        visitor::walk_hir_match_arm(self, arm);
    }

    fn visit_catch_clause(&mut self, clause: &HirCatchClause) {
        clause
            .exception_types
            .iter()
            .for_each(|t| self.note_type(t));
        visitor::walk_hir_catch_clause(self, clause);
    }
}

/// Append every `User(id)` reachable in `ty`'s tree to `f`.
pub(crate) fn collect_user_ids(
    ty: &axle_hir_core::ty::HirType,
    f: &mut impl FnMut(axle_hir_core::ids::TypeId),
) {
    use axle_hir_core::ty::HirType as T;
    match ty {
        T::User(id) => f(*id),
        // The contract is an id the consumer must remap like any other, and so
        // is every argument.
        T::TraitObject { trait_id, args } => {
            f(*trait_id);
            args.iter().for_each(|a| collect_user_ids(a, f));
        }
        T::HeapOwned(i)
        | T::HeapShared(i)
        | T::HeapWeak(i)
        | T::Borrow(i)
        | T::Nullable(i)
        | T::Range(i)
        | T::Future(i) => collect_user_ids(i, f),
        T::Bounded { base, .. } => collect_user_ids(base, f),
        T::ArenaRef(i, _) => collect_user_ids(i, f),
        T::Array { elem, .. } => collect_user_ids(elem, f),
        T::Vec { elem, .. } => collect_user_ids(elem, f),
        T::Tuple(ps) => ps.iter().for_each(|p| collect_user_ids(p, f)),
        T::Function(sig) => {
            sig.params.iter().for_each(|p| collect_user_ids(p, f));
            collect_user_ids(&sig.return_type, f);
        }
        T::Ptr(Some(i)) => collect_user_ids(i, f),
        // Enumerated, no `_`: a future `HirType` wrapping a `TypeId` must break
        // the build here so it joins the recursion — a silently-dropped id
        // would leak a stdlib-build id unremapped into the user program.
        T::I8
        | T::I16
        | T::I32
        | T::I64
        | T::U8
        | T::U16
        | T::U32
        | T::U64
        | T::F32
        | T::F64
        | T::Bool
        | T::Char
        | T::Unit
        | T::String
        | T::Ptr(None)
        | T::TypeParam(_)
        | T::Error => {}
    }
}
