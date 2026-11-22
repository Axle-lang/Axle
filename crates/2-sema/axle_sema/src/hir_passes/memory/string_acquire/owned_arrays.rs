//! A `string` element returned out of an array the frame owns leaves as a copy.
//!
//! `return words[0];` where the frame owns `words` hands out a buffer the array
//! still holds: releasing the array would free the returned string, so the exit
//! keeps the whole array and nobody releases it. Returning a copy detaches the
//! value; the array is then released with the frame, its other slots included.
//!
//! Only an array the frame releases is asked: an `own` parameter, and a local
//! bound to a buffer built at its declaration (`new string[n]`, a literal, a
//! repeat, a concatenation) and never stored into. An element of a borrowed
//! array is the caller's storage, and copying it would cost an allocation the
//! caller's release already pays for.
//!
//! Entry: the function before `materialize_temps`. Exit: a predicate over a
//! value leaf; the copy is the caller's to wrap.

use std::collections::HashSet;

use axle_common::OwnershipKind;
use axle_hir::visitor::{walk_hir_stmt, HirVisit};
use axle_hir::{
    ArraySize, HirExpr, HirExprKind, HirFunction, HirStmt, HirStmtKind, HirType, LocalId, ParamId,
    StorageOrigin,
};

/// The `string[]` bindings of one function whose slots the frame releases.
pub(super) struct OwnedStringArrays {
    locals: HashSet<LocalId>,
    params: HashSet<ParamId>,
}

impl OwnedStringArrays {
    /// The owned `string[]` bindings of `f`.
    pub(super) fn of(f: &HirFunction) -> Self {
        let params = f
            .params
            .iter()
            .filter(|p| p.ownership == OwnershipKind::Owned && is_string_array(&p.ty))
            .map(|p| p.id)
            .collect();
        let rebound = f.body.binding_writes().locals;
        let mut scan = FreshArrayDecls {
            locals: HashSet::new(),
        };
        scan.visit_block(&f.body);
        let locals = scan
            .locals
            .into_iter()
            .filter(|local| !rebound.contains(local))
            .collect();
        Self { locals, params }
    }

    /// `true` when `leaf` reads a `string` slot of one of these owned arrays.
    pub(super) fn reads_an_owned_array_string_slot(&self, leaf: &HirExpr) -> bool {
        let HirExprKind::Index(index) = &leaf.kind else {
            return false;
        };
        if !leaf.ty.is_string() {
            return false;
        }
        let receiver = &index.receiver.peel_transparent().kind;
        if let HirExprKind::Local(local) = receiver {
            return self.locals.contains(local);
        }
        if let HirExprKind::Param(param) = receiver {
            return self.params.contains(param);
        }
        false
    }
}

/// A dynamic `string[]`.
fn is_string_array(ty: &HirType) -> bool {
    matches!(
        ty,
        HirType::Array {
            size: ArraySize::Dynamic,
            elem,
        } if elem.is_string()
    )
}

/// The `string[]` locals declared from a buffer built at the declaration.
struct FreshArrayDecls {
    locals: HashSet<LocalId>,
}

/// `true` when `init` builds the buffer it hands its binding. A literal lowers
/// to a block whose tail is the temp it declared from such a buffer.
fn builds_a_buffer(init: &HirExpr) -> bool {
    match init.storage_origin() {
        StorageOrigin::ZeroedBuffer
        | StorageOrigin::ArrayLiteral(_)
        | StorageOrigin::ArrayRepeat
        | StorageOrigin::ArrayConcat => true,
        StorageOrigin::Block(block) => {
            let Some(temp) = block.result.as_ref().and_then(|tail| tail.peel_to_local()) else {
                return false;
            };
            block.stmts.iter().any(|stmt| {
                matches!(
                    &stmt.kind,
                    HirStmtKind::VariableDecl(decl)
                        if decl.local == temp && decl.init.as_ref().is_some_and(builds_a_buffer)
                )
            })
        }
        StorageOrigin::Object(_)
        | StorageOrigin::FrameObject
        | StorageOrigin::SharedObject
        | StorageOrigin::ShareOfOwned
        | StorageOrigin::Environment
        | StorageOrigin::StringConcat
        | StorageOrigin::Call(_)
        | StorageOrigin::Awaited
        | StorageOrigin::Launch
        | StorageOrigin::StructLiteral(_)
        | StorageOrigin::EnumLiteral(_)
        | StorageOrigin::TupleLiteral
        | StorageOrigin::Branch
        | StorageOrigin::Cast
        | StorageOrigin::Null
        | StorageOrigin::StringLiteral
        | StorageOrigin::LocalRead(_)
        | StorageOrigin::ParamRead(_)
        | StorageOrigin::OtherRead
        | StorageOrigin::NoStorage => false,
    }
}

impl HirVisit for FreshArrayDecls {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            let fresh = decl.init.as_ref().is_some_and(builds_a_buffer);
            if fresh && is_string_array(&decl.ty) {
                self.locals.insert(decl.local);
            }
        }
        walk_hir_stmt(self, stmt);
    }
}
