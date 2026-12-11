//! Human-readable classification of an HIR expression's kind.
//!
//! The role line shown under a hover's type fence (`*local binding*`,
//! `*arithmetic expression*`, …). Exhaustive over [`HirExprKind`] so a new
//! variant breaks the build until it is classified here.
//!
//! Entry invariant: a resolved [`HirExpr`] kind from the analysed HIR.
//! Exit invariant: a short, source-flavoured label string.

use axle_common::abi::stdlib_naming;
use axle_hir_core::tables::builtins;

use axle_hir::expr::{HirCallTarget, HirExprKind};

use crate::hover::hover_docs::DocCtx;
use crate::hover::render;

impl DocCtx<'_> {
    /// Human-readable classification of the expression's kind, shown
    /// under the type tooltip.
    pub(super) fn describe_kind(&self, kind: &HirExprKind) -> String {
        let hir = self.hir;
        use HirExprKind::*;
        match kind {
            // The editor runs sema with the optional transforms off, so this
            // never reaches a hover in practice — described rather than left
            // unhandled, because "never in practice" is not a compile-time fact.
            Prefetch(_) => "cache prefetch".into(),
            IntLiteral(_) => "integer literal".into(),
            // Named by what the reader wrote, not by the `i64` it becomes: the
            // hover is read beside the source, where "integer literal" would
            // describe something the source does not contain.
            LayoutQuery(q) if q.field.is_none() => "type size".into(),
            LayoutQuery(_) => "field offset".into(),
            FloatLiteral(_) => "float literal".into(),
            BoolLiteral(_) => "bool literal".into(),
            CharLiteral(_) => "char literal".into(),
            StringLiteral(_) => "string literal".into(),
            NullLiteral => "null literal".into(),
            Local(_) => "local binding".into(),
            Param(_) => "parameter".into(),
            Global(_) => "global binding".into(),
            Field(_) => "field access".into(),
            SafeField(_) => "safe field access (`?.`)".into(),
            Index(_) => "index expression".into(),
            ArrayLen(_) => "array length".into(),
            ScopedPath { namespace, name } => {
                format!(
                    "scoped path — {}::{}",
                    render::render_type_id(hir, *namespace),
                    name
                )
            }
            EnumCtor { .. } => "enum variant".into(),
            SelfExpr => "self receiver".into(),
            ArithBinary(_) => "arithmetic expression".into(),
            CmpBinary(_) => "comparison expression".into(),
            LogicBinary(_) => "logical expression".into(),
            BitBinary(_) => "bitwise expression".into(),
            RangeBinary(_) => "range expression".into(),
            StringConcat { .. } => "string concatenation".into(),
            Unary(_) => "unary expression".into(),
            Call(call) => self.describe_call_target(&call.target),
            StackAlloc(_) => "stack allocation".into(),
            ArenaAlloc(_) => "arena allocation".into(),
            HeapAlloc(_) => "heap allocation (own)".into(),
            SharedAlloc(_) => "shared allocation (refcounted)".into(),
            NewArray(_) => "array allocation".into(),
            StructInit(s) => format!("struct literal — {}", render::render_type_id(hir, s.ty)),
            ArrayInit(_) => "array literal".into(),
            HeapArrayInit { .. } => "dynamic array literal".into(),
            ArrayConcat { .. } => "array concatenation".into(),
            ArrayRepeat { .. } => "repeated array literal".into(),
            TupleInit(_) => "tuple literal".into(),
            TupleAccess { index, .. } => format!("tuple element access (`.{index}`)"),
            Block(_) => "block expression".into(),
            Ternary(_) => "ternary expression".into(),
            Match(_) => "match expression".into(),
            MatchType(_) => "match type (compile-time type switch)".into(),
            Assign(_) => "assignment".into(),
            Compound(_) => "compound assignment".into(),
            IncDec(_) => "increment / decrement".into(),
            Deref(_) => "dereference".into(),
            AddrOf(_) => "address-of".into(),
            RefcountInc { .. } => "refcount increment (compiler-inserted)".into(),
            RefcountDec { .. } => "refcount decrement (compiler-inserted)".into(),
            ShareOwned(_) => "share own — own → Shared transition".into(),
            TryUnwrapShared(_) => "unshare → Nullable<own>".into(),
            Downgrade(_) => "downgrade → Weak".into(),
            UpgradeWeak(_) => "upgrade → Nullable<Shared>".into(),
            WeakDec(_) => "weak decrement (compiler-inserted)".into(),
            Cast(_) => "cast".into(),
            TypeCheck(_) => "runtime type check".into(),
            Spawn(_) => "spawn".into(),
            AsyncBlock(_) => "async block".into(),
            Await(_) => "await".into(),
            HandleIsDone(_) => "handle readiness peek".into(),
            HandleIsAlive(_) => "handle liveness peek".into(),
            AwaitTimeout(_) => "await with deadline".into(),
            CoroCreate(_) => "async call (coroutine creation)".into(),
            JoinCreate(_) => "join of futures (Async::all)".into(),
            Lambda(_) => "lambda expression".into(),
            FnValue(_) => "function value".into(),
            Closure(_) => "closure (captures by value)".into(),
            EnvCapture(_) => "captured variable".into(),
            NullCoalesce(_) => "null-coalesce (`??`)".into(),
            Error => "error-recovery placeholder".into(),
        }
    }

    fn describe_call_target(&self, target: &HirCallTarget) -> String {
        let hir = self.hir;
        use HirCallTarget::*;
        match target {
            Function(id) => hir
                .functions
                .get(id.0 as usize)
                .map(|f| format!("call — fn {}", f.name))
                .unwrap_or_else(|| "call — fn <unknown>".into()),
            Method { class, .. } => {
                format!("call — method on {}", render::render_type_id(hir, *class))
            }
            TraitMethod { trait_id, .. } => format!(
                "call — trait method on {}",
                render::render_type_id(hir, *trait_id)
            ),
            Builtin(id) => match builtins::name_for(*id) {
                Some(n) => format!(
                    "builtin `{}`",
                    n.strip_prefix(stdlib_naming::INTERNAL_PREFIX).unwrap_or(n)
                ),
                None => "builtin".into(),
            },
            Constructor(id) => {
                format!("call — constructor {}", render::render_type_id(hir, *id))
            }
            VectorBuiltin { shape, op } => {
                format!("call — SIMD {}.{}", shape.name(), op.method_name())
            }
            Indirect(_) => "call — indirect (function value)".into(),
            Import(_) => "call — imported symbol".into(),
        }
    }
}
