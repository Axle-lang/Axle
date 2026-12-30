//! What executing a statement does beyond the expressions it holds: its side
//! effect, the scope state it leaves behind, the expression it evaluates once,
//! and the object it releases.

pub mod once_evaluated;
pub mod released_object;
pub mod scope_state;
pub mod side_effect;
mod super_unwind;
