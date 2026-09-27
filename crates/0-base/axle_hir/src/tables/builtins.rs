//! Single source of truth for builtins — one declarative [`BuiltinSpec`]
//! per builtin.
//!
//! Index in [`BUILTINS`] == numeric value of [`BuiltinId`]. Append-only:
//! reordering or removing an entry breaks serialised HIR (the id is
//! serialised, not the name). Every lookup — name, id, return type,
//! arity — derives from this one table, so the name array and the
//! `return_type_for` chain cannot drift apart.

use axle_common::abi::fn_name;
use axle_common::word::WordWidth;
use axle_common::word_access::{self, WordOp};

use crate::{naming, BuiltinId, HirType};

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
/// forced decision: the field is non-optional, so a new [`BUILTINS`] entry
/// must state whether it writes caller-visible memory and whether it
/// retains an argument.
///
/// Both flags default (via [`BuiltinEffect::PURE`]) to the *optimistic*
/// value, the effect of a pure-compute or stdout-only primitive; the word
/// stores (`setU32BE` and its family) are the rows that declare a write. The
/// query helpers ([`builtin_writes_caller_memory`],
/// [`builtin_retains_arg`]) return the *pessimistic* value for an id past
/// the table, so an out-of-range lookup never under-approximates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BuiltinEffect {
    /// `true` when the builtin may write memory a caller can observe —
    /// reallocate an array through an alias, or mutate a caller-visible
    /// buffer. `false` for a pure-compute or stdout-only builtin (writing
    /// to `stdout` touches neither a cached caller local nor an array
    /// backing store). Read by `call_effects::preserves_caller_locals`
    /// (a writing builtin cannot keep the load cache alive across it) and
    /// `loop_bounds_hoist::scan::runs_user_code` (a writing builtin could
    /// reallocate a hoisted array).
    pub writes_caller_memory: bool,
    /// `true` when the builtin takes ownership of / retains one of its
    /// arguments beyond the call. `false` for every builtin that only
    /// borrows its arguments. Read by
    /// `ffi_string_ownership::facts::arg_is_moved` — a retaining builtin's
    /// `string` argument must not be freed per loop iteration.
    pub retains_arg: bool,
}

impl BuiltinEffect {
    /// The pure-compute / stdout-only effect: writes no caller-visible
    /// memory, retains no argument.
    pub const PURE: Self = Self {
        writes_caller_memory: false,
        retains_arg: false,
    };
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
    pub ret: Option<crate::HirType>,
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
        // Borrows its source and writes only the fresh buffer it returns,
        // which no caller can observe until it is handed back. `retains_arg`
        // is the load-bearing half: a container's element acquisition clones
        // *because* it must not retain the caller's buffer, so a `true` here
        // would tell `ffi_string_ownership::facts::arg_is_moved` the opposite of the
        // reason this builtin exists and suppress the caller's own release.
        effect: BuiltinEffect::PURE,
        bare_prelude: false,
    },
    // stderr twins of `PRINT` / `PRINTLN` — same variadic typed-print
    // dispatch, routed to `axle_eprintf_*` instead of `axle_printf_*`
    // (`hir_codegen::builtins::print::stream_spec`). Appended rather than
    // placed beside their stdout siblings: `BUILTINS` is append-only, its
    // index is the serialised `BuiltinId`.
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
];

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
/// memory: every analysis that must not look through a buffer write treats it
/// as one.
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
                writes_caller_memory: true,
                retains_arg: false,
            },
            bare_prelude: false,
        },
    }
}

/// Best-effort lookup of the return type for a builtin call.
///
/// Read straight off the [`BUILTINS`] table's `ret` field.
pub fn return_type_for(id: BuiltinId) -> Option<crate::HirType> {
    BUILTINS
        .get(id.0 as usize)
        .and_then(|spec| spec.ret.clone())
}

/// The argument-count contract for a builtin, or `None` if the id is
/// past the table.
pub fn arity_for(id: BuiltinId) -> Option<Arity> {
    BUILTINS.get(id.0 as usize).map(|spec| spec.arity)
}

/// The declared [`BuiltinEffect`] of a builtin, or `None` if the id is past
/// the table. The typed-effect accessor the two boolean queries share.
pub fn effect_for(id: BuiltinId) -> Option<BuiltinEffect> {
    BUILTINS.get(id.0 as usize).map(|spec| spec.effect)
}

/// `true` when the builtin `id` may write caller-visible memory (an array
/// realloc through an alias, a caller-visible buffer store). Returns the
/// **pessimistic** `true` for an id past the table — an unknown builtin is
/// assumed to write, so a stale id never under-approximates its effect.
///
/// The SSOT replacing the `HirCallTarget::Builtin(_) => …` spelling test in
/// `call_effects::preserves_caller_locals` and
/// `loop_bounds_hoist::scan::runs_user_code`.
pub fn builtin_writes_caller_memory(id: BuiltinId) -> bool {
    effect_for(id).is_none_or(|e| e.writes_caller_memory)
}

/// `true` when the builtin `id` retains / takes ownership of one of its
/// arguments beyond the call. Returns the **pessimistic** `true` for an id
/// past the table — an unknown builtin is assumed to retain, so a borrowed
/// argument is never freed out from under a retaining callee.
///
/// The SSOT replacing the `HirCallTarget::Builtin(_) => false` spelling test
/// in `ffi_string_ownership::facts::arg_is_moved`.
pub fn builtin_retains_arg(id: BuiltinId) -> bool {
    effect_for(id).is_none_or(|e| e.retains_arg)
}

/// The word intrinsic builtin `id` performs, or `None` when it is not one.
pub fn word_intrinsic(id: BuiltinId) -> Option<&'static word_access::WordIntrinsic> {
    word_access::by_builtin(BUILTINS.get(id.0 as usize)?.name)
}

/// The builtin performing `access`.
pub fn word_builtin(access: word_access::WordAccess) -> Option<BuiltinId> {
    id_for(word_access::of(access)?.builtin)
}

pub fn id_for(name: &str) -> Option<BuiltinId> {
    BUILTINS
        .iter()
        .position(|spec| spec.name == name)
        .map(|i| BuiltinId::new(i as u32))
}

/// Map a bare class-method name to its `__`-prefixed dispatch id
/// (e.g. `"println"` → `BuiltinId::PRINTLN`). No allocation.
pub fn id_for_method(method: &str) -> Option<BuiltinId> {
    BUILTINS
        .iter()
        .position(|spec| spec.name.strip_prefix(naming::INTERNAL_PREFIX) == Some(method))
        .map(|i| BuiltinId::new(i as u32))
}

/// Map a bare, receiver-less identifier to its dispatch id — but only for
/// the small subset of builtins flagged [`BuiltinSpec::bare_prelude`]
/// (`print`, `println`, `eprint`, `eprintln`). Unlike [`id_for_method`],
/// this is the gate a *free-standing* call goes through
/// (`LowerCtx::resolve_callable`'s `bare_callable_builtin`): a builtin whose
/// stripped name collides with a common user identifier (`abs`, `compare`,
/// `sortKey`, …) must stay unreachable this way, which is exactly what the
/// `bare_prelude` flag — read here rather than re-derived from the name —
/// guarantees.
pub fn bare_prelude_id_for(name: &str) -> Option<BuiltinId> {
    BUILTINS
        .iter()
        .position(|spec| {
            spec.bare_prelude && spec.name.strip_prefix(naming::INTERNAL_PREFIX) == Some(name)
        })
        .map(|i| BuiltinId::new(i as u32))
}

pub fn name_for(id: BuiltinId) -> Option<&'static str> {
    BUILTINS.get(id.0 as usize).map(|spec| spec.name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_for_all_builtins() {
        for (i, spec) in BUILTINS.iter().enumerate() {
            let id = BuiltinId::new(i as u32);
            assert_eq!(id_for(spec.name), Some(id));
            assert_eq!(name_for(id), Some(spec.name));
            assert_eq!(arity_for(id), Some(spec.arity));
        }
    }

    #[test]
    fn unknown_inputs_return_none() {
        assert_eq!(id_for("ghost"), None);
        assert_eq!(id_for(""), None);
        assert_eq!(name_for(BuiltinId::new(99)), None);
        assert_eq!(arity_for(BuiltinId::new(99)), None);
        assert_eq!(return_type_for(BuiltinId::new(99)), None);
    }

    #[test]
    fn every_builtin_but_a_word_store_is_pure_and_queries_read_the_field() {
        // Every builtin but a word store is a pure-compute / stdout-only
        // primitive: it writes no caller-visible memory and retains no
        // argument. A word store writes the buffer it is handed, and says so.
        // The test locks both sides, so a future store/retain builtin added
        // without declaring its effect flips this red rather than being
        // silently classified pure.
        for (i, spec) in BUILTINS.iter().enumerate() {
            let id = BuiltinId::new(i as u32);
            let stores =
                word_access::by_builtin(spec.name).is_some_and(|w| w.access.op == WordOp::Set);
            assert_eq!(builtin_writes_caller_memory(id), stores, "{}", spec.name);
            assert!(!builtin_retains_arg(id), "{}", spec.name);
            if !stores {
                assert_eq!(spec.effect, BuiltinEffect::PURE, "{} is pure", spec.name);
            }
        }
    }

    #[test]
    fn effect_queries_are_pessimistic_past_the_table() {
        // An id past the table has no declared effect; the boolean queries
        // must assume the worst (writes + retains) so a stale id never
        // under-approximates and elides a guard / frees a retained arg.
        let ghost = BuiltinId::new(BUILTINS.len() as u32);
        assert_eq!(effect_for(ghost), None);
        assert!(builtin_writes_caller_memory(ghost));
        assert!(builtin_retains_arg(ghost));
    }

    #[test]
    fn return_types_match_the_declared_specs() {
        // print / println / abs fix no return type; the rest do.
        assert_eq!(return_type_for(id_for(fn_name::PRINT).unwrap()), None);
        assert_eq!(return_type_for(id_for(fn_name::ABS).unwrap()), None);
        assert_eq!(
            return_type_for(id_for(fn_name::HASH_KEY).unwrap()),
            Some(HirType::I64)
        );
        assert_eq!(
            return_type_for(id_for(fn_name::COMPARE).unwrap()),
            Some(HirType::I32)
        );
    }

    /// The prelude vocabulary (`print`, `println`, `eprint`, `eprintln`)
    /// resolves through [`bare_prelude_id_for`] by its stripped, unqualified
    /// name — without this, a bare `println(...)` call site has no builtin
    /// to resolve to and the sema identifier resolver reports it undefined.
    #[test]
    fn test_bare_prelude_id_for_resolves_print_family() {
        for (bare, full) in [
            ("print", fn_name::PRINT),
            ("println", fn_name::PRINTLN),
            ("eprint", fn_name::EPRINT),
            ("eprintln", fn_name::EPRINTLN),
        ] {
            assert_eq!(
                bare_prelude_id_for(bare),
                id_for(full),
                "bare name {bare:?} must resolve to the {full:?} builtin"
            );
        }
    }

    /// A builtin NOT flagged `bare_prelude` (`abs`, `hash_key`, `compare`, …)
    /// must stay unreachable by its bare stripped name — the whole point of
    /// the flag is to keep the prelude vocabulary to four names, not resolve
    /// every builtin's method-form name as a free call.  Without this
    /// distinction a user program could accidentally shadow `abs`/`compare`
    /// nowhere near a `Console`-style receiver.
    #[test]
    fn test_bare_prelude_id_for_rejects_non_prelude_builtins() {
        for bare in ["abs", "hash_key", "compare", "sortKey", "cttz_i32"] {
            assert_eq!(
                bare_prelude_id_for(bare),
                None,
                "{bare:?} must not be bare-prelude reachable"
            );
        }
        // Sanity: `bare_prelude_id_for`'s rejection above is the
        // `bare_prelude` gate at work, not a typo in the stripped name —
        // `STRING_BYTE_AT` / `STRING_CLONE` (also `bare_prelude: false`)
        // DO exist as method-form dispatch ids under their own stripped
        // name, proving `id_for_method` still finds them.
        assert!(id_for_method("string_byte_at").is_some());
        assert!(id_for_method("string_clone").is_some());
    }

    /// An unknown name and the empty string must resolve to `None`, exactly
    /// like [`id_for`] / [`id_for_method`] — no panic, no accidental match
    /// on an empty `strip_prefix` result.
    #[test]
    fn test_bare_prelude_id_for_unknown_name_returns_none() {
        assert_eq!(bare_prelude_id_for("ghost"), None);
        assert_eq!(bare_prelude_id_for(""), None);
    }

    /// Every word intrinsic has a builtin row, and the row is the one that
    /// names its access: the rows are listed by index, so an intrinsic added
    /// to the table without its row would reach sema's lookup with none.
    #[test]
    fn test_word_intrinsics_each_have_their_builtin_row() {
        for w in word_access::WORD_INTRINSICS.iter() {
            let id =
                id_for(w.builtin).unwrap_or_else(|| panic!("`{}` has no builtin row", w.builtin));
            assert_eq!(
                word_intrinsic(id).map(|found| found.builtin),
                Some(w.builtin),
                "`{}`'s row names another access",
                w.builtin
            );
        }
    }
}
