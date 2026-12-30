//! A tuple that owns something becomes the struct it is laid out as.
//!
//! ```text
//! let t = (new Node(n), 4);          let t = (Node, i32) { new Node(n), 4 };
//! return t.0.v + t.1;         ──►    return t.field#0.v + t.field#1;
//! ```
//!
//! A struct and a tuple hold their parts alike, but only a struct's parts have a
//! name the ownership rules know: which field owns, who emptied it, what a scope
//! exit releases. Giving an owning tuple that name makes each of those rules hold
//! for it, with none of them told what a tuple is.
//!
//! One struct stands for one list of element types, so two tuples of one type stay
//! of one type. Labels are no part of it, as they are no part of a tuple's type.
//! The struct carries the tuple's own spelling as its name, so a diagnostic reads
//! as it would have.
//!
//! Two tuples are left as written:
//!
//! - one that owns nothing: no rule here has anything to say about it;
//! - one spelled over a template's own type parameters: what is compiled is the
//!   instance, which carries the tuple with the arguments in place.
//!
//! Entry: the program as lowered. Exit: outside a template, no owning tuple a body
//! or a signature named is left anywhere in the program. Runs ahead of every row
//! that asks who owns a value.

use std::collections::HashSet;
use std::mem;

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::naming::Visibility;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::{HirType, TupleShape};

use axle_hir::build::type_id_rewrite::HirTypeIdRewrite;
use axle_hir::expr::{HirExpr, HirExprKind, HirFieldExpr, HirFieldInit, HirStructInit};
use axle_hir::pretty;
use axle_hir::program::{HirField, HirFunction, HirProgram, HirTypeDef, NodeIdAllocator};
use axle_hir::visitor::{walk_hir_expr, walk_hir_expr_mut, HirVisit, HirVisitMut};

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};

/// Rewrite every owning tuple the program's bodies name into its struct.
pub(crate) fn run(program: &mut HirProgram) {
    let OwningTuples {
        tuples, functions, ..
    } = OwningTuples::named_in(program);
    if tuples.is_empty() {
        return;
    }
    for tuple in &tuples {
        tuple.journal_unreleased_parts(program);
    }
    let structs = TupleStructs::declare(program, tuples);

    let mut ids = program.take_node_id_allocator();
    for function in &mut program.functions {
        if functions.contains(&function.id) {
            structs.rewrite_function(function, &mut ids);
        }
    }
    program.restore_node_id_allocator(ids);
    program.for_each_declared_type_mut(&mut |ty| *ty = structs.rewritten(ty));
}

/// An owning tuple, and where the program first names it.
struct NamedTuple {
    shape: TupleShape,
    span: Span,
}

impl NamedTuple {
    /// A part held through a trait names no class to release, so the struct keeps
    /// it: the one part of an owning tuple that is still lost.
    fn journal_unreleased_parts(&self, program: &HirProgram) {
        for (position, part) in self.shape.iter().enumerate() {
            if !part.peel_class_id().is_some_and(|id| program.is_trait(id)) {
                continue;
            }
            record(|| Decision {
                pass: "owning_tuples",
                function: None,
                node: None,
                subject: Subject::NameRelease,
                outcome: Outcome::Declined(Blocker::TraitObjectHasNoCountedRelease),
                detail: format!(
                    "part {position} of `{}`",
                    pretty::pretty_type(&program.types, &HirType::Tuple(self.shape.clone()))
                ),
            });
        }
    }
}

/// The owning tuples a program's functions name, and which functions name one.
struct OwningTuples<'p> {
    program: &'p HirProgram,
    /// Each shape once, a tuple nested in another ahead of the one that holds it.
    tuples: Vec<NamedTuple>,
    functions: HashSet<FunctionId>,
    /// Whether the function being read named one.
    seen_here: bool,
}

impl<'p> OwningTuples<'p> {
    fn named_in(program: &'p HirProgram) -> Self {
        let mut named = Self {
            program,
            tuples: Vec::new(),
            functions: HashSet::new(),
            seen_here: false,
        };
        for function in &program.functions {
            named.read(function);
        }
        named
    }

    fn read(&mut self, function: &HirFunction) {
        self.seen_here = false;
        function.for_each_signature_type(&mut |ty| self.note(ty, function.span));
        self.visit_block(&function.body);
        if self.seen_here {
            self.functions.insert(function.id);
        }
    }

    fn note(&mut self, ty: &HirType, span: Span) {
        for part in ty.contained_types() {
            self.note(part, span);
        }
        let HirType::Tuple(shape) = ty else {
            return;
        };
        if ty.contains_type_param() || !self.program.tuple_owns_a_resource(shape) {
            return;
        }
        self.seen_here = true;
        if !self.tuples.iter().any(|known| known.shape == *shape) {
            self.tuples.push(NamedTuple {
                shape: shape.clone(),
                span,
            });
        }
    }
}

impl HirVisit for OwningTuples<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        self.note(&expr.ty, expr.span);
        walk_hir_expr(self, expr);
    }
}

/// The struct each owning tuple becomes.
#[derive(Default)]
struct TupleStructs {
    structs: Vec<TupleStruct>,
}

struct TupleStruct {
    shape: TupleShape,
    id: TypeId,
}

impl TupleStructs {
    /// Declare one struct per tuple. A nested tuple comes ahead of the one that
    /// holds it, so a field's type always finds its struct.
    fn declare(program: &mut HirProgram, tuples: Vec<NamedTuple>) -> Self {
        let mut declared = Self::default();
        for tuple in tuples {
            let definition = declared.definition_of(&tuple, program);
            let id = program.push_tuple_struct(definition);
            declared.structs.push(TupleStruct {
                shape: tuple.shape,
                id,
            });
        }
        declared
    }

    fn definition_of(&self, tuple: &NamedTuple, program: &HirProgram) -> HirTypeDef {
        let written = HirType::Tuple(tuple.shape.clone());
        let fields = tuple
            .shape
            .iter()
            .enumerate()
            .map(|(position, elem)| HirField {
                name: position.to_string(),
                ty: self.rewritten(elem),
                span: tuple.span,
                visibility: Visibility::Public,
            });
        HirTypeDef::Struct {
            name: pretty::pretty_type(&program.types, &written),
            fields: fields.collect(),
            traits: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: tuple.span,
        }
    }

    fn struct_of(&self, ty: &HirType) -> Option<TypeId> {
        let HirType::Tuple(shape) = ty else {
            return None;
        };
        let found = self.structs.iter().find(|known| known.shape == *shape)?;
        Some(found.id)
    }

    fn rewritten(&self, ty: &HirType) -> HirType {
        ty.map_leaves(&|part| self.struct_of(part).map(HirType::User))
    }

    /// The nodes first, while each still carries the tuple type that says which
    /// struct it becomes; then the types.
    fn rewrite_function(&self, function: &mut HirFunction, ids: &mut NodeIdAllocator) {
        TupleNodes { structs: self }.visit_block(&mut function.body);
        function.for_each_signature_type_mut(&mut |ty| *ty = self.rewritten(ty));

        HirTypeIdRewrite {
            ids,
            map_tid: &|id| id,
            map_ty: &|ty| self.rewritten(ty),
            map_fid: &|id| id,
            map_sid: &|id| id,
            rewrite_match_arms: true,
        }
        .visit_block(&mut function.body);
    }
}

/// Turns the literals and the reads of an owning tuple into those of its struct.
struct TupleNodes<'s> {
    structs: &'s TupleStructs,
}

impl HirVisitMut for TupleNodes<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        walk_hir_expr_mut(self, expr);

        let written = mem::replace(&mut expr.kind, HirExprKind::Error);
        expr.kind = match written {
            HirExprKind::TupleInit(parts) => self.literal(parts, &expr.ty, expr.span),
            HirExprKind::TupleAccess { base, index } => self.read(base, index),
            other => other,
        };
    }
}

impl TupleNodes<'_> {
    fn literal(&self, parts: Vec<HirExpr>, ty: &HirType, span: Span) -> HirExprKind {
        let Some(id) = self.structs.struct_of(ty) else {
            return HirExprKind::TupleInit(parts);
        };
        let fields = FieldIndex::numbered(parts).map(|(index, value)| HirFieldInit {
            index,
            span: value.span,
            value,
        });
        HirExprKind::StructInit(HirStructInit {
            ty: id,
            fields: fields.collect(),
            name_span: span,
        })
    }

    fn read(&self, base: Box<HirExpr>, index: FieldIndex) -> HirExprKind {
        match self.structs.struct_of(&base.ty) {
            Some(id) => HirExprKind::Field(HirFieldExpr::new(base, index, id)),
            None => HirExprKind::TupleAccess { base, index },
        }
    }
}
