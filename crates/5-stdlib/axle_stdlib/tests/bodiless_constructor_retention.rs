//! The stdlib build refuses a constructor that travels bodiless and is not
//! proven to keep no copy of the object it builds.
//!
//! The guard lives in `build_modules/constructor_retention.rs`, which the build
//! script includes; this test compiles the same file, so what is held here is
//! what the build runs. A build script's own `#[cfg(test)]` items never execute.

use axle_diagnostics::Span;
use axle_hir_core::ids::{ParamId, TypeId};
use axle_hir_core::verdict::{HirFunctionKind, KeptAt, Retention};

use axle_hir::program::{HirFunction, HirProgram, HirTypeDef};

#[path = "../build_modules/constructor_retention.rs"]
mod constructor_retention;

use constructor_retention::{
    refuse_parking_constructors, refuse_parking_own_constructors, ParkingConstructor,
};

/// The class every constructor here builds.
const CLASS: TypeId = TypeId::new(1);

fn constructor(name: &str, retention: Retention, is_native: bool) -> HirFunction {
    let mut f = HirFunction {
        name: name.to_string(),
        kind: HirFunctionKind::Constructor {
            class: CLASS,
            self_param: ParamId::new(0),
        },
        is_native,
        ..Default::default()
    };
    f.set_receiver_retention(retention);
    f
}

/// A constructor that parks `self` would be read as keeping nothing by a user
/// compilation, which could then put the object on the stack.
#[test]
fn test_constructor_retention_a_kept_constructor_is_refused() {
    let kept = Retention::Kept { at: KeptAt::Field };
    let functions = [
        constructor("Gauge::__ctor", Retention::Contained, false),
        constructor("Registry::__ctor", kept, false),
    ];
    assert_eq!(
        refuse_parking_constructors(&functions),
        Err(ParkingConstructor {
            constructor: "Registry::__ctor".to_string(),
            retention: kept,
        })
    );
}

/// A constructor the build's solve did not read is not proven either.
#[test]
fn test_constructor_retention_an_unread_constructor_is_refused() {
    let functions = [constructor("Gauge::__ctor", Retention::Unread, false)];
    assert!(refuse_parking_constructors(&functions).is_err());
}

/// A program declaring one class named `name` (generic when `generic`) with a
/// constructor stamped `retention`.
fn push_class(program: &mut HirProgram, name: &str, generic: bool, retention: Retention) {
    let class = program.push_type(HirTypeDef::Class {
        name: name.into(),
        base: None,
        traits: Vec::new(),
        fields: Vec::new(),
        methods: Vec::new(),
        type_params: if generic {
            vec!["T".into()]
        } else {
            Vec::new()
        },
        type_args: Vec::new(),
        template_id: None,
        span: Span::dummy(),
        facts: Default::default(),
    });
    let mut ctor = constructor(&format!("{name}::__ctor"), retention, false);
    ctor.kind = HirFunctionKind::Constructor {
        class,
        self_param: ParamId::new(0),
    };
    program.push_function(ctor);
}

/// Only the module's own non-generic classes travel bodiless: a generic
/// class's constructor body is in the metadata, and a sibling's class is its
/// own module's to check.
#[test]
fn test_constructor_retention_only_own_non_generic_classes_are_asked() {
    let kept = Retention::Kept { at: KeptAt::Field };
    let mut program = HirProgram::new();
    push_class(&mut program, "Gauge", false, Retention::Contained);
    push_class(&mut program, "Cell", true, kept);
    push_class(&mut program, "Sibling", false, kept);
    let owns = |class: &str| class == "Gauge" || class == "Cell";
    assert_eq!(refuse_parking_own_constructors(&program, owns), Ok(1));
    push_class(&mut program, "Registry", false, kept);
    let owns = |class: &str| class == "Gauge" || class == "Registry";
    assert!(refuse_parking_own_constructors(&program, owns).is_err());
}

/// The control: contained constructors pass and are counted, and an FFI
/// constructor, with a body in no build, is not asked.
#[test]
fn test_constructor_retention_contained_constructors_pass_and_are_counted() {
    let functions = [
        constructor("Gauge::__ctor", Retention::Contained, false),
        constructor("Meter::__ctor", Retention::Contained, false),
        constructor("Handle::__ctor", Retention::Unread, true),
    ];
    assert_eq!(refuse_parking_constructors(&functions), Ok(2));
}
