//! Compact, indented pretty-printer for an [`HirProgram`].
//!
//! Replaces the `format!("{:#?}", hir)` dump the CLI used to emit
//! for `--emit=hir`. The `Debug` impl produces 10× more lines than
//! the structural shape warrants (one line per field, per node);
//! this printer keeps one line per statement / expression and
//! reuses [`super::pretty_type`] so types read as `Point*` instead
//! of `HeapOwned(User(TypeId(3)))`.
//!
//! Best-effort coverage: every common variant has a custom
//! rendering; rare or async-related variants fall back to the
//! [`std::fmt::Debug`] form (still better than the surrounding
//! `{:#?}` mass).

use super::pretty_type;
use axle_hir::{
    ArithOp, BitOp, CmpOp, CompoundOp, HirAllocation, HirArenaAllocation, HirArithBinary,
    HirAssignExpr, HirBitBinary, HirBlock, HirCallExpr, HirCallTarget, HirCmpBinary,
    HirCompoundExpr, HirConditional, HirDoWhileStmt, HirExpr, HirExprKind, HirFieldExpr,
    HirFieldInit, HirForInStmt, HirForLoopStmt, HirForOfStmt, HirForPattern, HirFunction,
    HirIfStmt, HirIncDecExpr, HirIndexExpr, HirLValue, HirLogicBinary, HirMallocArray, HirProgram,
    HirRangeBinary, HirStmt, HirStmtKind, HirStructInit, HirSuperCall, HirSwitchStmt,
    HirTryCatchStmt, HirTypeDef, HirUnaryExpr, HirVariableDecl, HirWhileStmt, IncDecOp, LogicOp,
    UnaryOp,
};
use std::fmt::Write;

/// Pretty-print an entire [`HirProgram`] in a dense, indented shape
/// suitable for `axle build --emit=hir`. Output is deterministic
/// and stable across runs (sorted by id where the underlying field
/// preserves declaration order).
pub fn pretty_hir(program: &HirProgram) -> String {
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
            write_function(&mut out, program, i, f);
        }
        out.push_str("  ],\n");
    }

    if !program.lambdas.is_empty() {
        let _ = writeln!(out, "  lambdas: [{} lambdas]", program.lambdas.len());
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
            is_abstract,
            base,
            fields,
            methods,
            type_params,
            ..
        } => {
            let _ = write!(
                out,
                "Class {{ name: {:?}{}{}",
                name,
                if *is_abstract { " (abstract)" } else { "" },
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
        HirTypeDef::Interface { name, methods, .. } => {
            let _ = write!(
                out,
                "Interface {{ name: {:?}, methods: [{} sigs] }}",
                name,
                methods.len()
            );
        }
        HirTypeDef::Enum { name, variants } => {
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
        HirTypeDef::Alias { name, target } => {
            let _ = write!(
                out,
                "Alias {{ name: {:?}, target: {} }}",
                name,
                pretty_type(&program.types, target)
            );
        }
    }
}

fn write_function(out: &mut String, program: &HirProgram, idx: usize, f: &HirFunction) {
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
    if f.may_throw {
        out.push_str("      may_throw: true\n");
    }
    if f.uses_arena {
        out.push_str("      uses_arena: true\n");
    }
    if !f.body.stmts.is_empty() || f.body.result.is_some() {
        out.push_str("      body:\n");
        write_block(out, program, &f.body, 8);
    }
    out.push_str("    },\n");
}

fn write_block(out: &mut String, program: &HirProgram, block: &HirBlock, indent: usize) {
    for stmt in &block.stmts {
        write_stmt(out, program, stmt, indent);
    }
    if let Some(result) = &block.result {
        write_indent(out, indent);
        let _ = writeln!(out, "= {}", expr_to_str(program, result));
    }
}

fn write_stmt(out: &mut String, program: &HirProgram, stmt: &HirStmt, indent: usize) {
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
        HirStmtKind::ForIn(f) => write_for_in(out, program, f, indent),
        HirStmtKind::Switch(s) => write_switch(out, program, s, indent),
        HirStmtKind::Break => {
            write_indent(out, indent);
            out.push_str("break;\n");
        }
        HirStmtKind::Continue => {
            write_indent(out, indent);
            out.push_str("continue;\n");
        }
        HirStmtKind::Throw(e) => {
            write_indent(out, indent);
            let _ = writeln!(out, "throw {};", expr_to_str(program, e));
        }
        HirStmtKind::TryCatch(t) => write_try_catch(out, program, t, indent),
        HirStmtKind::TryResources(_) => {
            write_indent(out, indent);
            out.push_str("try-with-resources { … }\n");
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
        HirStmtKind::SuperCall(s) => write_super_call(out, program, s, indent),
        HirStmtKind::Block(b) => {
            write_indent(out, indent);
            out.push_str("{\n");
            write_block(out, program, b, indent + 2);
            write_indent(out, indent);
            out.push_str("}\n");
        }
        HirStmtKind::ArrayFill(_) => {
            write_indent(out, indent);
            out.push_str("<array-fill idiom>\n");
        }
        HirStmtKind::ArrayCopy(_) => {
            write_indent(out, indent);
            out.push_str("<array-copy idiom>\n");
        }
        HirStmtKind::Unset(id) => {
            write_indent(out, indent);
            let _ = writeln!(out, "<unset local#{}>", id.0);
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
    if let Some(else_b) = &i.else_block {
        out.push_str(" else {\n");
        write_block(out, program, else_b, indent + 2);
        write_indent(out, indent);
        out.push('}');
    } else if let Some(else_if) = &i.else_if {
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

fn write_for_in(out: &mut String, program: &HirProgram, f: &HirForInStmt, indent: usize) {
    write_indent(out, indent);
    let _ = writeln!(
        out,
        "for {} in {} {{",
        for_pattern_to_str(&f.pattern),
        expr_to_str(program, &f.iterable),
    );
    write_block(out, program, &f.body, indent + 2);
    write_indent(out, indent);
    out.push_str("}\n");
}

fn write_switch(out: &mut String, program: &HirProgram, s: &HirSwitchStmt, indent: usize) {
    write_indent(out, indent);
    let _ = writeln!(out, "switch ({}) {{", expr_to_str(program, &s.value));
    for case in &s.cases {
        write_indent(out, indent + 2);
        out.push_str("case ");
        for (i, v) in case.values.iter().enumerate() {
            if i > 0 {
                out.push_str(" | ");
            }
            write_expr(out, program, v);
        }
        out.push_str(":\n");
        write_block(out, program, &case.body, indent + 4);
    }
    if let Some(d) = &s.default {
        write_indent(out, indent + 2);
        out.push_str("default:\n");
        write_block(out, program, d, indent + 4);
    }
    write_indent(out, indent);
    out.push_str("}\n");
}

fn write_try_catch(out: &mut String, program: &HirProgram, t: &HirTryCatchStmt, indent: usize) {
    write_indent(out, indent);
    out.push_str("try {\n");
    write_block(out, program, &t.try_block, indent + 2);
    for catch in &t.catches {
        write_indent(out, indent);
        let _ = writeln!(
            out,
            "}} catch ({} {}) {{",
            pretty_type(&program.types, &catch.exception_type),
            catch.variable_name,
        );
        write_block(out, program, &catch.body, indent + 2);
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
        HirForPattern::Destructure(_) => "(destructure)".into(),
    }
}

fn expr_to_str(program: &HirProgram, e: &HirExpr) -> String {
    let mut out = String::new();
    write_expr(&mut out, program, e);
    out
}

fn write_expr(out: &mut String, program: &HirProgram, e: &HirExpr) {
    match &e.kind {
        HirExprKind::IntLiteral(v) => {
            let _ = write!(out, "{}", v);
        }
        HirExprKind::FloatLiteral(v) => {
            let _ = write!(out, "{}", v);
        }
        HirExprKind::BoolLiteral(b) => {
            let _ = write!(out, "{}", b);
        }
        HirExprKind::CharLiteral(c) => {
            let _ = write!(out, "{:?}", c);
        }
        HirExprKind::StringLiteral(id) => {
            let s = program
                .strings
                .get(id.0 as usize)
                .map(String::as_str)
                .unwrap_or("<?>");
            let _ = write!(out, "{:?}", s);
        }
        HirExprKind::NullLiteral => out.push_str("null"),
        HirExprKind::Local(id) => {
            let _ = write!(out, "local#{}", id.0);
        }
        HirExprKind::Param(id) => {
            let _ = write!(out, "param#{}", id.0);
        }
        HirExprKind::Global(id) => {
            let _ = write!(out, "global#{}", id.0);
        }
        HirExprKind::This => out.push_str("this"),
        HirExprKind::Field(f) => write_field(out, program, f, "."),
        HirExprKind::SafeField(f) => write_field(out, program, f, "?."),
        HirExprKind::Index(idx) => write_index(out, program, idx),
        HirExprKind::ScopedPath { namespace, name } => {
            let _ = write!(
                out,
                "{}::{}",
                super::pretty_type_id(&program.types, *namespace),
                name
            );
        }
        HirExprKind::ArithBinary(b) => write_arith(out, program, b),
        HirExprKind::CmpBinary(b) => write_cmp(out, program, b),
        HirExprKind::LogicBinary(b) => write_logic(out, program, b),
        HirExprKind::BitBinary(b) => write_bit(out, program, b),
        HirExprKind::RangeBinary(b) => write_range(out, program, b),
        HirExprKind::StringConcat { parts } => {
            out.push_str("concat(");
            for (i, p) in parts.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_expr(out, program, p);
            }
            out.push(')');
        }
        HirExprKind::Unary(u) => write_unary(out, program, u),
        HirExprKind::Call(c) => write_call(out, program, c),
        HirExprKind::StackAlloc(a) => write_alloc(out, program, "stack", a),
        HirExprKind::HeapAlloc(a) => write_alloc(out, program, "new", a),
        HirExprKind::SharedAlloc(a) => write_alloc(out, program, "shared", a),
        HirExprKind::ArenaAlloc(a) => write_arena_alloc(out, program, a),
        HirExprKind::MallocArray(m) => write_malloc(out, program, m),
        HirExprKind::StructInit(s) => write_struct_init(out, program, s),
        HirExprKind::ArrayInit(elems) => {
            out.push('[');
            for (i, el) in elems.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_expr(out, program, el);
            }
            out.push(']');
        }
        HirExprKind::ArrayRepeat { value, count, .. } => {
            let _ = write!(out, "{}[", pretty_type(&program.types, &e.ty));
            write_expr(out, program, count);
            out.push_str("](");
            write_expr(out, program, value);
            out.push(')');
        }
        HirExprKind::TupleInit(elems) => {
            out.push('(');
            for (i, el) in elems.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_expr(out, program, el);
            }
            out.push(')');
        }
        HirExprKind::TupleAccess { base, index } => {
            write_expr(out, program, base);
            let _ = write!(out, ".{}", index);
        }
        HirExprKind::Assign(a) => write_assign(out, program, a),
        HirExprKind::Compound(c) => write_compound(out, program, c),
        HirExprKind::IncDec(d) => write_incdec(out, program, d),
        HirExprKind::Deref(inner) => {
            out.push('*');
            write_expr(out, program, inner);
        }
        HirExprKind::AddrOf(inner) => {
            out.push('&');
            write_expr(out, program, inner);
        }
        HirExprKind::RefcountInc(inner) => {
            out.push_str("refcount_inc(");
            write_expr(out, program, inner);
            out.push(')');
        }
        HirExprKind::RefcountDec(inner) => {
            out.push_str("refcount_dec(");
            write_expr(out, program, inner);
            out.push(')');
        }
        HirExprKind::Cast(c) => {
            write_expr(out, program, &c.expr);
            let _ = write!(out, " as {}", pretty_type(&program.types, &c.to));
        }
        HirExprKind::TypeCheck(t) => {
            write_expr(out, program, &t.expr);
            let _ = write!(
                out,
                "{}is {}",
                if t.negated { " !" } else { " " },
                super::pretty_type_id(&program.types, t.against),
            );
        }
        HirExprKind::If(c) | HirExprKind::Ternary(c) => write_conditional(out, program, c),
        HirExprKind::Block(_) => out.push_str("<block-expr>"),
        HirExprKind::Match(_) => out.push_str("<match-expr>"),
        HirExprKind::NullCoalesce(c) => {
            write_expr(out, program, &c.lhs);
            out.push_str(" ?? ");
            write_expr(out, program, &c.rhs);
        }
        HirExprKind::Spawn(inner) => {
            out.push_str("spawn ");
            write_expr(out, program, inner);
        }
        HirExprKind::AsyncBlock(_) => out.push_str("<async-block>"),
        HirExprKind::Await(a) => {
            out.push_str("await ");
            write_expr(out, program, &a.future);
        }
        HirExprKind::Lambda(_) => out.push_str("<lambda>"),
        HirExprKind::Error => out.push_str("<error>"),
    }
}

fn write_field(out: &mut String, program: &HirProgram, f: &HirFieldExpr, sep: &str) {
    write_expr(out, program, &f.receiver);
    let _ = write!(out, "{}field#{}", sep, f.index);
}

fn write_index(out: &mut String, program: &HirProgram, idx: &HirIndexExpr) {
    write_expr(out, program, &idx.receiver);
    out.push('[');
    write_expr(out, program, &idx.idx);
    out.push(']');
}

fn write_arith(out: &mut String, program: &HirProgram, b: &HirArithBinary) {
    write_binary(out, program, &b.lhs, arith_op_str(b.op), &b.rhs);
}

fn write_cmp(out: &mut String, program: &HirProgram, b: &HirCmpBinary) {
    write_binary(out, program, &b.lhs, cmp_op_str(b.op), &b.rhs);
}

fn write_logic(out: &mut String, program: &HirProgram, b: &HirLogicBinary) {
    write_binary(out, program, &b.lhs, logic_op_str(b.op), &b.rhs);
}

fn write_bit(out: &mut String, program: &HirProgram, b: &HirBitBinary) {
    write_binary(out, program, &b.lhs, bit_op_str(b.op), &b.rhs);
}

fn write_range(out: &mut String, program: &HirProgram, b: &HirRangeBinary) {
    write_expr(out, program, &b.lo);
    out.push_str(if b.inclusive { "..=" } else { ".." });
    write_expr(out, program, &b.hi);
}

fn write_binary(out: &mut String, program: &HirProgram, lhs: &HirExpr, op: &str, rhs: &HirExpr) {
    out.push('(');
    write_expr(out, program, lhs);
    let _ = write!(out, " {} ", op);
    write_expr(out, program, rhs);
    out.push(')');
}

fn write_unary(out: &mut String, program: &HirProgram, u: &HirUnaryExpr) {
    let op = match u.op {
        UnaryOp::Neg => "-",
        UnaryOp::LogicalNot => "!",
        UnaryOp::BitNot => "~",
    };
    out.push_str(op);
    write_expr(out, program, &u.operand);
}

fn write_call(out: &mut String, program: &HirProgram, c: &HirCallExpr) {
    out.push_str(&call_target_str(program, &c.target));
    out.push('(');
    for (i, a) in c.args.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        write_expr(out, program, a);
    }
    out.push(')');
}

fn call_target_str(program: &HirProgram, t: &HirCallTarget) -> String {
    match t {
        HirCallTarget::Function(fid) => program
            .functions
            .get(fid.0 as usize)
            .map(|f| f.name.clone())
            .unwrap_or_else(|| format!("FunctionId({})", fid.0)),
        HirCallTarget::Method { class, method } => format!(
            "{}::method#{}",
            super::pretty_type_id(&program.types, *class),
            method.0
        ),
        HirCallTarget::Builtin(id) => format!("@builtin#{:?}", id),
        HirCallTarget::Constructor(ty) => super::pretty_type_id(&program.types, *ty),
        HirCallTarget::Lambda(id) => format!("lambda#{}", id.0),
        HirCallTarget::Import(id) => format!("import#{:?}", id),
    }
}

fn write_alloc(out: &mut String, program: &HirProgram, kw: &str, a: &HirAllocation) {
    let _ = write!(
        out,
        "{} {}(",
        kw,
        super::pretty_type_id(&program.types, a.ty)
    );
    for (i, arg) in a.args.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        write_expr(out, program, arg);
    }
    out.push(')');
}

fn write_arena_alloc(out: &mut String, program: &HirProgram, a: &HirArenaAllocation) {
    let _ = write!(
        out,
        "arena {}(",
        super::pretty_type_id(&program.types, a.ty)
    );
    for (i, arg) in a.args.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        write_expr(out, program, arg);
    }
    out.push(')');
}

fn write_malloc(out: &mut String, program: &HirProgram, m: &HirMallocArray) {
    let _ = write!(out, "malloc<{}>(", pretty_type(&program.types, &m.elem));
    write_expr(out, program, &m.count);
    out.push(')');
}

fn write_struct_init(out: &mut String, program: &HirProgram, s: &HirStructInit) {
    let _ = write!(out, "{} {{ ", super::pretty_type_id(&program.types, s.ty));
    for (i, f) in s.fields.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        write_field_init(out, program, f);
    }
    out.push_str(" }");
}

fn write_field_init(out: &mut String, program: &HirProgram, f: &HirFieldInit) {
    let _ = write!(out, "field#{}: ", f.index);
    write_expr(out, program, &f.value);
}

fn write_assign(out: &mut String, program: &HirProgram, a: &HirAssignExpr) {
    write_lvalue(out, program, &a.target);
    out.push_str(" = ");
    write_expr(out, program, &a.value);
}

fn write_compound(out: &mut String, program: &HirProgram, c: &HirCompoundExpr) {
    write_lvalue(out, program, &c.target);
    let op = match c.op {
        CompoundOp::Arith(a) => arith_op_str(a),
        CompoundOp::Bit(b) => bit_op_str(b),
    };
    let _ = write!(out, " {}= ", op);
    write_expr(out, program, &c.value);
}

fn write_incdec(out: &mut String, program: &HirProgram, d: &HirIncDecExpr) {
    match d.op {
        IncDecOp::PreInc => {
            out.push_str("++");
            write_lvalue(out, program, &d.target);
        }
        IncDecOp::PreDec => {
            out.push_str("--");
            write_lvalue(out, program, &d.target);
        }
        IncDecOp::PostInc => {
            write_lvalue(out, program, &d.target);
            out.push_str("++");
        }
        IncDecOp::PostDec => {
            write_lvalue(out, program, &d.target);
            out.push_str("--");
        }
    }
}

fn write_lvalue(out: &mut String, program: &HirProgram, lv: &HirLValue) {
    match lv {
        HirLValue::Local(id) => {
            let _ = write!(out, "local#{}", id.0);
        }
        HirLValue::Param(id) => {
            let _ = write!(out, "param#{}", id.0);
        }
        HirLValue::Field {
            receiver, index, ..
        } => {
            write_expr(out, program, receiver);
            let _ = write!(out, ".field#{}", index);
        }
        HirLValue::Index { receiver, idx } => {
            write_expr(out, program, receiver);
            out.push('[');
            write_expr(out, program, idx);
            out.push(']');
        }
        HirLValue::Deref(inner) => {
            out.push('*');
            write_expr(out, program, inner);
        }
        HirLValue::Error => out.push_str("<lvalue-error>"),
    }
}

fn write_conditional(out: &mut String, program: &HirProgram, c: &HirConditional) {
    out.push_str("if (");
    write_expr(out, program, &c.cond);
    out.push_str(") { ");
    write_expr(out, program, &c.then_expr);
    out.push_str(" } else { ");
    write_expr(out, program, &c.else_expr);
    out.push_str(" }");
}

fn write_indent(out: &mut String, indent: usize) {
    for _ in 0..indent {
        out.push(' ');
    }
}

fn arith_op_str(op: ArithOp) -> &'static str {
    match op {
        ArithOp::Add => "+",
        ArithOp::Sub => "-",
        ArithOp::Mul => "*",
        ArithOp::Div => "/",
        ArithOp::Mod => "%",
    }
}

fn cmp_op_str(op: CmpOp) -> &'static str {
    match op {
        CmpOp::Eq => "==",
        CmpOp::NotEq => "!=",
        CmpOp::Less => "<",
        CmpOp::LessEq => "<=",
        CmpOp::Greater => ">",
        CmpOp::GreaterEq => ">=",
    }
}

fn logic_op_str(op: LogicOp) -> &'static str {
    match op {
        LogicOp::And => "&&",
        LogicOp::Or => "||",
    }
}

fn bit_op_str(op: BitOp) -> &'static str {
    match op {
        BitOp::And => "&",
        BitOp::Or => "|",
        BitOp::Xor => "^",
        BitOp::Shl => "<<",
        BitOp::Shr => ">>",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{
        FunctionId, HirBlock, HirFunctionKind, HirNodeId, HirParameter, HirProgram, HirStmt,
        HirType, HirVariableDecl, InlineHint, LocalId, ParamId, SlotClass,
    };

    fn lit(v: i64) -> HirExpr {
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
                        mutability: axle_common::Mutability::Mutable,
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
                ownership: axle_common::OwnershipKind::Borrowed,
                span: Span::dummy(),
                noalias: false,
                slot_class: SlotClass::default(),
                abi_attrs: axle_hir::ParamAbiAttrs::default(),
            }],
            return_type: HirType::I32,
            body,
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: Span::dummy(),
            fp_mode: axle_hir::FpMode::default(),
            may_throw: false,
            uses_arena: false,
            ctor_inits_all: false,
            effective_return_type: HirType::Unit,
            inline_hint: InlineHint::None,
        };
        p.push_function(f);
        let out = pretty_hir(&p);
        assert!(out.contains("0: f {"));
        assert!(out.contains("params: [n: i32 (Borrowed)]"));
        assert!(out.contains("returns: i32"));
        assert!(out.contains("let x : i32 = 7;"));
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
                op: ArithOp::Add,
                lhs: Box::new(local_read(0)),
                rhs: Box::new(lit(1)),
            }),
        );
        assert_eq!(expr_to_str(&p, &e), "(local#0 + 1)");
    }
}
