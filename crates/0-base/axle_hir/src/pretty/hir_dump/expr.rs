//! Expression-side pretty-printing for [`super::pretty_hir`].

use std::fmt::Write;

use axle_hir_core::naming::{AWAIT_KEYWORD, IS_ALIVE_METHOD, TIMEOUT_METHOD};
use axle_hir_core::verdict::SpawnResult;

use crate::expr::{HirArraySegment, HirExpr, HirExprKind};
use crate::program::HirProgram;

use super::forms::{
    write_alloc, write_arena_alloc, write_arith, write_assign, write_bit, write_call, write_cmp,
    write_compound, write_conditional, write_field, write_incdec, write_index, write_logic,
    write_new_array, write_range, write_struct_init, write_unary,
};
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
        HirExprKind::NewArray(m) => write_new_array(out, program, m),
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
            out.push_str("share ");
            write_expr(out, program, inner);
        }
        HirExprKind::TryUnwrapShared(u) => {
            let inner = &u.inner;
            out.push_str("unshare ");
            write_expr(out, program, inner);
        }
        HirExprKind::Downgrade(inner) => {
            out.push_str("downgrade ");
            write_expr(out, program, inner);
        }
        HirExprKind::UpgradeWeak(inner) => {
            out.push_str("upgrade ");
            write_expr(out, program, inner);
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
            let _ = write!(out, "{AWAIT_KEYWORD} ");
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

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LambdaId, LocalId};
    use axle_hir_core::ops::ArithOp;
    use axle_hir_core::ty::{HirType, ScalarSignedness};
    use axle_hir_core::verdict::{AccessBytes, BoundsCheckPolicy, HirLenSource, IndexSignedness};

    use crate::expr::{HirArithBinary, HirLValue};
    use crate::stmt::HirBlock;

    use super::super::forms::write_lvalue;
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
        use axle_hir_core::verdict::{AsyncDropKind, SpawnRuntime};

        use crate::expr::HirSpawn;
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
            check: axle_hir_core::stamp::Stamped::conservative(BoundsCheckPolicy::Checked),
            len_source: HirLenSource::Unknown,
            bytes: AccessBytes::default(),
        };
        write_lvalue(&mut out, &prog(), &lv);
        assert_eq!(out, "local#1[2]");
    }
}
