//! Foreign-boundary checks — what may cross the C ABI.
//!
//! [`extern_layout`] (**E0749** / **E0750**) rejects a field that is not
//! `extern "C"`-representable inside an `extern` record; [`catalogued_import`]
//! (**E0764**) holds a native binding to the runtime catalogue the build
//! ships; [`bounded_foreign`] (**E0822**) refuses a bounded integer on a function
//! a foreign caller reaches, because nothing checks that caller against the window.

pub mod bounded_foreign;
pub mod catalogued_import;
pub mod extern_layout;
#[cfg(test)]
mod extern_layout_tests;
