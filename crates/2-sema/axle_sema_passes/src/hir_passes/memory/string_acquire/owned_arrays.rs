//! A `string` element returned out of an array the frame owns leaves as a copy.
//!
//! `return words[0];` where the frame owns `words` hands out a buffer the array
//! still holds: releasing the array would free the returned string, so the exit
//! keeps the whole array and nobody releases it. Returning a copy detaches the
//! value; the array is then released with the frame, its other slots included.
//!
//! Only an array the frame releases is asked: an `own` parameter, a local
//! bound to a buffer built at its declaration (`new string[n]`, a literal, a
//! repeat, a concatenation), and a local declared as a second name on one of
//! those (`let w = words;`) — each never rebound. An element of a borrowed
//! array is the caller's storage, and copying it would cost an allocation the
//! caller's release already pays for.
//!
//! Entry: the function before `materialize_temps`. Exit: a predicate over a
//! value leaf; the copy is the caller's to wrap.

use std::collections::HashSet;

use axle_common::OwnershipKind;
use axle_hir_core::ids::{LocalId, ParamId};
use axle_hir_core::ty::{ArraySize, HirType};

use axle_hir::expr::{HirExpr, HirExprKind, StorageOrigin};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_stmt, HirVisit};

/// The `string[]` bindings of one function whose slots the frame releases.
pub(super) struct OwnedStringArrays {
    locals: HashSet<LocalId>,
    params: HashSet<ParamId>,
}

impl OwnedStringArrays {
    /// The owned `string[]` bindings of `f`.
    pub(super) fn of(f: &HirFunction) -> Self {
        let params: HashSet<ParamId> = f
            .params
            .iter()
            .filter(|p| p.ownership == OwnershipKind::Owned && is_string_array(&p.ty))
            .map(|p| p.id)
            .collect();
        let mut scan = FreshArrayDecls {
            rebound: f.body.binding_writes().locals,
            params: &params,
            locals: HashSet::new(),
        };
        scan.visit_block(&f.body);
        let locals = scan.locals;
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

/// The `string[]` locals, never rebound, declared from a buffer built at the
/// declaration or as a second name on one of the owned arrays already found.
struct FreshArrayDecls<'a> {
    rebound: HashSet<LocalId>,
    params: &'a HashSet<ParamId>,
    locals: HashSet<LocalId>,
}

impl FreshArrayDecls<'_> {
    /// `true` when `init` names an owned array already found: `let w = words;`
    /// gives the buffer a second name, and the frame still releases it through
    /// the first. The walk is in source order, so a chain of names is followed.
    fn names_an_owned_array(&self, init: &HirExpr) -> bool {
        match init.peel_transparent().storage_origin() {
            StorageOrigin::LocalRead(local) => self.locals.contains(&local),
            StorageOrigin::ParamRead(param) => self.params.contains(&param),
            StorageOrigin::Object(_)
            | StorageOrigin::FrameObject
            | StorageOrigin::SharedObject
            | StorageOrigin::ShareOfOwned
            | StorageOrigin::Environment
            | StorageOrigin::ZeroedBuffer
            | StorageOrigin::ArrayLiteral(_)
            | StorageOrigin::ArrayRepeat
            | StorageOrigin::ArrayConcat
            | StorageOrigin::StringConcat
            | StorageOrigin::Call(_)
            | StorageOrigin::Awaited
            | StorageOrigin::Launch
            | StorageOrigin::StructLiteral(_)
            | StorageOrigin::EnumLiteral(_)
            | StorageOrigin::TupleLiteral
            | StorageOrigin::Block(_)
            | StorageOrigin::Branch
            | StorageOrigin::Cast
            | StorageOrigin::Null
            | StorageOrigin::StringLiteral
            | StorageOrigin::Projection
            | StorageOrigin::Unshared
            | StorageOrigin::WeakShare
            | StorageOrigin::OtherRead
            | StorageOrigin::NoStorage => false,
        }
    }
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
        | StorageOrigin::Projection
        | StorageOrigin::Unshared
        | StorageOrigin::WeakShare
        | StorageOrigin::OtherRead
        | StorageOrigin::NoStorage => false,
    }
}

impl HirVisit for FreshArrayDecls<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            let owned = decl
                .init
                .as_ref()
                .is_some_and(|init| builds_a_buffer(init) || self.names_an_owned_array(init));
            if owned && is_string_array(&decl.ty) && !self.rebound.contains(&decl.local) {
                self.locals.insert(decl.local);
            }
        }
        walk_hir_stmt(self, stmt);
    }
}
