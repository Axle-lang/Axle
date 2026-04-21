//! Parameter-kind ingestion for Pass 5.
//!
//! Walks every `Declaration::Function` and records the `OwnershipKind`
//! of each parameter in [`OwnershipMap`](crate::ir::OwnershipMap),
//! keyed on the parameter's "NodeId" — we use the parameter span's
//! start as a stable surrogate until parameters grow their own NodeId.

use crate::SemanticResult;
use axle_ast::{DeclarationKind, Program};
use axle_common::NodeId;

impl crate::Analyzer {
    /// Pass 5 entry point — lift parameter ownership metadata + run
    /// the current ownership checks (move analysis on `own<T>` params).
    pub(crate) fn run_ownership_pass(&mut self, program: &Program) -> SemanticResult<()> {
        for decl in &program.declarations {
            if let DeclarationKind::Function(func) = &decl.kind {
                collect_function_param_kinds(func, &mut self.ownership_map);
            }
        }
        self.check_owned_params(program)?;
        self.check_mut_params(program)?;
        // storage_strategy removed: hir_builder::escape owns this
        // decision now (audit V4 §18 Phase G.1 — HeapAlloc →
        // StackAlloc rewriting is HIR-level).
        Ok(())
    }
}

fn collect_function_param_kinds(
    func: &axle_ast::FunctionDecl,
    map: &mut crate::ir::OwnershipMap,
) {
    for (idx, param) in func.params.iter().enumerate() {
        // Parameters do not carry a NodeId in the current AST; synthesise one
        // from the parameter's span start plus its positional index so two
        // params of different functions never alias.
        let surrogate = NodeId::new(param.span.start.wrapping_add(idx as u32));
        map.set_param_kind(surrogate, param.ownership.clone());
    }
}
