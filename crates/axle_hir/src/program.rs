//! `HirFunction` / `HirProgram` — the top-level HIR container.
//!
//! See audit §3.1–§3.2. `HirProgram` is the eventual replacement for
//! the current `TypedProgram` (which today bundles an AST-muted
//! Program with the three NodeId-keyed maps). `HirProgram` keeps
//! each HIR item addressed by a typed id so the tree stays flat and
//! references stay Copy.
//!
//! The types here are deliberately **minimal but complete**: enough
//! to hold every kind of declaration Axle supports, but no helpers
//! yet for AST→HIR construction. That conversion is a separate
//! phase.

use crate::ids::{FunctionId, GlobalId, LambdaId, LocalId, ParamId, StringId, TypeId};
use crate::stmt::HirBlock;
use crate::ty::HirType;
use axle_ast::OwnershipKind;
use axle_common::Span;

/// One parameter of a function — resolved name, type, ownership, id.
#[derive(Debug, Clone)]
pub struct HirParameter {
    pub id: ParamId,
    pub name: String,
    pub ty: HirType,
    pub ownership: OwnershipKind,
    pub span: Span,
}

/// One local binding introduced inside a function body.
#[derive(Debug, Clone)]
pub struct HirLocal {
    pub id: LocalId,
    pub name: String,
    pub ty: HirType,
    pub span: Span,
}

/// A top-level function — name, signature, body, and the locals
/// table accumulated during HIR construction.
#[derive(Debug, Clone)]
pub struct HirFunction {
    pub id: FunctionId,
    pub name: String,
    pub params: Vec<HirParameter>,
    pub return_type: HirType,
    pub body: HirBlock,
    pub throws: Vec<HirType>,
    pub is_async: bool,
    pub is_native: bool,
    /// Locals introduced in the body, addressed by `LocalId`.
    pub locals: Vec<HirLocal>,
    pub span: Span,
}

/// A lambda body, stored separately from the `HirExpr::Lambda(LambdaId)`
/// reference that introduces it.
#[derive(Debug, Clone)]
pub struct HirLambda {
    pub id: LambdaId,
    pub params: Vec<HirParameter>,
    pub return_type: HirType,
    pub body: HirBlock,
    pub is_async: bool,
    pub span: Span,
}

/// One field of a struct / class layout.
#[derive(Debug, Clone)]
pub struct HirField {
    pub name: String,
    pub ty: HirType,
    pub span: Span,
}

/// Definition of a user-defined type, addressed by [`TypeId`].
#[derive(Debug, Clone)]
pub enum HirTypeDef {
    Struct {
        name: String,
        fields: Vec<HirField>,
        /// Interfaces this struct implements.
        implements: Vec<TypeId>,
    },
    Class {
        name: String,
        is_abstract: bool,
        base: Option<TypeId>,
        interfaces: Vec<TypeId>,
        fields: Vec<HirField>,
        /// Method ids on this class (bodies live as top-level
        /// `HirFunction` entries after sema synthesis).
        methods: Vec<FunctionId>,
    },
    Interface {
        name: String,
        /// Method signatures the interface requires.
        methods: Vec<HirInterfaceMethod>,
    },
    Enum {
        name: String,
        variants: Vec<HirEnumVariant>,
    },
    /// `type Alias = Existing` — resolves to another HirType.
    Alias {
        name: String,
        target: HirType,
    },
}

/// One method signature on an `interface`.
#[derive(Debug, Clone)]
pub struct HirInterfaceMethod {
    pub name: String,
    pub params: Vec<HirParameter>,
    pub return_type: HirType,
    pub throws: Vec<HirType>,
    pub span: Span,
}

/// One variant of an `enum`.
#[derive(Debug, Clone)]
pub struct HirEnumVariant {
    pub name: String,
    pub fields: Vec<HirType>,
    pub span: Span,
}

/// A top-level `let` / `const` global variable declaration.
///
/// Addressed by [`GlobalId`], whose numeric value is the index into
/// [`HirProgram::globals`]. Stored separately from locals (which live
/// on each [`HirFunction`]) so codegen can materialise them as
/// module-level LLVM globals rather than function-scoped allocas.
#[derive(Debug, Clone)]
pub struct HirGlobal {
    pub id: GlobalId,
    pub name: String,
    pub ty: HirType,
    pub span: Span,
}

/// Top-level HIR container — analogous to the audit's §3.1
/// `HirProgram`. Every item is addressed by id; references are
/// Copy-cheap indices.
#[derive(Debug, Clone, Default)]
pub struct HirProgram {
    pub functions: Vec<HirFunction>,
    pub types: Vec<(TypeId, HirTypeDef)>,
    pub lambdas: Vec<HirLambda>,
    /// Top-level `let` / `const` bindings, addressed by [`GlobalId`].
    /// Audit C2 / BUG-SEMA-02: every user-visible global goes through
    /// this table, replacing the old `LocalId(u32::MAX)` sentinel.
    pub globals: Vec<HirGlobal>,
    /// Interned string literals addressed by `StringId`.
    pub strings: Vec<String>,
    /// Reverse index `string bytes → StringId`, kept in lockstep
    /// with `strings` by `intern_string`. Gives O(1) deduplication
    /// instead of the linear `strings.iter().position(…)` scan the
    /// first implementation used (audit §3.12). Never serialised —
    /// the invariant "re-derive from `strings` after
    /// deserialization" is trivial if this shape changes.
    string_index: std::collections::HashMap<String, StringId>,
    /// TypeIds whose LLVM representation is a 32-bit handle (not
    /// a heap struct). Populated by `axle_sema::stdlib_class` when
    /// it synthesises stdlib classes from metadata — the native FFI
    /// side treats each class instance as an `i32` registry index
    /// (`__axle_stdlib_xxx_Foo_new` returns one, `_get/_set/...`
    /// consume one), so the Axle side follows suit.
    pub stdlib_handle_classes: std::collections::HashSet<TypeId>,
}

impl HirProgram {
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a function and return its [`FunctionId`].
    pub fn push_function(&mut self, mut f: HirFunction) -> FunctionId {
        let id = FunctionId::new(self.functions.len() as u32);
        f.id = id;
        self.functions.push(f);
        id
    }

    /// Overwrite the function at `id` with `hf`, preserving the id.
    /// Used by the `hir_builder::LowerVisitor` to fill in the body
    /// of a function whose slot was pre-reserved by
    /// `RegisterVisitor`. Panics on out-of-range indices — ids are
    /// always obtained from a prior `push_function`, so that's a
    /// programming error.
    pub fn set_function(&mut self, id: FunctionId, mut hf: HirFunction) {
        hf.id = id;
        self.functions[id.0 as usize] = hf;
    }

    /// Add a type definition and return its [`TypeId`].
    pub fn push_type(&mut self, def: HirTypeDef) -> TypeId {
        let id = TypeId::new(self.types.len() as u32);
        self.types.push((id, def));
        id
    }

    /// Add a lambda body and return its [`LambdaId`].
    pub fn push_lambda(&mut self, mut l: HirLambda) -> LambdaId {
        let id = LambdaId::new(self.lambdas.len() as u32);
        l.id = id;
        self.lambdas.push(l);
        id
    }

    /// Intern a string literal and return its [`StringId`]. If the
    /// same bytes were already interned, return the existing id —
    /// O(1) amortised via `string_index` (audit §3.12).
    pub fn intern_string(&mut self, s: String) -> StringId {
        if let Some(&id) = self.string_index.get(&s) {
            return id;
        }
        let id = StringId::new(self.strings.len() as u32);
        self.string_index.insert(s.clone(), id);
        self.strings.push(s);
        id
    }

    /// Look up a function by id. Panics on out-of-range ids because
    /// ids are always minted from the program itself.
    pub fn function(&self, id: FunctionId) -> &HirFunction {
        &self.functions[id.0 as usize]
    }

    /// Look up a type definition by id.
    pub fn type_def(&self, id: TypeId) -> &HirTypeDef {
        &self.types[id.0 as usize].1
    }

    /// Look up a lambda body by id.
    pub fn lambda(&self, id: LambdaId) -> &HirLambda {
        &self.lambdas[id.0 as usize]
    }

    /// Look up an interned string by id.
    pub fn string(&self, id: StringId) -> &str {
        &self.strings[id.0 as usize]
    }

    /// Verify structural invariants in debug builds.
    ///
    /// Checks that all ID vectors are dense — i.e. `functions[i].id.0 == i`
    /// for every element. This catches off-by-one bugs in the HIR builder
    /// allocator early, before codegen emits wrong function references.
    ///
    /// Called at the end of `build_hir` (sema) and could be called at the
    /// entry of `compile_to_ir` (codegen) without runtime cost in release
    /// builds (`#[cfg(debug_assertions)]`).
    #[cfg(debug_assertions)]
    pub fn assert_well_formed(&self) {
        for (i, f) in self.functions.iter().enumerate() {
            assert_eq!(
                f.id.0 as usize,
                i,
                "FunctionId({}) at index {} — function IDs must be dense",
                f.id.0,
                i
            );
        }
        for (i, l) in self.lambdas.iter().enumerate() {
            assert_eq!(
                l.id.0 as usize,
                i,
                "LambdaId({}) at index {} — lambda IDs must be dense",
                l.id.0,
                i
            );
        }
        for (i, (type_id, _)) in self.types.iter().enumerate() {
            assert_eq!(
                type_id.0 as usize,
                i,
                "TypeId({}) at index {} — type IDs must be dense",
                type_id.0,
                i
            );
        }
        // Audit §5.4 / §9.5: once sema emits any diagnostic it bails
        // out before we get here, so a clean `HirProgram` reaching
        // this assert must not carry any `HirType::Error` on a
        // function signature, local, field, or interface method —
        // those would crash codegen with
        // `msg::HIR_TYPE_ERROR_REACHED_CODEGEN`. Catch the leak at
        // sema time with a pointer to the site instead.
        for f in &self.functions {
            assert_ty_no_error(&f.return_type, || format!("function `{}` return type", f.name));
            for p in &f.params {
                assert_ty_no_error(&p.ty, || {
                    format!("function `{}` param `{}`", f.name, p.name)
                });
            }
            for l in &f.locals {
                assert_ty_no_error(&l.ty, || {
                    format!("function `{}` local `{}`", f.name, l.name)
                });
            }
        }
        for (tid, def) in &self.types {
            match def {
                HirTypeDef::Struct { name, fields, .. }
                | HirTypeDef::Class { name, fields, .. } => {
                    for fld in fields {
                        assert_ty_no_error(&fld.ty, || {
                            format!("type `{}` (TypeId({})) field `{}`", name, tid.0, fld.name)
                        });
                    }
                }
                HirTypeDef::Interface { name, methods } => {
                    for m in methods {
                        assert_ty_no_error(&m.return_type, || {
                            format!(
                                "interface `{}` method `{}` return type",
                                name, m.name
                            )
                        });
                        for p in &m.params {
                            assert_ty_no_error(&p.ty, || {
                                format!(
                                    "interface `{}` method `{}` param `{}`",
                                    name, m.name, p.name
                                )
                            });
                        }
                    }
                }
                HirTypeDef::Enum { .. } | HirTypeDef::Alias { .. } => {}
            }
        }
    }

    /// Return the direct base-class `TypeId` of a class type, if any.
    /// Returns `None` for non-class types and root classes.
    pub fn class_base(&self, id: TypeId) -> Option<TypeId> {
        match self.types.get(id.0 as usize)?.1 {
            HirTypeDef::Class { base, .. } => base,
            HirTypeDef::Struct { .. }
            | HirTypeDef::Interface { .. }
            | HirTypeDef::Enum { .. }
            | HirTypeDef::Alias { .. } => None,
        }
    }

    /// Return the `FunctionId` of the first method named `method_name`
    /// on class `class_id`. Checks `methods` on the `Class` variant;
    /// returns `None` if the type is not a class or has no such method.
    ///
    /// Audit §3.11: the old implementation allocated a fresh `.{name}`
    /// `String` per candidate via `format!(".{}", method_name)`. For
    /// a method-heavy class this meant M allocations per lookup.
    /// Compare via slices against the `LLVM_SEP` byte instead —
    /// zero allocations, same O(M) scan.
    pub fn method_fn_id(&self, class_id: TypeId, method_name: &str) -> Option<FunctionId> {
        let HirTypeDef::Class { methods, .. } = &self.types.get(class_id.0 as usize)?.1 else {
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

    /// Verify that every `FunctionId` referenced inside type definitions
    /// points to a valid entry in `self.functions`.
    ///
    /// Only active in debug builds; called by the HIR builder after
    /// construction to catch dangling references early.
    #[cfg(debug_assertions)]
    pub fn validate_references(&self) {
        for (type_id, def) in &self.types {
            if let HirTypeDef::Class { methods, .. } = def {
                for &mid in methods {
                    assert!(
                        (mid.0 as usize) < self.functions.len(),
                        "Class TypeId({}) references FunctionId({}) which is out of range \
                         (program has {} functions)",
                        type_id.0,
                        mid.0,
                        self.functions.len()
                    );
                }
            }
        }
    }
}

/// Recursive check: `HirType::Error` must not appear anywhere in
/// the tree. Used by `assert_well_formed`. Audit §5.4.
#[cfg(debug_assertions)]
fn assert_ty_no_error(ty: &HirType, label: impl FnOnce() -> String) {
    if contains_error(ty) {
        panic!(
            "HirType::Error leaked into {}; sema must have emitted a diagnostic \
             and returned before reaching `assert_well_formed`",
            label()
        );
    }
}

#[cfg(debug_assertions)]
fn contains_error(ty: &HirType) -> bool {
    match ty {
        HirType::Error => true,
        HirType::HeapOwned(inner)
        | HirType::HeapShared(inner)
        | HirType::Borrow(inner)
        | HirType::Nullable(inner)
        | HirType::Range(inner)
        | HirType::AsyncFuture(inner) => contains_error(inner),
        HirType::ArenaRef(inner, _) => contains_error(inner),
        HirType::Array { elem, .. } => contains_error(elem),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_program_construction() {
        let p = HirProgram::new();
        assert!(p.functions.is_empty());
        assert!(p.types.is_empty());
        assert!(p.lambdas.is_empty());
    }

    #[test]
    fn push_function_assigns_id() {
        let mut p = HirProgram::new();
        let f = HirFunction {
            id: FunctionId::new(999), // will be overwritten
            name: "main".into(),
            params: Vec::new(),
            return_type: HirType::Unit,
            body: HirBlock::empty(Span::dummy()),
            throws: Vec::new(),
            is_async: false,
            is_native: false,
            locals: Vec::new(),
            span: Span::dummy(),
        };
        let id = p.push_function(f);
        assert_eq!(id, FunctionId::new(0));
        assert_eq!(p.function(id).name, "main");
    }

    #[test]
    fn intern_string_dedupes() {
        let mut p = HirProgram::new();
        let a = p.intern_string("hello".into());
        let b = p.intern_string("hello".into());
        let c = p.intern_string("world".into());
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_eq!(p.string(a), "hello");
        assert_eq!(p.string(c), "world");
    }

    #[test]
    fn push_type_assigns_id() {
        let mut p = HirProgram::new();
        let id = p.push_type(HirTypeDef::Alias {
            name: "Int".into(),
            target: HirType::I32,
        });
        assert_eq!(id, TypeId::new(0));
        assert!(matches!(p.type_def(id), HirTypeDef::Alias { .. }));
    }
}
