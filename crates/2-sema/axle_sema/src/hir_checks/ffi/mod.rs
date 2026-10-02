//! Foreign-boundary checks — what may cross the C ABI.
//!
//! [`extern_layout`] (**E0749** / **E0750**) rejects a field that is not
//! `extern "C"`-representable inside an `extern` record; [`catalogued_import`]
//! (**E0764**) holds a native binding to the runtime catalogue the build
//! ships.

pub mod catalogued_import;
pub mod extern_layout;
