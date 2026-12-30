//! What a `let` holds that its scope may have to release.
//!
//! ```text
//!  let a = new Node();     Object           let t = [1, 2, 3];        Nothing
//!  let s = share a;        Counted          let n = c ? a : b;        Choice
//!  let f = spawn job();    TaskHandle       let p = Pack { .. };      StructValue
//! ```
//!
//! The answer is a kind of storage, read off the declaration and off what the passes
//! before the walk proved about its name. It promises no release: `walk::decl` files
//! one, and the ledger may still refuse it to a second name on the same storage.
//!
//! Entry: the declaration as sema lowered it. Exit: one [`BoundStorage`], and the
//! journal lines of the choices and of the closure environments it looked at.

use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::HirType;

use axle_hir::stmt::HirVariableDecl;

use super::walker::Walker;
use crate::hir_analyses::alloc_routing::reclaimed_with_frame;
use crate::hir_passes::memory::drop_insertion::ledger::release::ReleasePlan;
use crate::hir_passes::memory::drop_insertion::ledger::scope::ExitPaths;
use crate::hir_passes::memory::drop_insertion::program::closure_env::ClosureEnvDrop;

/// What one declaration holds.
pub(super) enum BoundStorage {
    /// What a later store gives it: the name starts at null.
    LaterStore,
    /// A task handle no join consumes on some path.
    TaskHandle,
    /// A class object the escape passes left in the frame, whose class has a
    /// destructor.
    FrameObject(TypeId),
    /// A struct value whose fields own storage.
    StructValue(TypeId),
    /// A `T[N]` in the frame whose struct elements hold storage only it reaches.
    InlineElements,
    /// The heap environment of a closure nobody else names.
    ClosureEnvironment(ClosureEnvDrop),
    /// Whatever the arm that ran gave, all the arms owing the same release.
    Choice { plan: ReleasePlan, exits: ExitPaths },
    /// A pointer to an object, whose origin says whether it is owed.
    Object,
    /// An enum value whose payloads own storage.
    OwningEnum,
    /// A stdlib handle: an index into a registry, which two names may share.
    StdlibHandle,
    /// The buffer of a `T[]`.
    Buffer,
    /// A strong count of a `Shared<T>`.
    StrongCount,
    /// A weak count of a `Shared<T>`.
    WeakCount,
    /// Nothing this scope could owe a release for.
    Nothing,
}

impl Walker<'_> {
    /// What `decl` holds.
    ///
    /// The questions are ordered. What is proved about the *name* comes first, then
    /// what its initialiser made in the frame, then what its type alone can say.
    pub(super) fn storage_bound_by(&self, decl: &HirVariableDecl) -> BoundStorage {
        let local = decl.local;
        if self.null_starts.contains(local) {
            return BoundStorage::LaterStore;
        }
        if self.abandoned_futures.contains(&local) {
            return BoundStorage::TaskHandle;
        }
        if let Some(class) = self.stack_alloc_class_with_dtor(decl) {
            return BoundStorage::FrameObject(class);
        }
        if let Some(class) = self.struct_value_with_dtor(decl) {
            return BoundStorage::StructValue(class);
        }
        // The proof is the acquisition: the literal that filled the slots has no backing
        // of its own to derive one from.
        let is_sole_owner = self.sole_object_owners.contains(&local);
        if is_sole_owner && self.inline_value_elements(&decl.ty).is_some() {
            return BoundStorage::InlineElements;
        }
        if let Some(environment) = self.closure_env_held_by(decl) {
            return BoundStorage::ClosureEnvironment(environment);
        }
        if let Some((plan, exits)) = self.branch_release_plan(decl) {
            return BoundStorage::Choice { plan, exits };
        }
        self.storage_named_by_type(decl)
    }

    /// The answer of the type, for a declaration nothing more precise is known of.
    fn storage_named_by_type(&self, decl: &HirVariableDecl) -> BoundStorage {
        let ty = &decl.ty;
        if self.owned_object_drop(ty).is_some() {
            return BoundStorage::Object;
        }
        if self.tables.is_owning_enum(ty) {
            return BoundStorage::OwningEnum;
        }
        if self.is_stdlib_handle(ty) {
            return BoundStorage::StdlibHandle;
        }
        if ty.peel_nullable().is_dynamic_array() {
            // The classifier the allocation site reads: a buffer in the frame or in
            // its arena must never reach the allocator.
            return match decl.init.as_ref().is_some_and(reclaimed_with_frame) {
                true => BoundStorage::Nothing,
                false => BoundStorage::Buffer,
            };
        }
        if ty.is_strong_refcounted() {
            return BoundStorage::StrongCount;
        }
        match ty {
            HirType::HeapWeak(_) => BoundStorage::WeakCount,
            _ => BoundStorage::Nothing,
        }
    }

    fn is_stdlib_handle(&self, ty: &HirType) -> bool {
        matches!(ty, HirType::User(class) if self.tables.handle_teardowns.contains_key(class))
    }
}
