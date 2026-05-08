//! Type-Based Alias Analysis metadata (`!tbaa`).
//!
//! Audit item 3.1.1 — the largest single perf lever in the audit
//! (5-10 % on cache-friendly workloads). Without TBAA, LLVM must
//! assume every load aliases every store, which kills CSE / LICM /
//! vectorisation in tight loops.
//!
//! ## Scheme used today
//!
//! A flat per-primitive-type scheme:
//!
//! ```text
//!   !root      = !{ !"axle_root" }
//!   !i32_leaf  = !{ !"i32", !root, i64 0 }       (per primitive)
//!   !ptr_leaf  = !{ !"ptr", !root, i64 0 }       (one for any pointer-shaped)
//!   ...
//!   !i32_tag   = !{ !i32_leaf, !i32_leaf, i64 0 }  (access tag)
//! ```
//!
//! Every load/store reaches `attach_load` / `attach_store`, which
//! resolves the HIR type to a leaf and stamps the access tag. Two
//! loads of the same primitive share the same tag (cached on the
//! tree), two loads of different primitives observe distinct tags
//! and LLVM may assume they don't alias.
//!
//! Struct-field offsets (the hierarchical TBAA) are deferred — they
//! buy further wins on aggregate-heavy code but require registering
//! the layout for every user type, which the audit tracks under
//! 3.1.1.b. Today the helper degrades structs to the generic
//! pointer leaf, which is still strictly better than no TBAA.
//!
//! Scoped `!noalias` (audit 3.1.2) extends this in P2.3 once
//! `analysis::aliasing` lands (P4.3).

use axle_hir::HirType;
use inkwell::context::Context;
use inkwell::values::{BasicValueEnum, MetadataValue};
use std::collections::HashMap;

const KIND_TBAA: &str = "tbaa";
const TBAA_ROOT_NAME: &str = "axle_root";

/// Discriminant key over `HirType` reduced to its alias class —
/// every numeric width is its own class, every pointer-shaped HIR
/// (HeapOwned, HeapShared, Borrow, ArenaRef, Nullable, String,
/// Array, user-typed reference) collapses onto `Ptr`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum TbaaLeafKey {
    I8,
    I16,
    I32,
    I64,
    F32,
    F64,
    Bool,
    Char,
    Ptr,
    /// Fallback for anything we haven't classified — must never
    /// alias-share with another leaf, so loads carrying this tag
    /// effectively opt out of TBAA. Helper returns `None` for the
    /// caller to skip attachment entirely.
    Unknown,
}

impl TbaaLeafKey {
    fn label(self) -> &'static str {
        match self {
            Self::I8 => "axle_i8",
            Self::I16 => "axle_i16",
            Self::I32 => "axle_i32",
            Self::I64 => "axle_i64",
            Self::F32 => "axle_f32",
            Self::F64 => "axle_f64",
            Self::Bool => "axle_bool",
            Self::Char => "axle_char",
            Self::Ptr => "axle_ptr",
            Self::Unknown => "axle_unknown",
        }
    }

    fn from_hir(ty: &HirType) -> Self {
        match ty {
            HirType::I8 => Self::I8,
            HirType::I16 => Self::I16,
            HirType::I32 => Self::I32,
            HirType::I64 => Self::I64,
            HirType::F32 => Self::F32,
            HirType::F64 => Self::F64,
            HirType::Bool => Self::Bool,
            HirType::Char => Self::Char,
            HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::Borrow(_)
            | HirType::ArenaRef(_, _)
            | HirType::Nullable(_)
            | HirType::String => Self::Ptr,
            _ => Self::Unknown,
        }
    }
}

/// Per-module TBAA cache. Holds the root + a memoised leaf and
/// access-tag node per primitive class so identical tags stay
/// pointer-equal across the module (LLVM's TBAA semantics rely on
/// metadata identity, not structural equality).
pub(crate) struct TbaaTree<'ctx> {
    root: MetadataValue<'ctx>,
    leaves: HashMap<TbaaLeafKey, MetadataValue<'ctx>>,
    tags: HashMap<TbaaLeafKey, MetadataValue<'ctx>>,
}

impl<'ctx> TbaaTree<'ctx> {
    pub(crate) fn new(context: &'ctx Context) -> Self {
        let root_name = context.metadata_string(TBAA_ROOT_NAME);
        let root = context.metadata_node(&[root_name.into()]);
        Self {
            root,
            leaves: HashMap::new(),
            tags: HashMap::new(),
        }
    }

    fn leaf(&mut self, context: &'ctx Context, key: TbaaLeafKey) -> MetadataValue<'ctx> {
        if let Some(v) = self.leaves.get(&key) {
            return *v;
        }
        let name = context.metadata_string(key.label());
        let leaf = context.metadata_node(&[name.into(), self.root.into()]);
        self.leaves.insert(key, leaf);
        leaf
    }

    fn tag(&mut self, context: &'ctx Context, key: TbaaLeafKey) -> MetadataValue<'ctx> {
        if let Some(v) = self.tags.get(&key) {
            return *v;
        }
        let leaf = self.leaf(context, key);
        let i64_ty = context.i64_type();
        let zero = i64_ty.const_int(0, false);
        let tag = context.metadata_node(&[leaf.into(), leaf.into(), zero.into()]);
        self.tags.insert(key, tag);
        tag
    }

    /// Stamp `!tbaa` on the load instruction backing `value`. No-op
    /// when `value` is not a Load result or when the HIR type maps
    /// to `Unknown`. Mirrors the safety pattern of `range_md`.
    pub(crate) fn attach_load(
        &mut self,
        context: &'ctx Context,
        value: BasicValueEnum<'ctx>,
        ty: &HirType,
    ) {
        let key = TbaaLeafKey::from_hir(ty);
        if matches!(key, TbaaLeafKey::Unknown) {
            return;
        }
        let inst = match value {
            BasicValueEnum::IntValue(v) => v.as_instruction(),
            BasicValueEnum::FloatValue(v) => v.as_instruction(),
            BasicValueEnum::PointerValue(v) => v.as_instruction(),
            BasicValueEnum::StructValue(v) => v.as_instruction(),
            BasicValueEnum::ArrayValue(v) => v.as_instruction(),
            BasicValueEnum::VectorValue(v) => v.as_instruction(),
            BasicValueEnum::ScalableVectorValue(v) => v.as_instruction(),
        };
        let Some(inst) = inst else { return };
        if inst.get_opcode() != inkwell::values::InstructionOpcode::Load {
            return;
        }
        let tag = self.tag(context, key);
        let kind = context.get_kind_id(KIND_TBAA);
        inst.set_metadata(tag, kind).ok();
    }

    /// Stamp `!tbaa` on a freshly-built store instruction. Caller
    /// passes the store's `InstructionValue` directly because
    /// inkwell's `build_store` returns it (no need to round-trip
    /// through `BasicValueEnum`).
    pub(crate) fn attach_store(
        &mut self,
        context: &'ctx Context,
        store_inst: inkwell::values::InstructionValue<'ctx>,
        ty: &HirType,
    ) {
        let key = TbaaLeafKey::from_hir(ty);
        if matches!(key, TbaaLeafKey::Unknown) {
            return;
        }
        let tag = self.tag(context, key);
        let kind = context.get_kind_id(KIND_TBAA);
        store_inst.set_metadata(tag, kind).ok();
    }
}
