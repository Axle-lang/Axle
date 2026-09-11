//! Loop-statement pretty-printing for [`super::pretty_hir`].
//!
//! The four loop forms split out of [`super::stmt`] because they are one
//! taxonomy — every one prints a header line and then a body block, and the
//! body is where the printer recurses. `for` additionally renders its init
//! statement inline, which is why it reaches back for `write_stmt`.

use std::fmt::Write;

use axle_hir::{
    HirDoWhileStmt, HirForLoopStmt, HirForOfStmt, HirForPattern, HirProgram, HirWhileStmt,
};

use crate::pretty::hir_dump::expr::expr_to_str;
use crate::pretty::hir_dump::stmt::{write_block, write_indent, write_stmt};
use crate::pretty::hir_dump::DumpDetail;

pub(super) fn write_while(
    out: &mut String,
    program: &HirProgram,
    detail: DumpDetail,
    w: &HirWhileStmt,
    indent: usize,
) {
    write_indent(out, indent);
    let _ = writeln!(out, "while ({}) {{", expr_to_str(program, &w.condition));
    write_block(out, program, detail, &w.body, indent + 2);
    write_indent(out, indent);
    out.push_str("}\n");
}

pub(super) fn write_do_while(
    out: &mut String,
    program: &HirProgram,
    detail: DumpDetail,
    dw: &HirDoWhileStmt,
    indent: usize,
) {
    write_indent(out, indent);
    out.push_str("do {\n");
    write_block(out, program, detail, &dw.body, indent + 2);
    write_indent(out, indent);
    let _ = writeln!(out, "}} while ({});", expr_to_str(program, &dw.condition));
}

pub(super) fn write_for_loop(
    out: &mut String,
    program: &HirProgram,
    detail: DumpDetail,
    fl: &HirForLoopStmt,
    indent: usize,
) {
    write_indent(out, indent);
    out.push_str("for (");
    if let Some(init) = &fl.init {
        let mut init_buf = String::new();
        write_stmt(&mut init_buf, program, detail, init, 0);
        out.push_str(init_buf.trim_end().trim_end_matches(';'));
    }
    out.push_str("; ");
    if let Some(c) = &fl.condition {
        out.push_str(&expr_to_str(program, c));
    }
    out.push_str("; ");
    if let Some(u) = &fl.update {
        out.push_str(&expr_to_str(program, u));
    }
    out.push_str(") {\n");
    write_block(out, program, detail, &fl.body, indent + 2);
    write_indent(out, indent);
    out.push_str("}\n");
}

pub(super) fn write_for_of(
    out: &mut String,
    program: &HirProgram,
    detail: DumpDetail,
    f: &HirForOfStmt,
    indent: usize,
) {
    write_indent(out, indent);
    let _ = writeln!(
        out,
        "for {} of {} {{",
        for_pattern_to_str(&f.pattern),
        expr_to_str(program, &f.iterable),
    );
    write_block(out, program, detail, &f.body, indent + 2);
    write_indent(out, indent);
    out.push_str("}\n");
}

fn for_pattern_to_str(p: &HirForPattern) -> String {
    match p {
        HirForPattern::Identifier(id) => format!("local#{}", id.0),
        HirForPattern::Destructure(locals) => {
            let parts: Vec<String> = locals.iter().map(|id| format!("local#{}", id.0)).collect();
            format!("[{}]", parts.join(", "))
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        HirBlock, HirExpr, HirExprKind, HirNodeId, HirStmt, HirStmtKind, HirType, LocalId,
    };

    use super::*;

    fn prog() -> HirProgram {
        HirProgram::new()
    }

    fn bool_expr() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::BoolLiteral(true),
        )
    }

    fn empty_block() -> HirBlock {
        HirBlock::new(vec![], Span::dummy())
    }

    fn render(stmt: HirStmt) -> String {
        let mut out = String::new();
        write_stmt(&mut out, &prog(), DumpDetail::CodeOnly, &stmt, 0);
        out
    }

    #[test]
    fn test_write_stmt_while_renders_header() {
        let w = HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: bool_expr(),
                body: empty_block(),
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            Span::dummy(),
        );
        assert!(render(w).starts_with("while (true) {"));
    }
    #[test]
    fn test_for_pattern_destructure_renders_bracketed_locals() {
        let p = HirForPattern::Destructure(vec![LocalId::new(0), LocalId::new(1)]);
        assert_eq!(for_pattern_to_str(&p), "[local#0, local#1]");
    }
    #[test]
    fn test_for_pattern_identifier_renders_local() {
        let p = HirForPattern::Identifier(LocalId::new(4));
        assert_eq!(for_pattern_to_str(&p), "local#4");
    }
}
