//! Typed identifier newtypes used throughout the HIR.
//!
//! Per audit §3.1 and §3.2, HIR references everything through
//! specific ID types rather than ambiguous `u32` / `String` values.
//! This makes it impossible to pass a `FunctionId` where a `TypeId`
//! was expected, and gives each domain its own address space.
//!
//! All of these are plain `u32` newtypes — they're indices into their
//! respective tables on the `HirProgram` (functions, types, locals,
//! etc.). They deliberately don't carry a pointer or borrow so HIR
//! nodes stay Clone-friendly.
//!
//! `NodeId` and `SourceId` are **not** redefined here — they already
//! live in `axle_common` and are re-exported by the HIR crate.

/// Identifier of a user-defined type (`struct`, `class`, `interface`,
/// `enum`, alias) within a [`crate::HirProgram`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TypeId(pub u32);

impl TypeId {
    pub const fn new(id: u32) -> Self {
        Self(id)
    }
}

/// Identifier of a local binding (`let x = …`) within a
/// [`crate::HirFunction`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LocalId(pub u32);

impl LocalId {
    pub const fn new(id: u32) -> Self {
        Self(id)
    }
}

/// Identifier of a function parameter within a [`crate::HirFunction`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ParamId(pub u32);

impl ParamId {
    pub const fn new(id: u32) -> Self {
        Self(id)
    }
}

/// Identifier of a top-level function in a [`crate::HirProgram`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FunctionId(pub u32);

impl FunctionId {
    pub const fn new(id: u32) -> Self {
        Self(id)
    }
}

/// Identifier of a method declared on a class/interface. Scoped to
/// its owner [`TypeId`], so the same `MethodId` value is legal on
/// two different classes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MethodId(pub u32);

impl MethodId {
    pub const fn new(id: u32) -> Self {
        Self(id)
    }
}

/// Stable identifier for a HIR expression or statement node. Separate
/// from `NodeId` (which is assigned by the parser on the AST) so that
/// HIR nodes synthesised by sema (constructors, desugared string
/// interpolation, …) have their own id space.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct HirNodeId(pub u32);

impl HirNodeId {
    pub const fn new(id: u32) -> Self {
        Self(id)
    }
}

/// Identifier of an interned string literal stored on the
/// [`crate::HirProgram`]. Lets HIR nodes stay Copy-friendly for
/// lookups.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct StringId(pub u32);

impl StringId {
    pub const fn new(id: u32) -> Self {
        Self(id)
    }
}

/// Identifier of an arena scope. Scopes nest; the drop ordering is
/// computed by Pass 6 (memory analysis).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ArenaId(pub u32);

impl ArenaId {
    pub const fn new(id: u32) -> Self {
        Self(id)
    }
}

/// Identifier of a built-in function (`print`, `println`, `exit`,
/// `sleep`, `now`, `spawn`, …). Resolved to the FFI declaration by
/// codegen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BuiltinId(pub u32);

impl BuiltinId {
    pub const fn new(id: u32) -> Self {
        Self(id)
    }
}

/// Identifier of an imported symbol — resolved at link time rather
/// than during codegen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ImportId(pub u32);

impl ImportId {
    pub const fn new(id: u32) -> Self {
        Self(id)
    }
}

/// Identifier of a lambda expression's body. Bodies are stored
/// separately on [`crate::HirProgram`] so a `Lambda` expression
/// stays Copy-friendly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LambdaId(pub u32);

impl LambdaId {
    pub const fn new(id: u32) -> Self {
        Self(id)
    }
}

/// Identifier of a top-level `let` / `const` global variable. Used by
/// [`crate::HirExprKind::Global`] so globals never share the
/// `LocalId(u32::MAX)` sentinel the earlier MVP used (audit C2 /
/// BUG-SEMA-02). The numeric value is the index into the naming
/// table populated by `preregister_ids`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct GlobalId(pub u32);

impl GlobalId {
    pub const fn new(id: u32) -> Self {
        Self(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newtypes_are_copy_eq_ord() {
        let a = FunctionId::new(0);
        let b = FunctionId::new(1);
        assert_ne!(a, b);
        assert!(a < b);
        let a2 = a;
        assert_eq!(a, a2);
    }

    #[test]
    fn newtypes_are_distinct_types() {
        // Compile-time check: different id newtypes are not
        // assignable to each other. Uncommenting should fail to
        // compile:
        //   let _: TypeId = FunctionId::new(0);
        let _t = TypeId::new(0);
        let _f = FunctionId::new(0);
    }
}
