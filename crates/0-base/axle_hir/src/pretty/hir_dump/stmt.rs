//! Statement-side pretty-printing for [`super::pretty_hir`].

use std::fmt::Write;

use axle_hir_core::verdict::ArrayElementCleanup;

use crate::program::HirProgram;
use crate::stmt::{
    HirBlock, HirIfStmt, HirStmt, HirStmtKind, HirSuperCall, HirTryCatchStmt, HirVariableDecl,
    ReleasedStorage,
};

use super::expr::expr_to_str;
use crate::pretty::hir_dump::decisions::{stmt_decisions, write_decisions};
use crate::pretty::hir_dump::DumpDetail;
use crate::pretty::pretty_stored_type;

/// Writes statements and blocks of one function body into `out`.
///
/// The three values every statement writer needs travel together; `indent`
/// stays an argument because it changes at each nesting level.
pub(super) struct StatementWriter<'a> {
    pub(super) out: &'a mut String,
    pub(super) program: &'a HirProgram,
    pub(super) detail: DumpDetail,
}

impl StatementWriter<'_> {
    fn if_stmt(&mut self, i: &HirIfStmt, indent: usize) {
        write_indent(self.out, indent);
        let _ = writeln!(
            self.out,
            "if ({}) {{",
            expr_to_str(self.program, &i.condition)
        );
        self.write_block(&i.then_block, indent + 2);
        write_indent(self.out, indent);
        self.out.push('}');
        if let Some(else_b) = i.else_block() {
            self.out.push_str(" else {\n");
            self.write_block(else_b, indent + 2);
            write_indent(self.out, indent);
            self.out.push('}');
        } else if let Some(else_if) = i.else_if() {
            self.out.push_str(" else\n");
            self.write_stmt(else_if, indent);
            return;
        }
        self.out.push('\n');
    }

    fn variable_decl(&mut self, v: &HirVariableDecl, indent: usize) {
        write_indent(self.out, indent);
        let kw = v.mutability.binding_keyword();
        let _ = write!(
            self.out,
            "{} {} : {}",
            kw,
            v.name,
            pretty_stored_type(&self.program.types, &v.ty)
        );
        if let Some(init) = &v.init {
            let _ = write!(self.out, " = {}", expr_to_str(self.program, init));
        }
        self.out.push_str(";\n");
    }

    pub(super) fn write_stmt(&mut self, stmt: &HirStmt, indent: usize) {
        match &stmt.kind {
            HirStmtKind::VariableDecl(v) => self.variable_decl(v, indent),
            HirStmtKind::Expression(e) => {
                write_indent(self.out, indent);
                let _ = writeln!(self.out, "{};", expr_to_str(self.program, e));
            }
            HirStmtKind::Return(opt) => {
                write_indent(self.out, indent);
                match opt {
                    Some(e) => {
                        let _ = writeln!(self.out, "return {};", expr_to_str(self.program, e));
                    }
                    None => self.out.push_str("return;\n"),
                }
            }
            HirStmtKind::If(i) => self.if_stmt(i, indent),
            HirStmtKind::While(w) => self.while_loop(w, indent),
            HirStmtKind::DoWhile(dw) => self.do_while_loop(dw, indent),
            HirStmtKind::ForLoop(fl) => self.for_loop(fl, indent),
            HirStmtKind::ForOf(f) => self.for_of_loop(f, indent),
            HirStmtKind::Break => {
                write_indent(self.out, indent);
                self.out.push_str("break;\n");
            }
            HirStmtKind::Continue => {
                write_indent(self.out, indent);
                self.out.push_str("continue;\n");
            }
            HirStmtKind::Throw(throw) => {
                write_indent(self.out, indent);
                let _ = writeln!(
                    self.out,
                    "throw {};",
                    expr_to_str(self.program, &throw.value)
                );
            }
            HirStmtKind::TryCatch(t) => self.try_catch(t, indent),
            HirStmtKind::Synchronized(s) => {
                write_indent(self.out, indent);
                let lock = expr_to_str(self.program, &s.lock);
                let _ = writeln!(self.out, "synchronized ({}) {{", lock);
                self.write_block(&s.body, indent + 2);
                write_indent(self.out, indent);
                self.out.push_str("}\n");
            }
            HirStmtKind::Defer(inner) => {
                write_indent(self.out, indent);
                self.out.push_str("defer\n");
                self.write_stmt(inner, indent + 2);
            }
            HirStmtKind::Free(e) => {
                write_indent(self.out, indent);
                let _ = writeln!(self.out, "drop {};", expr_to_str(self.program, e));
            }
            HirStmtKind::FreeArray {
                ptr,
                element_cleanup,
            } => {
                write_indent(self.out, indent);
                match element_cleanup {
                    ArrayElementCleanup::None => {
                        let _ =
                            writeln!(self.out, "free_array({});", expr_to_str(self.program, ptr));
                    }
                    ArrayElementCleanup::RefcountDec(_, _) => {
                        let _ = writeln!(
                            self.out,
                            "free_array({}) [refcount_dec];",
                            expr_to_str(self.program, ptr)
                        );
                    }
                    ArrayElementCleanup::DtorThenFree(id) => {
                        let _ = writeln!(
                            self.out,
                            "free_array({}) [dtor_then_free class#{}];",
                            expr_to_str(self.program, ptr),
                            id
                        );
                    }
                    ArrayElementCleanup::FreeString => {
                        let _ = writeln!(
                            self.out,
                            "free_array({}) [free_string];",
                            expr_to_str(self.program, ptr)
                        );
                    }
                    ArrayElementCleanup::WeakDec => {
                        let _ = writeln!(
                            self.out,
                            "free_array({}) [weak_dec];",
                            expr_to_str(self.program, ptr)
                        );
                    }
                    ArrayElementCleanup::TraitObject(trait_id) => {
                        let _ = writeln!(
                            self.out,
                            "free_array({}) [trait_object trait#{}];",
                            expr_to_str(self.program, ptr),
                            trait_id
                        );
                    }
                    ArrayElementCleanup::ValueDtor(id) => {
                        let _ = writeln!(
                            self.out,
                            "free_array({}) [value_dtor class#{}];",
                            expr_to_str(self.program, ptr),
                            id
                        );
                    }
                    ArrayElementCleanup::FreeBuffer => {
                        let _ = writeln!(
                            self.out,
                            "free_array({}) [free_buffer];",
                            expr_to_str(self.program, ptr)
                        );
                    }
                    ArrayElementCleanup::CancelTask => {
                        let _ = writeln!(
                            self.out,
                            "free_array({}) [cancel_task];",
                            expr_to_str(self.program, ptr)
                        );
                    }
                }
            }
            HirStmtKind::ReclaimSlot { place, cleanup } => {
                write_indent(self.out, indent);
                let tag = match cleanup {
                    ArrayElementCleanup::None => "none",
                    ArrayElementCleanup::RefcountDec(_, _) => "refcount_dec",
                    ArrayElementCleanup::DtorThenFree(_) => "dtor_then_free",
                    ArrayElementCleanup::FreeString => "free_string",
                    ArrayElementCleanup::WeakDec => "weak_dec",
                    ArrayElementCleanup::TraitObject(_) => "trait_object",
                    ArrayElementCleanup::ValueDtor(_) => "value_dtor",
                    ArrayElementCleanup::FreeBuffer => "free_buffer",
                    ArrayElementCleanup::CancelTask => "cancel_task",
                };
                let _ = writeln!(
                    self.out,
                    "reclaim_slot({}) [{}];",
                    expr_to_str(self.program, place),
                    tag
                );
            }
            HirStmtKind::StringFree(e) => {
                write_indent(self.out, indent);
                let _ = writeln!(self.out, "string_free({});", expr_to_str(self.program, e));
            }
            HirStmtKind::CloseStdlibHandle { handle, teardown } => {
                write_indent(self.out, indent);
                let _ = writeln!(
                    self.out,
                    "close_stdlib_handle[fn#{}]({});",
                    teardown,
                    expr_to_str(self.program, handle)
                );
            }
            HirStmtKind::CancelFutureHandle { handle } => {
                write_indent(self.out, indent);
                let _ = writeln!(
                    self.out,
                    "cancel_future_handle({});",
                    expr_to_str(self.program, handle)
                );
            }
            HirStmtKind::DropOwnedObject {
                class_id,
                ptr,
                nullable,
            } => {
                write_indent(self.out, indent);
                let dtor = class_id.map_or_else(|| "-".to_string(), |c| format!("class#{c}"));
                let _ = writeln!(
                    self.out,
                    "drop_owned[dtor={}{}]({});",
                    dtor,
                    if *nullable { ", nullable" } else { "" },
                    expr_to_str(self.program, ptr)
                );
            }
            HirStmtKind::DropTraitObject {
                trait_id,
                ptr,
                nullable,
            } => {
                write_indent(self.out, indent);
                let _ = writeln!(
                    self.out,
                    "drop_trait[trait#{}]({}){};",
                    trait_id,
                    expr_to_str(self.program, ptr),
                    if *nullable { " [nullable]" } else { "" }
                );
            }
            HirStmtKind::DropEnumPayload { storage, enum_ty } => {
                write_indent(self.out, indent);
                let _ = writeln!(
                    self.out,
                    "drop_enum[enum#{}]({});",
                    enum_ty,
                    storage_to_str(*storage)
                );
            }
            HirStmtKind::DropClosureEnv {
                storage,
                tier,
                owned_fields,
                ..
            } => {
                write_indent(self.out, indent);
                let owned: Vec<u32> = owned_fields.iter().map(|f| f.index.into()).collect();
                let _ = writeln!(
                    self.out,
                    "drop_closure_env[{:?}]({}) owned={:?};",
                    tier,
                    storage_to_str(*storage),
                    owned
                );
            }
            HirStmtKind::DropArray {
                ptr,
                has_header,
                free_size,
            } => {
                write_indent(self.out, indent);
                let tier = free_size.map_or_else(|| "libc".to_string(), |n| format!("huge:{n}"));
                let _ = writeln!(
                    self.out,
                    "drop_array[{}{}]({});",
                    tier,
                    if *has_header { ", header" } else { "" },
                    expr_to_str(self.program, ptr)
                );
            }
            HirStmtKind::StackDtor { class, ptr } => {
                write_indent(self.out, indent);
                let _ = writeln!(
                    self.out,
                    "stack_dtor[class#{}]({});",
                    class,
                    expr_to_str(self.program, ptr)
                );
            }
            HirStmtKind::SuperCall(s) => self.super_call(s, indent),
            HirStmtKind::Block(b) => self.braced("", b, indent),
            HirStmtKind::LeaveTry(b) => self.braced("leave_try ", b, indent),
            HirStmtKind::ArrayFill(s) => {
                write_indent(self.out, indent);
                let _ = writeln!(
                    self.out,
                    "{}[{}..{}] = {};",
                    expr_to_str(self.program, &s.dst),
                    expr_to_str(self.program, &s.range.lo),
                    expr_to_str(self.program, &s.range.hi),
                    expr_to_str(self.program, &s.value),
                );
            }
            HirStmtKind::ArrayCopy(s) => {
                write_indent(self.out, indent);
                let _ = writeln!(
                    self.out,
                    "{}[{lo}..{hi}] = {}[{lo}..{hi}];",
                    expr_to_str(self.program, &s.dst),
                    expr_to_str(self.program, &s.src),
                    lo = expr_to_str(self.program, &s.range.lo),
                    hi = expr_to_str(self.program, &s.range.hi),
                );
            }
            HirStmtKind::ArrayMove(s) => {
                write_indent(self.out, indent);
                let _ = writeln!(
                    self.out,
                    "{}[{lo}+{d}..{hi}+{d}] = {}[{lo}+{srcoff}..{hi}+{srcoff}]; // memmove",
                    expr_to_str(self.program, &s.dst),
                    expr_to_str(self.program, &s.src),
                    lo = expr_to_str(self.program, &s.range.lo),
                    hi = expr_to_str(self.program, &s.range.hi),
                    d = s.dst_offset,
                    srcoff = s.src_offset,
                );
            }
            HirStmtKind::NestedItem(_) => {
                write_indent(self.out, indent);
                self.out.push_str("<nested-item>\n");
            }
            HirStmtKind::Error => {
                write_indent(self.out, indent);
                self.out.push_str("<stmt-error>\n");
            }
        }
    }

    pub(super) fn write_block(&mut self, block: &HirBlock, indent: usize) {
        for stmt in &block.stmts {
            self.write_stmt(stmt, indent);
            if self.detail == DumpDetail::WithDecisions {
                write_decisions(self.out, indent, &stmt_decisions(stmt));
            }
        }
        if let Some(result) = &block.result {
            write_indent(self.out, indent);
            let _ = writeln!(self.out, "= {}", expr_to_str(self.program, result));
        }
    }

    fn super_call(&mut self, s: &HirSuperCall, indent: usize) {
        write_indent(self.out, indent);
        self.out.push_str("super(");
        let args: Vec<String> = s
            .args
            .iter()
            .map(|a| expr_to_str(self.program, a))
            .collect();
        self.out.push_str(&args.join(", "));
        self.out.push_str(");\n");
    }

    /// `<head>{ … }`
    fn braced(&mut self, head: &str, block: &HirBlock, indent: usize) {
        write_indent(self.out, indent);
        self.out.push_str(head);
        self.out.push_str("{\n");
        self.write_block(block, indent + 2);
        write_indent(self.out, indent);
        self.out.push_str("}\n");
    }

    fn try_catch(&mut self, t: &HirTryCatchStmt, indent: usize) {
        write_indent(self.out, indent);
        self.out.push_str("try {\n");
        self.write_block(&t.try_block, indent + 2);
        for catch in &t.catches {
            write_indent(self.out, indent);
            let types = catch
                .exception_types
                .iter()
                .map(|ty| pretty_stored_type(&self.program.types, ty))
                .collect::<Vec<_>>()
                .join(" | ");
            let _ = writeln!(self.out, "}} catch {} : {} {{", catch.variable_name, types);
            self.write_block(&catch.body, indent + 2);
        }
        if let Some(finally_block) = &t.finally_block {
            write_indent(self.out, indent);
            self.out.push_str("} finally {\n");
            self.write_block(finally_block, indent + 2);
        }
        write_indent(self.out, indent);
        self.out.push_str("}\n");
    }
}

fn storage_to_str(storage: ReleasedStorage) -> String {
    match storage {
        ReleasedStorage::Local(local) => format!("local#{local}"),
        ReleasedStorage::FrameField(index) => format!("frame.field#{index}"),
    }
}

pub(super) fn write_indent(out: &mut String, indent: usize) {
    for _ in 0..indent {
        out.push(' ');
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::HirType;

    use crate::expr::{HirExpr, HirExprKind};
    use crate::stmt::HirElse;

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
    fn test_write_stmt_if_renders_header() {
        let s = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: bool_expr(),
                then_block: empty_block(),
                else_arm: Some(HirElse::Block(empty_block())),
            }),
            Span::dummy(),
        );
        let out = render(s);
        assert!(out.contains("if (true) {"));
        assert!(out.contains("else {"));
    }

    #[test]
    fn test_write_stmt_error_renders_marker() {
        let s = HirStmt::new(HirStmtKind::Error, Span::dummy());
        assert_eq!(render(s), "<stmt-error>\n");
    }
}
