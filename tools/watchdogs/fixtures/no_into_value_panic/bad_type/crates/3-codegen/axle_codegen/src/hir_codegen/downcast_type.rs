//! Planted violation for check_no_into_value_panic: the panicking
//! type-side downcast `into_int_type()` aborts the process on a kind
//! mismatch with no diagnostic — the failure the kernel's fallible
//! `expect_int_type` family was written to eliminate. The gate must
//! reject this on the type side, not only on the value side.

use inkwell::types::BasicTypeEnum;

fn integer_width(ty: BasicTypeEnum<'_>) -> u32 {
    ty.into_int_type().get_bit_width()
}
