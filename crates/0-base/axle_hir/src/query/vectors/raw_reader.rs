//! Which functions are raw readers: a body that is one read of a scalar through
//! its `i64` address argument, and nothing else.
//!
//! Entry: a function, or a whole program. Exit: the element the function
//! reads, or `None`; and the [`RawReaders`] table of a program.
//!
//! Which way the refusals run: a function not recognised is called as written,
//! which is always correct, while a function taken for a reader that does more
//! than read would have that work dropped by a gather.

use std::collections::HashMap;

use axle_hir_core::ids::{FunctionId, ParamId};
use axle_hir_core::ty::HirType;
use axle_hir_core::vector::VectorElem;

use crate::expr::{HirExpr, HirExprKind};
use crate::program::{HirFunction, HirProgram};
use crate::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};

/// The functions of a program that do nothing but read one scalar through their
/// `i64` address argument, with the element each one reads.
#[derive(Debug, Default)]
pub struct RawReaders {
    pub(super) elements: HashMap<FunctionId, VectorElem>,
}

impl RawReaders {
    /// Every function of `program` that [`HirFunction::raw_read_element`]
    /// recognises.
    pub fn found_in(program: &HirProgram) -> Self {
        let elements = program
            .functions
            .iter()
            .filter_map(|f| Some((f.id, f.raw_read_element()?)))
            .collect();
        Self { elements }
    }

    /// `true` when no function of the program is such a reader, so no list can
    /// be a raw gather and the walk can be skipped.
    pub fn is_empty(&self) -> bool {
        self.elements.is_empty()
    }

    /// The element `callee` reads, when it is a reader.
    pub fn element_read_by(&self, callee: FunctionId) -> Option<VectorElem> {
        self.elements.get(&callee).copied()
    }
}

impl HirFunction {
    /// The element this function reads, when its whole body is one read of that
    /// element through its only argument: `fn f(addr : i64) : T { let p = addr
    /// as ptr<T>; return *p; }`, with or without the `let` and however many
    /// statement blocks (an `unsafe` block among them) wrap the statements.
    ///
    /// Anything else answers `None`: a second parameter, a throwing or native or
    /// async body, an element that is not a vector lane, or a read that is not of
    /// the returned type through the parameter itself.
    pub fn raw_read_element(&self) -> Option<VectorElem> {
        if !self.may_be_copied_into_call_site() || !self.throws.is_empty() {
            return None;
        }

        let [parameter] = self.params.as_slice() else {
            return None;
        };

        if parameter.ty != HirType::I64 {
            return None;
        }

        let element = VectorElem::from_hir_type(&self.return_type)?;
        let mut statements = Vec::new();
        self.body.splice_statements_into(&mut statements)?;
        let (declaration, returned) = match statements.as_slice() {
            [only] => (None, only.returned_value()?),
            [first, second] => (Some(first.as_variable_decl()?), second.returned_value()?),
            _ => return None,
        };

        let HirExprKind::Deref(pointer) = &returned.kind else {
            return None;
        };

        let pointer: &HirExpr = pointer;
        if returned.ty != element.to_hir_type() {
            return None;
        }

        let address_cast = match declaration {
            Some(declaration) => declaration.initialiser_read_through(pointer)?,
            None => pointer,
        };
        address_cast
            .is_cast_of_parameter_to_pointer(parameter.id, element)
            .then_some(element)
    }
}

impl HirBlock {
    /// Append this block's statements to `out`, replacing every statement-position
    /// block among them by its own statements. `None` when a block yields a
    /// value: splicing it would drop the value.
    fn splice_statements_into<'a>(&'a self, out: &mut Vec<&'a HirStmt>) -> Option<()> {
        if self.result.is_some() {
            return None;
        }

        for statement in &self.stmts {
            if let HirStmtKind::Block(inner) = &statement.kind {
                inner.splice_statements_into(out)?;
                continue;
            }

            if let HirStmtKind::Expression(expr) = &statement.kind {
                if let HirExprKind::Block(inner) = &expr.kind {
                    inner.splice_statements_into(out)?;
                    continue;
                }
            }
            out.push(statement);
        }

        Some(())
    }
}

impl HirStmt {
    /// The value of a `return <expr>;`, when this statement is one.
    fn returned_value(&self) -> Option<&HirExpr> {
        let HirStmtKind::Return(value) = &self.kind else {
            return None;
        };
        value.as_ref()
    }
}

impl HirVariableDecl {
    /// The initialiser of this binding, when `pointer` reads exactly it.
    fn initialiser_read_through(&self, pointer: &HirExpr) -> Option<&HirExpr> {
        let HirExprKind::Local(read) = &pointer.kind else {
            return None;
        };

        if *read != self.local {
            return None;
        }
        self.init.as_ref()
    }
}

impl HirExpr {
    /// `true` when this is `parameter as ptr<element>`.
    fn is_cast_of_parameter_to_pointer(&self, parameter: ParamId, element: VectorElem) -> bool {
        let HirExprKind::Cast(cast) = &self.kind else {
            return false;
        };

        let reads_parameter =
            matches!(cast.expr.kind, HirExprKind::Param(read) if read == parameter);
        let to_element_pointer = cast.to == HirType::Ptr(Some(Box::new(element.to_hir_type())));
        reads_parameter && to_element_pointer
    }
}

#[cfg(test)]
mod tests {
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::ops::CastKind;

    use super::*;
    use crate::expr::HirCastExpr;
    use crate::program::HirParameter;

    const READER: u32 = 7;
    const OPAQUE: u32 = 9;

    fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    fn parameter(ty: HirType) -> HirParameter {
        HirParameter {
            id: ParamId::new(0),
            name: "addr".into(),
            ty,
            span: Span::dummy(),
            ..Default::default()
        }
    }

    fn pointer_type() -> HirType {
        HirType::Ptr(Some(Box::new(HirType::U32)))
    }

    fn address_cast() -> HirExpr {
        expr(
            pointer_type(),
            HirExprKind::Cast(HirCastExpr {
                expr: Box::new(expr(HirType::I64, HirExprKind::Param(ParamId::new(0)))),
                to: pointer_type(),
                kind: CastKind::Reinterpret,
                narrowing_fit: Default::default(),
                signedness: Default::default(),
            }),
        )
    }

    fn statement(kind: HirStmtKind) -> HirStmt {
        HirStmt::new(kind, Span::dummy())
    }

    fn binding(local: u32) -> HirStmt {
        statement(HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(local),
            name: "word".into(),
            ty: pointer_type(),
            init: Some(address_cast()),
            mutability: Mutability::Mutable,
        }))
    }

    fn return_deref_of(pointer: HirExpr) -> HirStmt {
        statement(HirStmtKind::Return(Some(expr(
            HirType::U32,
            HirExprKind::Deref(Box::new(pointer)),
        ))))
    }

    fn word_reader(statements: Vec<HirStmt>, params: Vec<HirParameter>) -> HirFunction {
        HirFunction {
            id: FunctionId::new(READER),
            name: "readWord".into(),
            params,
            return_type: HirType::U32,
            body: HirBlock::new(statements, Span::dummy()),
            span: Span::dummy(),
            ..Default::default()
        }
    }

    #[test]
    fn test_raw_read_element_accepts_a_let_and_a_return_inside_an_unsafe_block() {
        let local = expr(pointer_type(), HirExprKind::Local(LocalId::new(1)));
        let unsafe_block = statement(HirStmtKind::Block(HirBlock::new(
            vec![binding(1), return_deref_of(local)],
            Span::dummy(),
        )));
        let function = word_reader(vec![unsafe_block], vec![parameter(HirType::I64)]);
        assert_eq!(function.raw_read_element(), Some(VectorElem::U32));
    }

    #[test]
    fn test_raw_read_element_accepts_the_cast_read_in_place() {
        let function = word_reader(
            vec![return_deref_of(address_cast())],
            vec![parameter(HirType::I64)],
        );
        assert_eq!(function.raw_read_element(), Some(VectorElem::U32));
    }

    #[test]
    fn test_raw_read_element_refuses_a_read_through_another_binding() {
        let stray = expr(pointer_type(), HirExprKind::Local(LocalId::new(2)));
        let function = word_reader(
            vec![binding(1), return_deref_of(stray)],
            vec![parameter(HirType::I64)],
        );
        assert_eq!(function.raw_read_element(), None);
    }

    #[test]
    fn test_raw_read_element_refuses_a_second_parameter_and_a_non_address_parameter() {
        let body = || vec![return_deref_of(address_cast())];
        let two = word_reader(
            body(),
            vec![parameter(HirType::I64), parameter(HirType::I64)],
        );
        assert_eq!(two.raw_read_element(), None);
        let narrow = word_reader(body(), vec![parameter(HirType::I32)]);
        assert_eq!(narrow.raw_read_element(), None);
    }

    #[test]
    fn test_raw_read_element_refuses_a_body_that_does_more_than_read() {
        let function = word_reader(
            vec![
                statement(HirStmtKind::Break),
                return_deref_of(address_cast()),
            ],
            vec![parameter(HirType::I64)],
        );
        assert_eq!(function.raw_read_element(), None);
    }

    #[test]
    fn test_raw_readers_of_program_lists_only_the_reader() {
        let mut program = HirProgram::new();
        program.functions.push(word_reader(
            vec![return_deref_of(address_cast())],
            vec![parameter(HirType::I64)],
        ));
        let readers = RawReaders::found_in(&program);
        assert!(!readers.is_empty());
        assert_eq!(
            readers.element_read_by(FunctionId::new(READER)),
            Some(VectorElem::U32)
        );
        assert_eq!(readers.element_read_by(FunctionId::new(OPAQUE)), None);
        assert!(RawReaders::found_in(&HirProgram::new()).is_empty());
    }
}
