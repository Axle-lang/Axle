//! Questions about a call, asked of the tables: which function a target
//! resolves to and what it declares, what the standard library declares a
//! bodiless result is, the accessor shape a function implements, and which
//! launch arguments a task must own.

pub mod accessor;
pub mod call_resolve;
pub mod launch_storage;
pub mod native_result;
