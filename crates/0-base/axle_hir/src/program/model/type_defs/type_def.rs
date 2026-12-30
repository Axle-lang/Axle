//! User-type definitions: [`HirTypeDef`] (struct / class / trait / enum /
//! alias) plus the sub-shapes ([`HirField`], [`HirTraitMethod`],
//! [`HirEnumVariant`]) and the top-level [`HirGlobal`] binding type.

use axle_common::OwnershipKind;
use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, GlobalId, StringId, TypeId};
use axle_hir_core::naming::Visibility;
use axle_hir_core::ty::HirType;

use crate::program::{ClassFacts, HirParameter};

/// One field of a struct / class layout.
#[derive(Debug, Clone)]
pub struct HirField {
    pub name: String,
    pub ty: HirType,
    pub span: Span,
    /// Source-declared visibility (`pub` → `Public`, bare → `Private`).
    /// Carried onto the field so the stdlib metadata export
    /// (`export_fields`) records the true visibility instead of
    /// hard-coding `Public`; sema's field lookup then holds a container's
    /// implementation fields to it.
    /// Compiler-synthesised fields default to `Public` — user code
    /// cannot name them, so the field never gates their access.
    pub visibility: Visibility,
}

/// Which declaration a **reserved** slot stands in for.
///
/// Pass 1 reserves a [`TypeId`] for every declaration before any body is
/// lowered, so a rule that runs *during* lowering and asks another type's
/// **kind** must get the truth even when that type is declared further down the
/// file. The reservation therefore carries the kind the declaration wrote.
///
/// It carries nothing else, because nothing else is known yet — which is the
/// other half of the contract, held by [`HirProgram::resolved_def`].
///
/// [`HirProgram::resolved_def`]: crate::program::HirProgram::resolved_def
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeclaredKind {
    /// `struct S { … }`
    Struct,
    /// `class C { … }`
    Class,
    /// `exception E { … }` — a class on the throwable circuit.
    Exception,
    /// `trait T { … }`
    Trait,
    /// `enum E { … }`
    Enum,
    /// `type A = …;`
    Alias,
}

/// Definition of a user-defined type, addressed by [`TypeId`].
///
/// Every nominal variant's `methods` holds the inherent method ids in
/// declaration order: the bodies are top-level `HirFunction` entries after sema
/// synthesis, one per declaration position, and `MethodId` indexes the vec.
/// Dispatch is static, never through a vtable or an RTTI tag. Each variant's
/// doc states only what its own receiver rule adds.
#[derive(Debug, Clone)]
pub enum HirTypeDef {
    Struct {
        name: String,
        fields: Vec<HirField>,
        /// Traits this struct declares.
        traits: Vec<TypeId>,
        /// A struct is a value type, so the receiver is passed by pointer to
        /// the caller's storage — a `mut self` write is visible.
        methods: Vec<FunctionId>,
        /// Generic type parameter names declared on the struct — `["A", "B"]`
        /// for `struct Pair<A, B>`. Same contract as the `Class` variant's:
        /// non-empty **only on templates**, and an instantiation carries its
        /// substitution in `type_args` instead.
        ///
        /// A struct is a **value** type, so an instantiation is a distinct
        /// layout rather than a distinct dispatch table: `Pair<i64, i64>` is
        /// 16 bytes and `Pair<i64, f64>` is 16 bytes of different fields, and
        /// codegen emits one LLVM struct type per instantiation. That is what
        /// makes a generic struct usable as an array element — the element
        /// stride is the instantiation's own size, with no indirection.
        type_params: Vec<String>,
        /// Concrete type arguments of an **instantiation** (`[I64, String]`
        /// for `Pair<i64, string>`), indexed like the template's
        /// `type_params`: `type_args[i]` substitutes `TypeParam(i)`. Empty for
        /// templates and for non-generic structs.
        type_args: Vec<HirType>,
        /// For an instantiation, its template's `TypeId`; `None` for a
        /// template and for a non-generic struct.
        template_id: Option<TypeId>,
        /// Span of the type identifier in the source declaration.
        /// Used by LSP goto-definition / outline so navigation lands
        /// on `struct Foo` rather than the first field.
        span: Span,
    },
    Class {
        name: String,
        base: Option<TypeId>,
        traits: Vec<TypeId>,
        fields: Vec<HirField>,
        /// For an **instantiation** (`type_args` non-empty), this
        /// vec **reuses the template's method ids**. The bodies
        /// live once; codegen specialises per-call-site using the
        /// receiver's `type_args` (stdlib: routes through FFI
        /// mangling; user code: monomorphises at LLVM emit time).
        methods: Vec<FunctionId>,
        /// Generic type parameter names declared on the class
        /// (`["T"]` for `class ArrayList<T>`, `["K", "V"]` for
        /// `class HashMap<K, V>`). Non-empty **only on templates**;
        /// instantiations have this empty (their `type_args` is
        /// the concrete substitution).
        ///
        /// Drives stdlib FFI generic mangling — codegen reads it
        /// to decide between `mangle_method` (non-generic) and
        /// `mangle_generic_method` (one symbol per mono dimension
        /// instantiation).
        type_params: Vec<String>,
        /// Concrete type arguments for an **instantiation** of a
        /// generic class (e.g. `[I32]` for `Box<i32>`). Always
        /// empty for templates and for non-generic classes.
        /// Indexed in the same order as the template's
        /// `type_params` — `type_args[i]` is the substitution for
        /// `TypeParam(i)`.
        ///
        /// An argument may still name a type parameter, or another such
        /// instance: `Wrapper<T>` written inside `Box<T>` is an *abstract*
        /// instance, typed in `Box`'s parameter space and replaced by
        /// `Wrapper<i32>` in `Box<i32>` (see
        /// `HirProgram::class_is_abstract_instance`).
        type_args: Vec<HirType>,
        /// For an instantiation, points back to its template's
        /// `TypeId`. `None` for templates and non-generic classes.
        /// Used by codegen to recover the template's name (for FFI
        /// mangling) and method bodies (for specialisation).
        template_id: Option<TypeId>,
        /// What sema decided about this class — its provenance, its RTTI
        /// layout, its zero-init policy, its destructor, its descendants, and
        /// its handle constructor. See [`ClassFacts`], which also records which
        /// program-level set each field replaces and in which direction that
        /// set's absent entry ran.
        facts: ClassFacts,
        /// Span of the class identifier in the source declaration.
        span: Span,
    },
    /// A throwable type declared with the `exception` keyword. Structurally
    /// a heap aggregate (name / base / fields / methods, same carrier shape
    /// as `Class`), but a **distinct circuit**: it is never dispatched by
    /// reading its RTTI tag, its hierarchy is rooted at `Exception` (not
    /// `Object`), catch matching rides its own `subclass_closure`, and its
    /// layout keeps the trailing `__type_id` so `message` stays at offset 0
    /// (the runtime `ExceptionPayload` ABI). Sema stamps this variant from
    /// `axle_ast::declaration::ExceptionDecl`, the declaration the keyword produces;
    /// `HirProgram::class_is_throwable` is the single, authoritative test for
    /// it. Non-generic: the declaration carries a `<…>` clause only so sema
    /// can refuse it.
    Exception {
        name: String,
        /// Parent exception. `None` only for the root `Exception`.
        base: Option<TypeId>,
        /// Traits declared after the base in `exception E extends Base : Trait`.
        traits: Vec<TypeId>,
        fields: Vec<HirField>,
        /// Same contract as [`HirTypeDef::Class`]'s `methods`.
        methods: Vec<FunctionId>,
        /// Span of the exception identifier in the source declaration.
        span: Span,
    },
    Trait {
        name: String,
        /// Type parameter names the trait declares (`["T"]` for
        /// `trait Iterator<T>`). A contract slot naming one is
        /// `TypeParam(i)` at that parameter's position, and a class that lists
        /// the trait binds them through [`HirProgram::edge_args_of`].
        ///
        /// [`HirProgram::edge_args_of`]: crate::program::HirProgram::edge_args_of
        type_params: Vec<String>,
        /// Method signatures the trait requires.
        methods: Vec<HirTraitMethod>,
        /// Supertraits (`trait X : A, B { ... }`).
        /// Method inheritance is not propagated: sema records the parents
        /// for Closeable discovery and for cross-trait conformance checks.
        extends: Vec<TypeId>,
        /// Span of the trait identifier in the source declaration.
        span: Span,
    },
    Enum {
        name: String,
        /// Backing integer type controlling the tag width — stamped by
        /// sema from the `: T` annotation (default `I32`). Codegen lowers a
        /// payload-free enum body to `{ backing }` and reads every tag at
        /// this width.
        backing: HirType,
        variants: Vec<HirEnumVariant>,
        /// Traits this enum declares. A value type with no RTTI header,
        /// an enum flowing into a trait-typed slot is boxed into a tagged
        /// class-box (`hir_builder::…::trait_box`) whose leading `__type_id`
        /// drives dispatch; the box's shims tail-call these inherent methods.
        traits: Vec<TypeId>,
        /// An enum is a value type, so the receiver is the enum value passed
        /// by value — `self` reads it directly, and `match this` sees the
        /// variant.
        methods: Vec<FunctionId>,
        /// Span of the enum identifier in the source declaration.
        span: Span,
    },
    /// `type Alias = Existing` — resolves to another HirType.
    Alias {
        name: String,
        target: HirType,
        /// Span of the alias identifier in the source declaration.
        span: Span,
    },
}

/// One method signature on a `trait`.
#[derive(Debug, Clone)]
pub struct HirTraitMethod {
    pub name: String,
    /// The convention the contract declares for its receiver (`self`,
    /// `mut self`, `own self`), or `None` for a contract with no receiver.
    /// `params` lists the value parameters only, so this is where a call
    /// through the trait learns whether the callee may write the receiver.
    pub receiver: Option<OwnershipKind>,
    /// The value parameters, receiver left out.
    pub params: Vec<HirParameter>,
    pub return_type: HirType,
    pub throws: Vec<HirType>,
    pub span: Span,
    /// `true` when the trait supplies a default body for this method. A
    /// class that omits it then satisfies conformance (the default is
    /// grafted onto the class as its own method during lowering); the body
    /// itself stays on the AST `TraitDecl`, lowered per implementing class.
    pub has_default: bool,
}

impl HirTraitMethod {
    /// The contract as a receiver's trait arguments make it — `pull(self) : T`
    /// read over `[i32]` is `pull(self) : i32`.
    ///
    /// Only a slot that *is* a type parameter is rewritten; one nested in
    /// another type is that type's own argument list, which no edge records.
    pub fn with_type_params_bound(&self, args: &[HirType]) -> HirTraitMethod {
        HirTraitMethod {
            params: self
                .params
                .iter()
                .map(|p| HirParameter {
                    ty: p.ty.with_type_params_bound(args),
                    ..p.clone()
                })
                .collect(),
            return_type: self.return_type.with_type_params_bound(args),
            ..self.clone()
        }
    }
}

/// One variant of an `enum`.
#[derive(Debug, Clone)]
pub struct HirEnumVariant {
    pub name: String,
    pub fields: Vec<HirType>,
    /// Resolved discriminant (the runtime tag), stamped by sema — explicit
    /// (`Red = 5`) or auto-incremented from the previous variant. Codegen
    /// emits this value for a variant reference and compares against it in
    /// `match`. Held wider than any backing type, so the whole of `u64` keeps its value.
    pub discriminant: i128,
    pub span: Span,
}

/// The compile-time-constant value of a top-level global, evaluated by
/// sema from the declaration's initializer. Codegen materialises it
/// directly at each use site (constants are inlined, not stored), so a
/// `Str` carries the interned [`StringId`] the codegen string path emits.
#[derive(Debug, Clone)]
pub enum HirConstValue {
    Int(i128),
    Float(f64),
    Bool(bool),
    Char(char),
    Str(StringId),
}

/// A top-level `let` / `const` global constant.
///
/// Addressed by [`GlobalId`], whose numeric value is the index into
/// [`crate::program::HirProgram::globals`]. Stored separately from locals (which live
/// on each [`crate::program::HirFunction`]). `init` is the constant value sema
/// evaluated from the initializer; a [`HirExprKind::Global`] read
/// materialises it inline at the use site.
///
/// [`HirExprKind::Global`]: crate::expr::HirExprKind::Global
#[derive(Debug, Clone)]
pub struct HirGlobal {
    pub id: GlobalId,
    pub name: String,
    pub ty: HirType,
    pub init: HirConstValue,
    pub span: Span,
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::ParamId;
    use axle_hir_core::positions::TypeParamIndex;

    use super::*;

    fn param(index: u32, ty: HirType) -> HirParameter {
        HirParameter {
            id: ParamId::new(index),
            name: format!("p{index}"),
            ty,
            ..Default::default()
        }
    }

    fn pull_contract(params: Vec<HirParameter>, return_type: HirType) -> HirTraitMethod {
        HirTraitMethod {
            name: "pull".to_string(),
            receiver: Some(OwnershipKind::Mutable),
            params,
            return_type,
            throws: Vec::new(),
            span: Span::dummy(),
            has_default: true,
        }
    }

    /// A contract `pull(p0 : T) : T` read over `[i64]` is `pull(p0 : i64) : i64`:
    /// the parameter and the return both bind to the argument.
    #[test]
    fn test_with_type_params_bound_binds_a_parameter_and_the_return() {
        let contract = pull_contract(
            vec![param(0, HirType::TypeParam(TypeParamIndex::new(0)))],
            HirType::TypeParam(TypeParamIndex::new(0)),
        );
        let bound = contract.with_type_params_bound(&[HirType::I64]);
        assert_eq!(bound.params[0].ty, HirType::I64);
        assert_eq!(bound.return_type, HirType::I64);
    }

    /// A type parameter inside a tuple is a leaf of the slot's type, so it binds
    /// with the rest of the shape and the other element is left as written.
    #[test]
    fn test_with_type_params_bound_binds_a_parameter_inside_a_tuple() {
        let shape = HirType::Tuple(axle_hir_core::ty::TupleShape::unlabelled(vec![
            HirType::TypeParam(TypeParamIndex::new(0)),
            HirType::I32,
        ]));
        let contract = pull_contract(Vec::new(), shape);
        let bound = contract.with_type_params_bound(&[HirType::String]);
        assert_eq!(
            bound.return_type,
            HirType::Tuple(axle_hir_core::ty::TupleShape::unlabelled(vec![
                HirType::String,
                HirType::I32,
            ]))
        );
    }

    /// The fields the rewrite does not bind come from the contract itself: the name,
    /// the receiver convention, the default flag and the parameter names.
    #[test]
    fn test_with_type_params_bound_keeps_the_name_receiver_and_default_flag() {
        let contract = pull_contract(
            vec![param(0, HirType::TypeParam(TypeParamIndex::new(0)))],
            HirType::Unit,
        );
        let bound = contract.with_type_params_bound(&[HirType::I32]);
        assert_eq!(bound.name, "pull");
        assert_eq!(bound.receiver, Some(OwnershipKind::Mutable));
        assert!(bound.has_default);
        assert_eq!(bound.params[0].name, "p0");
    }

    /// An index past the argument list names no argument, so the slot keeps the
    /// type the contract wrote rather than being rebound to a neighbouring argument.
    #[test]
    fn test_with_type_params_bound_leaves_an_unbound_index_as_written() {
        let contract = pull_contract(Vec::new(), HirType::TypeParam(TypeParamIndex::new(1)));
        let bound = contract.with_type_params_bound(&[HirType::I64]);
        assert_eq!(
            bound.return_type,
            HirType::TypeParam(TypeParamIndex::new(1))
        );
    }

    /// No arguments is the identity: a contract outside a generic instance is read
    /// exactly as it was declared.
    #[test]
    fn test_with_type_params_bound_without_arguments_is_the_identity() {
        let contract = pull_contract(
            vec![param(0, HirType::TypeParam(TypeParamIndex::new(0)))],
            HirType::TypeParam(TypeParamIndex::new(0)),
        );
        let bound = contract.with_type_params_bound(&[]);
        assert_eq!(
            bound.params[0].ty,
            HirType::TypeParam(TypeParamIndex::new(0))
        );
        assert_eq!(
            bound.return_type,
            HirType::TypeParam(TypeParamIndex::new(0))
        );
    }

    /// A parameter whose type names no type parameter is left alone, whatever the
    /// arguments are.
    #[test]
    fn test_with_type_params_bound_does_not_rewrite_a_concrete_parameter() {
        let contract = pull_contract(vec![param(0, HirType::Bool)], HirType::Unit);
        let bound = contract.with_type_params_bound(&[HirType::I64]);
        assert_eq!(bound.params[0].ty, HirType::Bool);
    }
}
