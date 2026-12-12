//! Loop-statement pretty-printing for [`super::pretty_hir`].
//!
//! The four loop forms split out of [`super::stmt`] because they are one
//! taxonomy — every one prints a header line and then a body block, and the
//! body is where the printer recurses. `for` additionally renders its init
//! statement inline, which is why it reaches back for `write_stmt`.

use std::fmt::Write;

use crate::stmt::{HirDoWhileStmt, HirForLoopStmt, HirForOfStmt, HirForPattern, HirWhileStmt};

use crate::pretty::hir_dump::expr::expr_to_str;
use crate::pretty::hir_dump::stmt::{write_indent, StatementWriter};

impl StatementWriter<'_> {
    pub(super) fn while_loop(&mut self, w: &HirWhileStmt, indent: usize) {
        write_indent(self.out, indent);
        let _ = writeln!(
            self.out,
            "while ({}) {{",
            expr_to_str(self.program, &w.condition)
        );
        self.write_block(&w.body, indent + 2);
        write_indent(self.out, indent);
        self.out.push_str("}\n");
    }

    pub(super) fn do_while_loop(&mut self, dw: &HirDoWhileStmt, indent: usize) {
        write_indent(self.out, indent);
        self.out.push_str("do {\n");
        self.write_block(&dw.body, indent + 2);
        write_indent(self.out, indent);
        let _ = writeln!(
            self.out,
            "}} while ({});",
            expr_to_str(self.program, &dw.condition)
        );
    }

    pub(super) fn for_loop(&mut self, fl: &HirForLoopStmt, indent: usize) {
        write_indent(self.out, indent);
        self.out.push_str("for (");
        if let Some(init) = &fl.init {
            let mut init_buf = String::new();
            StatementWriter {
                out: &mut init_buf,
                program: self.program,
                detail: self.detail,
            }
            .write_stmt(init, 0);
            self.out.push_str(init_buf.trim_end().trim_end_matches(';'));
        }
        self.out.push_str("; ");
        if let Some(c) = &fl.condition {
            self.out.push_str(&expr_to_str(self.program, c));
        }
        self.out.push_str("; ");
        if let Some(u) = &fl.update {
            self.out.push_str(&expr_to_str(self.program, u));
        }
        self.out.push_str(") {\n");
        self.write_block(&fl.body, indent + 2);
        write_indent(self.out, indent);
        self.out.push_str("}\n");
    }

    pub(super) fn for_of_loop(&mut self, f: &HirForOfStmt, indent: usize) {
        write_indent(self.out, indent);
        let _ = writeln!(
            self.out,
            "for {} of {} {{",
            for_pattern_to_str(&f.pattern),
            expr_to_str(self.program, &f.iterable),
        );
        self.write_block(&f.body, indent + 2);
        write_indent(self.out, indent);
        self.out.push_str("}\n");
    }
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
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::ty::HirType;

    use crate::expr::{HirExpr, HirExprKind};
    use crate::program::HirProgram;
    use crate::stmt::{HirBlock, HirStmt, HirStmtKind};

    use super::*;
    use crate::pretty::hir_dump::DumpDetail;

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
        let program = prog();
        StatementWriter {
            out: &mut out,
            program: &program,
            detail: DumpDetail::CodeOnly,
        }
        .write_stmt(&stmt, 0);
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
