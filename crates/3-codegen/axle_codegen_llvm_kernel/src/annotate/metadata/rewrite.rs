//! In-place rewrite of the string operands a module's named metadata lists.
//!
//! LLVM offers no way to erase a named metadata or to drop an operand from it,
//! and inkwell exposes neither: a blob built by another toolchain (rustc's
//! `llvm.ident`) folds its entries into a module and they stay. What the C API
//! does offer is replacing one operand of a node, so the entries are kept and
//! their text is changed.
//!
//! This is the second place the crate rewrites a node's operand in place, and
//! it carries `unsafe` for the reason [`distinct`](super::distinct) does.
//!
//! Entry: a module, the name of one of its named metadata, the replacement
//! text. Exit: every string operand of every node that list holds equals the
//! text; a module without that named metadata is untouched.

// The crate is `deny(unsafe_code)`; this module is one of its audited
// exemptions (the crate README lists them and says why `deny` rather than
// `forbid`). No module outside that list may repeat the `allow`.
#![allow(unsafe_code)]

use inkwell::values::{AsValueRef, BasicMetadataValueEnum, MetadataValue};

use super::labels::LL_IDENT_METADATA;
use crate::module::ir_module::Module;

impl Module<'_> {
    /// Name `producer` as the producer of this module, in place of the toolchain
    /// that built a blob folded into it.
    ///
    /// A blob built by another toolchain stamps its own `llvm.ident`, and folding
    /// it in carries the entry along even when every function it came with is
    /// later dropped. The entries are kept and their text rewritten
    /// ([`Self::overwrite_named_metadata_strings`]); a module without the entry is
    /// left as it is.
    pub fn rename_producer(&self, producer: &str) {
        self.overwrite_named_metadata_strings(LL_IDENT_METADATA, producer);
    }

    /// Replace every string operand of the nodes the named metadata `name`
    /// lists with `text`.
    ///
    /// A replaced node is uniqued again by LLVM and, when an identical one
    /// exists, folded into it and freed — so the operand list is read afresh
    /// after each rewrite rather than walked from a snapshot. Each rewrite fixes
    /// one operand and never creates a stale one, so the number of rewrites is
    /// bounded by the operands the list holds, not by the nodes: a node with two
    /// string operands needs two.
    pub fn overwrite_named_metadata_strings(&self, name: &str, text: &str) {
        let module = self.llvm();
        let replacement = module.get_context().metadata_string(text);
        let bound: usize = module
            .get_global_metadata(name)
            .into_iter()
            .map(|node| node.get_node_values().map_or(0, |operands| operands.len()))
            .sum();
        for _ in 0..bound {
            let stale = module
                .get_global_metadata(name)
                .into_iter()
                .find_map(|node| stale_operand(node, &replacement));
            let Some((node, index)) = stale else {
                return;
            };
            // SAFETY: `node` was read from the module's named metadata an
            // instant ago, with nothing run between that read and this write,
            // so it is live; `stale_operand` found it to be a node with an
            // operand at `index`, the precondition of
            // `LLVMReplaceMDNodeOperandWith`. `replacement` is an MDString of the
            // same context, which `LLVMValueAsMetadata` turns into the operand
            // form the call takes.
            unsafe {
                use inkwell::llvm_sys::core::{LLVMReplaceMDNodeOperandWith, LLVMValueAsMetadata};
                let operand = LLVMValueAsMetadata(replacement.as_value_ref());
                LLVMReplaceMDNodeOperandWith(node.as_value_ref(), index, operand);
            }
        }
    }
}

/// The first string operand of `node` whose text is not `replacement`'s, with
/// its position.
///
/// `None` for a string operand already equal, for a node with no string
/// operand, and for a metadata value that is not a node at all.
fn stale_operand<'ctx>(
    node: MetadataValue<'ctx>,
    replacement: &MetadataValue<'ctx>,
) -> Option<(MetadataValue<'ctx>, u32)> {
    let operands = node.get_node_values()?;
    let wanted = replacement.get_string_value();
    let index = operands.iter().position(|operand| {
        matches!(
            operand,
            BasicMetadataValueEnum::MetadataValue(text)
                if text.is_string() && text.get_string_value() != wanted
        )
    })?;
    Some((node, u32::try_from(index).ok()?))
}

#[cfg(test)]
mod tests {
    use crate::ir::Context;

    const FOREIGN_IDENT: &str = r#"!llvm.module.flags = !{!0}
!llvm.ident = !{!1, !1, !2}
!0 = !{i32 1, !"wchar_size", i32 4}
!1 = !{!"rustc version 1.94.1 (e408947bf 2026-03-25)"}
!2 = !{!"rustc version 1.95.0 (aaaaaaaaa 2026-04-01)"}
"#;

    /// Every producer string is rewritten, whatever node holds it, and the
    /// module flags beside it are left exactly as they were.
    #[test]
    fn test_overwrite_named_metadata_strings_rewrites_every_entry_and_spares_the_rest() {
        let ctx = Context::new();
        let module = ctx
            .parse_ir(FOREIGN_IDENT.as_bytes(), "ident_probe")
            .expect("the fixture must parse");
        assert!(module.ir_text().contains("rustc version"));

        module.rename_producer("Axle");

        let ir = module.ir_text();
        assert!(!ir.contains("rustc"), "a foreign producer survived:\n{ir}");
        assert!(ir.contains("!\"Axle\""), "the producer is not named:\n{ir}");
        assert!(
            ir.contains("wchar_size"),
            "a sibling named metadata was touched:\n{ir}"
        );
        module
            .verify()
            .expect("the module must verify after the rewrite");
    }

    /// One node holding several string operands has every one of them
    /// rewritten, which a bound counting nodes rather than operands cannot do.
    #[test]
    fn test_overwrite_named_metadata_strings_rewrites_every_operand_of_one_node() {
        let ctx = Context::new();
        let module = ctx
            .parse_ir(
                "!axle.probe = !{!0}\n!0 = !{!\"first\", !\"second\", !\"third\"}\n".as_bytes(),
                "operands_probe",
            )
            .expect("the fixture must parse");

        module.overwrite_named_metadata_strings("axle.probe", "Axle");

        let ir = module.ir_text();
        assert!(
            ir.contains(r#"!{!"Axle", !"Axle", !"Axle"}"#),
            "every operand of the node is rewritten:\n{ir}"
        );
        assert!(
            !ir.contains("first") && !ir.contains("second") && !ir.contains("third"),
            "a stale operand survived:\n{ir}"
        );
    }

    /// Nodes shared across the list, a node mixing a string with a non-string
    /// operand, and a node of several strings all reach the same end state, and
    /// the non-string operand is left alone.
    #[test]
    fn test_overwrite_named_metadata_strings_handles_shared_and_mixed_nodes() {
        let ctx = Context::new();
        let module = ctx
            .parse_ir(
                concat!(
                    "!axle.probe = !{!0, !0, !1, !2, !0}\n",
                    "!0 = !{!\"x\", i32 7}\n",
                    "!1 = !{!\"y\"}\n",
                    "!2 = !{!\"z\", !\"w\", !\"v\"}\n",
                )
                .as_bytes(),
                "mixed_probe",
            )
            .expect("the fixture must parse");

        module.overwrite_named_metadata_strings("axle.probe", "Axle");

        let ir = module.ir_text();
        for stale in ["\"x\"", "\"y\"", "\"z\"", "\"w\"", "\"v\""] {
            assert!(!ir.contains(stale), "{stale} survived:\n{ir}");
        }
        assert!(
            ir.contains(r#"!{!"Axle", i32 7}"#),
            "the non-string operand must be kept:\n{ir}"
        );
        assert!(
            ir.contains(r#"!{!"Axle", !"Axle", !"Axle"}"#),
            "the three-string node is rewritten whole:\n{ir}"
        );
    }

    /// A module without the named metadata is not changed, and the rewrite is
    /// idempotent: a second call on a rewritten module changes nothing.
    #[test]
    fn test_overwrite_named_metadata_strings_is_a_no_op_when_absent_or_done() {
        let ctx = Context::new();
        let absent = ctx.open_module("no_ident");
        let before = absent.ir_text();
        absent.rename_producer("Axle");
        assert_eq!(absent.ir_text(), before);

        let module = ctx
            .parse_ir(FOREIGN_IDENT.as_bytes(), "ident_twice")
            .expect("the fixture must parse");
        module.rename_producer("Axle");
        let once = module.ir_text();
        module.rename_producer("Axle");
        assert_eq!(module.ir_text(), once);
    }
}
