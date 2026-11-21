//! Compact, indented pretty-printer for an [`HirProgram`].
//!
//! Drives `--emit=hir`.
//!
//! A `Debug` dump of the HIR is ten times longer than the structural shape
//! warrants (one line per field per node); this printer keeps one line per
//! statement / expression and reuses [`super::pretty_type`] so types read as
//! `Point*` instead of `HeapOwned(User(TypeId(3)))`.
//!
//! Split into:
//! - this file: program-level entry + type-def + function shape.
//! - [`stmt`]: every `HirStmtKind` variant.
//! - [`expr`]: every `HirExprKind` variant + lvalue + op-string
//!   helpers.

mod decisions;
mod expr;
mod forms;
mod loops;
mod ops;
mod stmt;

use std::fmt::Write;

use axle_hir::{HirExpr, HirFunction, HirProgram, HirTypeDef};

use super::pretty_type;
use stmt::StatementWriter;

/// Pretty-print an entire [`HirProgram`] in a dense, indented shape
/// suitable for `axle build --emit=hir`. Output is deterministic
/// and stable across runs (sorted by id where the underlying field
/// preserves declaration order).
pub fn pretty_hir(program: &HirProgram) -> String {
    pretty_hir_with(program, DumpDetail::CodeOnly)
}

/// How much of what sema knows the dump shows.
///
/// The default renders the program; the annotated form adds, under each
/// statement, the decisions its expressions carry — the fields codegen reads
/// and never re-derives.
///
/// It is opt-in because the plain form is what the `--emit=hir` guards and the
/// async-lowering tests read, and because a dump that answers "what does this
/// do" and one that answers "what did sema decide" are two different questions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DumpDetail {
    /// The program as it reads.
    CodeOnly,
    /// Plus one `//` line per decision, with its provenance where the field
    /// carries one.
    WithDecisions,
}

/// One expression as the HIR dump prints it — the readable form of a node
/// that has no source text of its own (a stdlib body, a synthesised node).
pub fn pretty_expr(program: &HirProgram, e: &HirExpr) -> String {
    expr::expr_to_str(program, e)
}

/// [`pretty_hir`] at a chosen detail level.
pub fn pretty_hir_with(program: &HirProgram, detail: DumpDetail) -> String {
    let mut out = String::new();
    out.push_str("hir_program {\n");

    if !program.types.is_empty() {
        out.push_str("  types: [\n");
        for (id, def) in &program.types {
            let _ = write!(out, "    TypeId({}): ", id.0);
            write_type_def(&mut out, program, def);
            out.push_str(",\n");
        }
        out.push_str("  ],\n");
    }

    if !program.globals.is_empty() {
        out.push_str("  globals: [\n");
        for (i, g) in program.globals.iter().enumerate() {
            let _ = writeln!(
                out,
                "    GlobalId({}): {} : {}",
                i,
                g.name,
                pretty_type(&program.types, &g.ty),
            );
        }
        out.push_str("  ],\n");
    }

    if !program.functions.is_empty() {
        out.push_str("  functions: [\n");
        for (i, f) in program.functions.iter().enumerate() {
            write_function(&mut out, program, detail, i, f);
        }
        out.push_str("  ],\n");
    }

    if !program.lambdas.is_empty() {
        out.push_str("  lambdas: [\n");
        for lam in program.lambdas.iter() {
            write_lambda(&mut out, program, detail, lam);
        }
        out.push_str("  ],\n");
    }

    if !program.strings.is_empty() {
        out.push_str("  strings: [\n");
        for (i, s) in program.strings.iter().enumerate() {
            let _ = writeln!(out, "    StringId({}): {:?}", i, s);
        }
        out.push_str("  ],\n");
    }

    out.push_str("}\n");
    out
}

fn write_type_def(out: &mut String, program: &HirProgram, def: &HirTypeDef) {
    match def {
        HirTypeDef::Struct {
            name,
            fields,
            implements,
            ..
        } => {
            let _ = write!(out, "Struct {{ name: {:?}, fields: [", name);
            for (i, f) in fields.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                let _ = write!(out, "{}: {}", f.name, pretty_type(&program.types, &f.ty));
            }
            let _ = write!(out, "], implements: {} ifaces }}", implements.len());
        }
        HirTypeDef::Class {
            name,
            base,
            fields,
            methods,
            type_params,
            ..
        } => {
            let _ = write!(
                out,
                "Class {{ name: {:?}{}",
                name,
                base.map(|b| format!(", base: TypeId({})", b.0))
                    .unwrap_or_default(),
            );
            if !type_params.is_empty() {
                let _ = write!(out, ", type_params: [{}]", type_params.join(", "));
            }
            out.push_str(", fields: [");
            for (i, f) in fields.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                let _ = write!(out, "{}: {}", f.name, pretty_type(&program.types, &f.ty));
            }
            let _ = write!(out, "], methods: [{} fns] }}", methods.len());
        }
        HirTypeDef::Exception {
            name,
            base,
            fields,
            methods,
            ..
        } => {
            let _ = write!(
                out,
                "Exception {{ name: {:?}{}",
                name,
                base.map(|b| format!(", base: TypeId({})", b.0))
                    .unwrap_or_default(),
            );
            out.push_str(", fields: [");
            for (i, f) in fields.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                let _ = write!(out, "{}: {}", f.name, pretty_type(&program.types, &f.ty));
            }
            let _ = write!(out, "], methods: [{} fns] }}", methods.len());
        }
        HirTypeDef::Trait { name, methods, .. } => {
            let _ = write!(
                out,
                "Trait {{ name: {:?}, methods: [{} sigs] }}",
                name,
                methods.len()
            );
        }
        HirTypeDef::Enum { name, variants, .. } => {
            let _ = write!(
                out,
                "Enum {{ name: {:?}, variants: [{}] }}",
                name,
                variants
                    .iter()
                    .map(|v| v.name.clone())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        HirTypeDef::Alias { name, target, .. } => {
            let _ = write!(
                out,
                "Alias {{ name: {:?}, target: {} }}",
                name,
                pretty_type(&program.types, target)
            );
        }
    }
}

fn write_function(
    out: &mut String,
    program: &HirProgram,
    detail: DumpDetail,
    idx: usize,
    f: &HirFunction,
) {
    let _ = write!(out, "    {}: ", idx);
    if f.is_native {
        out.push_str("native ");
    }
    if f.is_async {
        out.push_str("async ");
    }
    let _ = writeln!(out, "{} {{", f.name);

    let params: Vec<String> = f
        .params
        .iter()
        .map(|p| {
            format!(
                "{}: {} ({:?})",
                p.name,
                pretty_type(&program.types, &p.ty),
                p.ownership
            )
        })
        .collect();
    let _ = writeln!(out, "      params: [{}]", params.join(", "));
    // The declared `@upsert` role, when there is one: it is what decides
    // whether `hir_passes::idioms::upsert_idiom` can touch this method's container, so
    // a dump that omitted it would not answer why a fusion did not happen.
    if let Some(role) = f.upsert_role {
        let _ = writeln!(out, "      upsert: {role:?}");
    }
    let _ = writeln!(
        out,
        "      returns: {}",
        pretty_type(&program.types, &f.return_type)
    );
    if !f.throws.is_empty() {
        let throws: Vec<String> = f
            .throws
            .iter()
            .map(|t| pretty_type(&program.types, t))
            .collect();
        let _ = writeln!(out, "      throws: [{}]", throws.join(", "));
    }
    if f.may_throw() {
        out.push_str("      may_throw: true\n");
    }
    if f.uses_arena {
        out.push_str("      uses_arena: true\n");
    }
    if !f.body.stmts.is_empty() || f.body.result.is_some() {
        out.push_str("      body:\n");
        StatementWriter {
            out,
            program,
            detail,
        }
        .block(&f.body, 8);
    }
    out.push_str("    },\n");
}

fn write_lambda(
    out: &mut String,
    program: &HirProgram,
    detail: DumpDetail,
    lam: &axle_hir::HirLambda,
) {
    let _ = write!(out, "    LambdaId({}): ", lam.id.0);
    if lam.is_async {
        out.push_str("async ");
    }
    out.push_str("{\n");
    let params: Vec<String> = lam
        .params
        .iter()
        .map(|p| {
            format!(
                "{}: {} ({:?})",
                p.name,
                pretty_type(&program.types, &p.ty),
                p.ownership
            )
        })
        .collect();
    let _ = writeln!(out, "      params: [{}]", params.join(", "));
    let _ = writeln!(
        out,
        "      returns: {}",
        pretty_type(&program.types, &lam.return_type)
    );
    if !lam.body.stmts.is_empty() || lam.body.result.is_some() {
        out.push_str("      body:\n");
        StatementWriter {
            out,
            program,
            detail,
        }
        .block(&lam.body, 8);
    }
    out.push_str("    },\n");
}

#[cfg(test)]
mod tests {
    use axle_common::{Mutability, OwnershipKind};
    use axle_diagnostics::Span;
    use axle_hir::{
        ArithOp, FunctionId, HirArithBinary, HirBlock, HirExpr, HirExprKind, HirFunction,
        HirFunctionKind, HirNodeId, HirParameter, HirProgram, HirStmt, HirStmtKind, HirType,
        HirVariableDecl, LocalId, ParamId, ScalarSignedness,
    };

    use super::expr::expr_to_str;
    use super::*;

    fn lit(v: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    fn local_read(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    #[test]
    fn empty_program_renders_skeleton() {
        let p = HirProgram::new();
        let out = pretty_hir(&p);
        assert_eq!(out, "hir_program {\n}\n");
    }

    #[test]
    fn function_with_let_and_return_renders_dense_shape() {
        let mut p = HirProgram::new();
        let body = HirBlock::new(
            vec![
                HirStmt::new(
                    HirStmtKind::VariableDecl(HirVariableDecl {
                        local: LocalId::new(0),
                        name: "x".into(),
                        ty: HirType::I32,
                        init: Some(lit(7)),
                        mutability: Mutability::Mutable,
                    }),
                    Span::dummy(),
                ),
                HirStmt::new(HirStmtKind::Return(Some(local_read(0))), Span::dummy()),
            ],
            Span::dummy(),
        );
        let f = HirFunction {
            kind: HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "f".into(),
            params: vec![HirParameter {
                id: ParamId::new(0),
                name: "n".into(),
                ty: HirType::I32,
                ownership: OwnershipKind::Borrowed,
                span: Span::dummy(),
                ..Default::default()
            }],
            return_type: HirType::I32,
            body,
            span: Span::dummy(),
            ..Default::default()
        };
        p.push_function(f);
        let out = pretty_hir(&p);
        assert!(out.contains("0: f {"));
        assert!(out.contains("params: [n: i32 (Borrowed)]"));
        assert!(out.contains("returns: i32"));
        assert!(out.contains("let mut x : i32 = 7;"));
        assert!(out.contains("return local#0;"));
    }

    #[test]
    fn arith_renders_infix() {
        let p = HirProgram::new();
        let e = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                signedness: ScalarSignedness::default(),
                op: ArithOp::Add,
                lhs: Box::new(local_read(0)),
                rhs: Box::new(lit(1)),
                unified_ty: HirType::I32,
                exactness: Default::default(),
            }),
        );
        assert_eq!(expr_to_str(&p, &e), "(local#0 + 1)");
    }
}

/// The dump of programs that reach it through the whole front end: one source
/// carrying a class, an enum, a tuple, a safe-field read and a payload
/// construction, so each rendering arm is exercised by a real lowering.
#[cfg(test)]
mod source_dump_tests {
    use super::pretty_hir;
    use crate::tests::{analyze_code, analyze_code_recovering};

    const MIXED_PROGRAM: &str = "class Wrap {\n\
        pub a : i32;\n\
        constructor() { self.a = 1; }\n\
    }\n\
    enum E { Q, K(i64) }\n\
    fn main() : i32 {\n\
        let w : Wrap | null = null;\n\
        let v : i32 | null = w?.a;\n\
        let e : E = E::K(11);\n\
        let t : (i32, bool) = (1, true);\n\
        return 0;\n\
    }\n";

    /// A program that refuses an undefined name recovers with an error node in
    /// place of the expression, which the dump must print rather than skip.
    const RECOVERING_PROGRAM: &str =
        "fn main() : i32 { let x : i32 = undefinedThing + 5; return 0; }";

    #[test]
    fn test_pretty_hir_same_program_dumps_identically_twice() {
        let first = pretty_hir(&analyze_code(MIXED_PROGRAM).expect("the fixture must be accepted"));
        let second =
            pretty_hir(&analyze_code(MIXED_PROGRAM).expect("the fixture must be accepted"));
        assert_eq!(first, second, "the dump must not depend on the run");
    }

    #[test]
    fn test_pretty_hir_names_the_class_and_the_enum_declarations() {
        let out = pretty_hir(&analyze_code(MIXED_PROGRAM).expect("the fixture must be accepted"));
        assert!(out.contains("Class { name: \"Wrap\""), "{out}");
        assert!(
            out.contains("Enum { name: \"E\", variants: [Q, K] }"),
            "{out}"
        );
    }

    /// A safe-field read renders its `?.` separator, which tells it apart from
    /// the plain `.` read the same field would otherwise print as.
    #[test]
    fn test_pretty_hir_renders_a_safe_field_read_with_its_separator() {
        let out = pretty_hir(&analyze_code(MIXED_PROGRAM).expect("the fixture must be accepted"));
        assert!(out.contains("?.field#"), "{out}");
    }

    #[test]
    fn test_pretty_hir_renders_an_enum_payload_by_variant_index() {
        let out = pretty_hir(&analyze_code(MIXED_PROGRAM).expect("the fixture must be accepted"));
        assert!(out.contains("#1(11)"), "{out}");
    }

    #[test]
    fn test_pretty_hir_renders_a_tuple_literal_in_position() {
        let out = pretty_hir(&analyze_code(MIXED_PROGRAM).expect("the fixture must be accepted"));
        assert!(out.contains("(1, true)"), "{out}");
    }

    #[test]
    fn test_pretty_hir_prints_the_error_node_of_a_recovered_program() {
        let (program, errors) = analyze_code_recovering(RECOVERING_PROGRAM);
        assert!(!errors.is_empty(), "the undefined name must be refused");
        let out = pretty_hir(&program);
        assert!(out.contains("<error>"), "{out}");
    }
}
