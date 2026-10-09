//! Expression-side pretty-printing for [`super::pretty_hir`].

use std::fmt::Write;

use axle_hir::naming::{AWAIT_KEYWORD, IS_ALIVE_METHOD, TIMEOUT_METHOD};
use axle_hir::{
    CompoundOp, HirAllocation, HirArenaAllocation, HirArithBinary, HirArraySegment, HirAssignExpr,
    HirBitBinary, HirCallExpr, HirCallTarget, HirCmpBinary, HirCompoundExpr, HirConditional,
    HirExpr, HirExprKind, HirFieldExpr, HirFieldInit, HirIncDecExpr, HirIndexExpr, HirLValue,
    HirLogicBinary, HirMallocArray, HirProgram, HirRangeBinary, HirStructInit, HirUnaryExpr,
    IncDecOp, SpawnResult, UnaryOp,
};

use super::ops::{arith_op_str, bit_op_str, cmp_op_str, logic_op_str};
use crate::pretty::{pretty_type, pretty_type_id};

pub(super) fn expr_to_str(program: &HirProgram, e: &HirExpr) -> String {
    let mut out = String::new();
    write_expr(&mut out, program, e);
    out
}

pub(super) fn write_expr(out: &mut String, program: &HirProgram, e: &HirExpr) {
    match &e.kind {
        HirExprKind::Prefetch(inner) => {
            let _ = write!(out, "prefetch ");
            write_expr(out, program, inner);
        }
        HirExprKind::IntLiteral(v) => {
            let _ = write!(out, "{}", v);
        }
        // Rendered as it was written rather than as a number: the number is
        // the target's and does not exist yet at this stage, and printing a
        // placeholder would read as a value the dump had resolved.
        HirExprKind::LayoutQuery(q) => {
            let ty = pretty_type(&program.types, &q.ty);
            match q.field {
                None => {
                    let _ = write!(out, "sizeof<{ty}>()");
                }
                Some(i) => {
                    let _ = write!(out, "offsetof({ty}, #{i})");
                }
            }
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
        HirExprKind::SelfExpr => out.push_str("self"),
        HirExprKind::Field(f) => write_field(out, program, f, "."),
        HirExprKind::SafeField(f) => write_field(out, program, f, "?."),
        HirExprKind::Index(idx) => write_index(out, program, idx),
        HirExprKind::ScopedPath { namespace, name } => {
            let _ = write!(
                out,
                "{}::{}",
                pretty_type_id(&program.types, *namespace),
                name
            );
        }
        HirExprKind::EnumCtor {
            enum_ty,
            variant_index,
            payload,
            ..
        } => {
            let _ = write!(
                out,
                "{}#{}(",
                pretty_type_id(&program.types, *enum_ty),
                variant_index
            );
            for (i, a) in payload.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_expr(out, program, a);
            }
            out.push(')');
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
        HirExprKind::HeapArrayInit { elements, .. } => {
            out.push_str("heap[");
            for (i, el) in elements.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_expr(out, program, el);
            }
            out.push(']');
        }
        HirExprKind::ArrayConcat { segments, .. } => {
            out.push_str("concat[");
            for (i, seg) in segments.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                match seg {
                    HirArraySegment::One(e) => write_expr(out, program, e),
                    HirArraySegment::Spread(e) => {
                        out.push_str("...");
                        write_expr(out, program, e);
                    }
                }
            }
            out.push(']');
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
        HirExprKind::ArrayLen(l) => {
            write_expr(out, program, &l.receiver);
            out.push_str(".length");
        }
        HirExprKind::AddrOf(inner) => {
            out.push('&');
            write_expr(out, program, inner);
        }
        HirExprKind::RefcountInc { inner, .. } => {
            out.push_str("refcount_inc(");
            write_expr(out, program, inner);
            out.push(')');
        }
        HirExprKind::RefcountDec { inner, .. } => {
            out.push_str("refcount_dec(");
            write_expr(out, program, inner);
            out.push(')');
        }
        HirExprKind::ShareOwned(inner) => {
            out.push_str("Shared::wrap(");
            write_expr(out, program, inner);
            out.push(')');
        }
        HirExprKind::TryUnwrapShared(u) => {
            let inner = &u.inner;
            out.push_str("Shared::try_unwrap(");
            write_expr(out, program, inner);
            out.push(')');
        }
        HirExprKind::Downgrade(inner) => {
            out.push_str("Shared::downgrade(");
            write_expr(out, program, inner);
            out.push(')');
        }
        HirExprKind::UpgradeWeak(inner) => {
            out.push_str("Weak::upgrade(");
            write_expr(out, program, inner);
            out.push(')');
        }
        HirExprKind::WeakDec(inner) => {
            out.push_str("weak_dec(");
            write_expr(out, program, inner);
            out.push(')');
        }
        HirExprKind::Cast(c) => {
            write_expr(out, program, &c.expr);
            let _ = write!(out, " as {}", pretty_type(&program.types, &c.to));
        }
        HirExprKind::TypeCheck(t) => {
            write_expr(out, program, &t.expr);
            // `!is` is dumped as the wrapping `LogicalNot`, so the
            // check node itself is always the positive form.
            let _ = write!(out, " is {}", pretty_type_id(&program.types, t.against),);
        }
        HirExprKind::Ternary(c) => write_conditional(out, program, c),
        HirExprKind::Block(b) => {
            // `write_expr` has no indent state, so statements print as a count;
            // the **result** prints in full, because a value-position block is its
            // tail and a reader asking what the block yields is asking about that
            // expression, not how many statements preceded it. An elided tail
            // would read as though the block yielded nothing.
            let _ = write!(out, "{{ {} stmt(s)", b.stmts.len());
            if let Some(result) = b.result.as_deref() {
                out.push_str("; ");
                write_expr(out, program, result);
            }
            out.push_str(" }");
        }
        HirExprKind::Match(m) => {
            out.push_str("match ");
            write_expr(out, program, &m.scrutinee);
            let _ = write!(out, " {{ {} arm(s) }}", m.arms.len());
        }
        HirExprKind::MatchType(m) => {
            let _ = write!(out, "match type <…> {{ {} arm(s) }}", m.arms.len());
        }
        HirExprKind::NullCoalesce(c) => {
            write_expr(out, program, &c.lhs);
            out.push_str(" ?? ");
            write_expr(out, program, &c.rhs);
        }
        HirExprKind::Spawn(spawn) => {
            // The door and the value's fate are what a reader of the dump cannot
            // recover from the call's shape: the three doors take the same node,
            // and nothing in the call says who releases what it returns.
            out.push_str(&spawn.runtime.verb());
            out.push(' ');
            write_expr(out, program, &spawn.call);
            match spawn.result {
                SpawnResult::Handed => {}
                SpawnResult::Discarded(release) => {
                    let _ = write!(out, " [discarded, release {release:?}]");
                }
            }
        }
        HirExprKind::AsyncBlock(b) => {
            let _ = write!(out, "async {{ {} stmt(s) }}", b.stmts.len());
        }
        HirExprKind::Await(a) => {
            let _ = write!(out, "{AWAIT_KEYWORD} ");
            write_expr(out, program, &a.future);
        }
        HirExprKind::HandleIsDone(handle) => {
            out.push_str("is_done(");
            write_expr(out, program, handle);
            out.push(')');
        }
        HirExprKind::HandleIsAlive(handle) => {
            write_expr(out, program, handle);
            let _ = write!(out, ".{IS_ALIVE_METHOD}()");
        }
        HirExprKind::AwaitTimeout(at) => {
            write_expr(out, program, &at.future);
            let _ = write!(out, ".{TIMEOUT_METHOD}(");
            write_expr(out, program, &at.millis);
            out.push(')');
        }
        HirExprKind::CoroCreate(cc) => {
            let _ = write!(out, "coro_create(fn#{}", cc.resume.0);
            for a in &cc.args {
                out.push_str(", ");
                write_expr(out, program, a);
            }
            out.push(')');
        }
        HirExprKind::JoinCreate(jc) => {
            out.push_str("join_create(");
            write_expr(out, program, &jc.futures);
            out.push(')');
        }
        HirExprKind::Lambda(id) => {
            // `HirExprKind::Lambda` carries a `LambdaId` — render it with
            // the same `lambda#` spelling as the `LambdaId(...)` header in
            // the lambdas list so a value links to its body.
            let _ = write!(out, "lambda#{}", id.0);
        }
        HirExprKind::FnValue(fid) => {
            // The address of a top-level function (a hoisted lambda or a
            // named function referenced as a value).
            let _ = write!(out, "fn#{}", fid.0);
        }
        HirExprKind::Closure(c) => {
            // A capturing closure: its hoisted body id and the captured
            // environment tier, so a dump shows both the code and the
            // env-storage decision sema stamped.
            let _ = write!(out, "closure#{}[{:?}](", c.fid.0, c.env_tier);
            for (i, capture) in c.captures.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                let _ = write!(out, "{:?}", capture.source);
            }
            out.push(')');
        }
        HirExprKind::EnvCapture(i) => {
            let _ = write!(out, "env#{}", i);
        }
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
            // user-visible surface `f32x8.splat` etc.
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

fn write_alloc(out: &mut String, program: &HirProgram, kw: &str, a: &HirAllocation) {
    let _ = write!(out, "{} {}(", kw, pretty_type_id(&program.types, a.ty));
    for (i, arg) in a.args.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        write_expr(out, program, arg);
    }
    out.push(')');
}

fn write_arena_alloc(out: &mut String, program: &HirProgram, a: &HirArenaAllocation) {
    let _ = write!(out, "arena {}(", pretty_type_id(&program.types, a.ty));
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

fn write_conditional(out: &mut String, program: &HirProgram, c: &HirConditional) {
    out.push_str("if (");
    write_expr(out, program, &c.cond);
    out.push_str(") { ");
    write_expr(out, program, &c.then_expr);
    out.push_str(" } else { ");
    write_expr(out, program, &c.else_expr);
    out.push_str(" }");
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        AccessBytes, ArithOp, BoundsCheckPolicy, HirBlock, HirLenSource, HirNodeId, HirType,
        IndexSignedness, LambdaId, LocalId, ScalarSignedness,
    };

    use super::*;

    fn prog() -> HirProgram {
        HirProgram::new()
    }

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
    }

    fn s(kind: HirExprKind) -> String {
        expr_to_str(&prog(), &expr(kind))
    }

    #[test]
    fn test_expr_to_str_local_renders_local_slot() {
        assert_eq!(s(HirExprKind::Local(LocalId::new(3))), "local#3");
    }

    #[test]
    fn test_expr_to_str_arith_binary_renders_infix() {
        let e = HirExprKind::ArithBinary(HirArithBinary {
            div: Default::default(),
            signedness: ScalarSignedness::default(),
            op: ArithOp::Mul,
            lhs: Box::new(expr(HirExprKind::IntLiteral(2))),
            rhs: Box::new(expr(HirExprKind::Local(LocalId::new(0)))),
            unified_ty: HirType::I64,
            exactness: Default::default(),
        });
        assert_eq!(s(e), "(2 * local#0)");
    }

    #[test]
    fn test_expr_to_str_lambda_renders_lambda_id() {
        assert_eq!(s(HirExprKind::Lambda(LambdaId::new(5))), "lambda#5");
    }

    #[test]
    fn test_expr_to_str_async_block_renders_stmt_count() {
        let block = HirBlock::new(vec![], Span::dummy());
        assert_eq!(
            s(HirExprKind::AsyncBlock(Box::new(block))),
            "async { 0 stmt(s) }"
        );
    }

    /// A launch names its door and, for a value no consumer narrows, the
    /// release the worker owes it; a handed value carries no fate marker.
    #[test]
    fn test_expr_to_str_spawn_renders_its_door_and_discarded_release() {
        use axle_hir::{AsyncDropKind, HirSpawn, SpawnRuntime};
        let call = || Box::new(expr(HirExprKind::IntLiteral(7)));
        let mut thread = HirSpawn::launch(call(), SpawnRuntime::OsThread);
        thread.set_result(SpawnResult::Discarded(Some(AsyncDropKind::String)));
        let rendered = s(HirExprKind::Spawn(thread));
        assert!(
            rendered.ends_with("7 [discarded, release Some(String)]"),
            "{rendered}"
        );
        assert_eq!(s(HirExprKind::Spawn(HirSpawn::task(call()))), "spawn 7");
    }

    #[test]
    fn test_expr_to_str_error_renders_error_marker() {
        assert_eq!(s(HirExprKind::Error), "<error>");
    }

    #[test]
    fn test_write_lvalue_error_renders_error_marker() {
        let mut out = String::new();
        write_lvalue(&mut out, &prog(), &HirLValue::Error);
        assert_eq!(out, "<lvalue-error>");
    }

    #[test]
    fn test_write_lvalue_index_renders_brackets() {
        let mut out = String::new();
        let lv = HirLValue::Index {
            receiver: Box::new(expr(HirExprKind::Local(LocalId::new(1)))),
            idx: Box::new(expr(HirExprKind::IntLiteral(2))),
            idx_signedness: IndexSignedness::Signed,
            check: BoundsCheckPolicy::Checked,
            len_source: HirLenSource::Unknown,
            bytes: AccessBytes::default(),
        };
        write_lvalue(&mut out, &prog(), &lv);
        assert_eq!(out, "local#1[2]");
    }
}
