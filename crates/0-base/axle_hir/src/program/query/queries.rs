//! Read-side accessors on [`HirProgram`] — function / type / lambda
//! / string lookup, exception query, class-base / method-lookup helpers.
//! Node-id minting lives in the sibling [`crate::program::mint::node_id_alloc`].

use std::collections::HashSet;

use axle_common::abi::symbol_dispatch;
use axle_diagnostics::Span;

use crate::ids::{FunctionId, LambdaId, MethodId, StringId, TypeId};
use crate::naming;
use crate::program::{
    HirFunction, HirLambda, HirProgram, HirTypeDef, TraitDefaultImpl, TraitEdgeArgs,
};
use crate::ty::HirType;

use super::trait_queries::{class_implements, collect_trait_closure};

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

    /// Whether a call to `id` can let an exception out to its caller — the
    /// id-keyed face of [`HirFunction::may_throw`], the question codegen asks at
    /// every call site before planting the post-call poll.
    ///
    /// `false` for an id the program does not carry, and for a function
    /// `may_throw::compute` has not reached: an empty mask is the default, the
    /// direction that drops the poll. The analysis taints every function when
    /// it cannot resolve the call graph, so it never leaves that window open.
    pub fn may_throw_for(&self, id: FunctionId) -> bool {
        self.try_function(id)
            .filter(|f| f.id == id)
            .is_some_and(HirFunction::may_throw)
    }

    /// The functions whose write summary is `Nothing`: a call to one leaves every
    /// caller-visible fact standing.
    pub fn functions_writing_nothing(&self) -> HashSet<FunctionId> {
        self.functions
            .iter()
            .filter(|f| f.writes_when_called.is_nothing())
            .map(|f| f.id)
            .collect()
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

    /// The mutable half of [`Self::type_def`], for a pass that rewrites a
    /// definition in place. Same discipline: ids are minted from the program,
    /// so an out-of-range one is a programming error, not a lookup miss.
    pub fn type_def_mut(&mut self, id: TypeId) -> &mut HirTypeDef {
        &mut self
            .types
            .get_mut(id.0 as usize)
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

    /// Return the direct base-class `TypeId` of a class type, if any.
    /// Returns `None` for non-class types and root classes.
    pub fn class_base(&self, id: TypeId) -> Option<TypeId> {
        // Delegates rather than repeating the match: a new `HirTypeDef`
        // variant that carries a base must be recognised by *both* the
        // program-shaped and the slice-shaped reader, and two copies of one
        // exhaustive match are two chances to update only one.
        super::hierarchy::class_base_of(&self.types, id)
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
        let fid = def.method_slots().get(method.0 as usize).copied()?;
        self.functions.get(fid.0 as usize)
    }

    /// Every `(definition, method)` pair with the function it resolves to — the
    /// table [`Self::resolve_method`] indexes, for a pass that must look methods
    /// up while it holds the type table mutably.
    pub fn method_functions(&self) -> impl Iterator<Item = ((TypeId, MethodId), FunctionId)> + '_ {
        self.types.iter().flat_map(|(id, def)| {
            def.method_slots()
                .iter()
                .enumerate()
                .map(move |(index, function)| ((*id, MethodId::new(index as u32)), *function))
        })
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
        let sep = naming::LLVM_SEP.as_bytes();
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

    /// Every `exception` type the program declares, in id order — the
    /// enumeration form of [`Self::class_is_throwable`], read off the same
    /// stamped variant.
    pub fn exception_types(&self) -> impl Iterator<Item = TypeId> + '_ {
        self.types
            .iter()
            .filter(|(_, def)| matches!(def, HirTypeDef::Exception { .. }))
            .map(|(id, _)| *id)
    }

    /// `true` iff `id`'s `base` chain reaches `ancestor`. Strict —
    /// `class_extends(id, id) == false`.
    pub fn class_extends(&self, id: TypeId, ancestor: TypeId) -> bool {
        self.ancestors(id).any(|c| c == ancestor)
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
    /// the vtable build (`hir_analyses::trait_dispatch_rows`) iterate — so the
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

    /// `true` when `id` names a `trait`. Bounds-safe: an out-of-range id
    /// degrades to `false`.
    pub fn is_trait(&self, id: TypeId) -> bool {
        matches!(
            self.types.get(id.0 as usize).map(|(_, def)| def),
            Some(HirTypeDef::Trait { .. })
        )
    }

    /// The type arguments `class_id` (or the nearest base in its chain that
    /// lists `trait_id`) wrote for that trait — `[i32]` for
    /// `class Counter : Iterator<i32>`. `Some(&[])` for a bare `: Iterator`
    /// edge, `None` when no class in the chain lists the trait.
    ///
    /// Walks the chain because conformance asks about a subclass for the
    /// contracts a base declared: the arguments belong to the class that wrote
    /// the edge, not to the one being checked. The rows are few and read only
    /// by the conformance check, so the lookup is a scan.
    pub fn edge_args_of(&self, class_id: TypeId, trait_id: TypeId) -> Option<&[HirType]> {
        self.edge_of(class_id, trait_id)
            .map(|edge| edge.args.as_slice())
    }

    /// `true` when a value of `class` can stand behind a slot typed as
    /// `trait_id` applied to `args` — its own clause bound the same arguments,
    /// or it is a coercion box (which writes no clause and proves the contract
    /// by its dispatch row). A struct or enum has no clause to compare.
    ///
    /// Errs **permissive**: a value type, or an id that names nothing, answers
    /// `true`, because the rule rejects a clause binding other arguments and
    /// such a type binds none. A class that lists the trait with different
    /// arguments, or none, answers `false`.
    pub fn serves_trait_application(
        &self,
        class: TypeId,
        trait_id: TypeId,
        args: &[HirType],
    ) -> bool {
        if self
            .trait_box_rows
            .iter()
            .any(|row| row.box_class == class && row.trait_id == trait_id)
        {
            return true;
        }
        match self.types.get(class.0 as usize).map(|(_, def)| def) {
            Some(HirTypeDef::Class { .. } | HirTypeDef::Exception { .. }) => {
                self.edge_args_of(class, trait_id) == Some(args)
            }
            Some(
                HirTypeDef::Struct { .. }
                | HirTypeDef::Trait { .. }
                | HirTypeDef::Enum { .. }
                | HirTypeDef::Alias { .. },
            )
            | None => true,
        }
    }

    /// The arguments `class_id` binds `trait_id`'s parameters to, whether the
    /// class lists the trait itself ([`Self::edge_args_of`]) or reaches it
    /// through a trait it lists: `class Counter : Iterable<i32>` over
    /// `trait Iterable<T> : Iterator<T>` binds `Iterator`'s parameter to `i32`.
    ///
    /// Each supertrait edge states its arguments in the subtrait's own scope,
    /// so they are bound to the arguments the subtrait was reached with before
    /// the walk goes on. `None` when no clause on the chain reaches the trait;
    /// a clause that lists a generic trait bare leaves the parameters unbound
    /// in the answer, which the conformance check reads as undecided.
    pub fn closure_args_of(&self, class_id: TypeId, trait_id: TypeId) -> Option<Vec<HirType>> {
        if let Some(args) = self.edge_args_of(class_id, trait_id) {
            return Some(args.to_vec());
        }
        let chain: Vec<TypeId> = self.base_chain(class_id).collect();
        let mut visited: Vec<TypeId> = Vec::new();
        self.trait_edge_args
            .iter()
            .filter(|edge| chain.contains(&edge.class))
            .find_map(|edge| self.args_down_to(edge.trait_id, &edge.args, trait_id, &mut visited))
    }

    /// The arguments `target` receives when `from` is applied to `from_args`
    /// and its supertrait edges are followed. `visited` keeps a diamond or a
    /// cyclic `extends` from being walked twice.
    fn args_down_to(
        &self,
        from: TypeId,
        from_args: &[HirType],
        target: TypeId,
        visited: &mut Vec<TypeId>,
    ) -> Option<Vec<HirType>> {
        if from == target {
            return Some(from_args.to_vec());
        }
        if visited.contains(&from) {
            return None;
        }
        visited.push(from);
        self.trait_edge_args
            .iter()
            .filter(|edge| edge.class == from)
            .find_map(|edge| {
                let bound: Vec<HirType> = edge
                    .args
                    .iter()
                    .map(|arg| arg.with_type_params_bound(from_args))
                    .collect();
                self.args_down_to(edge.trait_id, &bound, target, visited)
            })
    }

    /// The edge by which `class_id` (or the nearest base in its chain that
    /// lists `trait_id`) lists the trait — the row [`Self::edge_args_of`] reads
    /// the arguments from. Its [`TraitEdgeArgs::class`] is the class that wrote
    /// the clause, which is not `class_id` for an inherited edge.
    pub fn edge_of(&self, class_id: TypeId, trait_id: TypeId) -> Option<&TraitEdgeArgs> {
        self.base_chain(class_id).find_map(|cls| {
            self.trait_edge_args
                .iter()
                .find(|edge| edge.class == cls && edge.trait_id == trait_id)
        })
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
    /// The reserved `trait_default_impls` row for `method` on `class_id` or a
    /// base in its chain.
    pub fn trait_default_row(&self, class_id: TypeId, method: &str) -> Option<&TraitDefaultImpl> {
        let chain: Vec<TypeId> = self.base_chain(class_id).collect();
        self.trait_default_impls
            .iter()
            .find(|d| d.method_name == method && chain.contains(&d.class_id))
    }

    pub fn trait_default_impl_for(&self, class_id: TypeId, method: &str) -> Option<FunctionId> {
        self.trait_default_row(class_id, method).map(|d| d.function)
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
    fn_name.ends_with(&symbol_dispatch::method_symbol_suffix(class_name, method))
}

/// Simple method name (`"read"`) from a mangled function name (`"Mem.read"`).
/// Falls back to the whole name when no separator is present.
fn simple_method_name(name: &str) -> &str {
    match name.rsplit_once(naming::LLVM_SEP) {
        Some((_, m)) => m,
        None => name,
    }
}

#[cfg(test)]
mod tests {
    use axle_common::limits;
    use axle_diagnostics::Span;

    use super::*;
    use crate::program::HirFunction;
    use crate::stmt::HirBlock;
    use crate::ty::HirType;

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
            name: format!("Shape{}area", naming::LLVM_SEP),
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
            facts: Default::default(),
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
            facts: Default::default(),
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
            "an empty mask means the analysis has not run, so the answer is false"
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
            name: "Exception".into(),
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
            type_params: Vec::new(),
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
            facts: Default::default(),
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
            facts: Default::default(),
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
            facts: Default::default(),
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
            type_params: Vec::new(),
            methods: Vec::new(),
            extends,
            span: Span::dummy(),
        }
    }

    /// The arguments a class wrote for a trait are found on the class that
    /// wrote the edge, and a subclass reads its base's — conformance asks
    /// about the subclass for the contracts the base declared.
    #[test]
    fn test_trait_edge_args_resolve_along_the_base_chain() {
        let mut p = HirProgram::new();
        let iface = p.push_type(trait_def("Iterator", Vec::new()));
        let other = p.push_type(trait_def("Other", Vec::new()));
        let class = |base: Option<TypeId>, traits: Vec<TypeId>| HirTypeDef::Class {
            name: "C".into(),
            base,
            traits,
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: Span::dummy(),
            facts: Default::default(),
        };
        let base = p.push_type(class(None, vec![iface]));
        let derived = p.push_type(class(Some(base), Vec::new()));
        p.record_trait_edge_args(crate::program::TraitEdgeArgs {
            class: base,
            trait_id: iface,
            args: vec![HirType::I32],
        });
        assert_eq!(p.edge_args_of(base, iface), Some(&[HirType::I32][..]));
        assert_eq!(p.edge_args_of(derived, iface), Some(&[HirType::I32][..]));
        assert_eq!(
            p.edge_of(derived, iface).map(|edge| edge.class),
            Some(base),
            "the edge is owned by the class that wrote the clause"
        );
        assert_eq!(
            p.edge_args_of(derived, other),
            None,
            "an edge states arguments for its own trait only"
        );
    }

    /// The program of `trait Iterable<T> : Iterator<T>` and a class listing
    /// `Iterable<i32>`: the class, `Iterable` and `Iterator` in that order.
    fn iterable_program() -> (HirProgram, TypeId, TypeId, TypeId) {
        let mut p = HirProgram::new();
        let iterator = p.push_type(trait_def("Iterator", Vec::new()));
        let iterable = p.push_type(trait_def("Iterable", vec![iterator]));
        let class = p.push_type(HirTypeDef::Class {
            name: "Counter".into(),
            base: None,
            traits: vec![iterable],
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: Span::dummy(),
            facts: Default::default(),
        });
        p.record_trait_edge_args(crate::program::TraitEdgeArgs {
            class,
            trait_id: iterable,
            args: vec![HirType::I32],
        });
        p.record_trait_edge_args(crate::program::TraitEdgeArgs {
            class: iterable,
            trait_id: iterator,
            args: vec![HirType::TypeParam(0)],
        });
        (p, class, iterable, iterator)
    }

    /// A trait the class reaches only through one it lists is bound to the
    /// arguments the supertrait edge passes up, with the subtrait's own
    /// parameters replaced by what the class wrote.
    #[test]
    fn test_closure_args_of_binds_a_supertrait_through_the_listed_trait() {
        let (p, class, iterable, iterator) = iterable_program();
        assert_eq!(p.closure_args_of(class, iterable), Some(vec![HirType::I32]));
        assert_eq!(p.closure_args_of(class, iterator), Some(vec![HirType::I32]));
    }

    #[test]
    fn test_closure_args_of_answers_none_when_no_clause_reaches_the_trait() {
        let (mut p, class, _, _) = iterable_program();
        let unrelated = p.push_type(trait_def("Unrelated", Vec::new()));
        assert_eq!(p.closure_args_of(class, unrelated), None);
    }

    /// A cyclic `extends` is diagnosed elsewhere; the walk must still end.
    #[test]
    fn test_closure_args_of_terminates_on_a_cyclic_extends() {
        let (mut p, class, iterable, iterator) = iterable_program();
        p.record_trait_edge_args(crate::program::TraitEdgeArgs {
            class: iterator,
            trait_id: iterable,
            args: vec![HirType::TypeParam(0)],
        });
        let unrelated = p.push_type(trait_def("Unrelated", Vec::new()));
        assert_eq!(p.closure_args_of(class, unrelated), None);
    }

    /// A wide closure (one trait extending many direct parents) is
    /// collected in full — the property a depth cap would have broken,
    /// silently dropping the last parents' contract methods.
    #[test]
    fn test_collect_trait_closure_wide_is_complete() {
        let mut p = HirProgram::new();
        let count = limits::MAX_INHERITANCE_DEPTH + 4;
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
