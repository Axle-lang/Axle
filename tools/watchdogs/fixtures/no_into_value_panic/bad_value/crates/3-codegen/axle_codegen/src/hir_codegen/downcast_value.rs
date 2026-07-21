//! Planted violation for check_no_into_value_panic: the panicking
//! value-side downcast `into_int_value()` — the original hazard the gate
//! was written for. Kept alongside the type-side fixture so the value
//! coverage cannot silently regress when the pattern is widened.

use inkwell::values::BasicValueEnum;
use inkwell::values::IntValue;

fn as_int<'ctx>(value: BasicValueEnum<'ctx>) -> IntValue<'ctx> {
    value.into_int_value()
}
