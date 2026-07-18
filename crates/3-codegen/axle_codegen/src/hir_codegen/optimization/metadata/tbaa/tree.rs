//! The per-module TBAA metadata node cache and the load/store attachers.
//!
//! Owns node **identity**: LLVM's TBAA semantics compare metadata by
//! pointer, not structure, so every leaf / access tag / struct node /
//! field tag is memoised here and reused. The classification lives in
//! [`super::class`]; the layout glue that builds a [`FieldTbaaPlan`] in
//! [`super::plan`].

use super::class::{FieldDesc, TbaaLeafKey};
use crate::error::CodegenError;
use axle_codegen_kernel::{kind_id, md_node, md_string, set_metadata, MdNode};
use axle_common::abi::llvm_md;
use inkwell::context::Context;
use inkwell::values::{BasicMetadataValueEnum, BasicValueEnum, InstructionValue};
use std::collections::HashMap;

/// The layout facts needed to stamp a path-aware `!tbaa` on one field
/// access. Built by [`super::plan::field_tbaa_plan`] (which reads
/// codegen's authoritative layout) and consumed by
/// [`TbaaTree::attach_field_load`] / [`TbaaTree::attach_field_store`].
/// Carries the whole physical field list so the struct node can be built
/// (and memoised) on first use.
pub(in crate::hir_codegen) struct FieldTbaaPlan {
    type_id: u32,
    fields: Vec<FieldDesc>,
    access: TbaaLeafKey,
    offset: u64,
}

impl FieldTbaaPlan {
    /// Assemble a plan from a struct's physical field descriptors plus
    /// the accessed field's leaf and byte offset (both read off the same
    /// descriptor list, so they cannot disagree with the struct node).
    pub(super) fn new(
        type_id: u32,
        fields: Vec<FieldDesc>,
        access: TbaaLeafKey,
        offset: u64,
    ) -> Self {
        Self {
            type_id,
            fields,
            access,
            offset,
        }
    }
}

/// Per-module TBAA cache. Holds the root + memoised leaf / access-tag
/// nodes per primitive class, plus per-`TypeId` struct-path nodes and
/// per-`(TypeId, offset)` field access tags, so identical tags stay
/// pointer-equal across the module (LLVM's TBAA semantics rely on
/// metadata identity, not structural equality).
pub(crate) struct TbaaTree<'ctx> {
    root: MdNode<'ctx>,
    leaves: HashMap<TbaaLeafKey, MdNode<'ctx>>,
    tags: HashMap<TbaaLeafKey, MdNode<'ctx>>,
    /// Struct-path type descriptor per user `TypeId.0`.
    struct_nodes: HashMap<u32, MdNode<'ctx>>,
    /// Field access tag per `(TypeId.0, field byte offset)` — the stable
    /// key a repeated access to the same field reuses (identity memo).
    field_tags: HashMap<(u32, u64), MdNode<'ctx>>,
}

impl<'ctx> TbaaTree<'ctx> {
    pub(in crate::hir_codegen) fn new(context: &'ctx Context) -> Self {
        let root_name = md_string(context, llvm_md::TBAA_ROOT);
        let root = md_node(context, &[root_name.into()]);
        Self {
            root,
            leaves: HashMap::new(),
            tags: HashMap::new(),
            struct_nodes: HashMap::new(),
            field_tags: HashMap::new(),
        }
    }

    fn leaf(&mut self, context: &'ctx Context, key: TbaaLeafKey) -> MdNode<'ctx> {
        if let Some(v) = self.leaves.get(&key) {
            return *v;
        }
        let name = md_string(context, key.label());
        let leaf = md_node(context, &[name.into(), self.root.as_operand()]);
        self.leaves.insert(key, leaf);
        leaf
    }

    fn tag(&mut self, context: &'ctx Context, key: TbaaLeafKey) -> MdNode<'ctx> {
        if let Some(v) = self.tags.get(&key) {
            return *v;
        }
        let leaf = self.leaf(context, key);
        let i64_ty = context.i64_type();
        let zero = i64_ty.const_int(0, false);
        let tag = md_node(
            context,
            &[leaf.as_operand(), leaf.as_operand(), zero.into()],
        );
        self.tags.insert(key, tag);
        tag
    }

    /// Struct-path type descriptor for `type_id`: `!{ !"axle_struct.N",
    /// leaf0, i64 off0, leaf1, i64 off1, … }`, one metadata operand pair
    /// per physical field. Memoised so every field of the same type
    /// shares one base node (identity is what LLVM's struct-path AA
    /// walks for containment).
    fn struct_node(
        &mut self,
        context: &'ctx Context,
        type_id: u32,
        fields: &[FieldDesc],
    ) -> MdNode<'ctx> {
        if let Some(v) = self.struct_nodes.get(&type_id) {
            return *v;
        }
        let name = md_string(context, &crate::labels::ll_tbaa_struct_node(type_id));
        let i64_ty = context.i64_type();
        let mut ops: Vec<BasicMetadataValueEnum<'ctx>> = Vec::with_capacity(1 + fields.len() * 2);
        ops.push(name.into());
        for d in fields {
            let leaf = self.leaf(context, d.leaf);
            ops.push(leaf.as_operand());
            ops.push(i64_ty.const_int(d.offset, false).into());
        }
        let node = md_node(context, &ops);
        self.struct_nodes.insert(type_id, node);
        node
    }

    /// Field access tag `!{ struct_node, field_leaf, i64 offset }`,
    /// memoised on `(type_id, offset)`. The base operand is the struct
    /// node (containment); the middle operand is the field's scalar leaf
    /// (so the access still may-alias a plain scalar access of the same
    /// type).
    fn field_tag(
        &mut self,
        context: &'ctx Context,
        type_id: u32,
        struct_node: MdNode<'ctx>,
        access: TbaaLeafKey,
        offset: u64,
    ) -> MdNode<'ctx> {
        if let Some(v) = self.field_tags.get(&(type_id, offset)) {
            return *v;
        }
        let leaf = self.leaf(context, access);
        let off = context.i64_type().const_int(offset, false);
        let tag = md_node(
            context,
            &[struct_node.as_operand(), leaf.as_operand(), off.into()],
        );
        self.field_tags.insert((type_id, offset), tag);
        tag
    }

    fn field_tag_for(&mut self, context: &'ctx Context, plan: &FieldTbaaPlan) -> MdNode<'ctx> {
        let node = self.struct_node(context, plan.type_id, &plan.fields);
        self.field_tag(context, plan.type_id, node, plan.access, plan.offset)
    }

    /// Stamp `!tbaa` on the load instruction backing `value`. No-op
    /// when `value` is not a Load result or when the HIR type maps
    /// to `Unknown`. Mirrors the safety pattern of `range_md`.
    ///
    /// # Errors
    /// Surfaces [`CodegenError`] when LLVM refuses the metadata attach.
    pub(in crate::hir_codegen) fn attach_load(
        &mut self,
        context: &'ctx Context,
        value: BasicValueEnum<'ctx>,
        ty: &axle_hir::HirType,
    ) -> Result<(), CodegenError> {
        let key = TbaaLeafKey::from_hir(ty);
        if matches!(key, TbaaLeafKey::Unknown) {
            return Ok(());
        }
        let Some(inst) = super::super::underlying_load(value) else {
            return Ok(());
        };
        let tag = self.tag(context, key);
        set_metadata(inst, kind_id(context, llvm_md::KIND_TBAA), tag)?;
        Ok(())
    }

    /// Stamp `!tbaa` on a freshly-built store instruction. Caller
    /// passes the store's `InstructionValue` directly because
    /// inkwell's `build_store` returns it (no need to round-trip
    /// through `BasicValueEnum`).
    ///
    /// # Errors
    /// Surfaces [`CodegenError`] when LLVM refuses the metadata attach.
    pub(in crate::hir_codegen) fn attach_store(
        &mut self,
        context: &'ctx Context,
        store_inst: InstructionValue<'ctx>,
        ty: &axle_hir::HirType,
    ) -> Result<(), CodegenError> {
        let key = TbaaLeafKey::from_hir(ty);
        if matches!(key, TbaaLeafKey::Unknown) {
            return Ok(());
        }
        let tag = self.tag(context, key);
        set_metadata(store_inst, kind_id(context, llvm_md::KIND_TBAA), tag)?;
        Ok(())
    }

    /// Replace the flat `!tbaa` on a field load with its path-aware tag
    /// (`attach_load` ran first through `typed_load`). No-op when
    /// `value` is not a Load result. `set_metadata` replaces the node of
    /// the same kind, so the load ends up carrying only the path tag.
    ///
    /// # Errors
    /// Surfaces [`CodegenError`] when LLVM refuses the metadata attach.
    pub(in crate::hir_codegen) fn attach_field_load(
        &mut self,
        context: &'ctx Context,
        value: BasicValueEnum<'ctx>,
        plan: &FieldTbaaPlan,
    ) -> Result<(), CodegenError> {
        let Some(inst) = super::super::underlying_load(value) else {
            return Ok(());
        };
        let tag = self.field_tag_for(context, plan);
        set_metadata(inst, kind_id(context, llvm_md::KIND_TBAA), tag)?;
        Ok(())
    }

    /// Replace the flat `!tbaa` on a field store with its path-aware tag.
    /// Tagging the store (not only the load) is what lets LLVM reorder a
    /// read of one field past a write to a different field of the same
    /// struct.
    ///
    /// # Errors
    /// Surfaces [`CodegenError`] when LLVM refuses the metadata attach.
    pub(in crate::hir_codegen) fn attach_field_store(
        &mut self,
        context: &'ctx Context,
        store_inst: InstructionValue<'ctx>,
        plan: &FieldTbaaPlan,
    ) -> Result<(), CodegenError> {
        let tag = self.field_tag_for(context, plan);
        set_metadata(store_inst, kind_id(context, llvm_md::KIND_TBAA), tag)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_hir::HirType;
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
        tree.attach_load(&context, loaded, &HirType::I32)
            .expect("attach load tbaa");
        let store = builder.build_store(dst, loaded).expect("store");
        tree.attach_store(&context, store, &HirType::I32)
            .expect("attach store tbaa");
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

    /// Build a two-field struct node and its field access tags directly.
    /// Two distinct fields (different offsets of the same struct) get
    /// distinct tags; the same field reuses one memoised tag; two
    /// different type ids get distinct struct nodes; and — the
    /// containment invariant — each field tag names the struct node as
    /// its base operand, so LLVM sees the struct as the parent of every
    /// field under it.
    #[test]
    fn struct_path_tags_are_distinct_memoised_and_contained() {
        let context = Context::create();
        let mut tree = TbaaTree::new(&context);
        // struct A { i32 @0; ptr @8 }
        let fields = [
            FieldDesc {
                leaf: TbaaLeafKey::I32,
                offset: 0,
            },
            FieldDesc {
                leaf: TbaaLeafKey::Ptr,
                offset: 8,
            },
        ];
        let node_a = tree.struct_node(&context, 7, &fields);
        let node_a_again = tree.struct_node(&context, 7, &fields);
        assert_eq!(node_a, node_a_again, "struct node is memoised per type id");

        let x0 = tree.field_tag(&context, 7, node_a, TbaaLeafKey::I32, 0);
        let x0_again = tree.field_tag(&context, 7, node_a, TbaaLeafKey::I32, 0);
        let y8 = tree.field_tag(&context, 7, node_a, TbaaLeafKey::Ptr, 8);
        assert_eq!(x0, x0_again, "same field reuses one memoised tag");
        assert_ne!(x0, y8, "distinct fields of one struct get distinct tags");

        // A different type id must not collapse onto A's node.
        let node_b = tree.struct_node(&context, 9, &fields);
        assert_ne!(
            node_a, node_b,
            "distinct type ids get distinct struct nodes"
        );

        // Containment: the field tag's base operand IS the struct node.
        let ops = x0
            .into_raw()
            .get_node_values()
            .expect("field tag is a node");
        match ops.first().expect("tag has a base operand") {
            BasicMetadataValueEnum::MetadataValue(base) => {
                assert_eq!(
                    *base,
                    node_a.into_raw(),
                    "field access base type must be the struct node"
                );
            }
            other => panic!("field tag base operand must be a metadata node, got {other:?}"),
        }
    }

    /// Two distinct field access tags of the same struct attached to two
    /// real loads keep the module valid — the end-to-end in-module check
    /// that a path-aware `!tbaa` verifies.
    #[test]
    fn field_tags_on_two_loads_keep_module_valid() {
        let context = Context::create();
        let module = context.create_module("tbaa_field_test");
        let builder = context.create_builder();
        let mut tree = TbaaTree::new(&context);

        let fields = vec![
            FieldDesc {
                leaf: TbaaLeafKey::I32,
                offset: 0,
            },
            FieldDesc {
                leaf: TbaaLeafKey::I32,
                offset: 4,
            },
        ];
        let plan_x = FieldTbaaPlan {
            type_id: 3,
            fields: fields.clone(),
            access: TbaaLeafKey::I32,
            offset: 0,
        };
        let plan_y = FieldTbaaPlan {
            type_id: 3,
            fields,
            access: TbaaLeafKey::I32,
            offset: 4,
        };

        let i32_ty = context.i32_type();
        let ptr_ty = context.ptr_type(AddressSpace::default());
        let struct_ty = context.struct_type(&[i32_ty.into(), i32_ty.into()], false);
        let fn_ty = i32_ty.fn_type(&[ptr_ty.into()], false);
        let f = module.add_function("read_two_fields", fn_ty, None);
        let entry = context.append_basic_block(f, "entry");
        builder.position_at_end(entry);
        let base = f.get_nth_param(0).expect("p0").into_pointer_value();

        let gx = builder
            .build_struct_gep(struct_ty, base, 0, "gx")
            .expect("gep x");
        let vx = builder.build_load(i32_ty, gx, "x").expect("load x");
        tree.attach_field_load(&context, vx, &plan_x)
            .expect("attach field load x");

        let gy = builder
            .build_struct_gep(struct_ty, base, 1, "gy")
            .expect("gep y");
        let vy = builder.build_load(i32_ty, gy, "y").expect("load y");
        tree.attach_field_load(&context, vy, &plan_y)
            .expect("attach field load y");

        let sum = builder
            .build_int_add(vx.into_int_value(), vy.into_int_value(), "sum")
            .expect("add");
        builder.build_return(Some(&sum)).expect("ret");

        let ir = module.print_to_string().to_string();
        assert!(
            ir.contains("!tbaa"),
            "both field loads must carry !tbaa; got:\n{ir}"
        );
        module
            .verify()
            .expect("module with path-aware !tbaa must verify");
    }
}
