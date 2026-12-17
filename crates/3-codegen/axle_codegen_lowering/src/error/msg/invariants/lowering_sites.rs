//! Operand-shape sites handed to the `downcast` doors: each names the value a
//! lowerer expected to be an integer, pointer, float or vector, so a refusal
//! says which lowering saw the wrong shape.

/// The site "the array release takes the slot's pointer" in a downcast refusal.
pub const THE_ARRAY_RELEASE_TAKES_THE_SLOT_S_POINTER: &str =
    "the array release takes the slot's pointer";

/// The site "a value with a release is pointer-shaped" in a downcast refusal.
pub const A_VALUE_WITH_A_RELEASE_IS_POINTER_SHAPED: &str =
    "a value with a release is pointer-shaped";

/// The site "JoinCreate.futures" in a downcast refusal.
pub const JOINCREATE_FUTURES: &str = "JoinCreate.futures";

/// The site "join-resume frame param is a pointer" in a downcast refusal.
pub const JOIN_RESUME_FRAME_PARAM_IS_A_POINTER: &str = "join-resume frame param is a pointer";

/// The site "join result array" in a downcast refusal.
pub const JOIN_RESULT_ARRAY: &str = "join result array";

/// The site "the launch reclaim takes the argument block" in a downcast refusal.
pub const THE_LAUNCH_RECLAIM_TAKES_THE_ARGUMENT_BLOCK: &str =
    "the launch reclaim takes the argument block";

/// The site "spawn thunk args-struct param is a pointer" in a downcast refusal.
pub const SPAWN_THUNK_ARGS_STRUCT_PARAM_IS_A_POINTER: &str =
    "spawn thunk args-struct param is a pointer";

/// The site "spawn thunk composite-return phi is i64" in a downcast refusal.
pub const SPAWN_THUNK_COMPOSITE_RETURN_PHI_IS_I64: &str = "spawn thunk composite-return phi is i64";

/// The site "abs: operand is an integer" in a downcast refusal.
pub const ABS_OPERAND_IS_AN_INTEGER: &str = "abs: operand is an integer";

/// The site "compare user-class operand lowers to a pointer" in a downcast refusal.
pub const COMPARE_USER_CLASS_OPERAND_LOWERS_TO_A_POINTER: &str =
    "compare user-class operand lowers to a pointer";

/// The site "hash_key enum tag is an integer" in a downcast refusal.
pub const HASH_KEY_ENUM_TAG_IS_AN_INTEGER: &str = "hash_key enum tag is an integer";

/// The site "compare integer operand lowers to an int" in a downcast refusal.
pub const COMPARE_INTEGER_OPERAND_LOWERS_TO_AN_INT: &str =
    "compare integer operand lowers to an int";

/// The site "compare float operand lowers to a float" in a downcast refusal.
pub const COMPARE_FLOAT_OPERAND_LOWERS_TO_A_FLOAT: &str = "compare float operand lowers to a float";

/// The site "hash_key i64 operand lowers to an integer" in a downcast refusal.
pub const HASH_KEY_I64_OPERAND_LOWERS_TO_AN_INTEGER: &str =
    "hash_key i64 operand lowers to an integer";

/// The site "hash_key narrow integer key is an integer" in a downcast refusal.
pub const HASH_KEY_NARROW_INTEGER_KEY_IS_AN_INTEGER: &str =
    "hash_key narrow integer key is an integer";

/// The site "hash_key user-class handle lowers to a pointer" in a downcast refusal.
pub const HASH_KEY_USER_CLASS_HANDLE_LOWERS_TO_A_POINTER: &str =
    "hash_key user-class handle lowers to a pointer";

/// The site "hash seed lo (k0) is i64" in a downcast refusal.
pub const HASH_SEED_LO_K0_IS_I64: &str = "hash seed lo (k0) is i64";

/// The site "hash seed hi (k1) is i64" in a downcast refusal.
pub const HASH_SEED_HI_K1_IS_I64: &str = "hash seed hi (k1) is i64";

/// The site "sortKey integer operand lowers to an int" in a downcast refusal.
pub const SORTKEY_INTEGER_OPERAND_LOWERS_TO_AN_INT: &str =
    "sortKey integer operand lowers to an int";

/// The site "sortKey float operand lowers to a float" in a downcast refusal.
pub const SORTKEY_FLOAT_OPERAND_LOWERS_TO_A_FLOAT: &str = "sortKey float operand lowers to a float";

/// The site "__string_byte_at source AxleString lowers to a pointer" in a downcast refusal.
pub const STRING_BYTE_AT_SOURCE_AXLESTRING_LOWERS_TO_A_POINTER: &str =
    "__string_byte_at source AxleString lowers to a pointer";

/// The site "__string_word_at source AxleString lowers to a pointer" in a downcast refusal.
pub const STRING_WORD_AT_SOURCE_AXLESTRING_LOWERS_TO_A_POINTER: &str =
    "__string_word_at source AxleString lowers to a pointer";

/// The site "__string_word32_at source AxleString lowers to a pointer" in a downcast refusal.
pub const STRING_WORD32_AT_SOURCE_AXLESTRING_LOWERS_TO_A_POINTER: &str =
    "__string_word32_at source AxleString lowers to a pointer";

/// The site "__string_byte_len source AxleString lowers to a pointer" in a downcast refusal.
pub const STRING_BYTE_LEN_SOURCE_AXLESTRING_LOWERS_TO_A_POINTER: &str =
    "__string_byte_len source AxleString lowers to a pointer";

/// The site "__string_clone source AxleString lowers to a pointer" in a downcast refusal.
pub const STRING_CLONE_SOURCE_AXLESTRING_LOWERS_TO_A_POINTER: &str =
    "__string_clone source AxleString lowers to a pointer";

/// The site "the string pool allocator returns a pointer" in a downcast refusal.
pub const THE_STRING_POOL_ALLOCATOR_RETURNS_A_POINTER: &str =
    "the string pool allocator returns a pointer";

/// The site "axle_string_clone returns a pointer" in a downcast refusal.
pub const AXLE_STRING_CLONE_RETURNS_A_POINTER: &str = "axle_string_clone returns a pointer";

/// The site "a pointer-shaped nullable ptrtoints to an i64" in a downcast refusal.
pub const A_POINTER_SHAPED_NULLABLE_PTRTOINTS_TO_AN_I64: &str =
    "a pointer-shaped nullable ptrtoints to an i64";

/// The site "print: ptr_to_i64 operand is a pointer" in a downcast refusal.
pub const PRINT_PTR_TO_I64_OPERAND_IS_A_POINTER: &str = "print: ptr_to_i64 operand is a pointer";

/// The site "select mask lowers to a vector" in a downcast refusal.
pub const SELECT_MASK_LOWERS_TO_A_VECTOR: &str = "select mask lowers to a vector";

/// The site "select 'a' operand is a vector" in a downcast refusal.
pub const SELECT_A_OPERAND_IS_A_VECTOR: &str = "select 'a' operand is a vector";

/// The site "select 'b' operand is a vector" in a downcast refusal.
pub const SELECT_B_OPERAND_IS_A_VECTOR: &str = "select 'b' operand is a vector";

/// The site "shuffle source operand is a vector" in a downcast refusal.
pub const SHUFFLE_SOURCE_OPERAND_IS_A_VECTOR: &str = "shuffle source operand is a vector";

/// The site "shuffle source is a vector" in a downcast refusal.
pub const SHUFFLE_SOURCE_IS_A_VECTOR: &str = "shuffle source is a vector";

/// The site "shuffle second source is a vector" in a downcast refusal.
pub const SHUFFLE_SECOND_SOURCE_IS_A_VECTOR: &str = "shuffle second source is a vector";

/// The site "vec compare: lhs is a vector operand" in a downcast refusal.
pub const VEC_COMPARE_LHS_IS_A_VECTOR_OPERAND: &str = "vec compare: lhs is a vector operand";

/// The site "vec compare: rhs is a vector operand" in a downcast refusal.
pub const VEC_COMPARE_RHS_IS_A_VECTOR_OPERAND: &str = "vec compare: rhs is a vector operand";

/// The site "converted operand is a vector" in a downcast refusal.
pub const CONVERTED_OPERAND_IS_A_VECTOR: &str = "converted operand is a vector";

/// The site "lane-extract receiver is a vector" in a downcast refusal.
pub const LANE_EXTRACT_RECEIVER_IS_A_VECTOR: &str = "lane-extract receiver is a vector";

/// The site "fma multiplicand operand lowers to a float vector" in a downcast refusal.
pub const FMA_MULTIPLICAND_OPERAND_LOWERS_TO_A_FLOAT_VECTOR: &str =
    "fma multiplicand operand lowers to a float vector";

/// The site "fma multiplier operand lowers to a float vector" in a downcast refusal.
pub const FMA_MULTIPLIER_OPERAND_LOWERS_TO_A_FLOAT_VECTOR: &str =
    "fma multiplier operand lowers to a float vector";

/// The site "fma addend operand lowers to a float vector" in a downcast refusal.
pub const FMA_ADDEND_OPERAND_LOWERS_TO_A_FLOAT_VECTOR: &str =
    "fma addend operand lowers to a float vector";

/// The site "withLane receiver is a vector" in a downcast refusal.
pub const WITHLANE_RECEIVER_IS_A_VECTOR: &str = "withLane receiver is a vector";

/// The site "lane intrinsic answers a vector" in a downcast refusal.
pub const LANE_INTRINSIC_ANSWERS_A_VECTOR: &str = "lane intrinsic answers a vector";

/// The site "lane-wise operand is a vector" in a downcast refusal.
pub const LANE_WISE_OPERAND_IS_A_VECTOR: &str = "lane-wise operand is a vector";

/// The site "movemask: operand is an integer-lane vector" in a downcast refusal.
pub const MOVEMASK_OPERAND_IS_AN_INTEGER_LANE_VECTOR: &str =
    "movemask: operand is an integer-lane vector";

/// The site "eq.movemask: lhs is a vector" in a downcast refusal.
pub const EQ_MOVEMASK_LHS_IS_A_VECTOR: &str = "eq.movemask: lhs is a vector";

/// The site "eq.movemask: rhs is a vector" in a downcast refusal.
pub const EQ_MOVEMASK_RHS_IS_A_VECTOR: &str = "eq.movemask: rhs is a vector";

/// The site "compress mask is a vector" in a downcast refusal.
pub const COMPRESS_MASK_IS_A_VECTOR: &str = "compress mask is a vector";

/// The site "compressed value is a vector" in a downcast refusal.
pub const COMPRESSED_VALUE_IS_A_VECTOR: &str = "compressed value is a vector";

/// The site "vec builtin shape maps to an LLVM vector type" in a downcast refusal.
pub const VEC_BUILTIN_SHAPE_MAPS_TO_AN_LLVM_VECTOR_TYPE: &str =
    "vec builtin shape maps to an LLVM vector type";

/// The site "vec sum: operand is a vector" in a downcast refusal.
pub const VEC_SUM_OPERAND_IS_A_VECTOR: &str = "vec sum: operand is a vector";

/// The site "vec fadd-reduce accumulator lane is a float" in a downcast refusal.
pub const VEC_FADD_REDUCE_ACCUMULATOR_LANE_IS_A_FLOAT: &str =
    "vec fadd-reduce accumulator lane is a float";

/// The site "vec reduce min/max: operand is a vector" in a downcast refusal.
pub const VEC_REDUCE_MIN_MAX_OPERAND_IS_A_VECTOR: &str = "vec reduce min/max: operand is a vector";

/// The site "vector literal accumulator is a vector" in a downcast refusal.
pub const VECTOR_LITERAL_ACCUMULATOR_IS_A_VECTOR: &str = "vector literal accumulator is a vector";

/// The site "lower_int: operand is statically an integer" in a downcast refusal.
pub const LOWER_INT_OPERAND_IS_STATICALLY_AN_INTEGER: &str =
    "lower_int: operand is statically an integer";

/// The site "lower_ptr: operand is statically a pointer" in a downcast refusal.
pub const LOWER_PTR_OPERAND_IS_STATICALLY_A_POINTER: &str =
    "lower_ptr: operand is statically a pointer";

/// The site "async frame parameter is a pointer" in a downcast refusal.
pub const ASYNC_FRAME_PARAMETER_IS_A_POINTER: &str = "async frame parameter is a pointer";

/// The site a co-owned spawn argument's pointer read names, on both halves.
pub const SPAWN_CO_OWNED_ARG: &str = "spawn co-owned argument";

/// The site a transferred spawn string argument's pointer read names.
pub const SPAWN_HANDED_STRING_ARG: &str = "spawn handed string";

/// The site a transferred spawn object argument's pointer read names.
pub const SPAWN_HANDED_OBJECT_ARG: &str = "spawn handed object";

/// The site a transferred spawn array argument's pointer read names.
pub const SPAWN_HANDED_ARRAY_ARG: &str = "spawn handed array";

/// The site "static array parameter slot holds a pointer" in a downcast refusal.
pub const STATIC_ARRAY_PARAM_SLOT_HOLDS_A_POINTER: &str =
    "static array parameter slot holds a pointer";

/// The site "unwrapped enum tag is an integer discriminant" in a downcast refusal.
pub const UNWRAPPED_ENUM_TAG_IS_AN_INTEGER_DISCRIMINANT: &str =
    "unwrapped enum tag is an integer discriminant";

/// The site "EnumToInt cast target is an integer type" in a downcast refusal.
pub const ENUM_TO_INT_CAST_TARGET_IS_AN_INTEGER_TYPE: &str =
    "EnumToInt cast target is an integer type";

/// The site "a `Shared<T[]>` handle is a pointer" in a downcast refusal.
pub const SHARED_ARRAY_HANDLE_IS_A_POINTER: &str = "a `Shared<T[]>` handle is a pointer";

/// The site "IntTruncation cast source lowers to an integer" in a downcast refusal.
pub const INT_TRUNCATION_CAST_SOURCE_LOWERS_TO_AN_INTEGER: &str =
    "IntTruncation cast source lowers to an integer";

/// The site "IntTruncation cast target is an integer type" in a downcast refusal.
pub const INT_TRUNCATION_CAST_TARGET_IS_AN_INTEGER_TYPE: &str =
    "IntTruncation cast target is an integer type";

/// The site "width_match reconciles an integer value against the target int
/// width" in a downcast refusal.
pub const WIDTH_MATCH_RECONCILES_AN_INTEGER_VALUE: &str =
    "width_match reconciles an integer value against the target int width";

/// The site "int-width cast target is an integer type" in a downcast refusal.
pub const INT_WIDTH_CAST_TARGET_IS_AN_INTEGER_TYPE: &str =
    "int-width cast target is an integer type";

/// The site "IntToFloat cast source lowers to an integer" in a downcast refusal.
pub const INT_TO_FLOAT_CAST_SOURCE_LOWERS_TO_AN_INTEGER: &str =
    "IntToFloat cast source lowers to an integer";

/// The site "IntToFloat cast target is a float type" in a downcast refusal.
pub const INT_TO_FLOAT_CAST_TARGET_IS_A_FLOAT_TYPE: &str = "IntToFloat cast target is a float type";

/// The site "FloatToInt cast source lowers to a float" in a downcast refusal.
pub const FLOAT_TO_INT_CAST_SOURCE_LOWERS_TO_A_FLOAT: &str =
    "FloatToInt cast source lowers to a float";

/// The site "FloatToInt cast target is an integer type" in a downcast refusal.
pub const FLOAT_TO_INT_CAST_TARGET_IS_AN_INTEGER_TYPE: &str =
    "FloatToInt cast target is an integer type";

/// The site "FloatWidening cast source lowers to a float" in a downcast refusal.
pub const FLOAT_WIDENING_CAST_SOURCE_LOWERS_TO_A_FLOAT: &str =
    "FloatWidening cast source lowers to a float";

/// The site "FloatWidening cast target is a float type" in a downcast refusal.
pub const FLOAT_WIDENING_CAST_TARGET_IS_A_FLOAT_TYPE: &str =
    "FloatWidening cast target is a float type";

/// The site "FloatTruncation cast source lowers to a float" in a downcast refusal.
pub const FLOAT_TRUNCATION_CAST_SOURCE_LOWERS_TO_A_FLOAT: &str =
    "FloatTruncation cast source lowers to a float";

/// The site "FloatTruncation cast target is a float type" in a downcast refusal.
pub const FLOAT_TRUNCATION_CAST_TARGET_IS_A_FLOAT_TYPE: &str =
    "FloatTruncation cast target is a float type";

/// The site "signed vector div guard lane type is an integer" in a downcast refusal.
pub const SIGNED_VECTOR_DIV_GUARD_LANE_IS_AN_INTEGER: &str =
    "signed vector div guard lane type is an integer";

/// The site "vector.reduce.or fold produces an i1 integer" in a downcast refusal.
pub const VECTOR_REDUCE_OR_FOLD_PRODUCES_AN_I1: &str =
    "vector.reduce.or fold produces an i1 integer";
