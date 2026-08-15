//! Owned-child inlining — which class-typed fields can be stored *in* their
//! parent instead of behind a pointer to a separate allocation.
//!
//! Entry: a whole [`HirProgram`], after `rtti_layout` has settled which classes
//! are polymorphic. Exit: [`HirProgram::inline_fields`], read by codegen when it
//! lays a class out and when it addresses one of its fields.
//!
//! # Why it exists
//!
//! An Axle class is a reference type, so `class Pair { a : Wrap; b : Wrap; }` is
//! three allocations and two indirections: the pair, and a separate `Wrap`
//! behind each field. When the children live and die with the parent — which is
//! what an `own` field *means* — that is three trips to the allocator where one
//! would do, and a dependent load on every `p.a.value` where a fixed offset
//! would do. The first costs allocator time; the second costs cache lines,
//! because the children are wherever the allocator put them rather than beside
//! the parent that reads them.
//!
//! Inlining the child makes `%T.Pair = { %T.Wrap, %T.Wrap }`: one allocation,
//! one cache line, and `p.a.value` is an offset.
//!
//! # What this analysis decides, and what it does not
//!
//! It decides **eligibility** and nothing else: the set of `(class, field)`
//! pairs whose child provably never outlives, and is never observed apart from,
//! its parent. The layout change reads that set. Separating them is what makes
//! the decision reviewable on its own — an eligibility bug is a use-after-free,
//! and it should not have to be read through a layout diff to be seen.
//!
//! # The gate, and why each clause is load-bearing
//!
//! A field is inlined only when every one of these holds. Each is stated as a
//! reason to refuse, because that is the direction that is safe: a field left
//! alone costs an allocation, a field wrongly inlined is a dangling pointer.
//!
//! * **The field is an owned class.** `Shared<T>` and `Weak<T>` are refcounted
//!   handles to a block others may hold; inlining one would make a co-owner's
//!   reference point into a parent it does not own.
//! * **The child is monomorphic.** Read off `tagless_classes` — the set
//!   `rtti_layout` proves can never have its RTTI tag read, i.e. can never flow
//!   into an `is` check or a trait dispatch. A polymorphic child could be
//!   addressed as a base whose layout the parent does not have.
//! * **Neither side is stdlib, throwable, or an async frame.** Layouts frozen in
//!   `stdlib.bc`, the runtime's `ExceptionPayload` ABI, and the coroutine
//!   frame's — the same three exclusions [`super::field_layout`] makes, for the
//!   same reasons.
//! * **Every write gives the field a freshly allocated child.** A value that
//!   came from anywhere else is a value somebody else may still hold, and
//!   inlining it would move an object out from under its owner.
//! * **The child has no destructor.** With one, overwriting the sub-object
//!   would skip a teardown the pointer field performed. Without one there is
//!   nothing to release, so a re-construction in place is exactly a field
//!   overwrite — which is why this analysis needs no "written exactly once"
//!   clause, and could not have one anyway: `ctor_inline` splices a
//!   constructor into its call site long before this runs, so the write that
//!   initialises a field is often not in a constructor by the time it is
//!   read.
//! * **The field is never read except to reach through it.** `p.a.value` is
//!   fine — it never materialises `p.a` as a value anyone keeps. Anything else
//!   (`f(p.a)`, `return p.a`, `q.x = p.a`, `&p.a`) hands the child's address to
//!   a holder whose lifetime this analysis does not bound, and the whole
//!   premise of inlining is that no such holder exists.
//! * **No type cycle.** A class cannot contain itself by value, directly or
//!   through a chain of inlined fields, or its size is unbounded.
//!
//! The read rule is deliberately blunt: a method call `p.a.method()` is refused
//! even though most methods only borrow their receiver, because "most" is not a
//! proof and the retention question belongs to an analysis this one does not
//! have. Refusing it costs an allocation on a shape that may well be safe —
//! which is the trade this whole gate is built to make.
//!
//! # The one read that is not an observation
//!
//! A container owning children earns a **synthesised destructor**, whose body
//! is `free(self.a); free(self.b);` — it reads every owned field as a value.
//! Taken as an observation that refuses every field this feature exists for: a
//! class with owned children is precisely a class with a destructor. It is not
//! one. The release is the operation inlining *deletes*, since a sub-object
//! goes away with its parent, so `free(self.f)` inside `C::__dtor` where `C`
//! declares `f` is exempt — and nothing broader is, because a user-written
//! `drop()` can hand the child anywhere.
//!
//! # This decides; it does not yet move anything
//!
//! Codegen reads [`HirProgram::inline_fields`] when it lays a class out. Until
//! it does, this analysis is inert by construction: an empty set and a full one
//! produce the same program.

use axle_hir::visitor::{walk_hir_expr, walk_hir_lvalue, HirVisit};
use axle_hir::{
    HirExpr, HirExprKind, HirFunction, HirFunctionKind, HirLValue, HirProgram, HirType, HirTypeDef,
    TypeId,
};
use std::collections::{HashMap, HashSet};

/// One field of one class, named the way both the analysis and codegen name it.
type FieldRef = (TypeId, u32);

/// Fill [`HirProgram::inline_fields`] with every field whose child can live
/// inside its parent. Idempotent over an unchanged program.
pub(crate) fn run(program: &mut HirProgram) {
    program.inline_fields.clear();
    // A stdlib build bakes its layouts into `stdlib.bc`; a user unit must
    // reproduce them exactly, and the cheapest guarantee is that neither side
    // inlines anything into a stdlib class.
    if program.is_stdlib_build {
        return;
    }
    let candidates = candidates(program);
    if candidates.is_empty() {
        return;
    }
    let mut scan = UseScan {
        candidates: &candidates,
        in_receiver: false,
        dtor_of: None,
        initialised: HashSet::new(),
        disqualified: HashSet::new(),
    };
    for function in program.functions.iter() {
        scan.enter(function);
    }
    let UseScan {
        initialised,
        disqualified,
        ..
    } = scan;

    let mut chosen: Vec<FieldRef> = candidates
        .keys()
        .copied()
        .filter(|f| initialised.contains(f) && !disqualified.contains(f))
        .collect();
    chosen.sort_unstable();
    drop_cycles(&mut chosen, &candidates);

    for (parent, index) in chosen {
        program
            .inline_fields
            .entry(parent)
            .or_default()
            .insert(index);
    }
}

/// Every `(class, field)` whose *shape* admits inlining, mapped to the child
/// class it would inline. Shape only — whether the program observes the field
/// apart from its parent is the scan's question.
fn candidates(program: &HirProgram) -> HashMap<FieldRef, TypeId> {
    let with_destructor = program.destructor_classes();
    let mut out = HashMap::new();
    for (id, def) in &program.types {
        if !host_admits(program, *id, def) {
            continue;
        }
        let HirTypeDef::Class { fields, .. } = def else {
            continue;
        };
        for (index, field) in fields.iter().enumerate() {
            if let Some(child) = owned_class(&field.ty) {
                if child_admits(program, child, &with_destructor) {
                    out.insert((*id, index as u32), child);
                }
            }
        }
    }
    out
}

/// Whether a class may hold an inlined child: a user class, not throwable, not
/// stdlib, and not an `async fn` frame.
fn host_admits(program: &HirProgram, id: TypeId, def: &HirTypeDef) -> bool {
    matches!(def, HirTypeDef::Class { .. })
        && !program.class_is_throwable(id)
        && !program.stdlib_classes.contains(&id)
        && !program.functions.iter().any(|f| f.async_frame == Some(id))
}

/// Whether a class may *be* inlined: everything [`host_admits`] requires, plus
/// monomorphism — a child whose RTTI tag can be read may be addressed as a base
/// whose layout its parent does not have.
fn child_admits(program: &HirProgram, id: TypeId, with_destructor: &HashSet<TypeId>) -> bool {
    program.tagless_classes.contains(&id)
        && !program.class_is_throwable(id)
        && !program.stdlib_classes.contains(&id)
        && !program.stdlib_handle_classes.contains(&id)
        // A destructor makes an overwrite a skipped teardown. Without one the
        // child holds nothing to release, so constructing over it is a field
        // overwrite and nothing else.
        && !with_destructor.contains(&id)
}

/// The class behind an owned class-typed field, or `None` for anything else —
/// a primitive, an array, and every refcounted handle (`Shared` / `Weak`),
/// which are shared by construction and so never inlinable.
fn owned_class(ty: &HirType) -> Option<TypeId> {
    match ty {
        HirType::HeapOwned(inner) => match inner.as_ref() {
            HirType::User(id) => Some(*id),
            _ => None,
        },
        _ => None,
    }
}

/// Drop any field whose inlining would make a type contain itself.
///
/// `chosen` is walked to a fixpoint rather than filtered once: dropping an edge
/// can break a cycle that made another edge look cyclic, and keeping an edge
/// that is only *part* of a cycle is exactly as unbounded as keeping all of it.
fn drop_cycles(chosen: &mut Vec<FieldRef>, candidates: &HashMap<FieldRef, TypeId>) {
    loop {
        let edges: HashMap<TypeId, Vec<TypeId>> =
            chosen.iter().fold(HashMap::new(), |mut acc, f| {
                if let Some(child) = candidates.get(f) {
                    acc.entry(f.0).or_default().push(*child);
                }
                acc
            });
        let Some(cyclic) = chosen
            .iter()
            .copied()
            .find(|f| candidates.get(f).is_some_and(|c| reaches(&edges, *c, f.0)))
        else {
            return;
        };
        chosen.retain(|f| *f != cyclic);
    }
}

/// Whether `from` reaches `target` through inlined-field edges (inclusive: a
/// class reaches itself, which is the direct `class C { c : C; }` cycle).
fn reaches(edges: &HashMap<TypeId, Vec<TypeId>>, from: TypeId, target: TypeId) -> bool {
    let mut seen = HashSet::new();
    let mut stack = vec![from];
    while let Some(node) = stack.pop() {
        if node == target {
            return true;
        }
        if !seen.insert(node) {
            continue;
        }
        stack.extend(edges.get(&node).into_iter().flatten().copied());
    }
    false
}

/// The whole-program walk: which candidate fields are initialised the one way
/// that is admissible, and which are observed a way that is not.
struct UseScan<'a> {
    candidates: &'a HashMap<FieldRef, TypeId>,
    /// Whether the expression being visited sits in the receiver position of a
    /// field access — the one place a candidate field may be read, because
    /// reaching *through* a child never hands its address to anyone.
    in_receiver: bool,
    /// The class whose destructor is being walked, if any. Its synthesised body
    /// reads each owned field in order to `free` it, and that read is the one
    /// materialisation of a child that inlining does not have to fear — it is
    /// the teardown the inlining *removes*.
    dtor_of: Option<TypeId>,
    initialised: HashSet<FieldRef>,
    disqualified: HashSet<FieldRef>,
}

impl UseScan<'_> {
    /// Walk one function body, remembering whether it is a destructor.
    fn enter(&mut self, function: &HirFunction) {
        self.dtor_of = match function.kind {
            HirFunctionKind::Destructor { class, .. } => Some(class),
            _ => None,
        };
        self.in_receiver = false;
        self.visit_block(&function.body);
        self.dtor_of = None;
    }

    /// Whether `expr` is this destructor releasing one of its own class's
    /// fields — `free(self.f)` inside `C::__dtor`, where `f` is declared by
    /// `C`. Narrow on purpose: a destructor that hands the child anywhere else
    /// is observing it, and a user-written `drop()` can do exactly that.
    fn is_own_field_release(&self, expr: &HirExpr) -> bool {
        matches!(&expr.kind, HirExprKind::Field(f) if self.dtor_of == Some(f.origin))
    }

    /// Visit an expression that is only ever reached *through* — a field
    /// access's receiver. Nothing here materialises the inner value.
    fn reach_through(&mut self, expr: &HirExpr) {
        let saved = std::mem::replace(&mut self.in_receiver, true);
        self.visit_expr(expr);
        self.in_receiver = saved;
    }

    /// Visit an expression whose value is consumed by something that may keep
    /// it.
    fn as_value(&mut self, expr: &HirExpr) {
        let saved = std::mem::replace(&mut self.in_receiver, false);
        self.visit_expr(expr);
        self.in_receiver = saved;
    }

    /// Refuse a field, whatever else the program does with it.
    fn refuse(&mut self, field: FieldRef) {
        if self.candidates.contains_key(&field) {
            self.disqualified.insert(field);
        }
    }

    /// Record an admissible write: the field is given a **freshly allocated**
    /// child, so nothing else can already hold it.
    ///
    /// Deliberately not "the write is in the parent's constructor": by the time
    /// this analysis runs, `ctor_inline` has spliced many constructors into
    /// their call sites, and the write that initialises a field frequently sits
    /// in the function that built the parent. Requiring the constructor refused
    /// the exact shape the feature targets — which is how this clause was found.
    fn note_write(&mut self, origin: TypeId, index: u32, value: &HirExpr) {
        let field = (origin, index);
        let fresh = matches!(
            value.kind,
            HirExprKind::HeapAlloc(_) | HirExprKind::StackAlloc(_) | HirExprKind::ArenaAlloc(_)
        );
        if fresh {
            self.initialised.insert(field);
        } else {
            self.refuse(field);
        }
    }
}

impl HirVisit for UseScan<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Field(f) => {
                if !self.in_receiver {
                    // Materialised as a value: somebody may keep this address.
                    self.refuse((f.origin, f.index));
                }
                // The receiver of a field access is only ever reached
                // *through*, so descending with the flag set is what admits
                // `p.a.value` while refusing `f(p.a)`.
                self.reach_through(&f.receiver);
            }
            // The one write shape that can be admitted, judged here because
            // only the assignment knows the value the field is given. Its
            // target is handled inline rather than through `visit_lvalue`,
            // which refuses every field write it sees precisely because it
            // cannot see the value.
            HirExprKind::Assign(a) => {
                if let HirLValue::Field {
                    receiver,
                    index,
                    origin,
                } = &a.target
                {
                    self.note_write(*origin, *index, &a.value);
                    self.reach_through(receiver);
                } else {
                    self.visit_lvalue(&a.target);
                }
                self.as_value(&a.value);
            }
            // Every other form consumes its operands as values.
            _ => {
                let saved = std::mem::replace(&mut self.in_receiver, false);
                walk_hir_expr(self, expr);
                self.in_receiver = saved;
            }
        }
    }

    fn visit_stmt(&mut self, stmt: &axle_hir::HirStmt) {
        // The synthesised destructor frees each owned field, which reads it as
        // a value. Refusing on that read would refuse every field the feature
        // targets — a container owning children is exactly what earns a
        // destructor. The release is not an observation: it is the operation
        // inlining deletes, since a sub-object is freed with its parent.
        if let axle_hir::HirStmtKind::Free(expr) = &stmt.kind {
            if self.is_own_field_release(expr) {
                self.reach_through(expr);
                return;
            }
        }
        axle_hir::visitor::walk_hir_stmt(self, stmt);
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        if let HirLValue::Field {
            receiver,
            index,
            origin,
        } = lvalue
        {
            // Reached by any route other than the plain assignment above — a
            // compound assignment, an increment, a nested target. Each writes
            // the field through a path this analysis has not proved is the
            // single initialising one, so the field is refused.
            self.refuse((*origin, *index));
            self.reach_through(receiver);
            return;
        }
        let saved = std::mem::replace(&mut self.in_receiver, false);
        walk_hir_lvalue(self, lvalue);
        self.in_receiver = saved;
    }
}

/// Whether `program` decided to inline `index` of `parent`.
pub fn is_inlined(program: &HirProgram, parent: TypeId, index: u32) -> bool {
    program
        .inline_fields
        .get(&parent)
        .is_some_and(|set| set.contains(&index))
}
