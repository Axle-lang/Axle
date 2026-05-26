//! `textDocument/hover` handler.
//!
//! Resolves the cursor to a [`HirNodeId`] via
//! [`SpanIndex::smallest_enclosing`], then walks the HIR to locate
//! the matching [`HirExpr`] and render its type as a markdown block.
//!
//! Only expressions surface — statement nodes don't carry a node id
//! (see `span_index.rs`), and the enclosing expression always
//! reaches the cursor for a well-formed file.

use crate::analysis::Analysis;
use crate::conversions::position_to_offset;
use crate::document::Document;
use axle_hir::ids::TypeId;
use axle_hir::{walk_hir_program, HirExpr, HirExprKind, HirNodeId, HirType, HirVisit};
use tower_lsp::lsp_types::{Hover, HoverContents, MarkupContent, MarkupKind, Position};

/// Compute the hover payload for `position` in `doc`.
pub fn hover_at(doc: &Document, position: Position) -> Option<Hover> {
    let report = doc.report.as_ref()?;
    let analysis = report.analysis.as_ref()?;
    let offset = position_to_offset(&doc.rope, position)?;
    let node = analysis
        .span_index
        .smallest_enclosing(report.source_id, offset)?;
    let expr = find_expr(&analysis.hir, node)?;
    Some(render_hover(&expr, analysis))
}

fn render_hover(expr: &HirExpr, analysis: &Analysis) -> Hover {
    let ty_str = format_type(&expr.ty, &analysis.hir);
    let kind_str = describe_kind(&expr.kind, &analysis.hir);
    let value = format!("```axle\n{}\n```\n\n**{}**", ty_str, kind_str);
    Hover {
        contents: HoverContents::Markup(MarkupContent {
            kind: MarkupKind::Markdown,
            value,
        }),
        range: None,
    }
}

/// Find the `HirExpr` whose `id == target` anywhere in the program.
fn find_expr(hir: &axle_hir::HirProgram, target: HirNodeId) -> Option<HirExpr> {
    let mut finder = ExprFinder {
        target,
        found: None,
    };
    walk_hir_program(&mut finder, hir);
    finder.found
}

struct ExprFinder {
    target: HirNodeId,
    found: Option<HirExpr>,
}

impl HirVisit for ExprFinder {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.found.is_some() {
            return;
        }
        if expr.id == self.target {
            self.found = Some(expr.clone());
            return;
        }
        axle_hir::walk_hir_expr(self, expr);
    }
}

/// Render a `HirType` into its Axle-facing spelling.
pub fn format_type(ty: &HirType, hir: &axle_hir::HirProgram) -> String {
    use HirType::*;
    match ty {
        I8 => "i8".into(),
        I16 => "i16".into(),
        I32 => "i32".into(),
        I64 => "i64".into(),
        F32 => "f32".into(),
        F64 => "f64".into(),
        Bool => "bool".into(),
        Char => "char".into(),
        Unit => "void".into(),
        String => "string".into(),
        ArenaRef(inner, _) => format!("arena<{}>", format_type(inner, hir)),
        // Owning heap pointer is the default — render the bare
        // inner so the spelling matches the source.
        HeapOwned(inner) => format_type(inner, hir),
        HeapShared(inner) => format!("Shared<{}>", format_type(inner, hir)),
        Borrow(inner) => format!("&{}", format_type(inner, hir)),
        Array { elem, size } => match size {
            axle_hir::ty::ArraySize::Static(n) => format!("[{}; {}]", format_type(elem, hir), n),
            axle_hir::ty::ArraySize::Dynamic => format!("[{}]", format_type(elem, hir)),
        },
        Tuple(parts) => {
            let inner: std::vec::Vec<_> = parts.iter().map(|t| format_type(t, hir)).collect();
            format!("({})", inner.join(", "))
        }
        Function(sig) => {
            let params: std::vec::Vec<_> = sig.params.iter().map(|p| format_type(p, hir)).collect();
            let ret = format_type(&sig.return_type, hir);
            let a = if sig.is_async { "async " } else { "" };
            format!("{}fn({}) : {}", a, params.join(", "), ret)
        }
        Future(inner) => format!("Future<{}>", format_type(inner, hir)),
        AsyncFuture(inner) => format!("AsyncFuture<{}>", format_type(inner, hir)),
        Nullable(inner) => format!("{}?", format_type(inner, hir)),
        Range(inner) => format!("Range<{}>", format_type(inner, hir)),
        Vec { elem, lanes } => format!("{}x{}", format_type(elem, hir), lanes),
        Ptr(None) => "ptr".into(),
        Ptr(Some(inner)) => format!("ptr<{}>", format_type(inner, hir)),
        User(id) => user_type_name(*id, hir),
        Error => "<type error>".into(),
        TypeParam(idx) => format!("T{idx}"),
    }
}

fn user_type_name(id: TypeId, hir: &axle_hir::HirProgram) -> String {
    use axle_hir::HirTypeDef::*;
    match hir.types.get(id.0 as usize).map(|(_, d)| d) {
        Some(Struct { name, .. })
        | Some(Class { name, .. })
        | Some(Interface { name, .. })
        | Some(Enum { name, .. })
        | Some(Alias { name, .. }) => name.clone(),
        None => format!("<type#{}>", id.0),
    }
}

/// Human-readable classification of the expression's kind, shown
/// under the type tooltip.
fn describe_kind(kind: &HirExprKind, hir: &axle_hir::HirProgram) -> String {
    use HirExprKind::*;
    match kind {
        IntLiteral(_) => "integer literal".into(),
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
        ScopedPath { namespace, name } => {
            format!(
                "scoped path — {}::{}",
                user_type_name(*namespace, hir),
                name
            )
        }
        This => "self receiver".into(),
        ArithBinary(_) => "arithmetic expression".into(),
        CmpBinary(_) => "comparison expression".into(),
        LogicBinary(_) => "logical expression".into(),
        BitBinary(_) => "bitwise expression".into(),
        RangeBinary(_) => "range expression".into(),
        StringConcat { .. } => "string concatenation".into(),
        Unary(_) => "unary expression".into(),
        Call(call) => describe_call_target(&call.target, hir),
        StackAlloc(_) => "stack allocation".into(),
        ArenaAlloc(_) => "arena allocation".into(),
        HeapAlloc(_) => "heap allocation (own)".into(),
        SharedAlloc(_) => "shared allocation (refcounted)".into(),
        MallocArray(_) => "malloc'd array".into(),
        StructInit(s) => format!("struct literal — {}", user_type_name(s.ty, hir)),
        ArrayInit(_) => "array literal".into(),
        ArrayRepeat { .. } => "repeated array literal".into(),
        TupleInit(_) => "tuple literal".into(),
        TupleAccess { index, .. } => format!("tuple element access (`.{index}`)"),
        Block(_) => "block expression".into(),
        If(_) => "if expression".into(),
        Ternary(_) => "ternary expression".into(),
        Match(_) => "match expression".into(),
        Assign(_) => "assignment".into(),
        Compound(_) => "compound assignment".into(),
        IncDec(_) => "increment / decrement".into(),
        Deref(_) => "dereference".into(),
        AddrOf(_) => "address-of".into(),
        RefcountInc { .. } => "refcount increment (compiler-inserted)".into(),
        RefcountDec { .. } => "refcount decrement (compiler-inserted)".into(),
        ShareOwned(_) => "Shared::wrap(own) — own → Shared transition".into(),
        TryUnwrapShared(_) => "Shared::try_unwrap → Nullable<own>".into(),
        Cast(_) => "cast".into(),
        TypeCheck(_) => "runtime type check".into(),
        Spawn(_) => "spawn".into(),
        AsyncBlock(_) => "async block".into(),
        Await(_) => "await".into(),
        Lambda(_) => "lambda expression".into(),
        NullCoalesce(_) => "null-coalesce (`??`)".into(),
        Error => "error-recovery placeholder".into(),
    }
}

fn describe_call_target(target: &axle_hir::HirCallTarget, hir: &axle_hir::HirProgram) -> String {
    use axle_hir::HirCallTarget::*;
    match target {
        Function(id) => hir
            .functions
            .get(id.0 as usize)
            .map(|f| format!("call — fn {}", f.name))
            .unwrap_or_else(|| "call — fn <unknown>".into()),
        Method { class, .. } => format!("call — method on {}", user_type_name(*class, hir)),
        Builtin(_) => "call — builtin".into(),
        Constructor(id) => format!("call — constructor {}", user_type_name(*id, hir)),
        VectorBuiltin { elem, lanes, op } => {
            format!("call — SIMD {:?}x{} {:?}", elem, lanes, op)
        }
        Lambda(_) => "call — lambda".into(),
        Import(_) => "call — imported symbol".into(),
    }
}
