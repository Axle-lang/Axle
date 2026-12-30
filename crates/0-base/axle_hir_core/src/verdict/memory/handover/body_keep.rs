//! What a body compiled elsewhere does with a parameter: the verdict a
//! body-less declaration carries in place of the body it does not have.
//!
//! Entry: the exporting build derived the rung from the body. Exit: the
//! declaration a consumer synthesises states it, and the parameter retention
//! table reads it where it would otherwise read a declared convention.

/// What a body **this program cannot see** does with a parameter once the call
/// returns: the verdict of the build that compiled the body, restated on the
/// body-less declaration a consumer receives.
///
/// A stdlib method with an Axle body is compiled once, by the stdlib build,
/// and reaches a program as a signature. Its declared convention says who may
/// release the argument, not whether the body parked it: a constructor that
/// stores a borrowed buffer in a field keeps it. Read from the declaration
/// alone, the caller releases a buffer the object's teardown releases again.
///
/// The default is [`Nothing`](BodyKeep::Nothing): what a declaration nobody
/// stamped has always read as, and the only answer for a foreign function
/// whose body no build saw.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BodyKeep {
    /// The body keeps nothing past the call.
    #[default]
    Nothing,
    /// The body puts the value where its build did not follow it: not proven kept,
    /// and not proven dead once the call returns.
    Unfollowed,
    /// The body keeps a hold without taking sole possession (a co-owning
    /// store); the caller's binding stays live.
    Retained,
    /// The body takes the value: the call consumes the caller's binding.
    Sole,
}
