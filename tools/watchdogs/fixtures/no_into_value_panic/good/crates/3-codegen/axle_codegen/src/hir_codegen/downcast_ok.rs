//! Legitimate form for check_no_into_value_panic: both the value-side and
//! the type-side downcasts go through the kernel's fallible `expect_*`
//! family, which surfaces a typed `IrError::Shape` propagated by `?` via
//! `From<IrError>` instead of aborting the process. The gate must accept
//! it — no `.into_*_value(` / `.into_*_type(` appears.

use axle_codegen_kernel::{expect_int, expect_int_type, IrResult};
use inkwell::types::BasicTypeEnum;
use inkwell::values::{BasicValueEnum, IntValue};

fn integer_width(ty: BasicTypeEnum<'_>) -> IrResult<u32> {
    Ok(expect_int_type(ty, "the mapped operand type is an integer")?.get_bit_width())
}

fn as_int<'ctx>(value: BasicValueEnum<'ctx>) -> IrResult<IntValue<'ctx>> {
    expect_int(value, "the lowered operand is an integer")
}
