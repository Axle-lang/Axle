//! Which strings an exception owns, and which constructor parameters hand it
//! one.
//!
//! An exception is released by whoever consumes it, and the release frees the
//! `message` buffer at field `EXCEPTION_MESSAGE_FIELD_INDEX`. That is sound only
//! if every store into the field wrote a buffer nobody else owns.
//!
//! [`ExceptionMessages`] holds the whole-program half of that guarantee:
//! - which constructor parameters are stored into the field, directly or by
//!   forwarding to a base constructor that stores them;
//! - the predicates that name the field in a read or a store.
//!
//! `string_acquire` applies it. Entry: a lowered program, instantiation behind
//! it, ahead of `hir_checks::type_circuit` — the check that rejects an exception
//! whose field 0 is not a `string`. Exit: answers only.
//!
//! # Which way it errs
//!
//! A parameter this fixpoint cannot prove forwarded reads as *unbound*, and the
//! store that reaches the field from it is copied. An unresolved constructor or
//! base reads as taking the message at every `string` position. Both cost a copy;
//! reading a parameter as bound when it is not would hand the exception a
//! caller's buffer to release.

use std::collections::{HashMap, HashSet};

use axle_common::abi::EXCEPTION_MESSAGE_FIELD_INDEX;
use axle_hir_core::ids::{FunctionId, ParamId, TypeId};
use axle_hir_core::verdict::HirFunctionKind;

use axle_hir::expr::{CaptureSource, HirExpr, HirExprKind, HirLValue};
use axle_hir::program::{HirParameter, HirProgram};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_function, walk_hir_stmt, HirVisit};

use axle_sema_facts::call::resolve::ALLOC_SELF_OFFSET;

/// A parameter position of a constructor, receiver included — the number a
/// `new` site's value argument lands on once shifted past `self`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) struct CtorPosition {
    index: usize,
}

impl CtorPosition {
    /// The position value argument `argument` of a `new` or `super(..)` site
    /// lands on.
    pub(crate) fn of_argument(argument: usize) -> Self {
        Self {
            index: argument.saturating_add(ALLOC_SELF_OFFSET),
        }
    }

    /// The position of the `index`-th entry of a constructor's parameter list.
    pub(crate) fn of_parameter(index: usize) -> Self {
        Self { index }
    }
}

/// One parameter of one constructor.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct CtorParam {
    ctor: FunctionId,
    position: CtorPosition,
}

/// The exception classes of a program, and the two shapes that name the
/// `message` field of one.
struct ExceptionClasses {
    classes: HashSet<TypeId>,
}

impl ExceptionClasses {
    /// Every exception class `program` declares.
    fn of(program: &HirProgram) -> Self {
        Self {
            classes: program.exception_types().collect(),
        }
    }

    fn contains(&self, class: TypeId) -> bool {
        self.classes.contains(&class)
    }

    /// `true` when `target` writes the `message` field of an exception.
    fn writes_message(&self, target: &HirLValue) -> bool {
        matches!(
            target,
            HirLValue::Field { index, origin, .. }
                if *index == EXCEPTION_MESSAGE_FIELD_INDEX && self.contains(*origin)
        )
    }

    /// `true` when `expr` reads the `message` field of an exception.
    fn reads_message(&self, expr: &HirExpr) -> bool {
        let HirExprKind::Field(field) = &expr.kind else {
            return false;
        };
        field.index == EXCEPTION_MESSAGE_FIELD_INDEX
            && expr.ty.is_string()
            && (self.contains(field.origin)
                || field
                    .receiver
                    .ty
                    .peel_class_id()
                    .is_some_and(|class| self.contains(class)))
    }
}

/// The exception classes of a program and the constructor parameters that
/// become an exception's `message`.
pub(crate) struct ExceptionMessages {
    exceptions: ExceptionClasses,
    constructors: HashSet<FunctionId>,
    /// Every constructor parameter whose buffer ends up in the `message` field.
    bound: HashSet<CtorParam>,
}

/// A parameter of an exception constructor handed on to a base constructor by
/// `super(..)`.
#[derive(Clone)]
struct Forward {
    from: CtorParam,
    to: CtorParam,
}

impl ExceptionMessages {
    /// Derive the bound parameters of every exception constructor.
    pub(crate) fn build(program: &HirProgram) -> Self {
        let exceptions = ExceptionClasses::of(program);
        let mut constructors: HashSet<FunctionId> = HashSet::new();
        let mut bound: HashSet<CtorParam> = HashSet::new();
        let mut forwards: Vec<Forward> = Vec::new();
        for f in program.functions.iter().filter(|f| !f.is_native) {
            let HirFunctionKind::Constructor { class, .. } = f.kind else {
                continue;
            };
            if !exceptions.contains(class) {
                continue;
            }
            constructors.insert(f.id);
            let mut scan = Scan {
                exceptions: &exceptions,
                params: &f.params,
                ctor: f.id,
                stored: Vec::new(),
                forwards: Vec::new(),
                reads: HashMap::new(),
            };
            walk_hir_function(&mut scan, f);
            // A buffer can be handed to one holder. A parameter read anywhere
            // else, or overwritten, is not the buffer the caller handed over by
            // the time the store runs, so its store is copied like any other.
            let written = f.body.binding_writes().params;
            bound.extend(
                scan.stored
                    .iter()
                    .filter(|param| scan.is_sole_use(param.position, &written))
                    .copied(),
            );
            forwards.extend(
                scan.forwards
                    .iter()
                    .filter(|fwd| scan.is_sole_use(fwd.from.position, &written))
                    .cloned(),
            );
        }
        // Inheritance flows from the base's parameter to the derived one, so a
        // chain of `super(m)` resolves in as many rounds as it is long.
        loop {
            let before = bound.len();
            for fwd in &forwards {
                if bound.contains(&fwd.to) {
                    bound.insert(fwd.from);
                }
            }
            if bound.len() == before {
                break;
            }
        }
        Self {
            exceptions,
            constructors,
            bound,
        }
    }

    /// `true` when `ty` is an exception class.
    pub(crate) fn is_exception(&self, ty: TypeId) -> bool {
        self.exceptions.contains(ty)
    }

    /// `true` when `function` is a constructor of an exception class.
    pub(crate) fn is_exception_constructor(&self, function: FunctionId) -> bool {
        self.constructors.contains(&function)
    }

    /// `true` when `target` writes the `message` field of an exception.
    pub(crate) fn is_message_target(&self, target: &HirLValue) -> bool {
        self.exceptions.writes_message(target)
    }

    /// `true` when `expr` reads the `message` field of an exception — a view of
    /// a buffer the exception releases with itself.
    pub(crate) fn is_message_read(&self, expr: &HirExpr) -> bool {
        self.exceptions.reads_message(expr)
    }

    /// The constructor of the exception class named `exception`, for a test
    /// that inspects what a pass did to its body.
    #[cfg(test)]
    pub(crate) fn constructor_of(program: &HirProgram, exception: &str) -> FunctionId {
        let class_id = program
            .types
            .iter()
            .find(|(_, def)| def.name() == exception)
            .map(|(id, _)| *id)
            .expect("the fixture declares the exception");
        program
            .functions
            .iter()
            .find(|f| matches!(f.kind, HirFunctionKind::Constructor { class, .. } if class == class_id))
            .map(|f| f.id)
            .expect("the fixture's exception declares a constructor")
    }

    /// `true` when the parameter at `position` of constructor `ctor` ends up in
    /// an exception's `message`.
    pub(crate) fn is_bound(&self, ctor: FunctionId, position: CtorPosition) -> bool {
        self.bound.contains(&CtorParam { ctor, position })
    }

    /// `true` when `position` of a site running `ctor` is stored as a message —
    /// or when `ctor` is unresolved, which has to be assumed.
    pub(crate) fn takes_message(&self, ctor: Option<FunctionId>, position: CtorPosition) -> bool {
        ctor.is_none_or(|ctor| self.is_bound(ctor, position))
    }
}

/// One constructor body: the parameters it stores into the message field, and
/// those it forwards to a base constructor.
struct Scan<'a> {
    exceptions: &'a ExceptionClasses,
    params: &'a [HirParameter],
    ctor: FunctionId,
    stored: Vec<CtorParam>,
    forwards: Vec<Forward>,
    /// How many times the body reads each parameter, a closure capture included.
    reads: HashMap<ParamId, usize>,
}

impl Scan<'_> {
    /// The position of the `string` parameter `id` names.
    fn string_param(&self, id: ParamId) -> Option<CtorPosition> {
        self.params
            .iter()
            .position(|p| p.id == id && p.ty.is_string())
            .map(CtorPosition::of_parameter)
    }

    /// `true` when the parameter at `position` is read exactly once and never
    /// written.
    fn is_sole_use(&self, position: CtorPosition, written: &HashSet<ParamId>) -> bool {
        self.params
            .iter()
            .enumerate()
            .find(|(index, _)| CtorPosition::of_parameter(*index) == position)
            .is_some_and(|(_, p)| {
                self.reads.get(&p.id).copied() == Some(1) && !written.contains(&p.id)
            })
    }
}

impl HirVisit for Scan<'_> {
    fn visit_capture_source(&mut self, source: &CaptureSource) {
        if let CaptureSource::Param(id) = source {
            *self.reads.entry(*id).or_insert(0) += 1;
        }
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::SuperCall(call) = &stmt.kind {
            if let Some(base) = call.base_ctor {
                for (argument, arg) in call.args.iter().enumerate() {
                    let HirExprKind::Param(id) = arg.kind else {
                        continue;
                    };
                    if let Some(position) = self.string_param(id) {
                        self.forwards.push(Forward {
                            from: CtorParam {
                                ctor: self.ctor,
                                position,
                            },
                            to: CtorParam {
                                ctor: base,
                                position: CtorPosition::of_argument(argument),
                            },
                        });
                    }
                }
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Param(id) = expr.kind {
            *self.reads.entry(id).or_insert(0) += 1;
        }
        if let HirExprKind::Assign(assign) = &expr.kind {
            if self.exceptions.writes_message(&assign.target) {
                if let HirExprKind::Param(id) = assign.value.kind {
                    if let Some(position) = self.string_param(id) {
                        self.stored.push(CtorParam {
                            ctor: self.ctor,
                            position,
                        });
                    }
                }
            }
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests;

    /// Constructor parameter positions: the receiver is 0.
    const FIRST_VALUE: CtorPosition = CtorPosition { index: 1 };
    const SECOND_VALUE: CtorPosition = CtorPosition { index: 2 };

    /// A parameter stored into the field is bound; one the constructor only
    /// reads is not.
    #[test]
    fn test_exception_messages_binds_the_parameter_stored_into_the_field() {
        let program = tests::analyze_code(
            "exception Stored {
    pub(file) message : string;
    pub(file) code : i32;

    constructor(m : string, c : i32) {
        self.message = m;
        self.code = c;
    }
}
exception Described {
    pub(file) message : string;

    constructor(m : string) {
        self.message = \"d: \" + m;
    }
}
fn main() : i32 { return 0; }
",
        )
        .expect("the fixture analyses");
        let messages = ExceptionMessages::build(&program);
        let stored = ExceptionMessages::constructor_of(&program, "Stored");
        assert!(messages.is_bound(stored, FIRST_VALUE), "`m` is the message");
        assert!(
            !messages.is_bound(stored, SECOND_VALUE),
            "`c` is not a string"
        );
        let described = ExceptionMessages::constructor_of(&program, "Described");
        assert!(
            !messages.is_bound(described, FIRST_VALUE),
            "`m` is only read to build another string"
        );
    }

    /// `super(m)` hands the parameter to the base constructor, which stores it:
    /// the derived parameter is the message too, through any depth of chain.
    #[test]
    fn test_exception_messages_follows_a_parameter_through_super() {
        let program = tests::analyze_code(
            "exception Base {
    pub(file) message : string;

    constructor(m : string) {
        self.message = m;
    }
}
exception Middle extends Base {
    constructor(m : string) {
        super(m);
    }
}
exception Leaf extends Middle {
    constructor(prefix : string, m : string) {
        super(m);
    }
}
fn main() : i32 { return 0; }
",
        )
        .expect("the fixture analyses");
        let messages = ExceptionMessages::build(&program);
        let middle = ExceptionMessages::constructor_of(&program, "Middle");
        assert!(messages.is_bound(middle, FIRST_VALUE));
        let leaf = ExceptionMessages::constructor_of(&program, "Leaf");
        assert!(
            messages.is_bound(leaf, SECOND_VALUE),
            "`m` reaches the message"
        );
        assert!(
            !messages.is_bound(leaf, FIRST_VALUE),
            "`prefix` goes nowhere"
        );
    }

    /// A constructor nothing resolved is assumed to store every string.
    #[test]
    fn test_exception_messages_reads_an_unresolved_constructor_as_taking_the_message() {
        let program = tests::analyze_code_uninlined("fn main() : i32 { return 0; }\n");
        let messages = ExceptionMessages::build(&program);
        assert!(messages.takes_message(None, FIRST_VALUE));
        assert!(!messages.takes_message(Some(FunctionId::new(u32::MAX)), FIRST_VALUE));
    }
}
