//! Pre-computed indices over an `HirProgram`.
//!
//! Centralises the `constructors`, `class_bases`, `class_by_name`,
//! and `class_defs` maps so the invariant "rebuilt once, then
//! read-only" lives with the type. Rebuilding them inline inside
//! [`ProgramCodegen`] would cost an O(T + F) scan per compile.
//!
//! [`ProgramCodegen`]: ../../../axle_codegen_lowering/src/mod.rs

use std::collections::{BTreeMap, HashMap};

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::naming::{CTOR_SUFFIX, DTOR_SUFFIX};

use crate::program::{HirProgram, HirTypeDef};

/// Derived read-only indices over an [`HirProgram`].
///
/// Borrows the program for `'hir`. Rebuilt every time the codegen
/// enters [`crate::program::HirProgram`] — never mutated after
/// [`TypeIndices::compute`] returns.
#[derive(Debug, Default, Clone)]
pub struct TypeIndices<'hir> {
    /// Class `TypeId` → its constructor [`FunctionId`]s, in declaration order.
    ///
    /// A class may declare several constructors; which one a call runs is
    /// resolved in sema and stamped on the allocation node, so this index is the
    /// whole set — a consumer that needs one answer asks [`Self::constructor`].
    ///
    /// Populated only for classes that pushed a `{ClassName}::__ctor` function;
    /// stdlib handle classes and classes whose ctor synthesis failed early will
    /// be absent.
    pub constructors: HashMap<TypeId, Vec<FunctionId>>,

    /// Class `TypeId` → its `__dtor` [`FunctionId`]. Populated only
    /// for classes that declared an explicit `destructor` block.
    pub destructors: HashMap<TypeId, FunctionId>,

    /// Class `TypeId` → parent `TypeId` (`None` for root classes).
    pub class_bases: HashMap<TypeId, Option<TypeId>>,

    /// Class name → `TypeId`. Borrows the name from the `HirTypeDef`
    /// so programs with many classes pay no extra string storage.
    pub class_by_name: HashMap<&'hir str, TypeId>,

    /// Class `TypeId` → its [`HirTypeDef`]. Lets callers replace
    /// `hir.types.iter().find(|(id, _)| *id == tid)` (O(T)) with a
    /// logarithmic lookup.
    ///
    /// Ordered, unlike its siblings: the one pass that walks every type files a
    /// decision per type as it goes, and the journal must list them in id order
    /// on every run rather than in the hasher's.
    pub class_defs: BTreeMap<TypeId, &'hir HirTypeDef>,
}

impl<'hir> TypeIndices<'hir> {
    /// Walk `program` once and populate every index.
    ///
    /// Cost: `O(T + F)` where `T = program.types.len()` and
    /// `F = program.functions.len()`. Every class contributes at
    /// most one ctor lookup; every non-class type contributes one
    /// `class_defs` insert and nothing else.
    pub fn compute(program: &'hir HirProgram) -> Self {
        let mut indices = Self::default();

        // Pass 1 — index every class by name / base / def. Non-class
        // variants (Struct, Trait, Enum, Alias) only contribute
        // to `class_defs` via the shared map (kept global so callers
        // asking "is there a HirTypeDef for this TypeId" get O(1)).
        for (type_id, def) in &program.types {
            indices.class_defs.insert(*type_id, def);
            if let HirTypeDef::Class { name, base, .. } | HirTypeDef::Exception { name, base, .. } =
                def
            {
                indices.class_by_name.insert(name.as_str(), *type_id);
                indices.class_bases.insert(*type_id, *base);
            }
        }

        // Pass 2 — resolve each class' ctor + dtor.
        //
        // Key off `Constructor { class }` / `Destructor { class }` first, so a
        // post-rewrite name (the stdlib build mangles a cloned ctor to the
        // canonical FFI symbol, dropping `::__ctor`) still resolves; the
        // name-based fallback below covers a plain `Free` registration.
        use axle_hir_core::verdict::HirFunctionKind;
        for f in &program.functions {
            match f.kind {
                HirFunctionKind::Constructor { class, .. } => {
                    // A class may declare several constructors; each is
                    // appended in `functions` order (declaration order, since
                    // pass 1 reserves them in source order).
                    indices.constructors.entry(class).or_default().push(f.id);
                }
                HirFunctionKind::Destructor { class, .. } => {
                    debug_assert!(
                        !indices.destructors.contains_key(&class),
                        "two Destructor functions for class TypeId({})",
                        class.0,
                    );
                    indices.destructors.entry(class).or_insert(f.id);
                }
                HirFunctionKind::Free
                | HirFunctionKind::Method { .. }
                | HirFunctionKind::StaticMethod { .. } => {}
            }
        }
        // The by-kind pass misses a ctor / dtor registered as plain `Free`, so
        // each class's name is resolved through the shared member index.
        let constructors = program.member_by_class_name(CTOR_SUFFIX);
        let destructors = program.member_by_class_name(DTOR_SUFFIX);
        for (class_id, def) in &program.types {
            if let HirTypeDef::Class { name, .. } | HirTypeDef::Exception { name, .. } = def {
                if !indices.constructors.contains_key(class_id) {
                    if let Some(fid) = constructors.get(name.as_str()) {
                        indices.constructors.insert(*class_id, vec![*fid]);
                    }
                }
                if !indices.destructors.contains_key(class_id) {
                    if let Some(fid) = destructors.get(name.as_str()) {
                        indices.destructors.insert(*class_id, *fid);
                    }
                }
            }
        }

        indices
    }

    /// The class's constructors, in declaration order.
    pub fn constructors_of(&self, class: TypeId) -> &[FunctionId] {
        self.constructors
            .get(&class)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// The class's constructor as a single answer — the **first** in
    /// declaration order.
    ///
    /// For a caller that must name *a* constructor and has no allocation node to
    /// read the resolved one off (a `Foo(args)` call target, which carries no
    /// `ctor_fid`). A site that runs a specific constructor reads it off the node
    /// (`HirAllocation::ctor_fid`); this is the class-level fallback, and it is
    /// the right answer only for a class that declares one constructor.
    pub fn constructor(&self, class: TypeId) -> Option<FunctionId> {
        self.constructors
            .get(&class)
            .and_then(|ctors| ctors.first())
            .copied()
    }

    /// Every indexed type, in id order.
    ///
    /// The order is part of the contract: a pass that files a decision per type
    /// as it walks them lists them the same way on every run.
    pub fn type_ids(&self) -> impl Iterator<Item = TypeId> + '_ {
        self.class_defs.keys().copied()
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ty::HirType;

    use super::*;
    use crate::program::{HirFunction, HirProgram, HirTypeDef};
    use crate::stmt::HirBlock;

    fn empty_fn(name: &str) -> HirFunction {
        HirFunction {
            name: name.into(),
            body: HirBlock::new(Vec::new(), Span::dummy()),
            ..Default::default()
        }
    }

    #[test]
    fn compute_indexes_two_classes_with_base() {
        let mut p = HirProgram::new();

        let parent_id = p.push_type(HirTypeDef::Class {
            name: "Animal".into(),
            base: None,
            traits: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: axle_diagnostics::Span::dummy(),
            facts: Default::default(),
        });
        let child_id = p.push_type(HirTypeDef::Class {
            name: "Cat".into(),
            base: Some(parent_id),
            traits: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: axle_diagnostics::Span::dummy(),
            facts: Default::default(),
        });

        // Ctor for Cat only (Animal has none).
        let cat_ctor = p.push_function(empty_fn("Cat::__ctor"));

        let idx = TypeIndices::compute(&p);

        assert_eq!(idx.class_by_name.get("Animal"), Some(&parent_id));
        assert_eq!(idx.class_by_name.get("Cat"), Some(&child_id));
        assert_eq!(idx.class_bases.get(&parent_id), Some(&None));
        assert_eq!(idx.class_bases.get(&child_id), Some(&Some(parent_id)));
        assert_eq!(idx.constructors.get(&child_id), Some(&vec![cat_ctor]));
        assert!(!idx.constructors.contains_key(&parent_id));
        assert!(idx.class_defs.contains_key(&parent_id));
        assert!(idx.class_defs.contains_key(&child_id));
    }

    #[test]
    fn compute_ignores_non_class_types() {
        let mut p = HirProgram::new();
        let alias_id = p.push_type(HirTypeDef::Alias {
            name: "MyInt".into(),
            target: HirType::I32,
            span: axle_diagnostics::Span::dummy(),
        });
        let idx = TypeIndices::compute(&p);
        assert!(idx.class_by_name.is_empty());
        assert!(idx.class_bases.is_empty());
        assert!(idx.constructors.is_empty());
        assert!(idx.class_defs.contains_key(&alias_id));
    }

    #[test]
    fn compute_empty_program_is_empty() {
        let p = HirProgram::new();
        let idx = TypeIndices::compute(&p);
        assert!(idx.class_by_name.is_empty());
        assert!(idx.class_bases.is_empty());
        assert!(idx.constructors.is_empty());
        assert!(idx.class_defs.is_empty());
    }
}
