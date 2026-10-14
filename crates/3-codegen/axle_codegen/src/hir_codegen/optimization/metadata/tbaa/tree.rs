//! The per-module TBAA metadata node cache and the load/store attachers.
//!
//! Owns node **identity**: LLVM's TBAA semantics compare metadata by
//! pointer, not structure, so every leaf / access tag / struct node /
//! field tag is memoised here and reused. The classification lives in
//! [`super::class`]; the layout glue that builds a [`FieldTbaaPlan`] in
//! [`super::plan`].

use std::collections::HashMap;

use axle_common::abi::llvm_md;
use axle_common::IntKind;
use axle_hir::{AccessBytes, AliasClass, HirLValue, HirType, ProvenAlign};

use axle_codegen_kernel::annotate::{MdBuilder, MdNode, MdOperand};
use axle_codegen_kernel::ir::{Instruction, Value};

use super::class::{leaf_label, FieldDesc};
use crate::error::CodegenError;
use crate::labels;

/// The layout facts needed to stamp a path-aware `!tbaa` on one field
/// access. Built by [`super::plan::field_tbaa_plan`] (which reads
/// codegen's authoritative layout) and consumed by
/// [`TbaaTree::attach_field_load`] / [`TbaaTree::attach_field_store`].
/// Carries the whole physical field list so the struct node can be built
/// (and memoised) on first use.
pub(in crate::hir_codegen) struct FieldTbaaPlan {
    /// The type's declared name — the node's identity, and the only
    /// spelling of it that survives a cross-module merge. See
    /// [`crate::labels::ll_tbaa_struct_node`].
    type_name: String,
    fields: Vec<FieldDesc>,
    access: AliasClass,
    offset: u64,
}

impl FieldTbaaPlan {
    /// Assemble a plan from a struct's physical field descriptors plus
    /// the accessed field's leaf and byte offset (both read off the same
    /// descriptor list, so they cannot disagree with the struct node).
    pub(super) fn new(
        type_name: String,
        fields: Vec<FieldDesc>,
        access: AliasClass,
        offset: u64,
    ) -> Self {
        Self {
            type_name,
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
    /// The context every node is built in, carried rather than passed: the
    /// tree lives as long as it does, and a second one would mint nodes LLVM
    /// never compares equal to these.
    md: MdBuilder<'ctx>,
    root: MdNode<'ctx>,
    leaves: HashMap<AliasClass, MdNode<'ctx>>,
    tags: HashMap<AliasClass, MdNode<'ctx>>,
    /// Struct-path type descriptor per type name, with the field list it
    /// was built from — see [`StructNode`].
    struct_nodes: HashMap<String, StructNode<'ctx>>,
    /// Field access tag per type name, then per field byte offset — the
    /// stable key a repeated access to the same field reuses (identity
    /// memo). Nested rather than keyed on a `(String, u64)` pair so a
    /// lookup borrows the name instead of cloning it: this runs once per
    /// field access in the module, and a memo hit must cost nothing.
    field_tags: HashMap<String, HashMap<u64, MdNode<'ctx>>>,
}

/// A memoised struct node and the layout it asserts.
///
/// The layout is kept so a second type arriving under the same name can be
/// *detected*. Two declared types sharing a name are two types, and letting
/// the second reuse the first's node would tell LLVM their fields are the
/// same type — the disjointness would be asserted, not merely lost.
struct StructNode<'ctx> {
    node: MdNode<'ctx>,
    fields: Vec<FieldDesc>,
}

impl<'ctx> TbaaTree<'ctx> {
    pub(in crate::hir_codegen) fn new(md: MdBuilder<'ctx>) -> Self {
        let root = md.node(&[md.string(llvm_md::TBAA_ROOT)]);
        Self {
            md,
            root,
            leaves: HashMap::new(),
            tags: HashMap::new(),
            struct_nodes: HashMap::new(),
            field_tags: HashMap::new(),
        }
    }

    fn leaf(&mut self, key: AliasClass) -> MdNode<'ctx> {
        if let Some(v) = self.leaves.get(&key) {
            return *v;
        }
        let name = self.md.string(leaf_label(key));
        let leaf = self.md.node(&[name, self.root.as_operand()]);
        self.leaves.insert(key, leaf);
        leaf
    }

    fn tag(&mut self, key: AliasClass) -> MdNode<'ctx> {
        if let Some(v) = self.tags.get(&key) {
            return *v;
        }
        let leaf = self.leaf(key);
        let tag = self.md.node(&[
            leaf.as_operand(),
            leaf.as_operand(),
            self.md.int_operand(IntKind::I64, 0),
        ]);
        self.tags.insert(key, tag);
        tag
    }

    /// Struct-path type descriptor for `type_name`:
    /// `!{ !"axle_struct.<name>", leaf0, i64 off0, leaf1, i64 off1, … }`,
    /// one metadata operand pair per physical field. Memoised so every
    /// field of the same type shares one base node (identity is what
    /// LLVM's struct-path AA
    /// walks for containment).
    /// `None` when the name is already taken by a type with a **different**
    /// layout: two declared types share a spelling, and the caller must
    /// fall back to the flat scheme rather than declare them identical.
    /// A flat tag may-aliases the path-aware one, so what is lost there is
    /// an optimisation and never a guarantee — which is the direction this
    /// has to fail in.
    fn struct_node(&mut self, type_name: &str, fields: &[FieldDesc]) -> Option<MdNode<'ctx>> {
        if let Some(v) = self.struct_nodes.get(type_name) {
            return (v.fields == fields).then_some(v.node);
        }
        let name = self.md.string(&labels::ll_tbaa_struct_node(type_name));
        let mut ops: Vec<MdOperand<'ctx>> = Vec::with_capacity(1 + fields.len() * 2);
        ops.push(name);
        for d in fields {
            let leaf = self.leaf(d.leaf);
            ops.push(leaf.as_operand());
            ops.push(self.md.int_operand(IntKind::I64, d.offset));
        }
        let node = self.md.node(&ops);
        self.struct_nodes.insert(
            type_name.to_string(),
            StructNode {
                node,
                fields: fields.to_vec(),
            },
        );
        Some(node)
    }

    /// Field access tag `!{ struct_node, field_leaf, i64 offset }`,
    /// memoised on `(type_name, offset)`. The base operand is the struct
    /// node (containment); the middle operand is the field's scalar leaf
    /// (so the access still may-alias a plain scalar access of the same
    /// type).
    fn field_tag(
        &mut self,
        type_name: &str,
        struct_node: MdNode<'ctx>,
        access: AliasClass,
        offset: u64,
    ) -> MdNode<'ctx> {
        if let Some(v) = self.field_tags.get(type_name).and_then(|m| m.get(&offset)) {
            return *v;
        }
        let leaf = self.leaf(access);
        let tag = self.md.node(&[
            struct_node.as_operand(),
            leaf.as_operand(),
            self.md.int_operand(IntKind::I64, offset),
        ]);
        self.field_tags
            .entry(type_name.to_string())
            .or_default()
            .insert(offset, tag);
        tag
    }

    /// `None` when the plan's type name is ambiguous (see
    /// [`Self::struct_node`]) — the caller keeps the flat tag it already
    /// stamped.
    fn field_tag_for(&mut self, plan: &FieldTbaaPlan) -> Option<MdNode<'ctx>> {
        let node = self.struct_node(&plan.type_name, &plan.fields)?;
        Some(self.field_tag(&plan.type_name, node, plan.access, plan.offset))
    }

    /// Stamp `!tbaa` on the load instruction backing `value`. No-op
    /// when `value` is not a Load result or when the HIR type maps
    /// to `Unknown`. Mirrors the safety pattern of `range_md`.
    pub(in crate::hir_codegen) fn attach_load(
        &mut self,
        value: Value<'ctx>,
        ty: &HirType,
    ) -> Result<(), CodegenError> {
        let key = ty.alias_class();
        if matches!(key, AliasClass::Unknown) {
            return Ok(());
        }
        let Some(inst) = value.defining_load() else {
            return Ok(());
        };
        let tag = self.tag(key);
        self.md.stamp_bytes_type(inst, llvm_md::KIND_TBAA, tag)?;
        Ok(())
    }

    /// Stamp `!tbaa` on a freshly-built store instruction. The caller passes
    /// the store's `Instruction` directly, because that is what the kernel's
    /// `store` answers with — no round trip through a `Value` that names it.
    pub(in crate::hir_codegen) fn attach_store(
        &mut self,
        store_inst: Instruction<'ctx>,
        ty: &HirType,
    ) -> Result<(), CodegenError> {
        let key = ty.alias_class();
        if matches!(key, AliasClass::Unknown) {
            return Ok(());
        }
        let tag = self.tag(key);
        self.md
            .stamp_bytes_type(store_inst, llvm_md::KIND_TBAA, tag)?;
        Ok(())
    }

    /// Stamp the tag of `byte`, the buffer's one-byte element type, on a word
    /// access into that buffer — the load, before any byte swap, or the store.
    /// Every other access to those bytes carries the same tag, so the word
    /// aliases them and nothing of another type. A `byte` wider than one byte
    /// is refused by the kernel door; one with no alias class is left
    /// untagged.
    pub(in crate::hir_codegen) fn attach_byte_buffer_word(
        &mut self,
        access: Instruction<'ctx>,
        byte: &HirType,
    ) -> Result<(), CodegenError> {
        let key = byte.alias_class();
        // Untagged may alias anything, which is the safe reading of an element
        // with no integer width to vouch for.
        let (Some(kind), false) = (byte.int_kind(), matches!(key, AliasClass::Unknown)) else {
            return Ok(());
        };
        let element_bytes = kind.bits() / 8;
        let tag = self.tag(key);
        self.md
            .stamp_byte_type_on_word(access, llvm_md::KIND_TBAA, tag, element_bytes)?;
        Ok(())
    }

    /// Stamp the tag of `lane`, the buffer's element type, on a vector load or
    /// store of several of its elements — the tag every scalar access to one
    /// of them carries, so the vector aliases them and nothing of another
    /// type. A byte lane goes through the word door: the access is `align 1`
    /// and wider than a byte, the shape the plain door refuses as a
    /// reinterpretation, while its bytes still hold the lane type. A lane with
    /// no alias class is left untagged.
    pub(in crate::hir_codegen) fn attach_lane_access(
        &mut self,
        access: Instruction<'ctx>,
        lane: &HirType,
    ) -> Result<(), CodegenError> {
        if lane.int_kind().is_some_and(|k| k.bits() == 8) {
            return self.attach_byte_buffer_word(access, lane);
        }
        let key = lane.alias_class();
        if matches!(key, AliasClass::Unknown) {
            return Ok(());
        }
        let tag = self.tag(key);
        self.md.stamp_bytes_type(access, llvm_md::KIND_TBAA, tag)?;
        Ok(())
    }

    /// Replace the flat `!tbaa` on a field load with its path-aware tag
    /// (`attach_load` ran first through `typed_load`). No-op when
    /// `value` is not a Load result. `set_metadata` replaces the node of
    /// the same kind, so the load ends up carrying only the path tag.
    pub(in crate::hir_codegen) fn attach_field_load(
        &mut self,
        value: Value<'ctx>,
        plan: &FieldTbaaPlan,
    ) -> Result<(), CodegenError> {
        let Some(inst) = value.defining_load() else {
            return Ok(());
        };
        let Some(tag) = self.field_tag_for(plan) else {
            return Ok(());
        };
        self.md.stamp_bytes_type(inst, llvm_md::KIND_TBAA, tag)?;
        Ok(())
    }

    /// Replace the flat `!tbaa` on a field store with its path-aware tag.
    /// Tagging the store (not only the load) is what lets LLVM reorder a
    /// read of one field past a write to a different field of the same
    /// struct.
    pub(in crate::hir_codegen) fn attach_field_store(
        &mut self,
        store_inst: Instruction<'ctx>,
        plan: &FieldTbaaPlan,
    ) -> Result<(), CodegenError> {
        let Some(tag) = self.field_tag_for(plan) else {
            return Ok(());
        };
        self.md
            .stamp_bytes_type(store_inst, llvm_md::KIND_TBAA, tag)?;
        Ok(())
    }
}

/// Whether an access may state, through `!tbaa`, which Axle type its bytes
/// hold.
///
/// The tree above is flat, so two leaves are always disjoint: a tagged store
/// and a differently-tagged load of the same bytes are told neither can see
/// the other. That holds for a named slot and fails for an access through a
/// `ptr<T>`, which is how a program reinterprets memory. A `u32` written
/// through a `ptr<u32>` into an `i8[]` and read back byte by byte had GVN
/// forward the buffer's earlier contents over the write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::hir_codegen) enum AliasTag {
    /// The address holds the Axle type the access names.
    FromType,
    /// The bytes may be read under another type, and the address is proven a
    /// multiple of the carried alignment: the access states that alignment and
    /// nothing else.
    Aligned(ProvenAlign),
    /// The bytes may be read under another type; state nothing.
    None,
}

impl AliasTag {
    /// The tag an access may carry, read off the verdict sema stamped on it.
    pub(in crate::hir_codegen) fn of(bytes: AccessBytes) -> AliasTag {
        match bytes {
            AccessBytes::Declared => AliasTag::FromType,
            AccessBytes::Reinterpreted => AliasTag::None,
            // The proven alignment is a fact about the *address*, not about the
            // bytes: a raw access may still read them under another type, which
            // is exactly what makes the tag false, and alignment says nothing
            // about aliasing — two accesses of different types can both be
            // aligned and still overlap. So this states no alias class either;
            // the alignment decides the load/store door, never the tag.
            AccessBytes::ReinterpretedAligned(a) => AliasTag::Aligned(a),
        }
    }

    /// The tag a write through `target` may carry.
    ///
    /// The verdict comes from [`HirLValue::access_bytes`]: a projection reads
    /// the stamp sema left on it, a deref target states nothing and a named
    /// slot holds its declared type — the last two being answers the variant
    /// fixes, which is why the analysis stamps neither.
    pub(in crate::hir_codegen) fn of_place(target: &HirLValue) -> AliasTag {
        AliasTag::of(target.access_bytes())
    }

    /// Whether this access may state anything at all about the bytes it
    /// touches: which type they hold, what range is in them, that the pointer
    /// read out of them is non-null and dereferenceable.
    ///
    /// One question for all of them, because they rest on one premise — that
    /// the address holds what its declared type says. `load_with` answers it
    /// for the stamps it makes itself; the sites that annotate the load
    /// *afterwards* ask it here, so an access cannot lose one claim and keep
    /// another.
    pub(in crate::hir_codegen) fn states_the_bytes(self) -> bool {
        matches!(self, AliasTag::FromType)
    }
}

#[cfg(test)]
mod tests {
    /// `struct_node` for a name the test knows is unambiguous.
    fn struct_node_of<'ctx>(
        tree: &mut TbaaTree<'ctx>,
        name: &str,
        fields: &[FieldDesc],
    ) -> MdNode<'ctx> {
        tree.struct_node(name, fields)
            .expect("a name used by one layout is never ambiguous")
    }

    /// Two declared types under one name must NOT share a node: reusing
    /// the first's would tell LLVM their fields are the same type, which
    /// is an asserted disjointness and not merely a lost one. The second
    /// falls back to the flat scheme instead.
    #[test]
    fn test_a_second_layout_under_one_name_is_refused() {
        let context = Context::new();
        let mut tree = TbaaTree::new(MdBuilder::new(&context));
        let one = vec![FieldDesc {
            leaf: AliasClass::I64,
            offset: 0,
        }];
        let other = vec![FieldDesc {
            leaf: AliasClass::Ptr,
            offset: 0,
        }];
        assert!(tree.struct_node("Clash", &one).is_some());
        assert!(
            tree.struct_node("Clash", &other).is_none(),
            "a different layout under a taken name must fall back to flat"
        );
        // …and the first type keeps its node, since nothing it asserted
        // was wrong.
        assert!(tree.struct_node("Clash", &one).is_some());
    }

    use axle_common::IntBits;
    use axle_hir::HirType;

    use axle_codegen_kernel::calls::FnParams;
    use axle_codegen_kernel::ir::Context;
    use axle_codegen_kernel::types::Packing;

    use super::*;

    /// A load + store both carrying `!tbaa` for the same primitive
    /// must keep the module valid. The two distinct-primitive tags
    /// also stay pointer-equal per class (LLVM TBAA relies on node
    /// identity), exercised indirectly by reusing the same tree.
    #[test]
    fn tbaa_on_load_and_store_keeps_module_valid() {
        let context = Context::new();
        let module = context.open_module("tbaa_test");
        let builder = context.open_builder();
        let mut tree = TbaaTree::new(MdBuilder::new(&context));

        let i32_ty = context.types().int(IntBits::B32);
        let ptr_ty = context.types().pointer();
        let fn_ty = FnParams::new()
            .and(ptr_ty)
            .and(ptr_ty)
            .fn_type_void(context.types());
        let f = module.declare_function("copy_i32", fn_ty, None);
        let entry = builder.ir().append_in(f, "entry");
        builder.ir().position(entry);

        let src = f.param(0).and_then(Value::as_pointer).expect("p0");
        let dst = f.param(1).and_then(Value::as_pointer).expect("p1");
        let loaded = builder.ir().load(i32_ty, src, "v").expect("load");
        tree.attach_load(loaded.into(), &HirType::I32)
            .expect("attach load tbaa");
        let store = builder.ir().store(dst, loaded).expect("store");
        tree.attach_store(store, &HirType::I32)
            .expect("attach store tbaa");
        builder.ir().ret(None).expect("ret");

        let ir = module.ir_text();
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
        let context = Context::new();
        let mut tree = TbaaTree::new(MdBuilder::new(&context));
        let a = tree.tag(AliasClass::I32);
        let b = tree.tag(AliasClass::I32);
        let c = tree.tag(AliasClass::F64);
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
        let context = Context::new();
        let mut tree = TbaaTree::new(MdBuilder::new(&context));
        // struct A { i32 @0; ptr @8 }
        let fields = [
            FieldDesc {
                leaf: AliasClass::I32,
                offset: 0,
            },
            FieldDesc {
                leaf: AliasClass::Ptr,
                offset: 8,
            },
        ];
        let node_a = struct_node_of(&mut tree, "Probe7", &fields);
        let node_a_again = struct_node_of(&mut tree, "Probe7", &fields);
        assert_eq!(node_a, node_a_again, "struct node is memoised per type id");

        let x0 = tree.field_tag("Probe7", node_a, AliasClass::I32, 0);
        let x0_again = tree.field_tag("Probe7", node_a, AliasClass::I32, 0);
        let y8 = tree.field_tag("Probe7", node_a, AliasClass::Ptr, 8);
        assert_eq!(x0, x0_again, "same field reuses one memoised tag");
        assert_ne!(x0, y8, "distinct fields of one struct get distinct tags");

        // A different type id must not collapse onto A's node.
        let node_b = struct_node_of(&mut tree, "Probe9", &fields);
        assert_ne!(
            node_a, node_b,
            "distinct type ids get distinct struct nodes"
        );

        // Containment: the field tag's base operand IS the struct node.
        assert_eq!(
            x0.base_node(),
            Some(node_a),
            "field access base type must be the struct node"
        );
    }

    /// Two distinct field access tags of the same struct attached to two
    /// real loads keep the module valid — the end-to-end in-module check
    /// that a path-aware `!tbaa` verifies.
    #[test]
    fn field_tags_on_two_loads_keep_module_valid() {
        let context = Context::new();
        let module = context.open_module("tbaa_field_test");
        let builder = context.open_builder();
        let mut tree = TbaaTree::new(MdBuilder::new(&context));

        let fields = vec![
            FieldDesc {
                leaf: AliasClass::I32,
                offset: 0,
            },
            FieldDesc {
                leaf: AliasClass::I32,
                offset: 4,
            },
        ];
        let plan_x = FieldTbaaPlan {
            type_name: "Probe".to_string(),
            fields: fields.clone(),
            access: AliasClass::I32,
            offset: 0,
        };
        let plan_y = FieldTbaaPlan {
            type_name: "Probe".to_string(),
            fields,
            access: AliasClass::I32,
            offset: 4,
        };

        let i32_ty = context.types().int(IntBits::B32);
        let ptr_ty = context.types().pointer();
        let struct_ty = context
            .types()
            .struct_of(&[i32_ty.into(), i32_ty.into()], Packing::Padded);
        let fn_ty = FnParams::new().and(ptr_ty).fn_type(i32_ty);
        let f = module.declare_function("read_two_fields", fn_ty, None);
        let entry = builder.ir().append_in(f, "entry");
        builder.ir().position(entry);
        let base = f.param(0).and_then(Value::as_pointer).expect("p0");

        let gx = builder
            .ir()
            .struct_gep(struct_ty, base, 0, "gx")
            .expect("gep x");
        let vx = builder.ir().load_int_at(gx, "x").expect("load x");
        tree.attach_field_load(vx.into(), &plan_x)
            .expect("attach field load x");

        let gy = builder
            .ir()
            .struct_gep(struct_ty, base, 1, "gy")
            .expect("gep y");
        let vy = builder.ir().load_int_at(gy, "y").expect("load y");
        tree.attach_field_load(vy.into(), &plan_y)
            .expect("attach field load y");

        let sum = builder.ir().int_add(vx, vy, "sum").expect("add");
        builder.ir().ret(Some(sum.into())).expect("ret");

        let ir = module.ir_text();
        assert!(
            ir.contains("!tbaa"),
            "both field loads must carry !tbaa; got:\n{ir}"
        );
        module
            .verify()
            .expect("module with path-aware !tbaa must verify");
    }

    /// One declared type labels the same way in every compilation.
    ///
    /// This is the shape that broke: the label was `axle_struct.{TypeId}`,
    /// ids are minted per compilation, and the stdlib merges one module's
    /// blob into another's. `axle_struct.7` then named one class here and
    /// a different class there, LLVM unified the two nodes by name, and
    /// every optimisation above `-O1` was told that two unrelated field
    /// accesses had the same type. A name does not move between
    /// compilations, which is what makes it the identity to key on.
    #[test]
    fn test_one_type_name_always_produces_one_label() {
        assert_eq!(
            labels::ll_tbaa_struct_node("HttpBody"),
            labels::ll_tbaa_struct_node("HttpBody"),
        );
    }

    /// …and two different types never collide, whatever order they were
    /// registered in.
    #[test]
    fn test_two_type_names_get_two_labels() {
        assert_ne!(
            labels::ll_tbaa_struct_node("HttpBody"),
            labels::ll_tbaa_struct_node("HttpHead"),
        );
    }

    /// The label carries the name itself, so a reader of the emitted IR
    /// can tell which type a node describes — and so two compilations of
    /// the same declaration cannot disagree.
    #[test]
    fn test_the_label_names_the_type() {
        let label = labels::ll_tbaa_struct_node("HttpBody");
        assert!(label.ends_with("HttpBody"), "{label}");
        // The literal, deliberately: this pins the wire spelling that a
        // reader of the emitted IR sees, so a rename of the constant
        // cannot silently change it.
        assert!(label.starts_with("axle_struct."), "{label}");
    }

    /// The node memo is keyed by name: asking twice hands back the *same*
    /// metadata node, since LLVM compares TBAA metadata by pointer and a
    /// second structurally-identical node would alias nothing.
    #[test]
    fn test_a_repeated_type_name_reuses_one_node() {
        let context = Context::new();
        let mut tree = TbaaTree::new(MdBuilder::new(&context));
        let fields = vec![FieldDesc {
            leaf: AliasClass::I64,
            offset: 0,
        }];
        let first = struct_node_of(&mut tree, "Same", &fields);
        let second = struct_node_of(&mut tree, "Same", &fields);
        assert_eq!(first, second);
    }

    /// Two names produce two nodes — the property the whole scheme rests
    /// on, since struct-path TBAA disjoins types by node identity.
    #[test]
    fn test_two_type_names_produce_two_nodes() {
        let context = Context::new();
        let mut tree = TbaaTree::new(MdBuilder::new(&context));
        let fields = vec![FieldDesc {
            leaf: AliasClass::I64,
            offset: 0,
        }];
        let a = struct_node_of(&mut tree, "Left", &fields);
        let b = struct_node_of(&mut tree, "Right", &fields);
        assert_ne!(a, b);
    }

    /// A field tag is memoised per `(type name, offset)`: the same field
    /// of the same type is one tag, and two offsets are two tags even
    /// when the leaf class is identical.
    #[test]
    fn test_field_tags_key_on_the_name_and_the_offset() {
        let context = Context::new();
        let mut tree = TbaaTree::new(MdBuilder::new(&context));
        let fields = vec![
            FieldDesc {
                leaf: AliasClass::I64,
                offset: 0,
            },
            FieldDesc {
                leaf: AliasClass::I64,
                offset: 8,
            },
        ];
        let rec = struct_node_of(&mut tree, "Rec", &fields);
        let a0 = tree.field_tag("Rec", rec, AliasClass::I64, 0);
        let a0_again = tree.field_tag("Rec", rec, AliasClass::I64, 0);
        let a8 = tree.field_tag("Rec", rec, AliasClass::I64, 8);
        let other = struct_node_of(&mut tree, "Other", &fields);
        let b0 = tree.field_tag("Other", other, AliasClass::I64, 0);
        assert_eq!(a0, a0_again, "one field of one type is one tag");
        assert_ne!(a0, a8, "two offsets are two tags");
        assert_ne!(a0, b0, "two types are two tags at the same offset");
    }
}
