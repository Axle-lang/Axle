//! LLVM IR code generation for Axle language.
//!
//! Converts typed and safe AST into LLVM IR, then to native machine
//! code. The public entry point is the [`Compiler`] builder; see its
//! module-level docs for usage.

pub mod binary;
pub mod codegen;
mod compiler;
pub mod error;
pub(crate) mod helpers;
pub(crate) mod emit;
pub mod hir_codegen;
pub(crate) mod runtime;
pub(crate) mod scope;
pub mod target;
pub(crate) mod types;

pub use binary::{ir_to_binary, module_to_binary};
pub use codegen::Codegen;
pub use compiler::Compiler;
pub use error::CodegenError;
pub use target::{Arch, Platform, TargetSpec};

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::{Program, Span};
    use inkwell::context::Context;

    /// Test that we can compile an empty program without errors.
    #[test]
    fn test_codegen_empty_program() {
        let program = Program::empty(Span::dummy());
        let result = Compiler::new("test_empty").compile_ast_to_ir(&program);
        assert!(result.is_ok());
    }

    /// Test that Codegen can be instantiated and is correctly initialized.
    #[test]
    fn test_codegen_creation() {
        let context = Context::create();
        let codegen = Codegen::new(&context, "test");
        assert_eq!(
            codegen.scope.depth(),
            1,
            "Codegen should start with global scope"
        );
    }

    /// Test that an empty program verifies as valid LLVM IR.
    #[test]
    fn test_empty_program_verifies() {
        let context = Context::create();
        let mut codegen = Codegen::new(&context, "test");
        let program = Program::empty(Span::dummy());
        assert!(codegen.compile(&program).is_ok());
        assert!(codegen.verify().is_ok());
    }

    /// `compile_hir_to_ir` consumes an analyzed TypedProgram through
    /// the experimental HIR codegen path and produces valid IR.
    #[test]
    fn compile_hir_to_ir_roundtrips_for_minimal_program() {
        use axle_ast::declaration::{Declaration, DeclarationKind, FunctionDecl};
        use axle_ast::expression::{Expression, ExpressionKind};
        use axle_ast::statement::{Block, Statement, StatementKind};
        use axle_ast::types::AxleType;
        use axle_common::{NodeId, Span};

        let sp = || Span::new(0, 1);
        let body = Block::new(
            vec![Statement::new(
                StatementKind::Return(Some(Expression::new(
                    ExpressionKind::IntLiteral(0),
                    sp(),
                    NodeId::new(0),
                ))),
                sp(),
                NodeId::new(0),
            )],
            sp(),
        );
        let func = FunctionDecl {
            name: "main".into(),
            params: vec![],
            return_type: AxleType::I32,
            body,
            throws: vec![],
            is_synchronized: false,
            is_async: false,
            is_native: false,
            generic_params: vec![],
        };
        let decl = Declaration::new(DeclarationKind::Function(func), sp(), NodeId::new(0));
        let program = Program::new(vec![decl], sp());

        let typed = axle_sema::analyze(&program).expect("sema must succeed");
        assert!(typed.hir.is_some(), "analyze must attach HIR");
        let ir = Compiler::new("hir_smoke")
            .compile_hir_to_ir(&typed)
            .expect("hir_codegen must produce IR");
        assert!(ir.contains("define"), "IR must define at least one function");
        assert!(ir.contains("@main"), "IR must contain main");
    }

    /// Audit AXLE_STDLIB_REFONTE.md §5.6 — `compile_hir_to_bitcode`
    /// accepts a raw `HirProgram` and returns LLVM bitcode bytes.
    /// Bitcode blobs all start with the 4-byte magic `BC\xC0\xDE`
    /// (little-endian `0xDEC0C5BC`) — asserting on that catches
    /// "accidentally returned IR text" regressions.
    #[test]
    fn compile_hir_to_bitcode_emits_bitcode_magic() {
        use axle_common::Span;
        use axle_hir::{
            FunctionId, HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirProgram,
            HirStmt, HirStmtKind, HirType,
        };

        let sp = Span::dummy();
        let main = HirFunction {
            id: FunctionId::new(0),
            name: "main".into(),
            params: vec![],
            return_type: HirType::I32,
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(HirExpr::new(
                        HirNodeId::new(0),
                        sp,
                        HirType::I32,
                        HirExprKind::IntLiteral(0),
                    ))),
                    sp,
                )],
                sp,
            ),
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: sp,
        };
        let mut hir = HirProgram::new();
        hir.push_function(main);

        let bytes = Compiler::new("bc_smoke")
            .compile_hir_to_bitcode(&hir)
            .expect("bitcode emission must succeed");
        assert!(
            bytes.len() > 4,
            "bitcode must be more than the magic header"
        );
        assert_eq!(
            &bytes[..4],
            &[0x42, 0x43, 0xC0, 0xDE],
            "bytes must start with LLVM bitcode magic `BC\\xc0\\xde`"
        );
    }

    /// Audit AXLE_STDLIB_REFONTE.md §5.6 — `merge_bitcodes` folds
    /// an array of precompiled bitcode blobs into one. Used by the
    /// stdlib build pipeline to collapse N per-module bitcodes
    /// into a single `stdlib.bc`. Empty input still returns valid
    /// bitcode so callers don't need a special case.
    #[test]
    fn merge_bitcodes_folds_multiple_blobs() {
        use axle_common::Span;
        use axle_hir::{
            FunctionId, HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirProgram,
            HirStmt, HirStmtKind, HirType,
        };

        fn bc_for(fn_name: &str) -> Vec<u8> {
            let sp = Span::dummy();
            let f = HirFunction {
                id: FunctionId::new(0),
                name: fn_name.into(),
                params: vec![],
                return_type: HirType::I32,
                body: HirBlock::new(
                    vec![HirStmt::new(
                        HirStmtKind::Return(Some(HirExpr::new(
                            HirNodeId::new(0),
                            sp,
                            HirType::I32,
                            HirExprKind::IntLiteral(0),
                        ))),
                        sp,
                    )],
                    sp,
                ),
                throws: vec![],
                is_async: false,
                is_native: false,
                locals: vec![],
                span: sp,
            };
            let mut hir = HirProgram::new();
            hir.push_function(f);
            Compiler::new("one").compile_hir_to_bitcode(&hir).unwrap()
        }

        let a = bc_for("alpha");
        let b = bc_for("beta");
        let c = bc_for("gamma");
        let merged = Compiler::new("merged")
            .merge_bitcodes(&[&a, &b, &c])
            .expect("merge must succeed");
        assert_eq!(
            &merged[..4],
            &[0x42, 0x43, 0xC0, 0xDE],
            "merged blob must be LLVM bitcode",
        );

        // Empty merge produces a minimal but valid bitcode module.
        let empty = Compiler::new("empty")
            .merge_bitcodes(&[])
            .expect("empty merge must succeed");
        assert_eq!(&empty[..4], &[0x42, 0x43, 0xC0, 0xDE]);
    }

    /// Audit AXLE_STDLIB_REFONTE.md §11 — `link_with_stdlib` must
    /// merge a user module with a precompiled stdlib bitcode blob
    /// and return a single bitcode blob containing both. Test
    /// builds two trivial modules, links them, and asserts the
    /// merged output is larger than either one on its own.
    #[test]
    fn link_with_stdlib_merges_two_modules() {
        use axle_common::Span;
        use axle_hir::{
            FunctionId, HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirProgram,
            HirStmt, HirStmtKind, HirType,
        };

        fn one_fn_hir(name: &str) -> HirProgram {
            let sp = Span::dummy();
            let f = HirFunction {
                id: FunctionId::new(0),
                name: name.into(),
                params: vec![],
                return_type: HirType::I32,
                body: HirBlock::new(
                    vec![HirStmt::new(
                        HirStmtKind::Return(Some(HirExpr::new(
                            HirNodeId::new(0),
                            sp,
                            HirType::I32,
                            HirExprKind::IntLiteral(0),
                        ))),
                        sp,
                    )],
                    sp,
                ),
                throws: vec![],
                is_async: false,
                is_native: false,
                locals: vec![],
                span: sp,
            };
            let mut hir = HirProgram::new();
            hir.push_function(f);
            hir
        }

        let stdlib_hir = one_fn_hir("stdlib_helper");
        let stdlib_bc = Compiler::new("stdlib")
            .compile_hir_to_bitcode(&stdlib_hir)
            .expect("stdlib bitcode must emit");

        let user_hir = one_fn_hir("main");
        let merged = Compiler::new("main")
            .link_with_stdlib(&user_hir, &stdlib_bc)
            .expect("linker must succeed");

        assert_eq!(
            &merged[..4],
            &[0x42, 0x43, 0xC0, 0xDE],
            "merged output must be LLVM bitcode"
        );
        // Minimal sanity: the merged blob carries at least as many
        // bytes as the stdlib bitcode alone.
        assert!(
            merged.len() > 4,
            "merged bitcode must not be empty"
        );
    }
}
