//! Statement-side pretty-printing for [`super::pretty_hir`].

use super::expr::expr_to_str;
use crate::pretty::pretty_type;
use axle_hir::{
    HirBlock, HirDoWhileStmt, HirForLoopStmt, HirForOfStmt, HirForPattern, HirIfStmt, HirProgram,
    HirStmt, HirStmtKind, HirSuperCall, HirTryCatchStmt, HirVariableDecl, HirWhileStmt,
};
use std::fmt::Write;

pub(super) fn write_block(out: &mut String, program: &HirProgram, block: &HirBlock, indent: usize) {
    for stmt in &block.stmts {
        write_stmt(out, program, stmt, indent);
    }
    if let Some(result) = &block.result {
        write_indent(out, indent);
        let _ = writeln!(out, "= {}", expr_to_str(program, result));
    }
}

pub(super) fn write_stmt(out: &mut String, program: &HirProgram, stmt: &HirStmt, indent: usize) {
    match &stmt.kind {
        HirStmtKind::VariableDecl(v) => write_variable_decl(out, program, v, indent),
        HirStmtKind::Expression(e) => {
            write_indent(out, indent);
            let _ = writeln!(out, "{};", expr_to_str(program, e));
        }
        HirStmtKind::Return(opt) => {
            write_indent(out, indent);
            match opt {
                Some(e) => {
                    let _ = writeln!(out, "return {};", expr_to_str(program, e));
                }
                None => out.push_str("return;\n"),
            }
        }
        HirStmtKind::If(i) => write_if(out, program, i, indent),
        HirStmtKind::While(w) => write_while(out, program, w, indent),
        HirStmtKind::DoWhile(dw) => write_do_while(out, program, dw, indent),
        HirStmtKind::ForLoop(fl) => write_for_loop(out, program, fl, indent),
        HirStmtKind::ForOf(f) => write_for_of(out, program, f, indent),
        HirStmtKind::Break => {
            write_indent(out, indent);
            out.push_str("break;\n");
        }
        HirStmtKind::Continue => {
            write_indent(out, indent);
            out.push_str("continue;\n");
        }
        HirStmtKind::Throw(throw) => {
            write_indent(out, indent);
            let _ = writeln!(out, "throw {};", expr_to_str(program, &throw.value));
        }
        HirStmtKind::TryCatch(t) => write_try_catch(out, program, t, indent),
        HirStmtKind::TryResources(t) => {
            write_indent(out, indent);
            let _ = writeln!(
                out,
                "try-with-resources ({} resource(s)) {{",
                t.resources.len()
            );
            write_block(out, program, &t.body, indent + 2);
            write_indent(out, indent);
            out.push_str("}\n");
        }
        HirStmtKind::Synchronized(s) => {
            write_indent(out, indent);
            let lock = s
                .lock
                .as_ref()
                .map(|e| expr_to_str(program, e))
                .unwrap_or_else(|| "self".into());
            let _ = writeln!(out, "synchronized ({}) {{", lock);
            write_block(out, program, &s.body, indent + 2);
            write_indent(out, indent);
            out.push_str("}\n");
        }
        HirStmtKind::Defer(inner) => {
            write_indent(out, indent);
            out.push_str("defer\n");
            write_stmt(out, program, inner, indent + 2);
        }
        HirStmtKind::Free(e) => {
            write_indent(out, indent);
            let _ = writeln!(out, "free({});", expr_to_str(program, e));
        }
        HirStmtKind::FreeArray {
            ptr,
            element_cleanup,
        } => {
            write_indent(out, indent);
            match element_cleanup {
                axle_hir::ArrayElementCleanup::None => {
                    let _ = writeln!(out, "free_array({});", expr_to_str(program, ptr));
                }
                axle_hir::ArrayElementCleanup::RefcountDec(_, _) => {
                    let _ = writeln!(
                        out,
                        "free_array({}) [refcount_dec];",
                        expr_to_str(program, ptr)
                    );
                }
                axle_hir::ArrayElementCleanup::DtorThenFree(id) => {
                    let _ = writeln!(
                        out,
                        "free_array({}) [dtor_then_free class#{}];",
                        expr_to_str(program, ptr),
                        id.0
                    );
                }
                axle_hir::ArrayElementCleanup::FreeString => {
                    let _ = writeln!(
                        out,
                        "free_array({}) [free_string];",
                        expr_to_str(program, ptr)
                    );
                }
                axle_hir::ArrayElementCleanup::WeakDec => {
                    let _ = writeln!(out, "free_array({}) [weak_dec];", expr_to_str(program, ptr));
                }
            }
        }
        HirStmtKind::ReclaimSlot { place, cleanup } => {
            write_indent(out, indent);
            let tag = match cleanup {
                axle_hir::ArrayElementCleanup::None => "none",
                axle_hir::ArrayElementCleanup::RefcountDec(_, _) => "refcount_dec",
                axle_hir::ArrayElementCleanup::DtorThenFree(_) => "dtor_then_free",
                axle_hir::ArrayElementCleanup::FreeString => "free_string",
                axle_hir::ArrayElementCleanup::WeakDec => "weak_dec",
            };
            let _ = writeln!(
                out,
                "reclaim_slot({}) [{}];",
                expr_to_str(program, place),
                tag
            );
        }
        HirStmtKind::StringFree(e) => {
            write_indent(out, indent);
            let _ = writeln!(out, "string_free({});", expr_to_str(program, e));
        }
        HirStmtKind::MutexDestroy(e) => {
            write_indent(out, indent);
            let _ = writeln!(out, "mutex_destroy({});", expr_to_str(program, e));
        }
        HirStmtKind::CloseStdlibHandle { handle, teardown } => {
            write_indent(out, indent);
            let _ = writeln!(
                out,
                "close_stdlib_handle[fn#{}]({});",
                teardown.0,
                expr_to_str(program, handle)
            );
        }
        HirStmtKind::DropOwnedObject {
            class_id,
            ptr,
            nullable,
        } => {
            write_indent(out, indent);
            let dtor = class_id.map_or_else(|| "-".to_string(), |c| format!("class#{}", c.0));
            let _ = writeln!(
                out,
                "drop_owned[dtor={}{}]({});",
                dtor,
                if *nullable { ", nullable" } else { "" },
                expr_to_str(program, ptr)
            );
        }
        HirStmtKind::DropEnumPayload { local, enum_ty } => {
            write_indent(out, indent);
            let _ = writeln!(out, "drop_enum[enum#{}](local#{});", enum_ty.0, local.0);
        }
        HirStmtKind::DropClosureEnv {
            env_local,
            tier,
            owned_fields,
            ..
        } => {
            write_indent(out, indent);
            let owned: Vec<u32> = owned_fields.iter().map(|f| f.index).collect();
            let _ = writeln!(
                out,
                "drop_closure_env[{:?}](local#{}) owned={:?};",
                tier, env_local.0, owned
            );
        }
        HirStmtKind::DropArray {
            ptr,
            has_header,
            free_size,
        } => {
            write_indent(out, indent);
            let tier = free_size.map_or_else(|| "libc".to_string(), |n| format!("huge:{n}"));
            let _ = writeln!(
                out,
                "drop_array[{}{}]({});",
                tier,
                if *has_header { ", header" } else { "" },
                expr_to_str(program, ptr)
            );
        }
        HirStmtKind::StackDtor { class, ptr } => {
            write_indent(out, indent);
            let _ = writeln!(
                out,
                "stack_dtor[class#{}]({});",
                class.0,
                expr_to_str(program, ptr)
            );
        }
        HirStmtKind::SuperCall(s) => write_super_call(out, program, s, indent),
        HirStmtKind::Block(b) => {
            write_indent(out, indent);
            out.push_str("{\n");
            write_block(out, program, b, indent + 2);
            write_indent(out, indent);
            out.push_str("}\n");
        }
        HirStmtKind::ArrayFill(s) => {
            write_indent(out, indent);
            let _ = writeln!(
                out,
                "{}[{}..{}] = {};",
                expr_to_str(program, &s.dst),
                expr_to_str(program, &s.range.lo),
                expr_to_str(program, &s.range.hi),
                expr_to_str(program, &s.value),
            );
        }
        HirStmtKind::ArrayCopy(s) => {
            write_indent(out, indent);
            let _ = writeln!(
                out,
                "{}[{lo}..{hi}] = {}[{lo}..{hi}];",
                expr_to_str(program, &s.dst),
                expr_to_str(program, &s.src),
                lo = expr_to_str(program, &s.range.lo),
                hi = expr_to_str(program, &s.range.hi),
            );
        }
        HirStmtKind::ArrayMove(s) => {
            write_indent(out, indent);
            let _ = writeln!(
                out,
                "{}[{lo}+{d}..{hi}+{d}] = {}[{lo}+{srcoff}..{hi}+{srcoff}]; // memmove",
                expr_to_str(program, &s.dst),
                expr_to_str(program, &s.src),
                lo = expr_to_str(program, &s.range.lo),
                hi = expr_to_str(program, &s.range.hi),
                d = s.dst_offset,
                srcoff = s.src_offset,
            );
        }
        HirStmtKind::NestedItem(_) => {
            write_indent(out, indent);
            out.push_str("<nested-item>\n");
        }
        HirStmtKind::Error => {
            write_indent(out, indent);
            out.push_str("<stmt-error>\n");
        }
    }
}

fn write_variable_decl(out: &mut String, program: &HirProgram, v: &HirVariableDecl, indent: usize) {
    write_indent(out, indent);
    let kw = match v.mutability {
        axle_common::Mutability::Mutable => "let",
        axle_common::Mutability::Const => "const",
    };
    let _ = write!(
        out,
        "{} {} : {}",
        kw,
        v.name,
        pretty_type(&program.types, &v.ty)
    );
    if let Some(init) = &v.init {
        let _ = write!(out, " = {}", expr_to_str(program, init));
    }
    out.push_str(";\n");
}

fn write_if(out: &mut String, program: &HirProgram, i: &HirIfStmt, indent: usize) {
    write_indent(out, indent);
    let _ = writeln!(out, "if ({}) {{", expr_to_str(program, &i.condition));
    write_block(out, program, &i.then_block, indent + 2);
    write_indent(out, indent);
    out.push('}');
    if let Some(else_b) = i.else_block() {
        out.push_str(" else {\n");
        write_block(out, program, else_b, indent + 2);
        write_indent(out, indent);
        out.push('}');
    } else if let Some(else_if) = i.else_if() {
        out.push_str(" else\n");
        write_stmt(out, program, else_if, indent);
        return;
    }
    out.push('\n');
}

fn write_while(out: &mut String, program: &HirProgram, w: &HirWhileStmt, indent: usize) {
    write_indent(out, indent);
    let _ = writeln!(out, "while ({}) {{", expr_to_str(program, &w.condition));
    write_block(out, program, &w.body, indent + 2);
    write_indent(out, indent);
    out.push_str("}\n");
}

fn write_do_while(out: &mut String, program: &HirProgram, dw: &HirDoWhileStmt, indent: usize) {
    write_indent(out, indent);
    out.push_str("do {\n");
    write_block(out, program, &dw.body, indent + 2);
    write_indent(out, indent);
    let _ = writeln!(out, "}} while ({});", expr_to_str(program, &dw.condition));
}

fn write_for_loop(out: &mut String, program: &HirProgram, fl: &HirForLoopStmt, indent: usize) {
    write_indent(out, indent);
    out.push_str("for (");
    if let Some(init) = &fl.init {
        let mut init_buf = String::new();
        write_stmt(&mut init_buf, program, init, 0);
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
    write_block(out, program, &fl.body, indent + 2);
    write_indent(out, indent);
    out.push_str("}\n");
}

fn write_for_of(out: &mut String, program: &HirProgram, f: &HirForOfStmt, indent: usize) {
    write_indent(out, indent);
    let _ = writeln!(
        out,
        "for {} of {} {{",
        for_pattern_to_str(&f.pattern),
        expr_to_str(program, &f.iterable),
    );
    write_block(out, program, &f.body, indent + 2);
    write_indent(out, indent);
    out.push_str("}\n");
}

fn write_try_catch(out: &mut String, program: &HirProgram, t: &HirTryCatchStmt, indent: usize) {
    write_indent(out, indent);
    out.push_str("try {\n");
    write_block(out, program, &t.try_block, indent + 2);
    for catch in &t.catches {
        write_indent(out, indent);
        let types = catch
            .exception_types
            .iter()
            .map(|ty| pretty_type(&program.types, ty))
            .collect::<Vec<_>>()
            .join(" | ");
        let _ = writeln!(out, "}} catch {} : {} {{", catch.variable_name, types);
        write_block(out, program, &catch.body, indent + 2);
    }
    if let Some(finally_block) = &t.finally_block {
        write_indent(out, indent);
        out.push_str("} finally {\n");
        write_block(out, program, finally_block, indent + 2);
    }
    write_indent(out, indent);
    out.push_str("}\n");
}

fn write_super_call(out: &mut String, program: &HirProgram, s: &HirSuperCall, indent: usize) {
    write_indent(out, indent);
    out.push_str("super(");
    let args: Vec<String> = s.args.iter().map(|a| expr_to_str(program, a)).collect();
    out.push_str(&args.join(", "));
    out.push_str(");\n");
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

pub(super) fn write_indent(out: &mut String, indent: usize) {
    for _ in 0..indent {
        out.push(' ');
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{
        HirExpr, HirExprKind, HirNodeId, HirResourceDecl, HirTryResourcesStmt, HirType, LocalId,
    };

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
        write_stmt(&mut out, &prog(), &stmt, 0);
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
    fn test_write_stmt_if_renders_header() {
        let s = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: bool_expr(),
                then_block: empty_block(),
                else_arm: Some(axle_hir::HirElse::Block(empty_block())),
            }),
            Span::dummy(),
        );
        let out = render(s);
        assert!(out.contains("if (true) {"));
        assert!(out.contains("else {"));
    }

    #[test]
    fn test_write_stmt_try_resources_renders_count() {
        let res = HirResourceDecl {
            local: LocalId::new(0),
            name: "r".into(),
            ty: HirType::I64,
            init: bool_expr(),
            span: Span::dummy(),
        };
        let s = HirStmt::new(
            HirStmtKind::TryResources(HirTryResourcesStmt {
                resources: vec![res],
                body: empty_block(),
            }),
            Span::dummy(),
        );
        assert!(render(s).contains("try-with-resources (1 resource(s)) {"));
    }

    #[test]
    fn test_write_stmt_error_renders_marker() {
        let s = HirStmt::new(HirStmtKind::Error, Span::dummy());
        assert_eq!(render(s), "<stmt-error>\n");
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
