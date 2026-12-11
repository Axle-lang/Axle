//! Occurrence collection for every non-type [`RefTarget`]: one HIR walk that
//! decides which expressions are a use of the target.
//!
//! The walk reads each shape that can *spell* the target's name: a local, a
//! parameter, a direct or method call (its callee span), a function used as a
//! value, a field access, a struct-literal field label, and a binding captured by
//! a lambda. A capture is rewritten by sema into an `EnvCapture(index)` read
//! inside the hoisted lambda function, so [`ClosureEnvs`] maps it back to the
//! enclosing binding through the closure expression's capture list.
//!
//! Entry: a target and the program. Exit: use-site spans; every span is meant to
//! be exactly the identifier, and the rename edit plan re-verifies that against
//! the text rather than trusting it.

use std::collections::HashMap;

use axle_diagnostics::Span;
use axle_hir::expr::{CaptureSource, HirCallTarget, HirExpr, HirExprKind, HirFieldInit};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::visitor::{walk_hir_expr, walk_hir_function, walk_hir_program, HirVisit};
use axle_hir_core::ids::{FunctionId, TypeId};
use axle_lexer::Token;

use super::references::RefTarget;
use super::unit_view::UnitView;

/// Closures keyed by the hoisted function that carries their body.
#[derive(Default)]
pub(crate) struct ClosureEnvs {
    created: HashMap<FunctionId, CreatedClosure>,
}

/// Where a closure was built and what each environment slot captures.
struct CreatedClosure {
    creator: FunctionId,
    sources: Vec<CaptureSource>,
}

impl ClosureEnvs {
    /// Every closure expression of the program, found in one walk.
    pub(crate) fn of(hir: &HirProgram) -> Self {
        let mut scan = EnvScan {
            envs: Self::default(),
            current_fn: None,
        };
        walk_hir_program(&mut scan, hir);
        scan.envs
    }

    /// The enclosing binding that environment slot `index` of the closure body
    /// `inside` captures. `None` for an unknown function or slot, and for a
    /// captured `self`, which is no renameable binding.
    pub(crate) fn captured_by(&self, inside: FunctionId, index: u32) -> Option<RefTarget> {
        let created = self.created.get(&inside)?;
        let source = created.sources.get(usize::try_from(index).ok()?)?;
        match source {
            CaptureSource::Local(local) => Some(RefTarget::Local {
                fn_id: created.creator,
                local: *local,
            }),
            CaptureSource::Param(param) => Some(RefTarget::Param {
                fn_id: created.creator,
                param: *param,
            }),
            CaptureSource::SelfRecv => None,
        }
    }
}

struct EnvScan {
    envs: ClosureEnvs,
    current_fn: Option<FunctionId>,
}

impl HirVisit for EnvScan {
    fn visit_function(&mut self, f: &HirFunction) {
        let prev = self.current_fn.replace(f.id);
        walk_hir_function(self, f);
        self.current_fn = prev;
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let (HirExprKind::Closure(closure), Some(creator)) = (&expr.kind, self.current_fn) {
            self.envs.created.insert(
                closure.fid,
                CreatedClosure {
                    creator,
                    sources: closure.captures.iter().map(|c| c.source).collect(),
                },
            );
        }
        walk_hir_expr(self, expr);
    }
}

impl RefTarget {
    /// The use sites of the target (declaration excluded), in walk order.
    ///
    /// `name` is the target's spelling; it locates a struct-literal field label,
    /// whose init span covers the whole `label : value`.
    pub(crate) fn uses_in(&self, unit: &UnitView<'_>, name: Option<&str>) -> Vec<Span> {
        let envs = match *self {
            RefTarget::Local { .. } | RefTarget::Param { .. } => ClosureEnvs::of(unit.hir),
            RefTarget::Function(_)
            | RefTarget::Method { .. }
            | RefTarget::Field { .. }
            | RefTarget::Type(_) => ClosureEnvs::default(),
        };
        let mut collector = Collector {
            target: *self,
            name,
            spans: Vec::new(),
            current_fn: None,
            unit: *unit,
            envs,
        };
        walk_hir_program(&mut collector, unit.hir);
        collector.spans
    }
}

impl UnitView<'_> {
    /// The initialiser spans written in shorthand (`Vec3 { x, y }`), where the
    /// field label and the value binding are one and the same token. A rename of
    /// either half must split that token into `label: value`, which is why the
    /// edit plan needs to know which spans are such tokens.
    pub(crate) fn shorthand_init_spans(&self) -> Vec<Span> {
        let mut scan = ShorthandScan {
            unit: *self,
            spans: Vec::new(),
        };
        walk_hir_program(&mut scan, self.hir);
        scan.spans
    }
}

struct ShorthandScan<'a> {
    unit: UnitView<'a>,
    spans: Vec<Span>,
}

impl ShorthandScan<'_> {
    /// Whether `field` of a literal of `ty` was written without a colon.
    ///
    /// The long form always carries a colon, so a lone identifier token spelled
    /// as the field is the shorthand. The copy a sema pass synthesises for a
    /// struct assignment stamps every field with the copied place's span and
    /// reads each one through a field access; the access is what rules those
    /// out when the place happens to be named like a field.
    fn is_shorthand(&self, ty: TypeId, field: &HirFieldInit) -> bool {
        let reads_a_field = matches!(
            field.value.kind,
            HirExprKind::Field(_) | HirExprKind::SafeField(_)
        );
        let declared = self
            .unit
            .hir
            .types
            .get(ty.0 as usize)
            .and_then(|(_, def)| def.declared_fields().get(field.index as usize))
            .map(|declared| declared.name.as_str());
        let tokens: Vec<_> = self
            .unit
            .tokens_in(
                field.span.source(),
                field.span.start() as usize,
                field.span.end() as usize,
            )
            .into_iter()
            .filter(|t| !matches!(t.token, Token::Eof))
            .collect();
        match (tokens.as_slice(), declared) {
            ([only], Some(declared)) => {
                !reads_a_field && matches!(&only.token, Token::Identifier(n) if n == declared)
            }
            _ => false,
        }
    }
}

impl HirVisit for ShorthandScan<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::StructInit(init) = &expr.kind {
            let shorthand = init
                .fields
                .iter()
                .filter(|field| self.is_shorthand(init.ty, field))
                .map(|field| field.span)
                .collect::<Vec<_>>();
            self.spans.extend(shorthand);
        }
        walk_hir_expr(self, expr);
    }
}

struct Collector<'a> {
    target: RefTarget,
    name: Option<&'a str>,
    spans: Vec<Span>,
    current_fn: Option<FunctionId>,
    unit: UnitView<'a>,
    envs: ClosureEnvs,
}

impl HirVisit for Collector<'_> {
    fn visit_function(&mut self, f: &HirFunction) {
        let prev = self.current_fn.replace(f.id);
        walk_hir_function(self, f);
        self.current_fn = prev;
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        match (&self.target, &expr.kind) {
            (RefTarget::Local { fn_id, local }, HirExprKind::Local(lid))
                if self.current_fn == Some(*fn_id) && lid == local =>
            {
                self.spans.push(expr.span);
            }
            (RefTarget::Param { fn_id, param }, HirExprKind::Param(pid))
                if self.current_fn == Some(*fn_id) && pid == param =>
            {
                self.spans.push(expr.span);
            }
            (RefTarget::Local { .. } | RefTarget::Param { .. }, HirExprKind::EnvCapture(index)) => {
                let captured = self
                    .current_fn
                    .and_then(|inside| self.envs.captured_by(inside, *index));
                if captured == Some(self.target) {
                    self.spans.push(expr.span);
                }
            }
            (RefTarget::Function(fid), HirExprKind::Call(call)) => {
                if matches!(call.target, HirCallTarget::Function(cid) if cid == *fid) {
                    // The callee identifier span only — not `expr.span`,
                    // which spans the whole `f(args)` call.
                    self.spans.push(call.callee_span);
                }
            }
            (RefTarget::Function(fid), HirExprKind::FnValue(value)) if value == fid => {
                self.spans.push(expr.span);
            }
            (RefTarget::Method { class, method }, HirExprKind::Call(call)) => {
                if matches!(call.target, HirCallTarget::Method { class: c, method: m } if c == *class && m == *method)
                {
                    self.spans.push(call.callee_span);
                }
            }
            (RefTarget::Field { origin, index }, HirExprKind::Field(fe))
            | (RefTarget::Field { origin, index }, HirExprKind::SafeField(fe))
                if fe.origin == *origin && fe.index == *index =>
            {
                let name_span = self.field_name_span(expr.span);
                self.spans.push(name_span);
            }
            (RefTarget::Field { origin, index }, HirExprKind::StructInit(init))
                if init.ty == *origin =>
            {
                let labels: Vec<Span> = init
                    .fields
                    .iter()
                    .filter(|field| field.index == *index)
                    .filter_map(|field| self.label_span(field.span))
                    .collect();
                self.spans.extend(labels);
            }
            _ => {}
        }
        walk_hir_expr(self, expr);
    }
}

impl Collector<'_> {
    /// The `.field` identifier of an access span `receiver.field`: the last
    /// identifier token in it. The whole access span when none lexes, which the
    /// edit plan then refuses instead of rewriting.
    fn field_name_span(&self, access: Span) -> Span {
        let tokens = self.unit.tokens_in(
            access.source(),
            access.start() as usize,
            access.end() as usize,
        );
        tokens
            .iter()
            .rev()
            .find(|t| matches!(&t.token, Token::Identifier(_)))
            .map_or(access, |t| t.span)
    }

    /// The label of a struct-literal field initialiser, when the init span
    /// starts with an identifier spelled as the field. A defaulted field's init
    /// carries the default value's span instead, which starts with no such
    /// token and so yields no label.
    fn label_span(&self, init: Span) -> Option<Span> {
        let name = self.name?;
        let tokens = self
            .unit
            .tokens_in(init.source(), init.start() as usize, init.end() as usize);
        let first = tokens.first()?;
        match &first.token {
            Token::Identifier(label) if label == name => Some(first.span),
            _ => None,
        }
    }
}
