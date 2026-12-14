//! Single source of truth for builtins — one declarative [`BuiltinSpec`]
//! per builtin.
//!
//! Index in [`BUILTINS`] == numeric value of `BuiltinId`. Append-only:
//! reordering or removing an entry breaks serialised HIR (the id is
//! serialised, not the name). Every lookup — name, id, return type,
//! arity — derives from this one table, so the name array and the
//! `return_type_for` chain cannot drift apart; those lookups live in
//! [`query`], beside the rows rather than among them.

mod query;
mod table;

pub use query::*;
pub use table::*;

#[cfg(test)]
mod tests {
    use axle_common::abi::fn_name;
    use axle_common::word_access::{self, WordOp};

    use crate::ids::BuiltinId;
    use crate::ty::HirType;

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
        // primitive: it writes no caller-visible memory and retains no argument.
        // A word store writes the buffer it is handed, and says so. The test locks
        // both sides, so a store/retain builtin added without declaring its effect
        // flips this red rather than being silently classified pure.
        for (i, spec) in BUILTINS.iter().enumerate() {
            let id = BuiltinId::new(i as u32);
            let stores =
                word_access::by_builtin(spec.name).is_some_and(|w| w.access.op == WordOp::Set);
            assert_eq!(builtin_writes_caller_memory(id), stores, "{}", spec.name);
            let written = stores.then_some(WORD_BUFFER_ARGUMENT);
            assert_eq!(builtin_written_argument(id), written, "{}", spec.name);
            assert!(!builtin_retains_arg(id), "{}", spec.name);
            if !stores {
                assert_eq!(spec.effect, BuiltinEffect::PURE, "{} is pure", spec.name);
            }
        }
    }

    /// The row-level reading of the argument verdict: a row that keeps an
    /// argument says so, and the pure effect lends every one.
    #[test]
    fn test_keeps_an_argument_reads_the_row_verdict() {
        let keeping = BuiltinEffect {
            arguments: ArgumentUse::Keeps,
            ..BuiltinEffect::PURE
        };
        assert!(keeping.keeps_an_argument());
        assert!(!BuiltinEffect::PURE.keeps_an_argument());
    }

    /// Every row states its verdict on its arguments: none keeps one today, so
    /// a row that does must flip this list rather than ride the default.
    #[test]
    fn test_every_row_lends_its_arguments_explicitly() {
        for spec in BUILTINS {
            assert_eq!(spec.effect.arguments, ArgumentUse::Lends, "{}", spec.name);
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
        assert_eq!(builtin_written_argument(ghost), None);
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

    /// The print family is a classification the table cannot carry as a column,
    /// so it is a list in `query` — and it must name exactly the rows flagged
    /// `bare_prelude`, the four free-standing callables.
    #[test]
    fn test_print_family_is_the_bare_prelude_set() {
        let flagged: Vec<BuiltinId> = BUILTINS
            .iter()
            .enumerate()
            .filter(|(_, spec)| spec.bare_prelude)
            .map(|(i, _)| BuiltinId::new(i as u32))
            .collect();
        assert!(!flagged.is_empty(), "the bare prelude is not empty");
        for id in &flagged {
            assert!(
                is_print_family(*id),
                "{:?} is bare but not a print",
                name_for(*id)
            );
        }
        let printing = (0..BUILTINS.len() as u32)
            .map(BuiltinId::new)
            .filter(|id| is_print_family(*id))
            .count();
        assert_eq!(printing, flagged.len());
    }
}
