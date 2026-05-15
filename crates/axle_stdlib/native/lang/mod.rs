//! `std/lang` group — exception subclass cascade.
//!
//! Pure Axle today (no native shims). The root types
//! (`Object` / `Throwable` / `Exception`) live in `runtime/lang`;
//! this directory hosts only the stdlib-level subclasses
//! (`RuntimeException`, `IOException`, …).
