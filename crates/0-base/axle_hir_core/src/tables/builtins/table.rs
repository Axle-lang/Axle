//! The `BUILTINS` rows and the types a row is made of.
//!
//! Append-only: the index of a row is the numeric value of its `BuiltinId`, and
//! ids are serialised. The questions asked of the rows live in [`super::query`].

use axle_common::abi::fn_name;
use axle_common::word::WordWidth;
use axle_common::word_access::{self, WordOp};

use crate::ty::HirType;
use crate::vector::BUFFER_ARGUMENT;

/// Argument-count contract for a builtin. Mirrored onto the codegen
/// kernel's own `Arity` at the L3 registration point (the kernel keeps a
/// separate copy so it depends on no domain crate).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arity {
    /// Exactly `n` arguments.
    Exact(u8),
    /// At least `n` arguments.
    AtLeast(u8),
    /// Any number of arguments, including zero.
    Variadic,
}

/// What a builtin does with the arguments it is handed.
///
/// Stated on every row, never defaulted by omission: a row that keeps an
/// argument the table calls lent is a use-after-free in every placement that
/// trusts a loan (`OwnershipFacts::lends_arg`) and a double free in every
/// release that trusts a borrow (`OwnershipFacts::retains_arg`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArgumentUse {
    /// The builtin reads its arguments and hands none of them on.
    Lends,
    /// The builtin may hold an argument past the call.
    Keeps,
}

/// What caller-visible memory a builtin writes.
///
/// The position, not only the fact: the ownership checks read it to see a
/// word store as a write through the buffer it is handed, which a builtin's
/// missing parameter list cannot say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallerWrite {
    /// Writes nothing a caller can observe (pure compute, or `stdout` only).
    Nothing,
    /// Writes the buffer handed at this argument position.
    ThroughArgument(usize),
}

/// The memory / ownership effect of a builtin — the SSOT three sema
/// analyses read instead of concluding "no builtin stores or retains"
/// from the bare `HirCallTarget::Builtin(_)` spelling.
///
/// [`BUILTINS`] is append-only, so a spelling-only test silently
/// misclassifies any *future* builtin that stores or retains: a
/// store-bearing builtin would be assumed pure (its OOB guard elided, its
/// array-realloc invisible to loop-bounds hoisting) and a retaining
/// builtin would be assumed to borrow (its argument freed per iteration →
/// use-after-free). Declaring the effect per builtin makes adding one a
/// forced decision: both fields are non-optional, so a new [`BUILTINS`] entry
/// must state whether it writes caller-visible memory and whether it keeps
/// an argument.
///
/// [`BuiltinEffect::PURE`] is the effect of a pure-compute or stdout-only
/// primitive; the word stores (`setU32BE` and its family) are the rows that
/// declare a write. The query helpers ([`builtin_writes_caller_memory`],
/// [`builtin_retains_arg`]) return the *pessimistic* value for an id past
/// the table, so an out-of-range lookup never under-approximates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BuiltinEffect {
    /// The memory a caller can observe the builtin writing — a caller-visible
    /// buffer, through the argument that hands it over. [`CallerWrite::Nothing`]
    /// for a pure-compute or stdout-only builtin (writing to `stdout` touches
    /// neither a cached caller local nor an array backing store). Read by
    /// `call_effects::caches::preserves_caller_locals` (a writing builtin
    /// cannot keep the load cache alive across it),
    /// `loop_bounds_hoist::scan::runs_user_code` (a writing builtin could
    /// reallocate a hoisted array) and the ownership checks (a write through a
    /// parameter needs `mut`).
    pub writes: CallerWrite,
    /// Whether the builtin keeps an argument beyond the call. Read by
    /// `ffi_string_ownership::facts::moves_string_into_callee` — a retaining builtin's
    /// `string` argument must not be freed per loop iteration — and, through
    /// `OwnershipFacts::holders_of`, by every loan: `lends_arg`, the frame
    /// confinement of a buffer and the loop arena scope.
    pub arguments: ArgumentUse,
}

impl BuiltinEffect {
    /// The pure-compute / stdout-only effect: writes no caller-visible
    /// memory, lends every argument.
    pub const PURE: Self = Self {
        writes: CallerWrite::Nothing,
        arguments: ArgumentUse::Lends,
    };

    /// Whether the builtin may hold an argument beyond the call.
    pub const fn keeps_an_argument(self) -> bool {
        matches!(self.arguments, ArgumentUse::Keeps)
    }
}

/// One builtin's declarative surface: its reserved dispatch name, its
/// argument-count contract, the return type sema stamps at the call
/// site (`None` when the return shape is `Unit` or is inferred from the
/// operand rather than fixed by the builtin), and its memory / ownership
/// effect.
pub struct BuiltinSpec {
    /// The `__`-prefixed reserved dispatch name (e.g. `__println`).
    pub name: &'static str,
    /// How many arguments the codegen lowering accepts.
    pub arity: Arity,
    /// The return type sema stamps, if the builtin fixes one.
    pub ret: Option<HirType>,
    /// Memory / ownership effect — read by the sema analyses that must not
    /// derive purity from the `Builtin(_)` spelling alone.
    pub effect: BuiltinEffect,
    /// `true` when this builtin's *stripped* name (`__print` → `print`) is
    /// itself reachable as a bare, receiver-less call — the small prelude
    /// vocabulary (`print`, `println`, `eprint`, `eprintln`) that is called
    /// often enough for a qualifier to be a real cost on every call site.
    /// `false` for every other builtin, which stays reachable only through
    /// a builtin class's method dispatch (`id_for_method`) or its raw
    /// internal name from stdlib source — `abs` / `hash_key` / `compare` are
    /// exactly the kind of common-word name that would collide with an
    /// ordinary user identifier if made bare, so they stay qualified.
    pub bare_prelude: bool,
}

/// The builtin table — one entry per builtin, index == [`BuiltinId`].
///
/// `arity` is the argument count each codegen lowering enforces;
/// `ret` is the return type sema's `resolve_return_type` would otherwise
/// degrade to `Unit` at the call site (SIMD lanes, bit-count widths,
/// hash, three-way compare, and string-byte primitives all need an
/// explicit listing). `__print` / `__println` are `Unit`-returning and
/// `abs`'s result type follows its operand, so both carry `ret = None`.
pub const BUILTINS: &[BuiltinSpec] = &[
    BuiltinSpec {
        name: fn_name::PRINT,
        arity: Arity::Variadic,
        ret: None,
        effect: BuiltinEffect::PURE,
        bare_prelude: true,
    },
    BuiltinSpec {
        name: fn_name::PRINTLN,
        arity: Arity::Variadic,
        ret: None,
        effect: BuiltinEffect::PURE,
        bare_prelude: true,
    },
    BuiltinSpec {
        name: fn_name::ABS,
        arity: Arity::Exact(1),
        ret: None,
        effect: BuiltinEffect::PURE,
        bare_prelude: false,
    },
    BuiltinSpec {
        name: fn_name::HASH_KEY,
        arity: Arity::Exact(1),
        ret: Some(HirType::I64),
        effect: BuiltinEffect::PURE,
        bare_prelude: false,
    },
    BuiltinSpec {
        name: fn_name::CTTZ_I32,
        arity: Arity::Exact(1),
        ret: Some(HirType::I32),
        effect: BuiltinEffect::PURE,
        bare_prelude: false,
    },
    BuiltinSpec {
        name: fn_name::CTTZ_I64,
        arity: Arity::Exact(1),
        ret: Some(HirType::I64),
        effect: BuiltinEffect::PURE,
        bare_prelude: false,
    },
    BuiltinSpec {
        name: fn_name::CTLZ_I32,
        arity: Arity::Exact(1),
        ret: Some(HirType::I32),
        effect: BuiltinEffect::PURE,
        bare_prelude: false,
    },
    BuiltinSpec {
        name: fn_name::CTLZ_I64,
        arity: Arity::Exact(1),
        ret: Some(HirType::I64),
        effect: BuiltinEffect::PURE,
        bare_prelude: false,
    },
    BuiltinSpec {
        name: fn_name::POPCNT_I32,
        arity: Arity::Exact(1),
        ret: Some(HirType::I32),
        effect: BuiltinEffect::PURE,
        bare_prelude: false,
    },
    BuiltinSpec {
        name: fn_name::POPCNT_I64,
        arity: Arity::Exact(1),
        ret: Some(HirType::I64),
        effect: BuiltinEffect::PURE,
        bare_prelude: false,
    },
    BuiltinSpec {
        name: fn_name::STRING_BYTE_AT,
        arity: Arity::Exact(2),
        ret: Some(HirType::I32),
        effect: BuiltinEffect::PURE,
        bare_prelude: false,
    },
    BuiltinSpec {
        name: fn_name::STRING_WORD_AT,
        arity: Arity::Exact(2),
        ret: Some(HirType::I64),
        effect: BuiltinEffect::PURE,
        bare_prelude: false,
    },
    BuiltinSpec {
        name: fn_name::STRING_WORD32_AT,
        arity: Arity::Exact(2),
        ret: Some(HirType::I64),
        effect: BuiltinEffect::PURE,
        bare_prelude: false,
    },
    BuiltinSpec {
        name: fn_name::STRING_BYTE_LEN,
        arity: Arity::Exact(1),
        ret: Some(HirType::I64),
        effect: BuiltinEffect::PURE,
        bare_prelude: false,
    },
    BuiltinSpec {
        name: fn_name::BITREVERSE_I64,
        arity: Arity::Exact(1),
        ret: Some(HirType::I64),
        effect: BuiltinEffect::PURE,
        bare_prelude: false,
    },
    BuiltinSpec {
        name: fn_name::BSWAP_I64,
        arity: Arity::Exact(1),
        ret: Some(HirType::I64),
        effect: BuiltinEffect::PURE,
        bare_prelude: false,
    },
    BuiltinSpec {
        name: fn_name::ROTL_I64,
        arity: Arity::Exact(2),
        ret: Some(HirType::I64),
        effect: BuiltinEffect::PURE,
        bare_prelude: false,
    },
    BuiltinSpec {
        name: fn_name::ROTR_I64,
        arity: Arity::Exact(2),
        ret: Some(HirType::I64),
        effect: BuiltinEffect::PURE,
        bare_prelude: false,
    },
    BuiltinSpec {
        name: fn_name::COMPARE,
        arity: Arity::Exact(2),
        ret: Some(HirType::I32),
        effect: BuiltinEffect::PURE,
        bare_prelude: false,
    },
    BuiltinSpec {
        name: fn_name::SORT_KEY,
        arity: Arity::Exact(1),
        ret: Some(HirType::I64),
        effect: BuiltinEffect::PURE,
        bare_prelude: false,
    },
    BuiltinSpec {
        name: fn_name::STRING_CLONE,
        arity: Arity::Exact(1),
        ret: Some(HirType::String),
        // Lending is load-bearing: a container's element acquisition clones
        // *because* it must not retain the caller's buffer, so `Keeps` would
        // tell `moves_string_into_callee` to suppress the caller's own release.
        effect: BuiltinEffect::PURE,
        bare_prelude: false,
    },
    // stderr twins of `PRINT` / `PRINTLN`: same variadic typed-print dispatch,
    // routed to `axle_eprintf_*` instead of `axle_printf_*`. Appended rather than
    // placed beside their stdout siblings — `BUILTINS` is append-only, its index
    // the serialised `BuiltinId`.
    BuiltinSpec {
        name: fn_name::EPRINT,
        arity: Arity::Variadic,
        ret: None,
        effect: BuiltinEffect::PURE,
        bare_prelude: true,
    },
    BuiltinSpec {
        name: fn_name::EPRINTLN,
        arity: Arity::Variadic,
        ret: None,
        effect: BuiltinEffect::PURE,
        bare_prelude: true,
    },
    // The word accesses, in `word_access::WORD_INTRINSICS` order.
    word_row(0),
    word_row(1),
    word_row(2),
    word_row(3),
    word_row(4),
    word_row(5),
    word_row(6),
    word_row(7),
    word_row(8),
    word_row(9),
    word_row(10),
    word_row(11),
    word_row(12),
    word_row(13),
    word_row(14),
    word_row(15),
    word_row(16),
    word_row(17),
    word_row(18),
    word_row(19),
    word_row(20),
    word_row(21),
    word_row(22),
    word_row(23),
    BuiltinSpec {
        name: fn_name::BSWAP_I32,
        arity: Arity::Exact(1),
        ret: Some(HirType::I32),
        effect: BuiltinEffect::PURE,
        bare_prelude: false,
    },
    BuiltinSpec {
        name: fn_name::SIMD_HOST_RUNS_V3,
        arity: Arity::Exact(0),
        ret: Some(HirType::Bool),
        effect: BuiltinEffect::PURE,
        bare_prelude: false,
    },
    BuiltinSpec {
        name: fn_name::SIMD_HOST_RUNS_V4,
        arity: Arity::Exact(0),
        ret: Some(HirType::Bool),
        effect: BuiltinEffect::PURE,
        bare_prelude: false,
    },
];

/// The argument position of a word intrinsic's buffer: the rows below take the
/// buffer first, the position every buffer-addressing vector op takes too.
pub const WORD_BUFFER_ARGUMENT: usize = BUFFER_ARGUMENT;

/// The unsigned integer a word of `width` reads as, and a store of one takes.
pub const fn word_value_type(width: WordWidth) -> HirType {
    match width {
        WordWidth::W16 => HirType::U16,
        WordWidth::W32 => HirType::U32,
        WordWidth::W64 => HirType::U64,
    }
}

/// The builtin row of the `index`-th word intrinsic. Arguments are the buffer,
/// the byte index and the buffer's length, then the value for a store — the
/// length travels as an argument so it is the `ArrayLen` node sema stamped,
/// read from the source every other guard on the buffer reads.
///
/// A store writes the caller's buffer, so it is declared as writing caller
/// memory through [`WORD_BUFFER_ARGUMENT`]: every analysis that must not look
/// through a buffer write treats it as one.
const fn word_row(index: usize) -> BuiltinSpec {
    let intrinsic = &word_access::WORD_INTRINSICS[index];

    match intrinsic.access.op {
        WordOp::Get => BuiltinSpec {
            name: intrinsic.builtin,
            arity: Arity::Exact(3),
            ret: Some(word_value_type(intrinsic.access.width)),
            effect: BuiltinEffect::PURE,
            bare_prelude: false,
        },
        WordOp::Set => BuiltinSpec {
            name: intrinsic.builtin,
            arity: Arity::Exact(4),
            ret: None,
            effect: BuiltinEffect {
                writes: CallerWrite::ThroughArgument(WORD_BUFFER_ARGUMENT),
                arguments: ArgumentUse::Lends,
            },
            bare_prelude: false,
        },
    }
}
