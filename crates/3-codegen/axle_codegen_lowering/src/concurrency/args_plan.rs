//! The argument block of a `spawn`: which values the launch packs, their LLVM
//! types, and the handover each is released by on the worker's side.
//!
//! [`SpawnArgsPlan`] is built once per launch by [`super::spawn`] and read by
//! the thunk, the reclaim of a refused launch and the handed release, so all
//! of them agree on the slot order: the target's arguments, then the roots the
//! launch hands over beside them.
//!
//! Entry: a stamped `HirSpawn` (its handover vector is written by sema). Exit:
//! the plan, or a typed codegen error from the type mapper.

use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{ArgHandover, HirExpr, HirSpawn};

use axle_codegen_llvm_kernel::ir::Value;
use axle_codegen_llvm_kernel::types::Repr;

use super::handover::HandedArg;
use crate::error::{internal_err, msg, CodegenError};
use crate::expr::leaves::locals::load_local;
use crate::{read, ProgramCodegen};

/// An object the launch hands to the task beside the target's arguments: the
/// local a chain of field reads starts from, whose release the worker runs once
/// the target returns. The target never receives it.
pub(super) struct RootSlot {
    pub(super) root: LocalId,
    /// The local's declared type, which is the type of the packed slot.
    pub(super) ty: HirType,
    /// Always a transfer of the release the node stamped on the argument.
    pub(super) handover: ArgHandover,
}

/// Layout plan for a spawn site. `arg_exprs` points at the original
/// HIR args; `arg_llvm_tys` mirrors their LLVM lowered types — then those of
/// the `roots` — for both the struct construction at the spawn site and the
/// GEP-based unpacking inside the thunk; `handover` is each argument's stamped
/// handover, read on both sides.
///
/// The argument block is the target's arguments followed by the roots, in that
/// order: the target is called with the first `arg_exprs.len()` values, and
/// every slot is released by its handover.
pub(super) struct SpawnArgsPlan<'a, 'ctx> {
    pub(super) arg_exprs: &'a [HirExpr],
    pub(super) arg_llvm_tys: Vec<Repr<'ctx>>,
    pub(super) handover: Vec<&'a ArgHandover>,
    pub(super) roots: Vec<RootSlot>,
}

impl<'a, 'ctx> SpawnArgsPlan<'a, 'ctx> {
    /// The plan for `arg_exprs`, the arguments `spawn` packs.
    pub(super) fn of(
        cg: &ProgramCodegen<'ctx, '_>,
        spawn: &'a HirSpawn,
        arg_exprs: &'a [HirExpr],
    ) -> Result<Self, CodegenError> {
        let mut roots = Vec::new();
        for (root, release) in spawn.handed_roots() {
            let ty = read::local::declared_type(cg, root)
                .ok_or_else(|| internal_err(msg::SPAWN_ROOT_LOCAL_UNKNOWN))?;
            roots.push(RootSlot {
                root,
                ty,
                handover: ArgHandover::Transferred(release.clone()),
            });
        }
        let mut arg_llvm_tys = lower_arg_types(cg, arg_exprs)?;
        for slot in &roots {
            arg_llvm_tys.push(cg.mcg.type_mapper.map(&slot.ty)?);
        }
        Ok(Self {
            arg_exprs,
            arg_llvm_tys,
            handover: (0..arg_exprs.len())
                .map(|index| spawn.arg_handover(index))
                .collect(),
            roots,
        })
    }

    /// Every slot of the argument block with its handover and HIR type, the
    /// target's arguments first.
    fn slots(&self) -> impl Iterator<Item = (&ArgHandover, &HirType)> + '_ {
        let args = self
            .handover
            .iter()
            .copied()
            .zip(self.arg_exprs.iter().map(|arg| &arg.ty));
        let roots = self.roots.iter().map(|slot| (&slot.handover, &slot.ty));
        args.chain(roots)
    }

    /// Evaluate every slot in the launching frame: the target's arguments, then
    /// the roots.
    pub(super) fn evaluate<'hir>(
        &self,
        cg: &mut ProgramCodegen<'ctx, 'hir>,
    ) -> Result<Vec<Value<'ctx>>, CodegenError> {
        let mut values = lower_spawn_args(cg, self.arg_exprs)?;
        for slot in &self.roots {
            values.push(load_local(cg, slot.root)?);
        }
        Ok(values)
    }

    /// Each slot with its handover, paired with the value it has on the side
    /// asking: the frame's evaluated value, or the worker's unpacked one.
    pub(super) fn handed<'p>(&'p self, values: &[Value<'ctx>]) -> Vec<HandedArg<'p, 'ctx>> {
        self.slots()
            .zip(values)
            .zip(&self.arg_llvm_tys)
            .map(|(((handover, ty), value), repr)| HandedArg {
                handover,
                value: *value,
                ty,
                repr: *repr,
            })
            .collect()
    }
}

/// What a launch's argument block is, apart from the site that packs it: the
/// part of a plan the functions emitted for a block are keyed by.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct ArgsShape<'ctx> {
    /// The block's field types, in order.
    reprs: Vec<Repr<'ctx>>,
    /// Each slot's HIR type: a transferred array's release reads its element
    /// type to size the free, which the field type does not say.
    tys: Vec<HirType>,
    /// Each slot's handover, in order.
    handover: Vec<ArgHandover>,
}

impl<'ctx> ArgsShape<'ctx> {
    /// The shape of the block `args` packs, copied because a key outlives the
    /// launch site it was read from.
    pub(super) fn of(args: &SpawnArgsPlan<'_, 'ctx>) -> Self {
        Self {
            reprs: args.arg_llvm_tys.clone(),
            tys: args.slots().map(|(_, ty)| ty.clone()).collect(),
            handover: args.slots().map(|(handover, _)| handover.clone()).collect(),
        }
    }

    /// Whether any argument is released by whoever takes the launch over.
    pub(super) fn owes_a_release(&self) -> bool {
        self.handover.iter().any(|handover| match handover {
            // A root-transferred argument is a borrow; the release is its
            // root slot's, which is a transfer of its own.
            ArgHandover::Lent | ArgHandover::Abandoned | ArgHandover::RootTransferred { .. } => {
                false
            }
            ArgHandover::CoOwned { .. } | ArgHandover::Transferred(_) => true,
        })
    }
}

/// The LLVM type each argument lowers to, for the args struct's layout.
pub(super) fn lower_arg_types<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<Vec<Repr<'ctx>>, CodegenError> {
    let mut out = Vec::with_capacity(args.len());
    for a in args {
        out.push(cg.mcg.type_mapper.map(&a.ty)?);
    }
    Ok(out)
}

/// Eagerly evaluate each argument expression. Values are produced
/// in the caller's context and packed into the heap struct before
/// the thread is spawned.
pub(super) fn lower_spawn_args<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<Vec<Value<'ctx>>, CodegenError> {
    let mut out = Vec::with_capacity(args.len());
    for a in args {
        out.push(cg.lower_expr(a)?);
    }
    Ok(out)
}
