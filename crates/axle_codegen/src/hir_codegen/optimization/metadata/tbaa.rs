//! Type-Based Alias Analysis metadata (`!tbaa`).
//!
//! 5-10 % win on cache-friendly workloads. Without TBAA, LLVM must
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
//! the layout for every user type. Until then a struct (and any
//! inline aggregate, e.g. a static array) resolves to `Unknown` and
//! opts out of TBAA entirely, so a whole-aggregate access is never
//! falsely disjoined from an access to one of its fields/elements.
//!
//! Scoped `!noalias` is an extension layered on top of this once an
//! aliasing analysis stamps the required facts.

use axle_common::abi::llvm_md;
use axle_hir::HirType;
use inkwell::context::Context;
use inkwell::values::{BasicValueEnum, MetadataValue};
use std::collections::HashMap;

/// Discriminant key over `HirType` reduced to its alias class —
/// every numeric width is its own class, every pointer-shaped HIR
/// (HeapOwned, HeapShared, HeapWeak, Borrow, ArenaRef, Nullable,
/// String, and the dynamic array `T[]` — a heap buffer reached by a
/// handle pointer) collapses onto `Ptr`. A static array `T[N]` is an
/// inline aggregate whose storage overlaps its own elements, so it
/// stays `Unknown` (a `Ptr` tag would falsely disjoin the whole-array
/// access from its element accesses) — the same treatment structs get.
///
/// A SIMD `Vec { elem, lanes }` collapses onto its **lane** class
/// (`f32x4` → `F32`), not onto a fresh disjoint class: a vector load
/// can legitimately overlap scalar loads of the same lane type in
/// memory (`f32x4` over a `f32[]`), so it must may-alias them — while
/// still being proven disjoint from unrelated primitives. Mirrors
/// clang's "vector aliases its element" TBAA rule.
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
            Self::I8 => llvm_md::TBAA_LEAF_I8,
            Self::I16 => llvm_md::TBAA_LEAF_I16,
            Self::I32 => llvm_md::TBAA_LEAF_I32,
            Self::I64 => llvm_md::TBAA_LEAF_I64,
            Self::F32 => llvm_md::TBAA_LEAF_F32,
            Self::F64 => llvm_md::TBAA_LEAF_F64,
            Self::Bool => llvm_md::TBAA_LEAF_BOOL,
            Self::Char => llvm_md::TBAA_LEAF_CHAR,
            Self::Ptr => llvm_md::TBAA_LEAF_PTR,
            Self::Unknown => llvm_md::TBAA_LEAF_UNKNOWN,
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
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::ArenaRef(_, _)
            | HirType::Nullable(_)
            | HirType::String => Self::Ptr,
            // The dynamic array `T[]` is a handle pointer into a
            // separate heap region (distinct from its elements, which
            // carry their own leaf) — sound to share the `Ptr` class.
            // A static `T[N]` overlaps its elements, so it is excluded.
            HirType::Array {
                size: axle_hir::ArraySize::Dynamic,
                ..
            } => Self::Ptr,
            // A SIMD vector aliases scalar accesses of its lane type, so
            // it takes the lane's leaf (never `Ptr` — a `Vec` is a value,
            // not a pointer). Lanes are always scalar primitives, so this
            // recursion terminates on a concrete leaf (or `Unknown`).
            HirType::Vec { elem, .. } => Self::from_hir(elem),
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
    pub(in crate::hir_codegen) fn new(context: &'ctx Context) -> Self {
        let root_name = context.metadata_string(llvm_md::TBAA_ROOT);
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
    pub(in crate::hir_codegen) fn attach_load(
        &mut self,
        context: &'ctx Context,
        value: BasicValueEnum<'ctx>,
        ty: &HirType,
    ) {
        let key = TbaaLeafKey::from_hir(ty);
        if matches!(key, TbaaLeafKey::Unknown) {
            return;
        }
        let Some(inst) = super::underlying_load(value) else {
            return;
        };
        let tag = self.tag(context, key);
        let kind = context.get_kind_id(llvm_md::KIND_TBAA);
        inst.set_metadata(tag, kind).ok();
    }

    /// Stamp `!tbaa` on a freshly-built store instruction. Caller
    /// passes the store's `InstructionValue` directly because
    /// inkwell's `build_store` returns it (no need to round-trip
    /// through `BasicValueEnum`).
    pub(in crate::hir_codegen) fn attach_store(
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
        let kind = context.get_kind_id(llvm_md::KIND_TBAA);
        store_inst.set_metadata(tag, kind).ok();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inkwell::AddressSpace;

    /// A load + store both carrying `!tbaa` for the same primitive
    /// must keep the module valid. The two distinct-primitive tags
    /// also stay pointer-equal per class (LLVM TBAA relies on node
    /// identity), exercised indirectly by reusing the same tree.
    #[test]
    fn tbaa_on_load_and_store_keeps_module_valid() {
        let context = Context::create();
        let module = context.create_module("tbaa_test");
        let builder = context.create_builder();
        let mut tree = TbaaTree::new(&context);

        let i32_ty = context.i32_type();
        let ptr_ty = context.ptr_type(AddressSpace::default());
        let fn_ty = context
            .void_type()
            .fn_type(&[ptr_ty.into(), ptr_ty.into()], false);
        let f = module.add_function("copy_i32", fn_ty, None);
        let entry = context.append_basic_block(f, "entry");
        builder.position_at_end(entry);

        let src = f.get_nth_param(0).expect("p0").into_pointer_value();
        let dst = f.get_nth_param(1).expect("p1").into_pointer_value();
        let loaded = builder.build_load(i32_ty, src, "v").expect("load");
        tree.attach_load(&context, loaded, &HirType::I32);
        let store = builder.build_store(dst, loaded).expect("store");
        tree.attach_store(&context, store, &HirType::I32);
        builder.build_return(None).expect("ret");

        let ir = module.print_to_string().to_string();
        assert!(
            ir.contains("!tbaa"),
            "load/store must carry !tbaa; got:\n{ir}"
        );
        module.verify().expect("module with !tbaa must verify");
    }

    /// Two loads of the same primitive share one access-tag node
    /// (identity-memoised on the tree) while a different primitive
    /// gets a distinct one — the property LLVM's alias analysis
    /// depends on.
    #[test]
    fn same_class_shares_tag_distinct_class_differs() {
        let context = Context::create();
        let mut tree = TbaaTree::new(&context);
        let a = tree.tag(&context, TbaaLeafKey::I32);
        let b = tree.tag(&context, TbaaLeafKey::I32);
        let c = tree.tag(&context, TbaaLeafKey::F64);
        assert_eq!(a, b, "same class must reuse the cached tag node");
        assert_ne!(a, c, "distinct classes must get distinct tags");
    }

    /// An `Unknown` HIR type opts out of TBAA entirely — no metadata
    /// is attached, so the value is conservatively assumed to alias
    /// everything.
    #[test]
    fn unknown_type_is_skipped() {
        assert!(matches!(
            TbaaLeafKey::from_hir(&HirType::Unit),
            TbaaLeafKey::Unknown
        ));
    }

    /// A SIMD `Vec` takes its lane's alias class — `f32x4` shares the
    /// `F32` leaf (so it may-alias scalar `f32` accesses, sound for a
    /// vector load over a `f32[]`) while staying distinct from an
    /// unrelated lane class (`i32`). A `Vec` must never collapse onto
    /// `Ptr` (it is a value, not a pointer) or `Unknown` (that would
    /// forfeit the disjointness win against other primitives).
    #[test]
    fn vec_takes_lane_alias_class() {
        let f32x4 = HirType::Vec {
            elem: Box::new(HirType::F32),
            lanes: 4,
            signed: true,
        };
        let i32x8 = HirType::Vec {
            elem: Box::new(HirType::I32),
            lanes: 8,
            signed: true,
        };
        assert_eq!(
            TbaaLeafKey::from_hir(&f32x4),
            TbaaLeafKey::from_hir(&HirType::F32),
            "f32x4 must share the f32 lane leaf"
        );
        assert_ne!(
            TbaaLeafKey::from_hir(&f32x4),
            TbaaLeafKey::from_hir(&i32x8),
            "distinct lane types stay distinct classes"
        );
        assert!(
            !matches!(
                TbaaLeafKey::from_hir(&f32x4),
                TbaaLeafKey::Ptr | TbaaLeafKey::Unknown
            ),
            "a Vec must not collapse onto Ptr or Unknown"
        );
    }
}
