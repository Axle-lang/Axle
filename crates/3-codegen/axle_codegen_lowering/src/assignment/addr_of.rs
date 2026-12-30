//! `&operand`: the address of an operand's storage.
//!
//! Entry: the operand expression. Exit: a pointer value, either into the
//! operand's existing storage or to a fresh entry-block temporary for a
//! by-value operand. A declared variant unpacker: the operand's place is what
//! answers, never a shape decision.

use axle_hir::expr::{HirExpr, HirExprKind};

use axle_codegen_llvm_kernel::ir::Value;

use super::lvalue::{self, FieldRef};
use crate::ctx::resolve::ctx_hint;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use crate::mem::{self, GepLabels, IndexAccess};
use crate::ProgramCodegen;

/// Lowers `&operand` to the address of the operand's storage; a by-value
/// operand with no storage gets a fresh entry-block temporary.
pub(crate) fn addr_of<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    operand: &HirExpr,
) -> Result<Value<'ctx>, CodegenError> {
    // Whoever holds the pointer can write through it, invalidating cached
    // loads; the whole cache goes rather than guessing which local was taken.
    cg.clear_local_load_cache();
    // A place operand uses the write path's resolvers, so `&p` and a store to
    // `p` name one location; only a by-value operand gets a temporary.
    // `as_alloca` refuses a `Direct` slot instead of silently materialising one.
    match &operand.kind {
        HirExprKind::Local(id) => cg
            .resolve_local(*id, ctx_hint::ADDR_OF)?
            .as_alloca()
            .map(|a| a.ptr().into()),
        HirExprKind::Param(id) => cg
            .resolve_param(*id, ctx_hint::ADDR_OF)?
            .as_alloca()
            .map(|a| a.ptr().into()),
        // `&arr[i]` / `&obj.f` project into existing storage; every GEP fact is
        // read off the node sema stamped.
        HirExprKind::Index(i) => lvalue::index_place_ptr(
            cg,
            IndexAccess {
                receiver: &i.receiver,
                idx: &i.idx,
                idx_signedness: i.idx_signedness,
                check: i.check.value,
                len_source: i.len_source,
            },
        )
        .map(|p| p.ptr().into()),
        HirExprKind::Field(f) => {
            let field = FieldRef {
                index: f.index,
                origin: f.origin,
            };
            lvalue::field_place_ptr(cg, &f.receiver, field).map(|p| p.ptr().into())
        }
        HirExprKind::TupleAccess { base, index } => {
            let labels = GepLabels {
                spill: labels::LL_LV_RECV_TMP,
                index_gep: labels::LL_LV_IDX,
            };
            mem::tuple_element_place(cg, base, *index, labels).map(|p| p.ptr().into())
        }
        // `&*p` is `p`: the operand already *is* the address, so
        // re-loading through it would hand back the pointee.
        HirExprKind::Deref(inner) => {
            let v = cg.lower_expr(inner)?;
            if v.as_pointer().is_none() {
                return Err(internal_err(msg::DEREF_LVALUE_OPERAND_NOT_POINTER));
            }
            Ok(v)
        }
        HirExprKind::IntLiteral(_)
        | HirExprKind::FloatLiteral(_)
        | HirExprKind::BoolLiteral(_)
        | HirExprKind::CharLiteral(_)
        | HirExprKind::StringLiteral(_)
        | HirExprKind::NullLiteral
        | HirExprKind::Global(_)
        | HirExprKind::SafeField(_)
        | HirExprKind::ArrayLen(_)
        | HirExprKind::ScopedPath { .. }
        | HirExprKind::EnumCtor { .. }
        | HirExprKind::SelfExpr
        | HirExprKind::ArithBinary(_)
        | HirExprKind::CmpBinary(_)
        | HirExprKind::LogicBinary(_)
        | HirExprKind::BitBinary(_)
        | HirExprKind::RangeBinary(_)
        | HirExprKind::StringConcat { .. }
        | HirExprKind::Unary(_)
        | HirExprKind::Call(_)
        | HirExprKind::StackAlloc(_)
        | HirExprKind::ArenaAlloc(_)
        | HirExprKind::HeapAlloc(_)
        | HirExprKind::SharedAlloc(_)
        | HirExprKind::NewArray(_)
        | HirExprKind::StructInit(_)
        | HirExprKind::ArrayInit(_)
        | HirExprKind::HeapArrayInit { .. }
        | HirExprKind::ArrayRepeat { .. }
        | HirExprKind::ArrayConcat { .. }
        | HirExprKind::TupleInit(_)
        | HirExprKind::Block(_)
        | HirExprKind::Ternary(_)
        | HirExprKind::Match(_)
        | HirExprKind::MatchType(_)
        | HirExprKind::NullCoalesce(_)
        | HirExprKind::Assign(_)
        | HirExprKind::Compound(_)
        | HirExprKind::IncDec(_)
        | HirExprKind::AddrOf(_)
        | HirExprKind::RefcountInc { .. }
        | HirExprKind::RefcountDec { .. }
        | HirExprKind::ShareOwned(_)
        | HirExprKind::TryUnwrapShared(_)
        | HirExprKind::Downgrade(_)
        | HirExprKind::UpgradeWeak(_)
        | HirExprKind::WeakDec(_)
        | HirExprKind::LayoutQuery(_)
        | HirExprKind::Cast(_)
        | HirExprKind::TypeCheck(_)
        | HirExprKind::Spawn(_)
        | HirExprKind::Await(_)
        | HirExprKind::HandleIsDone(_)
        | HirExprKind::HandleIsAlive(_)
        | HirExprKind::AwaitTimeout(_)
        | HirExprKind::CoroCreate(_)
        | HirExprKind::JoinCreate(_)
        | HirExprKind::FnValue(_)
        | HirExprKind::Closure(_)
        | HirExprKind::EnvCapture(_)
        | HirExprKind::Prefetch(_)
        | HirExprKind::Error => {
            // A by-value operand (`&42`, `&(a + b)`, a call result) owns no storage:
            // evaluate into a fresh entry alloca and hand back its address.
            let v = cg.lower_expr(operand)?;
            let ty = cg.mcg.type_mapper.map(&operand.ty)?;
            let tmp = cg.entry_alloca_init(ty, v, labels::LL_ADDROF_TMP)?;
            Ok(tmp.ptr().into())
        }
    }
}
