//! Read-side accessors on [`HirProgram`] — function / type / lambda
//! / string lookup, exception query, node-id minting, class-base /
//! method-lookup helpers.

use super::HirProgram;
use crate::ids::{FunctionId, LambdaId, MethodId, StringId, TypeId};
use crate::program::{HirFunction, HirLambda, HirTypeDef};
use axle_diagnostics::Span;

/// Detachable minter of fresh [`HirNodeId`]s for Phase-2 passes that
/// introduce nodes after AST→HIR lowering (inline, refcount-inc / drop
/// insertion, loop rewriting) — the generic
/// [`axle_common::id_alloc::IdAllocator`] specialised to [`HirNodeId`].
/// Obtained from [`HirProgram::take_node_id_allocator`] and handed back
/// with [`HirProgram::restore_node_id_allocator`]. `fresh` is the only
/// place the high-water mark advances, so the increment cannot be
/// forgotten — the failure mode of the open-coded `*cursor += 1` pattern
/// (a dropped bump silently re-issues an id, colliding two distinct nodes).
///
/// [`HirNodeId`]: crate::HirNodeId
pub type NodeIdAllocator = axle_common::id_alloc::IdAllocator<crate::HirNodeId>;

impl HirProgram {
    /// Look up a function by id. Panics on out-of-range ids because
    /// ids are always minted from the program itself.
    pub fn function(&self, id: FunctionId) -> &HirFunction {
        self.functions
            .get(id.0 as usize)
            .expect("FunctionId is always minted from this program's push_function")
    }

    /// Fallible function lookup — `None` for an out-of-range id.
    /// Keeps the `FunctionId.0`-as-index unwrapping in one place so
    /// consumers that read a stamped field off the callee (codegen's
    /// intrinsic check) never spell the raw `id.0 as usize` at the site.
    pub fn try_function(&self, id: FunctionId) -> Option<&HirFunction> {
        self.functions.get(id.0 as usize)
    }

    /// `true` when the function `id` is in the analyzer's `may_throw`
    /// set — i.e. its body can possibly propagate an exception to
    /// the caller. Codegen consults this at every call site to
    /// decide whether the post-call `axle_has_exception` polling
    /// check is needed (skipped for statically-pure callees).
    ///
    /// Wraps the underlying `HashSet<FunctionId>` so the
    /// representation can migrate to a per-function `bool` field on
    /// [`HirFunction`] later without touching the dozen-plus call
    /// sites that ask this question. Returns `false` when the
    /// analyzer has not run yet (empty set means "no analysis");
    /// see the field doc on [`HirProgram::may_throw`] for how that
    /// conservativeness composes with codegen's always-instrument
    /// fallback.
    pub fn may_throw_for(&self, id: FunctionId) -> bool {
        self.may_throw.contains(&id)
    }

    /// `expected` plus every class id whose `base` chain transitively
    /// reaches it — the id-set a `catch e : Expected` clause must match,
    /// so `catch e : Exception` covers every subclass. Reads the closure
    /// stamped by sema's `hir_analyses::subclass_closure`; returns
    /// `[expected]` alone when the closure has no entry (an unregistered
    /// `TypeId` — e.g. a stdlib root type in a test harness — since sema
    /// seeds every real class). Always non-empty.
    pub fn catch_closure(&self, expected: TypeId) -> Vec<TypeId> {
        match self.subclass_closure.get(&expected) {
            Some(ids) => ids.clone(),
            None => vec![expected],
        }
    }

    /// Every concrete type whose runtime `__type_id` implements the trait
    /// `iface` — the tag set a `x is iface` membership test accepts.
    /// Reads the closure stamped by sema's
    /// `hir_analyses::trait_impl_closure`; returns an empty vec when the
    /// trait has no implementer entry (a trait no concrete type
    /// implements), so `x is iface` folds to a constant `false`. The
    /// trait-side mirror of [`Self::catch_closure`].
    pub fn trait_impl_closure(&self, iface: TypeId) -> Vec<TypeId> {
        self.trait_impl_closure
            .get(&iface)
            .cloned()
            .unwrap_or_default()
    }

    /// Look up a type definition by id. Panics on out-of-range ids
    /// because ids are always minted from the program itself.
    pub fn type_def(&self, id: TypeId) -> &HirTypeDef {
        &self
            .types
            .get(id.0 as usize)
            .expect("TypeId is always minted from this program's push_type")
            .1
    }

    /// Look up a lambda body by id. Panics on out-of-range ids because
    /// ids are always minted from the program itself.
    pub fn lambda(&self, id: LambdaId) -> &HirLambda {
        self.lambdas
            .get(id.0 as usize)
            .expect("LambdaId is always minted from this program's push_lambda")
    }

    /// Look up an interned string by id. Panics on out-of-range ids
    /// because ids are always minted from the program itself.
    pub fn string(&self, id: StringId) -> &str {
        self.strings
            .get(id.0 as usize)
            .expect("StringId is always minted from this program's intern_string")
    }

    /// Mint a fresh [`HirNodeId`] using the program's high-water
    /// mark. Used by Phase 2 passes that introduce new nodes after
    /// AST→HIR lowering — most notably `inline_trivial`, which
    /// re-allocates ids for cloned trivial-fn subtrees so the
    /// "globally unique node id" invariant holds across inlining.
    ///
    /// [`HirNodeId`]: crate::HirNodeId
    pub fn alloc_node_id(&mut self) -> crate::HirNodeId {
        // Mint through the shared allocator so its checked `fresh()` is the
        // ONE place `next_node_id` advances. The open-coded `+= 1` this
        // replaces was a second, *unchecked* mint path into the very id space
        // `IdAllocator` owns — it would silently wrap at `u32::MAX` and alias
        // two nodes, the exact failure `fresh`'s `checked_add` guards against.
        let mut alloc = self.take_node_id_allocator();
        let id = alloc.fresh();
        self.restore_node_id_allocator(alloc);
        id
    }

    /// Detach a [`NodeIdAllocator`] seeded at the program's current
    /// high-water mark. A Phase-2 pass that mints nodes while holding
    /// `&mut self.functions` cannot call [`Self::alloc_node_id`]
    /// (it would need a second `&mut self`); it takes the allocator,
    /// threads it through its walk, then hands it back via
    /// [`Self::restore_node_id_allocator`]. The allocator's `fresh`
    /// is the single mint point, so the `+= 1` can never be dropped.
    ///
    /// While the allocator is held, `self.next_node_id` is stale — the
    /// caller must not also call [`Self::alloc_node_id`] until it is
    /// restored. The borrow checker enforces this for the usual caller
    /// (which holds `&mut self.functions` across the walk, blocking any
    /// concurrent `&mut self`).
    pub fn take_node_id_allocator(&mut self) -> NodeIdAllocator {
        NodeIdAllocator::new(self.next_node_id)
    }

    /// Re-attach an allocator detached by [`Self::take_node_id_allocator`],
    /// writing its high-water mark back onto the program.
    pub fn restore_node_id_allocator(&mut self, alloc: NodeIdAllocator) {
        self.next_node_id = alloc.high_water();
    }

    /// Return the direct base-class `TypeId` of a class type, if any.
    /// Returns `None` for non-class types and root classes.
    pub fn class_base(&self, id: TypeId) -> Option<TypeId> {
        match self.types.get(id.0 as usize)?.1 {
            HirTypeDef::Class { base, .. } | HirTypeDef::Exception { base, .. } => base,
            HirTypeDef::Struct { .. }
            | HirTypeDef::Trait { .. }
            | HirTypeDef::Enum { .. }
            | HirTypeDef::Alias { .. } => None,
        }
    }

    /// Span of the source-declaration identifier for `id` (the
    /// `class Foo` / `struct Bar` / `trait I` / `enum E` /
    /// `type A = …` head). Returns `None` for out-of-range ids.
    /// Used by the LSP for goto-definition and outline so navigation
    /// lands on the type's declaration line rather than its first
    /// child.
    pub fn type_def_span(&self, id: TypeId) -> Option<Span> {
        let (_, def) = self.types.get(id.0 as usize)?;
        Some(match def {
            HirTypeDef::Struct { span, .. }
            | HirTypeDef::Class { span, .. }
            | HirTypeDef::Exception { span, .. }
            | HirTypeDef::Trait { span, .. }
            | HirTypeDef::Enum { span, .. }
            | HirTypeDef::Alias { span, .. } => *span,
        })
    }

    /// Resolve a `(class, method)` pair to its `HirFunction`,
    /// encapsulating the "`MethodId.0` indexes
    /// `HirTypeDef::Class.methods` directly" invariant. Returns
    /// `None` if `class` isn't a class type or `method` is out of
    /// range.
    pub fn resolve_method(&self, class: TypeId, method: MethodId) -> Option<&HirFunction> {
        let (_, def) = self.types.get(class.0 as usize)?;
        let methods = match def {
            HirTypeDef::Class { methods, .. }
            | HirTypeDef::Exception { methods, .. }
            | HirTypeDef::Struct { methods, .. }
            | HirTypeDef::Enum { methods, .. } => methods,
            HirTypeDef::Trait { .. } | HirTypeDef::Alias { .. } => return None,
        };
        let fid = methods.get(method.0 as usize).copied()?;
        self.functions.get(fid.0 as usize)
    }

    /// Return the `FunctionId` of the first method named `method_name`
    /// on class `class_id`. Checks `methods` on the `Class` variant;
    /// returns `None` if the type is not a class or has no such method.
    ///
    /// Compares name suffixes via slices against the `LLVM_SEP`
    /// byte — zero allocations per candidate, O(M) scan.
    pub fn method_fn_id(&self, class_id: TypeId, method_name: &str) -> Option<FunctionId> {
        let (HirTypeDef::Class { methods, .. } | HirTypeDef::Exception { methods, .. }) =
            &self.types.get(class_id.0 as usize)?.1
        else {
            return None;
        };
        let sep = crate::naming::LLVM_SEP.as_bytes();
        debug_assert_eq!(sep.len(), 1, "LLVM_SEP must be single-byte ASCII");
        let sep_byte = sep[0];
        methods.iter().copied().find(|&fid| {
            let Some(f) = self.functions.get(fid.0 as usize) else {
                return false;
            };
            let suffix_len = method_name.len() + 1; // +1 for the separator
            if f.name.len() < suffix_len {
                return false;
            }
            let start = f.name.len() - suffix_len;
            let bytes = f.name.as_bytes();
            bytes[start] == sep_byte && &f.name[start + 1..] == method_name
        })
    }

    /// `true` iff `id` denotes an `exception` type — the single,
    /// authoritative throwability test. Reads the stamped
    /// [`HirTypeDef::Exception`] variant directly (O(1)); no `base`-chain
    /// walk or name-list lookup. A `class Foo {}` returns `false` even if
    /// its name shadows a stdlib exception.
    pub fn class_is_throwable(&self, id: TypeId) -> bool {
        matches!(
            self.types.get(id.0 as usize).map(|(_, d)| d),
            Some(HirTypeDef::Exception { .. })
        )
    }

    /// `true` iff `id`'s `base` chain reaches `ancestor`. Strict —
    /// `class_extends(id, id) == false`.
    pub fn class_extends(&self, id: TypeId, ancestor: TypeId) -> bool {
        self.base_chain(id).skip(1).any(|c| c == ancestor)
    }

    /// `true` iff `class_id` (or any of its base classes) implements
    /// `iface`, walking transitively through `trait … extends …`
    /// chains. A `class Pattern implements Closeable { … }` returns
    /// `true` for `iface = Closeable`; a `class Foo extends Pattern`
    /// also returns `true` (inherits the implementation).
    ///
    /// Thin wrapper over the slice-based [`class_implements`] so the
    /// late sema checkers (which hold only a `&[(TypeId, HirTypeDef)]`,
    /// not a `&HirProgram`) and this method share one algorithm — a
    /// single SSOT, a single depth cap.
    pub fn class_implements(&self, class_id: TypeId, iface: TypeId) -> bool {
        class_implements(&self.types, class_id, iface)
    }

    /// Every trait in `class_id`'s implements closure: each trait the class
    /// or any base in its chain declares, plus everything those traits
    /// transitively `extends` (visit order, each trait once).
    ///
    /// The single set both conformance (`hir_checks::trait_conformance`) and
    /// the vtable build (`hir_analyses::trait_vtables`) iterate — so the
    /// contract a class must satisfy and the `(trait, class)` dispatch rows
    /// emitted for it are taken over identical trait sets and can never
    /// diverge.
    pub fn implemented_trait_closure(&self, class_id: TypeId) -> Vec<TypeId> {
        let mut out: Vec<TypeId> = Vec::new();
        for cls in self.base_chain(class_id) {
            if let HirTypeDef::Class { traits, .. } | HirTypeDef::Exception { traits, .. } =
                self.type_def(cls)
            {
                for &i in traits {
                    collect_trait_closure(self, i, &mut out);
                }
            }
        }
        out
    }

    /// The `FunctionId` of the method named `method` reachable on `class_id`
    /// through its `base` chain — the most-derived class that declares it
    /// wins. Matches either body-name form a class carries: the dotted
    /// `Class.method` of a user definition, or the FFI link symbol
    /// (`__axle_stdlib_<mod>_<Class>_<method>`) of a stdlib-synthesised
    /// method (which has no [`LLVM_SEP`], so a dotted-name extraction alone
    /// would miss it). `None` if no class in the chain declares it.
    ///
    /// [`LLVM_SEP`]: crate::naming::LLVM_SEP
    ///
    /// The single resolver shared by conformance and the vtable build: a
    /// contract slot must resolve identically on both paths, or conformance
    /// raises a false E0026 against a class the vtable nonetheless gives a
    /// complete dispatch row (the divergence a name-form mismatch caused
    /// when each carried its own resolver).
    pub fn resolve_class_method_fid(&self, class_id: TypeId, method: &str) -> Option<FunctionId> {
        self.base_chain(class_id).find_map(|c| {
            let (HirTypeDef::Class { methods, name, .. }
            | HirTypeDef::Exception { methods, name, .. }) = self.type_def(c)
            else {
                return None;
            };
            methods
                .iter()
                .copied()
                .find(|&fid| method_name_matches(&self.function(fid).name, name, method))
        })
    }

    /// The grafted trait-default `FunctionId` for `method` on `class_id` (or a
    /// base in its chain), recorded in `trait_default_impls` when the class
    /// omits a defaulted contract method. The single lookup shared by static
    /// dispatch (`try_trait_default_method`) and the RTTI vtable build, so a
    /// call through a trait-typed receiver and a direct `recv.method()` land
    /// on the same body.
    pub fn trait_default_impl_for(&self, class_id: TypeId, method: &str) -> Option<FunctionId> {
        let chain: Vec<TypeId> = self.base_chain(class_id).collect();
        self.trait_default_impls.iter().find_map(|d| {
            (d.method_name == method && chain.contains(&d.class_id)).then_some(d.function)
        })
    }
}

/// Whether `fn_name` denotes the method named `method` on `class_name`, in
/// either body-name form a class carries: the dotted `Class.method` of a
/// user/local definition, or the FFI link symbol
/// (`__axle_stdlib_<mod>_<Class>_<method>`) of a stdlib-synthesised method —
/// the latter has no [`LLVM_SEP`], so the dotted extraction alone misses it
/// and would leave a contract slot unresolved.
///
/// [`LLVM_SEP`]: crate::naming::LLVM_SEP
fn method_name_matches(fn_name: &str, class_name: &str, method: &str) -> bool {
    if simple_method_name(fn_name) == method {
        return true;
    }
    fn_name.ends_with(&axle_common::abi::symbol_dispatch::method_symbol_suffix(
        class_name, method,
    ))
}

/// Simple method name (`"read"`) from a mangled function name (`"Mem.read"`).
/// Falls back to the whole name when no separator is present.
fn simple_method_name(name: &str) -> &str {
    match name.rsplit_once(crate::naming::LLVM_SEP) {
        Some((_, m)) => m,
        None => name,
    }
}

/// `true` iff `class_id` (or any base class) implements `iface`,
/// walking transitively through `trait … extends …` chains.
///
/// Slice-based form — the single source of truth shared by
/// [`HirProgram::class_implements`] and the late sema checkers that
/// hold only the bare `&[(TypeId, HirTypeDef)]` type table. The class
/// `base` chain is depth-capped by `axle_common::limits::MAX_INHERITANCE_DEPTH`
/// against a malformed cyclic HIR; the trait `extends` graph terminates
/// by visited-set in [`trait_chain_reaches`], matching
/// [`collect_trait_closure`] so the two never disagree on trait reachability.
pub fn class_implements(types: &[(TypeId, HirTypeDef)], class_id: TypeId, iface: TypeId) -> bool {
    let def = |id: TypeId| types.get(id.0 as usize).map(|(_, d)| d);
    let mut cur = Some(class_id);
    for _ in 0..axle_common::limits::MAX_INHERITANCE_DEPTH {
        let Some(class) = cur else { return false };
        let Some(
            HirTypeDef::Class { traits, base, .. } | HirTypeDef::Exception { traits, base, .. },
        ) = def(class)
        else {
            return false;
        };
        if traits.iter().any(|&i| trait_chain_reaches(types, i, iface)) {
            return true;
        }
        cur = *base;
    }
    false
}

/// `true` iff walking `extends` from trait `start` reaches
/// `target` (reflexive). Slice-based companion to [`class_implements`].
///
/// Termination is by visited-set, matching [`collect_trait_closure`]
/// exactly: the two MUST agree on which traits a starting trait reaches,
/// or assignability/bound-checking (this) and conformance/vtable-build
/// (the closure) disagree about "implements I" — a silent miscompile. A
/// depth counter would diverge on a *wide* closure (`trait I : A, B, C, …`
/// with >`MAX_INHERITANCE_DEPTH` parents), abandoning it mid-way; the
/// visited-set is complete and still terminates on a cyclic graph (each
/// trait is pushed once).
pub fn trait_chain_reaches(types: &[(TypeId, HirTypeDef)], start: TypeId, target: TypeId) -> bool {
    let mut stack = vec![start];
    let mut visited: Vec<TypeId> = Vec::new();
    while let Some(i) = stack.pop() {
        if i == target {
            return true;
        }
        if visited.contains(&i) {
            continue;
        }
        visited.push(i);
        if let Some(HirTypeDef::Trait { extends, .. }) = types.get(i.0 as usize).map(|(_, d)| d) {
            stack.extend_from_slice(extends);
        }
    }
    false
}

/// Collect `start` and every trait reachable from it through `extends`
/// into `out` (visit order, each trait once) — the single source of truth
/// shared by sema's conformance check (`hir_checks::trait_conformance`)
/// and its trait-vtable build (`hir_analyses::trait_vtables`).
///
/// Both passes must agree on exactly which traits a starting trait pulls
/// in transitively: conformance decides which contract methods a class
/// must provide, and the vtable build emits one dispatch row per
/// `(trait, class)` pair over the same set. A divergence is a silent
/// miscompile — conformance accepts a class while the vtable omits a row,
/// leaving codegen's per-row `switch` short of a dispatch line and
/// indexing out of bounds. Funnelling both through this one function
/// makes the divergence unrepresentable.
///
/// `out` doubles as the visited set: a trait already collected is skipped
/// *before* its parents are pushed, so a cyclic `extends` graph
/// (`trait A : B` / `trait B : A`) drains the stack instead of re-feeding
/// it forever. The traversal is unbounded on purpose — a *wide* closure
/// (`trait I : A, B, C, …` with many direct parents) is collected in
/// full, where a depth-counter cap would abandon it mid-way and silently
/// drop contract methods (a false-negative E0026, a missing dispatch row).
pub fn collect_trait_closure(program: &HirProgram, start: TypeId, out: &mut Vec<TypeId>) {
    let mut stack = vec![start];
    while let Some(i) = stack.pop() {
        if let HirTypeDef::Trait { extends, .. } = program.type_def(i) {
            // Skip before re-pushing parents: this is the cycle guard —
            // without it a back-edge re-queues an already-visited trait
            // and the loop never terminates.
            if out.contains(&i) {
                continue;
            }
            out.push(i);
            stack.extend_from_slice(extends);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::program::HirFunction;
    use crate::stmt::HirBlock;
    use crate::ty::HirType;
    use axle_diagnostics::Span;

    // ── NodeIdAllocator ─────────────────────────────────────────────

    #[test]
    fn test_node_id_allocator_fresh_advances_high_water() {
        let mut a = NodeIdAllocator::new(0);
        assert_eq!(a.high_water(), 0);
        let first = a.fresh();
        let second = a.fresh();
        assert_eq!(first, crate::HirNodeId::new(0));
        assert_eq!(second, crate::HirNodeId::new(1));
        assert_ne!(first, second, "every mint is unique");
        assert_eq!(a.high_water(), 2, "high-water tracks the count minted");
    }

    #[test]
    fn test_node_id_allocator_seeds_at_given_mark() {
        let mut a = NodeIdAllocator::new(42);
        assert_eq!(a.high_water(), 42);
        assert_eq!(a.fresh(), crate::HirNodeId::new(42));
        assert_eq!(a.high_water(), 43);
    }

    #[test]
    fn test_take_restore_node_id_allocator_round_trips_high_water() {
        let mut p = HirProgram::new();
        let before = p.alloc_node_id();
        let mut alloc = p.take_node_id_allocator();
        let minted = alloc.fresh();
        assert_ne!(before, minted);
        p.restore_node_id_allocator(alloc);
        // The next program-minted id must continue past the detached
        // allocator's high-water, never re-issue `minted`.
        let after = p.alloc_node_id();
        assert_ne!(after, minted, "restore advanced the program counter");
    }

    // ── HirProgram query helpers ────────────────────────────────────

    /// Build a program: free fn `main`, method fn `Shape.area`, class
    /// `Shape` (root, one method), class `Circle extends Shape`, and an
    /// alias — enough to exercise every query branch.
    fn fixture() -> (HirProgram, FunctionId, FunctionId, TypeId, TypeId, TypeId) {
        let mut p = HirProgram::new();
        let main_fid = p.push_function(HirFunction {
            name: "main".into(),
            body: HirBlock::empty(Span::dummy()),
            ..Default::default()
        });
        let area_fid = p.push_function(HirFunction {
            name: format!("Shape{}area", crate::naming::LLVM_SEP),
            body: HirBlock::empty(Span::dummy()),
            ..Default::default()
        });
        let shape = p.push_type(HirTypeDef::Class {
            name: "Shape".into(),
            base: None,
            traits: Vec::new(),
            fields: Vec::new(),
            methods: vec![area_fid],
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: Span::dummy(),
        });
        let circle = p.push_type(HirTypeDef::Class {
            name: "Circle".into(),
            base: Some(shape),
            traits: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: Span::dummy(),
        });
        let alias = p.push_type(HirTypeDef::Alias {
            name: "Int".into(),
            target: HirType::I32,
            span: Span::dummy(),
        });
        (p, main_fid, area_fid, shape, circle, alias)
    }

    #[test]
    fn test_function_returns_named_function() {
        let (p, main_fid, area_fid, ..) = fixture();
        assert_eq!(p.function(main_fid).name, "main");
        assert!(p.function(area_fid).name.ends_with("area"));
    }

    #[test]
    fn test_may_throw_for_defaults_false_without_analysis() {
        let (p, main_fid, ..) = fixture();
        assert!(
            !p.may_throw_for(main_fid),
            "an empty may_throw set means analysis has not run — conservative false"
        );
    }

    #[test]
    fn test_catch_closure_returns_stamped_set_and_falls_back_to_self() {
        let (mut p, _, _, shape, circle, _) = fixture();
        p.subclass_closure.insert(shape, vec![shape, circle]);
        assert_eq!(
            p.catch_closure(shape),
            vec![shape, circle],
            "a stamped entry is returned verbatim — `catch Shape` covers Circle"
        );
        assert_eq!(
            p.catch_closure(circle),
            vec![circle],
            "no entry falls back to `[expected]`, never empty"
        );
    }

    #[test]
    fn test_class_base_resolves_parent_and_none_for_root_and_non_class() {
        let (p, _, _, shape, circle, alias) = fixture();
        assert_eq!(p.class_base(circle), Some(shape), "Circle extends Shape");
        assert_eq!(p.class_base(shape), None, "root class has no base");
        assert_eq!(p.class_base(alias), None, "alias is not a class");
    }

    #[test]
    fn test_type_def_span_some_for_class_and_alias() {
        let (p, _, _, shape, _, alias) = fixture();
        assert!(p.type_def_span(shape).is_some());
        assert!(p.type_def_span(alias).is_some());
        assert!(
            p.type_def_span(TypeId::new(999)).is_none(),
            "out-of-range id yields None, not a panic"
        );
    }

    #[test]
    fn test_resolve_method_in_range_and_rejects_oob_and_non_class() {
        let (p, _, area_fid, shape, _, alias) = fixture();
        let m = p.resolve_method(shape, MethodId::new(0));
        assert_eq!(
            m.map(|f| f.name.as_str()),
            Some(p.function(area_fid).name.as_str())
        );
        assert!(
            p.resolve_method(shape, MethodId::new(5)).is_none(),
            "method index past the methods vec is None"
        );
        assert!(
            p.resolve_method(alias, MethodId::new(0)).is_none(),
            "non-class type has no methods"
        );
    }

    #[test]
    fn test_method_fn_id_matches_suffix_and_rejects_unknown() {
        let (p, _, area_fid, shape, _, alias) = fixture();
        assert_eq!(p.method_fn_id(shape, "area"), Some(area_fid));
        assert_eq!(
            p.method_fn_id(shape, "perimeter"),
            None,
            "no method with that name"
        );
        assert_eq!(
            p.method_fn_id(shape, "rea"),
            None,
            "a partial suffix must not match — the separator byte guards it"
        );
        assert_eq!(p.method_fn_id(alias, "area"), None, "non-class yields None");
    }

    // ── set_* mutators (pre-reserved-slot invariant) ────────────────

    #[test]
    fn test_set_function_preserves_id_on_prereserved_slot() {
        let (mut p, main_fid, ..) = fixture();
        p.set_function(
            main_fid,
            HirFunction {
                id: FunctionId::new(999), // overwritten by set_function
                name: "renamed_main".into(),
                body: HirBlock::empty(Span::dummy()),
                ..Default::default()
            },
        );
        assert_eq!(p.function(main_fid).name, "renamed_main");
        assert_eq!(
            p.function(main_fid).id,
            main_fid,
            "set_function overwrites the id with the slot's own id"
        );
    }

    #[test]
    #[should_panic(expected = "pre-reserved by push_function")]
    fn test_set_function_out_of_range_panics_with_invariant() {
        let (mut p, ..) = fixture();
        p.set_function(
            FunctionId::new(999),
            HirFunction {
                name: "oob".into(),
                body: HirBlock::empty(Span::dummy()),
                ..Default::default()
            },
        );
    }

    #[test]
    fn test_set_type_overwrites_and_preserves_id() {
        let (mut p, _, _, shape, _, _) = fixture();
        p.set_type(
            shape,
            HirTypeDef::Alias {
                name: "ShapeAlias".into(),
                target: HirType::I32,
                span: Span::dummy(),
            },
        );
        assert!(matches!(p.type_def(shape), HirTypeDef::Alias { .. }));
        assert_eq!(
            p.types[shape.0 as usize].0, shape,
            "the slot id is preserved"
        );
    }

    #[test]
    #[should_panic(expected = "pre-reserved by push_type")]
    fn test_set_type_out_of_range_panics_with_invariant() {
        let (mut p, ..) = fixture();
        p.set_type(
            TypeId::new(999),
            HirTypeDef::Alias {
                name: "oob".into(),
                target: HirType::I32,
                span: Span::dummy(),
            },
        );
    }

    // ── inheritance queries ─────────────────────────────────────────

    #[test]
    fn test_class_is_throwable_reads_exception_variant() {
        let (mut p, _, _, shape, _, _) = fixture();
        // A plain class is never throwable, whatever its name.
        assert!(!p.class_is_throwable(shape));
        // An `exception` type is throwable; so is one derived from it —
        // each is its own `Exception` variant, the authoritative marker.
        let root = p.push_type(HirTypeDef::Exception {
            name: "Throwable".into(),
            base: None,
            traits: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            span: Span::dummy(),
        });
        let derived = p.push_type(HirTypeDef::Exception {
            name: "IOException".into(),
            base: Some(root),
            traits: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            span: Span::dummy(),
        });
        assert!(p.class_is_throwable(root));
        assert!(p.class_is_throwable(derived));
    }

    #[test]
    fn test_class_extends_is_strict() {
        let (p, _, _, shape, circle, _) = fixture();
        assert!(p.class_extends(circle, shape), "Circle extends Shape");
        assert!(
            !p.class_extends(shape, shape),
            "class_extends is strict — a class does not extend itself"
        );
        assert!(!p.class_extends(shape, circle), "no upward edge");
    }

    #[test]
    fn test_class_implements_transitive_through_base_chain() {
        let mut p = HirProgram::new();
        let iface = p.push_type(HirTypeDef::Trait {
            name: "Closeable".into(),
            extends: Vec::new(),
            methods: Vec::new(),
            span: Span::dummy(),
        });
        let base = p.push_type(HirTypeDef::Class {
            name: "Resource".into(),
            base: None,
            traits: vec![iface],
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: Span::dummy(),
        });
        let derived = p.push_type(HirTypeDef::Class {
            name: "FileResource".into(),
            base: Some(base),
            traits: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: Span::dummy(),
        });
        assert!(p.class_implements(base, iface), "base implements directly");
        assert!(
            p.class_implements(derived, iface),
            "derived inherits the implementation through its base chain"
        );
    }

    /// `class_implements` walks `trait … extends …` chains transitively:
    /// a class declaring only the derived trait still implements every
    /// trait that derived trait extends.
    #[test]
    fn test_class_implements_transitive_through_trait_extends() {
        let mut p = HirProgram::new();
        let root = p.push_type(trait_def("Closeable", Vec::new()));
        let derived = p.push_type(trait_def("Resource", vec![root]));
        let class = p.push_type(HirTypeDef::Class {
            name: "FileHandle".into(),
            base: None,
            traits: vec![derived],
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: Span::dummy(),
        });
        assert!(
            p.class_implements(class, derived),
            "the directly declared trait is implemented"
        );
        assert!(
            p.class_implements(class, root),
            "Resource extends Closeable, so the class implements Closeable transitively"
        );
        assert!(
            !p.class_implements(class, TypeId::new(999)),
            "an unrelated trait id is not implemented"
        );
    }

    fn trait_def(name: &str, extends: Vec<TypeId>) -> HirTypeDef {
        HirTypeDef::Trait {
            name: name.into(),
            methods: Vec::new(),
            extends,
            span: Span::dummy(),
        }
    }

    /// A wide closure (one trait extending many direct parents) is
    /// collected in full — the property a depth cap would have broken,
    /// silently dropping the last parents' contract methods.
    #[test]
    fn test_collect_trait_closure_wide_is_complete() {
        let mut p = HirProgram::new();
        let count = axle_common::limits::MAX_INHERITANCE_DEPTH + 4;
        let parents: Vec<TypeId> = (0..count)
            .map(|i| p.push_type(trait_def(&format!("I{i}"), Vec::new())))
            .collect();
        let combined = p.push_type(trait_def("Combined", parents.clone()));
        let mut out = Vec::new();
        collect_trait_closure(&p, combined, &mut out);
        assert_eq!(out.len(), count + 1, "Combined itself plus every parent");
        for parent in parents {
            assert!(out.contains(&parent));
        }
    }

    /// A cyclic `extends` graph terminates (each trait collected once)
    /// instead of looping forever — the `out.contains` guard fires
    /// before a back-edge re-queues an already-visited trait.
    #[test]
    fn test_collect_trait_closure_cycle_terminates() {
        let mut p = HirProgram::new();
        let a = p.push_type(trait_def("A", Vec::new()));
        let b = p.push_type(trait_def("B", vec![a]));
        // Close the cycle: A extends B, B extends A.
        p.set_type(a, trait_def("A", vec![b]));
        let mut out = Vec::new();
        collect_trait_closure(&p, a, &mut out);
        assert_eq!(out.len(), 2);
        assert!(out.contains(&a) && out.contains(&b));
    }
}
