//! `runtime/lang` native shims for `Object` methods.
//!
//! Symbol convention parallels stdlib's :
//!   `__axle_runtime_<Class>_<method>(handle, …)`

#![allow(dead_code)]

use axle_stdlib_macros::axle_native;

/// Default reference equality. Two distinct `Object` instances
/// are never equal under this method; subclasses override.
#[axle_native]
fn __axle_runtime_Object_equals(a: i64, b: i64) -> bool {
    a == b
}

/// Low 32 bits of the object's pointer-derived handle. Cheap to
/// compute, stable for the lifetime of the instance.
#[axle_native]
fn __axle_runtime_Object_hashCode(handle: i64) -> i32 {
    handle as i32
}

/// Numeric class id. Real RTTI lookup lands when the codegen
/// dispatch table is populated; today every instance reports 0.
#[axle_native]
fn __axle_runtime_Object_classId(handle: i64) -> i32 {
    let _ = handle;
    0
}
