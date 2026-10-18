//! User-type definitions: `HirTypeDef` (struct / class / trait
//! / enum / alias) plus the sub-shapes (`HirField`,
//! `HirTraitMethod`, `HirEnumVariant`) and the top-level
//! `HirGlobal` binding type.

use axle_diagnostics::Span;

use crate::ids::{FunctionId, GlobalId, StringId, TypeId};
use crate::program::{ClassFacts, HirParameter};
use crate::stdlib_metadata::Visibility;
use crate::ty::HirType;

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
/// [`HirProgram::resolved_def`]: crate::HirProgram::resolved_def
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
/// synthesis, one per declaration position, and `MethodId.0` indexes the vec.
/// Dispatch is static, never through a vtable or an RTTI tag. Each variant's
/// doc states only what its own receiver rule adds.
#[derive(Debug, Clone)]
pub enum HirTypeDef {
    Struct {
        name: String,
        fields: Vec<HirField>,
        /// Traits this struct implements.
        implements: Vec<TypeId>,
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
    /// `axle_ast::ExceptionDecl`, the declaration the keyword produces;
    /// `HirProgram::class_is_throwable` is the single, authoritative test for
    /// it. Non-generic: the declaration carries a `<…>` clause only so sema
    /// can refuse it.
    Exception {
        name: String,
        /// Parent exception. `None` only for the root `Exception`.
        base: Option<TypeId>,
        /// Traits declared after the base in `exception E : Base, Trait`.
        traits: Vec<TypeId>,
        fields: Vec<HirField>,
        /// Same contract as [`HirTypeDef::Class`]'s `methods`.
        methods: Vec<FunctionId>,
        /// Span of the exception identifier in the source declaration.
        span: Span,
    },
    Trait {
        name: String,
        /// Method signatures the trait requires.
        methods: Vec<HirTraitMethod>,
        /// Supertraits (`trait X : A, B { ... }`).
        /// Method inheritance is not yet propagated — sema records
        /// the parents for future try-resources / Closeable
        /// discovery and for cross-trait conformance checks.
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
        /// Traits this enum implements. A value type with no RTTI header,
        /// an enum flowing into a trait-typed slot is boxed into a tagged
        /// class-box (`hir_builder::…::trait_box`) whose leading `__type_id`
        /// drives dispatch; the box's shims tail-call these inherent methods.
        implements: Vec<TypeId>,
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

impl HirTypeDef {
    /// The functions a definition's method table names, in [`MethodId`] order.
    /// Empty for a trait, whose `methods` are contract signatures rather than
    /// bodies, and for an alias.
    ///
    /// [`MethodId`]: crate::ids::MethodId
    pub fn method_slots(&self) -> &[FunctionId] {
        match self {
            HirTypeDef::Class { methods, .. }
            | HirTypeDef::Exception { methods, .. }
            | HirTypeDef::Struct { methods, .. }
            | HirTypeDef::Enum { methods, .. } => methods,
            HirTypeDef::Trait { .. } | HirTypeDef::Alias { .. } => &[],
        }
    }

    /// The empty definition pass 1 reserves for a declaration of `kind`.
    ///
    /// **Kind-correct on purpose.** A reservation that claimed to be a struct
    /// whatever the declaration said made two rules answer wrongly for any type
    /// declared below its use: `b as i32` on an `enum` became a hard "invalid
    /// cast", and a brace-initialised `class` slipped past the refusal that
    /// exists because brace-init cannot populate a runtime type tag — the
    /// object came out untagged and `c is C` answered `false`.
    ///
    /// Its **contents** are still empty, and that is why
    /// [`HirProgram::resolved_def`] refuses to hand a reservation out: an
    /// emptiness read as data is the permissive answer everywhere
    /// (`variants.iter().all(…)` over no variants is `true`), and for
    /// `is_inert_value_type` the permissive answer is a double free.
    ///
    /// [`HirProgram::resolved_def`]: crate::HirProgram::resolved_def
    pub fn reserved(kind: DeclaredKind, name: &str, span: Span) -> Self {
        let name = name.to_string();
        match kind {
            DeclaredKind::Struct => HirTypeDef::Struct {
                name,
                fields: Vec::new(),
                implements: Vec::new(),
                methods: Vec::new(),
                type_params: Vec::new(),
                type_args: Vec::new(),
                template_id: None,
                span,
            },
            DeclaredKind::Class => HirTypeDef::Class {
                name,
                base: None,
                traits: Vec::new(),
                fields: Vec::new(),
                methods: Vec::new(),
                type_params: Vec::new(),
                type_args: Vec::new(),
                template_id: None,
                facts: Default::default(),
                span,
            },
            DeclaredKind::Exception => HirTypeDef::Exception {
                name,
                base: None,
                traits: Vec::new(),
                fields: Vec::new(),
                methods: Vec::new(),
                span,
            },
            DeclaredKind::Trait => HirTypeDef::Trait {
                name,
                methods: Vec::new(),
                extends: Vec::new(),
                span,
            },
            DeclaredKind::Enum => HirTypeDef::Enum {
                name,
                // The declared backing is read off the `: T` annotation during
                // lowering; a reservation has not seen it. Nothing may read it
                // from here — `scalar_signedness` collects it from the
                // completed table, which is the only place it is true.
                backing: crate::HirType::I32,
                variants: Vec::new(),
                implements: Vec::new(),
                methods: Vec::new(),
                span,
            },
            DeclaredKind::Alias => HirTypeDef::Alias {
                name,
                target: crate::HirType::Error,
                span,
            },
        }
    }

    /// The declared name, which every shape carries.
    ///
    /// Total rather than fallible: a definition with no name cannot be
    /// built, so a caller that wants to print one has nothing to handle.
    pub fn name(&self) -> &str {
        match self {
            HirTypeDef::Class { name, .. }
            | HirTypeDef::Struct { name, .. }
            | HirTypeDef::Exception { name, .. }
            | HirTypeDef::Trait { name, .. }
            | HirTypeDef::Enum { name, .. }
            | HirTypeDef::Alias { name, .. } => name,
        }
    }

    /// The declared fields of a class-like definition, or `None` for a shape
    /// that has none.
    ///
    /// [`HirTypeDef::Class`] and [`HirTypeDef::Exception`] are the two that
    /// carry them: an exception is a structural twin of a class, laid out the
    /// same way. A struct's members are a different list with a different
    /// contract, and trait, enum and alias declare no storage at all.
    pub fn class_fields(&self) -> Option<&[HirField]> {
        match self {
            HirTypeDef::Class { fields, .. } | HirTypeDef::Exception { fields, .. } => Some(fields),
            HirTypeDef::Struct { .. }
            | HirTypeDef::Trait { .. }
            | HirTypeDef::Enum { .. }
            | HirTypeDef::Alias { .. } => None,
        }
    }

    /// The fields a value of this definition stores, in declaration order — the
    /// list a field expression's `index` counts into. Empty for trait, enum and
    /// alias, which declare no storage.
    pub fn declared_fields(&self) -> &[HirField] {
        match self {
            HirTypeDef::Struct { fields, .. }
            | HirTypeDef::Class { fields, .. }
            | HirTypeDef::Exception { fields, .. } => fields,
            HirTypeDef::Trait { .. } | HirTypeDef::Enum { .. } | HirTypeDef::Alias { .. } => &[],
        }
    }

    /// The base this definition extends, or `None` for a root or a shape that
    /// cannot extend one. Reads the same field [`Self::class_fields`] reads
    /// its list from, for the same two variants.
    pub fn base_class(&self) -> Option<TypeId> {
        match self {
            HirTypeDef::Class { base, .. } | HirTypeDef::Exception { base, .. } => *base,
            HirTypeDef::Struct { .. }
            | HirTypeDef::Trait { .. }
            | HirTypeDef::Enum { .. }
            | HirTypeDef::Alias { .. } => None,
        }
    }

    /// The sema-decided facts of a class definition, or `None` for a type
    /// that carries none.
    ///
    /// Only [`HirTypeDef::Class`] carries them. [`HirTypeDef::Exception`] is a
    /// structural twin but a distinct circuit — it is never dispatched through
    /// an RTTI tag, its hierarchy is rooted at `Exception`, and its layout is
    /// fixed by the runtime `ExceptionPayload` ABI — so none of the layout
    /// decisions in [`ClassFacts`] apply to it. Struct, trait, enum and alias
    /// are not heap aggregates at all.
    pub fn class_facts(&self) -> Option<&ClassFacts> {
        match self {
            HirTypeDef::Class { facts, .. } => Some(facts),
            HirTypeDef::Struct { .. }
            | HirTypeDef::Exception { .. }
            | HirTypeDef::Trait { .. }
            | HirTypeDef::Enum { .. }
            | HirTypeDef::Alias { .. } => None,
        }
    }

    /// Mutable mirror of [`Self::class_facts`] — the way a sema pass stamps a
    /// class fact without re-matching the variant at every writer.
    pub fn class_facts_mut(&mut self) -> Option<&mut ClassFacts> {
        match self {
            HirTypeDef::Class { facts, .. } => Some(facts),
            HirTypeDef::Struct { .. }
            | HirTypeDef::Exception { .. }
            | HirTypeDef::Trait { .. }
            | HirTypeDef::Enum { .. }
            | HirTypeDef::Alias { .. } => None,
        }
    }
}

/// One method signature on a `trait`.
#[derive(Debug, Clone)]
pub struct HirTraitMethod {
    pub name: String,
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

/// One variant of an `enum`.
#[derive(Debug, Clone)]
pub struct HirEnumVariant {
    pub name: String,
    pub fields: Vec<HirType>,
    /// Resolved discriminant (the runtime tag), stamped by sema — explicit
    /// (`Red = 5`) or auto-incremented from the previous variant. Codegen
    /// emits this value for a variant reference and compares against it in
    /// `match`.
    pub discriminant: i64,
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
/// [`super::HirProgram::globals`]. Stored separately from locals (which live
/// on each [`super::HirFunction`]). `init` is the constant value sema
/// evaluated from the initializer; a [`HirExprKind::Global`] read
/// materialises it inline at the use site.
///
/// [`HirExprKind::Global`]: crate::HirExprKind::Global
#[derive(Debug, Clone)]
pub struct HirGlobal {
    pub id: GlobalId,
    pub name: String,
    pub ty: HirType,
    pub init: HirConstValue,
    pub span: Span,
}
