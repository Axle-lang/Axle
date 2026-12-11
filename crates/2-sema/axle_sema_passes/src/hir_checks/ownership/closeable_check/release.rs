//! What counts as releasing a resource, read once for the path walk and for the
//! scan that answers leniently where a path cannot be followed.
//!
//! A resource is released by the contract's `close()`, or handed to someone who
//! takes the duty: a callee's `own` parameter, an object's constructor, a field,
//! a slot, a struct literal. [`ReleaseRules::handed_over_by`] names the operands
//! one expression releases; the callers decide on which paths the release holds.
//!
//! A borrowed parameter releases nothing: the callee only looks at the handle.

use std::collections::HashMap;

use axle_common::{abi, OwnershipKind};
use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::naming;
use axle_hir_core::naming::CLOSEABLE_RELEASE_METHOD;

use axle_hir::expr::{
    HirAssignExpr, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirLValue, MutationRef,
    ObjectAllocRef,
};
use axle_hir::program::HirProgram;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};

use super::resource::{Resolver, Resource};

/// The program facts the release rules read: callee signatures, and the
/// constructor each class declares.
#[derive(Clone, Copy)]
pub(super) struct ReleaseRules<'p> {
    /// The program the function belongs to.
    pub(super) program: &'p HirProgram,
    /// Each class's constructor, which an allocation's arguments are bound to.
    pub(super) constructors: &'p HashMap<TypeId, FunctionId>,
}

impl ReleaseRules<'_> {
    /// The operands `expr` releases, wherever its operands are evaluated.
    pub(super) fn handed_over_by<'e>(&'e self, expr: &'e HirExpr) -> Vec<&'e HirExpr> {
        if let HirExprKind::Call(call) = &expr.kind {
            return self.call_handovers(call);
        }
        if let Some(allocation) = expr.as_object_alloc() {
            return self.allocation_handovers(allocation);
        }
        if let HirExprKind::StructInit(init) = &expr.kind {
            return init.fields.iter().map(|field| &field.value).collect();
        }
        if let Some(MutationRef::Assign(assign)) = expr.as_mutation() {
            return stored_value(assign);
        }
        Vec::new()
    }

    /// The operands a call releases: its receiver when it is the contract's
    /// `close`, or when the callee takes `self` by `own`, and every argument
    /// bound to an `own` parameter.
    fn call_handovers<'e>(&'e self, call: &'e HirCallExpr) -> Vec<&'e HirExpr> {
        let mut handed = Vec::new();
        let receiver = call.args.first();
        if self.is_release_call(call) {
            handed.extend(receiver);
        }
        let receiver_is_owned = self
            .program
            .callee_receiver(&call.target)
            .is_some_and(|callee| callee.ownership == OwnershipKind::Owned);
        if receiver_is_owned {
            handed.extend(receiver);
        }
        handed.extend(
            self.program
                .bound_value_arguments(call)
                .filter(|(parameter, _)| parameter.ownership == OwnershipKind::Owned)
                .map(|(_, argument)| argument),
        );
        handed
    }

    /// The arguments of `new C(..)` bound to an `own` parameter of `C`'s
    /// constructor.
    fn allocation_handovers<'e>(&'e self, allocation: ObjectAllocRef<'e>) -> Vec<&'e HirExpr> {
        let (class, arguments): (TypeId, &'e [HirExpr]) = match allocation {
            ObjectAllocRef::Heap(a) | ObjectAllocRef::Stack(a) | ObjectAllocRef::Shared(a) => {
                (a.ty, a.args.as_slice())
            }
            ObjectAllocRef::Arena(a) => (a.ty, a.args.as_slice()),
        };
        self.constructor_handovers(self.constructors.get(&class).copied(), arguments)
    }

    /// The arguments bound to an `own` parameter of `constructor`. A
    /// constructor that is not known takes nothing: the resource stays owed.
    pub(super) fn constructor_handovers<'e>(
        &'e self,
        constructor: Option<FunctionId>,
        arguments: &'e [HirExpr],
    ) -> Vec<&'e HirExpr> {
        let Some(ctor) = constructor.and_then(|id| self.program.functions.get(id.0 as usize))
        else {
            return Vec::new();
        };
        ctor.params
            .iter()
            .filter(|parameter| parameter.name != naming::SELF_PARAM_NAME)
            .zip(arguments)
            .filter(|(parameter, _)| parameter.ownership == OwnershipKind::Owned)
            .map(|(_, argument)| argument)
            .collect()
    }

    /// Whether `call` is the reserved release method on a class's own body.
    fn is_release_call(&self, call: &HirCallExpr) -> bool {
        let HirCallTarget::Method { class, method } = &call.target else {
            return false;
        };
        self.program
            .resolve_method(*class, *method)
            .is_some_and(|callee| method_name_is(&callee.name, CLOSEABLE_RELEASE_METHOD))
    }
}

/// The value a store into a field, a slot or a pointee hands to the container
/// that now holds it. A store into a binding is a rebind, not a hand-over.
fn stored_value(assign: &HirAssignExpr) -> Vec<&HirExpr> {
    match &assign.target {
        HirLValue::Field { .. } | HirLValue::Index { .. } | HirLValue::Deref(_) => {
            vec![&*assign.value]
        }
        HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error => Vec::new(),
    }
}

/// Whether the method name names `member` ([`CLOSEABLE_RELEASE_METHOD`]) in any
/// form a body carries: the dotted `Class.member`, the bare source spelling, or
/// a compiler-mangled `__axle_stdlib_..._member`.
///
/// Never a *suffix* of an author's name: reading `force_close` as the
/// contract's `close` would whiten a genuine leak, the worst direction for this
/// check. The `'_'` reading is admitted only under the [`abi`] mangling prefix,
/// which no author writes.
fn method_name_is(qualified: &str, member: &str) -> bool {
    match qualified.rsplit_once(naming::LLVM_SEP) {
        // Dotted user form: the segment after the separator is exact.
        Some((_, m)) => m == member,
        // Bare spelling, or the FFI-mangled form entitled to the trailing segment.
        None => {
            qualified == member
                || (is_ffi_mangled(qualified)
                    && qualified.rsplit_once('_').is_some_and(|(_, m)| m == member))
        }
    }
}

/// Whether `name` came from the FFI mangler (the three `__axle_*_` families of
/// [`abi`]). Read off the prefix constants, not a `__` test: an author's
/// `__close` must not get the trailing-segment reading.
fn is_ffi_mangled(name: &str) -> bool {
    [
        abi::stdlib_symbol::PREFIX,
        abi::runtime_symbol::PREFIX,
        abi::crate_symbol::PREFIX,
    ]
    .iter()
    .any(|p| name.starts_with(p))
}

/// The resources a region of code releases **on some path**, read without
/// following the paths.
///
/// The answer for a region the walk cannot order against its surroundings: a
/// `finally` that runs at every exit of its `try`, the optimistic entry of a
/// handler, a block whose body runs on another task. Counting its releases as
/// unconditional errs toward accepting a leak, never toward refusing a program
/// that closes its resource.
pub(super) struct FlatReleases<'r, 'p> {
    rules: &'r ReleaseRules<'p>,
    resolver: Resolver<'r>,
    released: Vec<Resource>,
}

impl<'r, 'p> FlatReleases<'r, 'p> {
    /// The resources released anywhere in `block`.
    pub(super) fn in_block(
        rules: &'r ReleaseRules<'p>,
        resolver: Resolver<'r>,
        block: &HirBlock,
    ) -> Vec<Resource> {
        let mut scan = FlatReleases {
            rules,
            resolver,
            released: Vec::new(),
        };
        walk_hir_block(&mut scan, block);
        scan.released
    }

    fn note(&mut self, operand: &HirExpr) {
        if let Some(resource) = self.resolver.resource_read_by(operand) {
            self.released.push(resource);
        }
    }
}

impl HirVisit for FlatReleases<'_, '_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        // `return local` hands the resource to the caller.
        if let HirStmtKind::Return(Some(value)) = &stmt.kind {
            self.note(value);
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        let rules = self.rules;
        for handed in rules.handed_over_by(expr) {
            self.note(handed);
        }
        walk_hir_expr(self, expr);
    }
}
