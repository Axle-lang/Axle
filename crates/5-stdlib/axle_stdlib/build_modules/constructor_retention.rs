//! A stdlib constructor that travels bodiless keeps no copy of the object it
//! builds.
//!
//! A user compilation receives a non-generic stdlib class's constructor without
//! its body, so its receiver walk answers `Retention::Unread`, and the escape
//! analysis reads that as "parks nothing": the object may live in its caller's
//! frame or arena. Read the other way, every such object would be handed to a
//! holder that does not exist and never be released. The answer is therefore a
//! claim about bodies only this build sees, and this module is what holds it:
//! the build refuses the first constructor its own solve did not find
//! contained, instead of shipping one a user compilation would put on the stack
//! while a copy of it survives the frame.
//!
//! A generic class's constructor is not asked: its body travels in the
//! metadata, and the user compilation walks it. An FFI constructor has no body
//! in any build; its native half builds a handle the runtime owns.
//!
//! Depends on `axle_hir` alone, so the integration test compiles the same file
//! the build script does.
//!
//! Entry: one module's lowered program, retention stamped. Exit: `Ok` with the
//! number of constructors checked, or the first constructor of the module that
//! travels bodiless and is not contained.

use std::fmt;

use axle_hir_core::verdict::Retention;

use axle_hir::program::{HirFunction, HirProgram, HirTypeDef};

/// A constructor that travels bodiless, which its build did not find
/// contained.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ParkingConstructor {
    /// The constructor's HIR name (`Class::__ctor`).
    pub(crate) constructor: String,
    /// What the build's solve found it doing with its receiver.
    pub(crate) retention: Retention,
}

impl fmt::Display for ParkingConstructor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "axle_stdlib build: the constructor `{}` is not proven to keep no copy of \
             the object it builds (its receiver retention is {:?}), but a user \
             compilation receives it bodiless and reads it as keeping none, so an \
             object it promotes to the stack would outlive its frame through the copy. \
             Make the constructor keep no copy of `self`, or export its retention to \
             user compilations first.",
            self.constructor, self.retention,
        )
    }
}

impl std::error::Error for ParkingConstructor {}

/// [`refuse_parking_constructors`] over the constructors of the non-generic
/// classes of `program` that `owns_class` accepts by name: the ones a user
/// compilation receives bodiless. An exception class is not one of them, since
/// a user compilation lowers its constructor with a body.
pub(crate) fn refuse_parking_own_constructors(
    program: &HirProgram,
    owns_class: impl Fn(&str) -> bool,
) -> Result<usize, ParkingConstructor> {
    let travels_bodiless = |f: &&HirFunction| {
        f.kind
            .class()
            .is_some_and(|class| match program.type_def(class) {
                HirTypeDef::Class {
                    name, type_params, ..
                } => type_params.is_empty() && owns_class(name),
                HirTypeDef::Exception { .. }
                | HirTypeDef::Struct { .. }
                | HirTypeDef::Enum { .. }
                | HirTypeDef::Trait { .. }
                | HirTypeDef::Alias { .. } => false,
            })
    };
    refuse_parking_constructors(program.functions.iter().filter(travels_bodiless))
}

/// `Ok` when every constructor of `bodiless` with an Axle body was found
/// contained by its build's solve; also the number of constructors checked,
/// so a caller can tell a pass over nothing from a pass.
pub(crate) fn refuse_parking_constructors<'a>(
    bodiless: impl IntoIterator<Item = &'a HirFunction>,
) -> Result<usize, ParkingConstructor> {
    let mut checked = 0;
    for f in bodiless
        .into_iter()
        .filter(|f| f.is_constructor() && !f.is_native)
    {
        if f.receiver_retention != Retention::Contained {
            return Err(ParkingConstructor {
                constructor: f.name.clone(),
                retention: f.receiver_retention,
            });
        }
        checked += 1;
    }
    Ok(checked)
}
