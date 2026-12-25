//! Expression forms behind [`super::expr::write_expr`]: operators, calls,
//! allocations, assignments and lvalues, one writer per payload type.

use std::fmt::Write;

use axle_common::DataInit;
use axle_hir_core::ops::{CompoundOp, IncDecOp, UnaryOp};

use crate::expr::{
    HirAllocation, HirArenaAllocation, HirArithBinary, HirAssignExpr, HirBitBinary, HirCallExpr,
    HirCallTarget, HirCmpBinary, HirCompoundExpr, HirConditional, HirExpr, HirFieldExpr,
    HirFieldInit, HirIncDecExpr, HirIndexExpr, HirLValue, HirLogicBinary, HirNewArray,
    HirRangeBinary, HirStructInit, HirUnaryExpr,
};
use crate::program::HirProgram;

use super::expr::write_expr;
use super::ops::{arith_op_str, bit_op_str, cmp_op_str, logic_op_str};
use crate::pretty::{pretty_stored_type, pretty_type_id};

pub(super) fn write_field(out: &mut String, program: &HirProgram, f: &HirFieldExpr, sep: &str) {
    write_expr(out, program, &f.receiver);
    let _ = write!(out, "{}field#{}", sep, f.index);
}

pub(super) fn write_index(out: &mut String, program: &HirProgram, idx: &HirIndexExpr) {
    write_expr(out, program, &idx.receiver);
    out.push('[');
    write_expr(out, program, &idx.idx);
    out.push(']');
}

pub(super) fn write_arith(out: &mut String, program: &HirProgram, b: &HirArithBinary) {
    write_binary(out, program, &b.lhs, arith_op_str(b.op), &b.rhs);
}

pub(super) fn write_cmp(out: &mut String, program: &HirProgram, b: &HirCmpBinary) {
    write_binary(out, program, &b.lhs, cmp_op_str(b.op), &b.rhs);
}

pub(super) fn write_logic(out: &mut String, program: &HirProgram, b: &HirLogicBinary) {
    write_binary(out, program, &b.lhs, logic_op_str(b.op), &b.rhs);
}

pub(super) fn write_bit(out: &mut String, program: &HirProgram, b: &HirBitBinary) {
    write_binary(out, program, &b.lhs, bit_op_str(b.op), &b.rhs);
}

pub(super) fn write_range(out: &mut String, program: &HirProgram, b: &HirRangeBinary) {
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

pub(super) fn write_unary(out: &mut String, program: &HirProgram, u: &HirUnaryExpr) {
    let op = match u.op {
        UnaryOp::Neg => "-",
        UnaryOp::LogicalNot => "!",
        UnaryOp::BitNot => "~",
    };
    out.push_str(op);
    write_expr(out, program, &u.operand);
}

pub(super) fn write_call(out: &mut String, program: &HirProgram, c: &HirCallExpr) {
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
            pretty_type_id(&program.types, *class),
            method.0
        ),
        HirCallTarget::TraitMethod {
            trait_id,
            method_index,
        } => format!(
            "{}::trait#{}",
            pretty_type_id(&program.types, *trait_id),
            method_index
        ),
        HirCallTarget::Builtin(id) => format!("@builtin#{:?}", id),
        HirCallTarget::Constructor(ty) => pretty_type_id(&program.types, *ty),
        HirCallTarget::VectorBuiltin { shape, op } => {
            // Render as `@vec.{shape}.{method}` — mirrors the
            // user-visible surface `f32x8::splat` etc.
            format!("@vec.{}.{}", shape.name(), op.method_name())
        }
        // `HirCallTarget::Indirect` carries the callee function-value
        // expression — render it as `<expr>()` so the indirect call site
        // reads distinctly from a direct one.
        HirCallTarget::Indirect(callee) => {
            let mut inner = String::new();
            write_expr(&mut inner, program, callee);
            format!("{inner}()")
        }
        HirCallTarget::Import(id) => format!("import#{:?}", id),
    }
}

pub(super) fn write_alloc(out: &mut String, program: &HirProgram, kw: &str, a: &HirAllocation) {
    let _ = write!(out, "{} {}(", kw, pretty_type_id(&program.types, a.ty));
    for (i, arg) in a.args.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        write_expr(out, program, arg);
    }
    out.push(')');
}

pub(super) fn write_arena_alloc(out: &mut String, program: &HirProgram, a: &HirArenaAllocation) {
    let _ = write!(out, "arena {}(", pretty_type_id(&program.types, a.ty));
    for (i, arg) in a.args.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        write_expr(out, program, arg);
    }
    out.push(')');
}

pub(super) fn write_new_array(out: &mut String, program: &HirProgram, m: &HirNewArray) {
    // The effective initialisation, so a dump says whether the slots are cleared:
    // `new unzeroed` is what the program wrote or what a proof established, plain
    // `new` is zeroed.
    let start = match m.data_init {
        DataInit::Zeroed => "",
        DataInit::Unzeroed => "unzeroed ",
    };
    let _ = write!(
        out,
        "new {start}{}[",
        pretty_stored_type(&program.types, &m.elem)
    );
    write_expr(out, program, &m.count);
    out.push(']');
}

pub(super) fn write_struct_init(out: &mut String, program: &HirProgram, s: &HirStructInit) {
    let _ = write!(out, "{} {{ ", pretty_type_id(&program.types, s.ty));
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

pub(super) fn write_assign(out: &mut String, program: &HirProgram, a: &HirAssignExpr) {
    write_lvalue(out, program, &a.target);
    out.push_str(" = ");
    write_expr(out, program, &a.value);
}

pub(super) fn write_compound(out: &mut String, program: &HirProgram, c: &HirCompoundExpr) {
    write_lvalue(out, program, &c.target);
    let op = match c.op {
        CompoundOp::Arith(a) => arith_op_str(a),
        CompoundOp::Bit(b) => bit_op_str(b),
    };
    let _ = write!(out, " {}= ", op);
    write_expr(out, program, &c.value);
}

pub(super) fn write_incdec(out: &mut String, program: &HirProgram, d: &HirIncDecExpr) {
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

pub(super) fn write_lvalue(out: &mut String, program: &HirProgram, lv: &HirLValue) {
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
        HirLValue::Index { receiver, idx, .. } => {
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

pub(super) fn write_conditional(out: &mut String, program: &HirProgram, c: &HirConditional) {
    out.push_str("if (");
    write_expr(out, program, &c.cond);
    out.push_str(") { ");
    write_expr(out, program, &c.then_expr);
    out.push_str(" } else { ");
    write_expr(out, program, &c.else_expr);
    out.push_str(" }");
}
