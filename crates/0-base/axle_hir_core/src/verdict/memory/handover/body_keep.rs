//! What a body does with a parameter once the call returns.
//!
//! Entry: somebody read the body, in this build or in the one that compiled it.
//! Exit: the parameter states it, and the parameter retention table reads the
//! statement where it would otherwise read the body, or a declared convention.

/// What a body does with a parameter once the call returns, stated on the parameter.
///
/// It spares each reader a walk of the bodies, and it is all a program knows of a body
/// it cannot see.
///
/// A stdlib method with an Axle body is compiled once, by the stdlib build,
/// and reaches a program as a signature. Its declared convention says who may
/// release the argument, not whether the body parked it: a constructor that
/// stores a borrowed buffer in a field keeps it. Read from the declaration
/// alone, the caller releases a buffer the object's teardown releases again.
///
/// The default is [`Nothing`](BodyKeep::Nothing), the only answer for a foreign
/// function whose body no build saw.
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
