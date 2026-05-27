//! Pre-computed indices over an `HirProgram`.
//!
//! Centralises the `constructors`, `class_bases`, `class_by_name`,
//! and `class_defs` maps so the invariant "rebuilt once, then
//! read-only" lives with the type. Rebuilding them inline inside
//! [`ProgramCodegen`] would cost an O(T + F) scan per compile.
//!
//! [`ProgramCodegen`]: ../../../axle_codegen/src/hir_codegen/mod.rs

use std::collections::HashMap;

use crate::naming::{ctor_of, dtor_of};
use crate::program::{HirProgram, HirTypeDef};
use crate::{FunctionId, TypeId};

/// Derived read-only indices over an [`HirProgram`].
///
/// Borrows the program for `'hir`. Rebuilt every time the codegen
/// enters [`crate::program::HirProgram`] — never mutated after
/// [`TypeIndices::compute`] returns.
#[derive(Debug, Default, Clone)]
pub struct TypeIndices<'hir> {
    /// Class `TypeId` → its `__ctor` [`FunctionId`].
    ///
    /// Populated only for classes whose `RegisterVisitor` pushed a
    /// `{ClassName}::__ctor` function; stdlib handle classes and
    /// classes whose ctor synthesis failed early will be absent.
    pub constructors: HashMap<TypeId, FunctionId>,

    /// Class `TypeId` → its `__dtor` [`FunctionId`]. Populated only
    /// for classes that declared an explicit `destructor` block.
    pub destructors: HashMap<TypeId, FunctionId>,

    /// Class `TypeId` → parent `TypeId` (`None` for root classes).
    pub class_bases: HashMap<TypeId, Option<TypeId>>,

    /// Class name → `TypeId`. Borrows the name from the `HirTypeDef`
    /// so programs with many classes pay no extra string storage.
    pub class_by_name: HashMap<&'hir str, TypeId>,

    /// Class `TypeId` → its [`HirTypeDef`]. Lets callers replace
    /// `hir.types.iter().find(|(id, _)| *id == tid)` (O(T)) with an
    /// O(1) lookup.
    pub class_defs: HashMap<TypeId, &'hir HirTypeDef>,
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
        // variants (Struct, Interface, Enum, Alias) only contribute
        // to `class_defs` via the shared map (kept global so callers
        // asking "is there a HirTypeDef for this TypeId" get O(1)).
        for (type_id, def) in &program.types {
            indices.class_defs.insert(*type_id, def);
            if let HirTypeDef::Class { name, base, .. } = def {
                indices.class_by_name.insert(name.as_str(), *type_id);
                indices.class_bases.insert(*type_id, *base);
            }
        }

        // Pass 2 — resolve each class' ctor + dtor.
        //
        // Key off `HirFunctionKind::Constructor { class }` /
        // `Destructor { class }` first so post-rewrite names (the
        // stdlib build mangles cloned `Class<i64, f64>::__ctor`
        // into the canonical FFI symbol, dropping the `::__ctor`
        // suffix the name lookup relies on) still resolve. The
        // name-based fallback below covers functions that don't
        // carry a `Constructor` / `Destructor` kind.
        use crate::program::HirFunctionKind;
        for f in &program.functions {
            match f.kind {
                HirFunctionKind::Constructor { class, .. } => {
                    // Two ctors claiming the same TypeId is a sema
                    // invariant violation — surface it in debug
                    // builds so the upstream bug is caught here
                    // rather than as a missing ctor body downstream.
                    debug_assert!(
                        !indices.constructors.contains_key(&class),
                        "two Constructor functions for class TypeId({})",
                        class.0,
                    );
                    indices.constructors.entry(class).or_insert(f.id);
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
        for (class_id, def) in &program.types {
            if let HirTypeDef::Class { name, .. } = def {
                if !indices.constructors.contains_key(class_id) {
                    let qualified_ctor = ctor_of(name);
                    if let Some(ctor_fn) =
                        program.functions.iter().find(|f| f.name == qualified_ctor)
                    {
                        indices.constructors.insert(*class_id, ctor_fn.id);
                    }
                }
                if !indices.destructors.contains_key(class_id) {
                    let qualified_dtor = dtor_of(name);
                    if let Some(dtor_fn) =
                        program.functions.iter().find(|f| f.name == qualified_dtor)
                    {
                        indices.destructors.insert(*class_id, dtor_fn.id);
                    }
                }
            }
        }

        indices
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::program::{HirFunction, HirProgram, HirTypeDef};
    use crate::{FunctionId, HirBlock, HirType};
    use axle_diagnostics::Span;

    fn empty_fn(name: &str) -> HirFunction {
        HirFunction {
            kind: crate::HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: name.into(),
            params: Vec::new(),
            return_type: HirType::Unit,
            body: HirBlock::new(Vec::new(), Span::dummy()),
            throws: Vec::new(),
            is_async: false,
            is_native: false,
            locals: Vec::new(),
            span: Span::dummy(),
            fp_mode: crate::FpMode::default(),
            may_throw: false,
            uses_arena: false,
            ctor_inits_all: false,
            effective_return_type: HirType::Unit,
            inline_hint: crate::InlineHint::None,
            link_name: None,
        }
    }

    #[test]
    fn compute_indexes_two_classes_with_base() {
        let mut p = HirProgram::new();

        let parent_id = p.push_type(HirTypeDef::Class {
            name: "Animal".into(),
            is_abstract: false,
            base: None,
            interfaces: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: axle_diagnostics::Span::dummy(),
        });
        let child_id = p.push_type(HirTypeDef::Class {
            name: "Cat".into(),
            is_abstract: false,
            base: Some(parent_id),
            interfaces: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: axle_diagnostics::Span::dummy(),
        });

        // Ctor for Cat only (Animal has none).
        let cat_ctor = p.push_function(empty_fn("Cat::__ctor"));

        let idx = TypeIndices::compute(&p);

        assert_eq!(idx.class_by_name.get("Animal"), Some(&parent_id));
        assert_eq!(idx.class_by_name.get("Cat"), Some(&child_id));
        assert_eq!(idx.class_bases.get(&parent_id), Some(&None));
        assert_eq!(idx.class_bases.get(&child_id), Some(&Some(parent_id)));
        assert_eq!(idx.constructors.get(&child_id), Some(&cat_ctor));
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
