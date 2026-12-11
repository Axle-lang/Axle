//! The locals a `for-of` desugar writes for itself.
//!
//! # Pipeline role
//!
//! Both desugars — the array's counted loop and the protocol's `while` — park a
//! computed value in a local of their own and declare the element binding with a
//! plain `let`. [`LoopLocal`] is that one description: a name, a type, a
//! mutability and a span, which register the local on the function and write
//! its declaration, so the two paths cannot disagree about how a loop-written
//! local is made.
//!
//! The names are the [`naming`] loop constants, all under the synthetic prefix:
//! one convention, which `naming::is_internal` recognises and no source
//! identifier can spell.

use axle_diagnostics::Span;
use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::LocalRole;

use axle_ast::declaration::Mutability;
use axle_hir::expr::HirExpr;
use axle_hir::program::HirLocal;
use axle_hir::stmt::{HirStmt, HirStmtKind, HirVariableDecl};

use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::scope::{Symbol, SymbolKind};

/// One local a loop desugar declares.
pub(super) struct LoopLocal<'a> {
    name: &'a str,
    ty: HirType,
    mutability: Mutability,
    span: Span,
}

impl<'a> LoopLocal<'a> {
    /// A local nothing writes after its declaration.
    pub(super) fn immutable(name: &'a str, ty: HirType, span: Span) -> Self {
        Self {
            name,
            ty,
            mutability: Mutability::Immutable,
            span,
        }
    }

    /// A local the loop's own calls advance (`next` on a held iterator).
    pub(super) fn mutable(name: &'a str, ty: HirType, span: Span) -> Self {
        Self {
            mutability: Mutability::Mutable,
            ..Self::immutable(name, ty, span)
        }
    }

    /// Allocate the local and record it on the function. Loop HIR refers to it
    /// by id.
    pub(super) fn register(&self, ctx: &mut LowerCtx) -> LocalId {
        self.register_in_role(ctx, LocalRole::Binding)
    }

    /// [`Self::register`] for a local a later pass must tell apart from an
    /// author's binding.
    pub(super) fn register_in_role(&self, ctx: &mut LowerCtx, role: LocalRole) -> LocalId {
        let id = ctx.alloc_local_id();
        let mut local = HirLocal::new(id, self.name.to_string(), self.ty.clone(), self.span);
        local.set_role(role);
        ctx.fn_ctx.current_locals.push(local);
        id
    }

    /// [`Self::register`], and bind the name in the current scope frame so the
    /// loop's synthetic AST can name it.
    pub(super) fn register_nameable(&self, ctx: &mut LowerCtx) -> LocalId {
        let id = self.register(ctx);
        ctx.fn_ctx.scope.declare(
            self.name.to_string(),
            Symbol {
                kind: SymbolKind::Local(id),
                ty: self.ty.clone(),
                mutability: self.mutability.clone(),
            },
        );
        id
    }

    /// `let <name> : <ty> = <init>;` for the local `local` stands for.
    pub(super) fn declaration(&self, local: LocalId, init: Option<HirExpr>) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local,
                name: self.name.to_string(),
                ty: self.ty.clone(),
                init,
                mutability: self.mutability.clone(),
            }),
            self.span,
        )
    }
}
