//! Read-side accessors on [`HirProgram`] — function / type / lambda
//! / string lookup, exception query, node-id minting, class-base /
//! method-lookup helpers.

use super::HirProgram;
use crate::ids::{FunctionId, LambdaId, MethodId, StringId, TypeId};
use crate::program::{HirFunction, HirLambda, HirTypeDef};
use axle_diagnostics::Span;

impl HirProgram {
    /// Look up a function by id. Panics on out-of-range ids because
    /// ids are always minted from the program itself.
    pub fn function(&self, id: FunctionId) -> &HirFunction {
        &self.functions[id.0 as usize]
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

    /// Mint a fresh [`HirNodeId`] using the program's high-water
    /// mark. Used by Phase 2 passes that introduce new nodes after
    /// AST→HIR lowering — most notably `inline_trivial`, which
    /// re-allocates ids for cloned trivial-fn subtrees so the
    /// "globally unique node id" invariant holds across inlining.
    ///
    /// [`HirNodeId`]: crate::HirNodeId
    pub fn alloc_node_id(&mut self) -> crate::HirNodeId {
        let id = crate::HirNodeId::new(self.next_node_id);
        self.next_node_id += 1;
        id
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

    /// Span of the source-declaration identifier for `id` (the
    /// `class Foo` / `struct Bar` / `interface I` / `enum E` /
    /// `type A = …` head). Returns `None` for out-of-range ids.
    /// Used by the LSP for goto-definition and outline so navigation
    /// lands on the type's declaration line rather than its first
    /// child.
    pub fn type_def_span(&self, id: TypeId) -> Option<Span> {
        let (_, def) = self.types.get(id.0 as usize)?;
        Some(match def {
            HirTypeDef::Struct { span, .. }
            | HirTypeDef::Class { span, .. }
            | HirTypeDef::Interface { span, .. }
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
            HirTypeDef::Class { methods, .. } => methods,
            HirTypeDef::Struct { .. }
            | HirTypeDef::Interface { .. }
            | HirTypeDef::Enum { .. }
            | HirTypeDef::Alias { .. } => return None,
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
}
