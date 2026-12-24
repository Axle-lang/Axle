//! Human-readable classification of an HIR expression's kind.
//!
//! The role line shown under a hover's type fence (`*local binding*`,
//! `*arithmetic expression*`, …). Exhaustive over [`HirExprKind`] so a new
//! variant breaks the build until it is classified here.
//!
//! Entry invariant: a resolved [`HirExpr`] kind from the analysed HIR.
//! Exit invariant: a short, source-flavoured label string.

use axle_hir::expr::{HirCallTarget, HirExprKind};

use crate::hover::hover_docs::DocCtx;
use crate::hover::render;

impl DocCtx<'_> {
    /// Human-readable classification of the expression's kind, shown
    /// under the type tooltip.
    pub(super) fn describe_kind(&self, kind: &HirExprKind) -> String {
        let hir = self.hir();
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
            SelfExpr => "receiver".into(),
            ArithBinary(_) => "arithmetic expression".into(),
            CmpBinary(_) => "comparison expression".into(),
            LogicBinary(_) => "logical expression".into(),
            BitBinary(_) => "bitwise expression".into(),
            RangeBinary(_) => "range expression".into(),
            StringConcat { .. } => "string concatenation".into(),
            Unary(_) => "unary expression".into(),
            Call(call) => self.describe_call_target(&call.target),
            StackAlloc(_) | ArenaAlloc(_) | HeapAlloc(_) => "new object".into(),
            SharedAlloc(_) => "new shared object".into(),
            NewArray(_) => "new array".into(),
            StructInit(s) => format!("struct literal — {}", render::render_type_id(hir, s.ty)),
            ArrayInit(_) => "array literal".into(),
            HeapArrayInit { .. } => "array literal".into(),
            ArrayConcat { .. } => "array concatenation".into(),
            ArrayRepeat { .. } => "repeated array literal".into(),
            TupleInit(_) => "tuple literal".into(),
            TupleAccess { index, .. } => format!("tuple element access (`.{index}`)"),
            Block(_) => "block expression".into(),
            Ternary(_) => "ternary expression".into(),
            Match(_) => "match expression".into(),
            MatchType(_) => "match on a type".into(),
            Assign(_) => "assignment".into(),
            Compound(_) => "compound assignment".into(),
            IncDec(_) => "increment / decrement".into(),
            Deref(_) => "dereference".into(),
            AddrOf(_) => "address-of".into(),
            RefcountInc { .. } => "one more holder (written by the compiler)".into(),
            RefcountDec { .. } => "one holder less (written by the compiler)".into(),
            ShareOwned(_) => "owned value made shared".into(),
            TryUnwrapShared(_) => {
                "shared value taken back, `null` while another holder remains".into()
            }
            Downgrade(_) => "weak reference".into(),
            UpgradeWeak(_) => "weak reference read, `null` once the value is released".into(),
            WeakDec(_) => "one weak holder less (written by the compiler)".into(),
            Cast(_) => "cast".into(),
            TypeCheck(_) => "runtime type check".into(),
            Spawn(_) => "spawn".into(),
            Await(_) => "await".into(),
            HandleIsDone(_) => "whether the task has finished".into(),
            HandleIsAlive(_) => "whether the task still runs".into(),
            AwaitTimeout(_) => "await with deadline".into(),
            CoroCreate(_) => "coroutine creation".into(),
            JoinCreate(_) => "one future for several".into(),
            FnValue(_) => "function value".into(),
            Closure(_) => "closure".into(),
            EnvCapture(_) => "captured variable".into(),
            NullCoalesce(_) => "null-coalesce (`??`)".into(),
            Error => "error-recovery placeholder".into(),
        }
    }

    /// What is called, when no signature could be shown for it.
    fn describe_call_target(&self, target: &HirCallTarget) -> String {
        match target {
            HirCallTarget::Constructor(id) => {
                format!(
                    "constructor of `{}`",
                    render::render_type_id(self.hir(), *id)
                )
            }
            HirCallTarget::Indirect(_) => "call of a function value".into(),
            HirCallTarget::Function(_)
            | HirCallTarget::Method { .. }
            | HirCallTarget::TraitMethod { .. }
            | HirCallTarget::Builtin(_)
            | HirCallTarget::VectorBuiltin { .. }
            | HirCallTarget::Import(_) => "call".into(),
        }
    }
}
