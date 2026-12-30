//! Which bases get a teardown that asks the object, and what it asks, in order.

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::naming::{self, Visibility};
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::verdict::{ClassOrigin, HirFunctionKind};

use axle_hir::expr::HirExprKind;
use axle_hir::program::{HirField, HirFunction, HirProgram, HirTypeDef};
use axle_hir::query::destructors::DtorIndex;
use axle_hir::stmt::{HirBlock, HirElse, HirStmtKind};

use super::*;

/// What a class declares, besides what it inherits.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Declares {
    /// One `i32`.
    Scalar,
    /// One `i32[]`, which it owns.
    Buffer,
}

fn span() -> Span {
    Span::new(0, 1)
}

/// A program of classes whose layouts are flattened base first, as lowering
/// leaves them.
#[derive(Default)]
struct Hierarchy {
    program: HirProgram,
}

impl Hierarchy {
    fn class(&mut self, name: &str, base: Option<TypeId>, declares: Declares) -> TypeId {
        let mut fields = match base {
            Some(base) => self.program.type_def(base).declared_fields().to_vec(),
            None => Vec::new(),
        };
        fields.push(HirField {
            name: format!("of_{name}"),
            ty: match declares {
                Declares::Scalar => HirType::I32,
                Declares::Buffer => HirType::Array {
                    size: ArraySize::Dynamic,
                    elem: Box::new(HirType::I32),
                },
            },
            span: span(),
            visibility: Visibility::Public,
        });
        self.program.push_type(HirTypeDef::Class {
            name: name.to_string(),
            base,
            traits: Vec::new(),
            fields,
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: span(),
            facts: Default::default(),
        })
    }

    /// Gives `class` a `drop()` of its own.
    fn writes_drop(&mut self, class: TypeId) {
        let name = naming::dtor_of(self.program.type_def(class).name());
        self.program.push_function(HirFunction {
            name,
            kind: HirFunctionKind::Destructor {
                class,
                self_param: OBJECT,
            },
            params: vec![HirParameter::self_ptr(class, span())],
            span: span(),
            ..Default::default()
        });
    }

    fn synthesised(mut self) -> Synthesised {
        super::super::run(&mut self.program);
        Synthesised {
            program: self.program,
        }
    }
}

struct Synthesised {
    program: HirProgram,
}

impl Synthesised {
    fn asks(&self, class: TypeId) -> bool {
        self.program.class_teardown_fns.contains_key(&class)
    }

    /// The classes the teardown of `class` asks for, in order, then the one it
    /// ends on. Each test must run the destructor of the class it names.
    fn order_asked(&self, class: TypeId) -> Vec<TypeId> {
        let id = self.program.class_teardown_fns[&class];
        let mut block = &self.function(id).body;
        let mut asked = Vec::new();
        while let HirStmtKind::If(choice) = &block.stmts[0].kind {
            let HirExprKind::TypeCheck(check) = &choice.condition.kind else {
                panic!("the condition is a type test, got {:?}", choice.condition);
            };
            assert_eq!(destroyed_by(&choice.then_block), check.against);
            asked.push(check.against);
            let Some(HirElse::Block(rest)) = &choice.else_arm else {
                panic!("an object of no listed class is still torn down");
            };
            block = rest;
        }
        asked.push(destroyed_by(block));
        asked
    }

    fn function(&self, id: FunctionId) -> &HirFunction {
        self.program.function(id)
    }

    fn destructor(&self, class: TypeId) -> Option<FunctionId> {
        DtorIndex::build(&self.program).of_exactly(class)
    }
}

/// The class whose destructor `block` runs, and nothing else.
fn destroyed_by(block: &HirBlock) -> TypeId {
    match block.stmts.as_slice() {
        [only] => match &only.kind {
            HirStmtKind::StackDtor { class, .. } => *class,
            other => panic!("expected a destructor, got {other:?}"),
        },
        other => panic!("expected one statement, got {other:?}"),
    }
}

#[test]
fn test_base_of_an_owning_class_asks_the_object() {
    let mut classes = Hierarchy::default();
    let base = classes.class("Base", None, Declares::Buffer);
    let leaf = classes.class("Leaf", Some(base), Declares::Buffer);
    let program = classes.synthesised();
    assert_eq!(program.order_asked(base), vec![leaf, base]);
    assert!(!program.asks(leaf), "nothing extends it");
}

/// The function receives the object as a destructor does, so it declares it.
#[test]
fn test_teardown_that_asks_the_object_declares_its_receiver() {
    let mut classes = Hierarchy::default();
    let base = classes.class("Base", None, Declares::Buffer);
    classes.class("Leaf", Some(base), Declares::Buffer);
    let program = classes.synthesised();
    let teardown = program.program.class_teardown_fns[&base];
    assert_eq!(program.function(teardown).receiver_param(), Some(OBJECT));
}

#[test]
fn test_base_with_nothing_to_release_ends_on_an_empty_destructor() {
    let mut classes = Hierarchy::default();
    let base = classes.class("Base", None, Declares::Scalar);
    let leaf = classes.class("Leaf", Some(base), Declares::Buffer);
    let program = classes.synthesised();
    assert_eq!(program.order_asked(base), vec![leaf, base]);
    let empty = program.destructor(base).expect("the base has a destructor");
    assert!(program.function(empty).body.stmts.is_empty());
}

#[test]
fn test_the_deepest_class_is_asked_first() {
    // `is Middle` accepts a `Leaf`: asked first, it would skip what `Leaf` owns.
    let mut classes = Hierarchy::default();
    let root = classes.class("Root", None, Declares::Scalar);
    let middle = classes.class("Middle", Some(root), Declares::Buffer);
    let leaf = classes.class("Leaf", Some(middle), Declares::Buffer);
    let program = classes.synthesised();
    assert_eq!(program.order_asked(root), vec![leaf, middle, root]);
    assert_eq!(program.order_asked(middle), vec![leaf, middle]);
}

#[test]
fn test_depth_orders_the_tests_whatever_the_declaration_order() {
    let mut classes = Hierarchy::default();
    let root = classes.class("Root", None, Declares::Scalar);
    let shallow = classes.class("Shallow", Some(root), Declares::Buffer);
    let middle = classes.class("Middle", Some(root), Declares::Scalar);
    let deep = classes.class("Deep", Some(middle), Declares::Buffer);
    let beside = classes.class("Beside", Some(root), Declares::Buffer);
    let program = classes.synthesised();
    assert_eq!(
        program.order_asked(root),
        vec![deep, shallow, beside, root],
        "one level apart, then in id order"
    );
}

#[test]
fn test_subclass_with_nothing_of_its_own_is_never_asked() {
    let mut classes = Hierarchy::default();
    let root = classes.class("Root", None, Declares::Buffer);
    let plain = classes.class("Plain", Some(root), Declares::Scalar);
    let program = classes.synthesised();
    assert!(
        !program.asks(root),
        "every object is torn down the same way"
    );
    assert!(program.destructor(plain).is_some(), "chain-only");
}

#[test]
fn test_plain_leaf_is_answered_by_the_class_above_it() {
    let mut classes = Hierarchy::default();
    let root = classes.class("Root", None, Declares::Scalar);
    let middle = classes.class("Middle", Some(root), Declares::Buffer);
    let _plain = classes.class("Plain", Some(middle), Declares::Scalar);
    let program = classes.synthesised();
    assert_eq!(program.order_asked(root), vec![middle, root]);
    assert!(!program.asks(middle));
}

#[test]
fn test_sibling_of_an_owning_class_gets_no_destructor() {
    let mut classes = Hierarchy::default();
    let root = classes.class("Root", None, Declares::Scalar);
    let _owner = classes.class("Owner", Some(root), Declares::Buffer);
    let sibling = classes.class("Sibling", Some(root), Declares::Scalar);
    let program = classes.synthesised();
    assert_eq!(program.destructor(sibling), None);
}

#[test]
fn test_written_drop_counts_without_any_owned_field() {
    let mut classes = Hierarchy::default();
    let root = classes.class("Root", None, Declares::Scalar);
    let logged = classes.class("Logged", Some(root), Declares::Scalar);
    classes.writes_drop(logged);
    let program = classes.synthesised();
    assert_eq!(program.order_asked(root), vec![logged, root]);
}

#[test]
fn test_written_drop_of_the_base_alone_asks_nothing() {
    let mut classes = Hierarchy::default();
    let root = classes.class("Root", None, Declares::Scalar);
    classes.writes_drop(root);
    let _plain = classes.class("Plain", Some(root), Declares::Scalar);
    let program = classes.synthesised();
    assert!(!program.asks(root));
}

#[test]
fn test_standard_library_base_is_left_alone() {
    let mut classes = Hierarchy::default();
    let library = classes.class("Library", None, Declares::Scalar);
    if let Some(facts) = classes
        .program
        .types_def_mut(library)
        .and_then(|def| def.class_facts_mut())
    {
        facts.origin = ClassOrigin::StdlibValue;
    }
    let _own = classes.class("Own", Some(library), Declares::Buffer);
    let program = classes.synthesised();
    assert!(!program.asks(library));
    assert_eq!(program.destructor(library), None);
}

#[test]
fn test_two_classes_extending_each_other_terminate() {
    // E0032 reports the cycle and leaves the links in place.
    let mut classes = Hierarchy::default();
    let first = classes.class("First", None, Declares::Buffer);
    let second = classes.class("Second", Some(first), Declares::Buffer);
    if let Some(HirTypeDef::Class { base, .. }) = classes.program.types_def_mut(first) {
        *base = Some(second);
    }
    let program = classes.synthesised();
    assert!(program.destructor(first).is_some());
    assert!(program.destructor(second).is_some());
}
