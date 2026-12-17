//! The grammar of one entry of a feature string (`+avx2`, `-fma`).
//!
//! Entry: the text between two commas of a `--target-features` value. Exit: the
//! switch and the name it carries, or the one fault that makes the entry no
//! entry of the grammar.
//!
//! The driver refuses a value holding a faulty entry before any code is
//! emitted, and the readers that derive capabilities from the same value
//! ([`SimdCapabilities`](super::SimdCapabilities), [`enabled_features`]) skip
//! one: both ask [`FeatureEntry::parse`], so the entry the user is refused for
//! is exactly the entry the planner ignores. LLVM itself does not trim an
//! entry, so whitespace is a fault here rather than something one reader
//! forgives and another passes through to the backend.
//!
//! [`enabled_features`]: super::features::enabled_features

/// The character that turns a feature on.
pub const ENABLE_SIGN: char = '+';

/// The character that turns a feature off.
pub const DISABLE_SIGN: char = '-';

/// What an entry does to the feature it names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeatureSwitch {
    /// `+name`.
    Enable,
    /// `-name`.
    Disable,
}

/// One well-formed entry: a switch and the name that follows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FeatureEntry<'text> {
    /// Whether the entry turns the feature on or off.
    pub switch: FeatureSwitch,
    /// The name as it follows the sign. It may still be no feature of the
    /// target (`+avx22`, `++avx2` reads as the name `+avx2`): the grammar
    /// settles the shape of an entry, the target settles its meaning.
    pub name: &'text str,
}

/// Why a piece of text is no entry of the grammar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeatureEntryFault {
    /// Nothing, only whitespace, or a bare sign: no name to switch.
    NoName,
    /// Whitespace before or after the entry.
    Padded,
    /// A name with no `+` or `-` before it.
    Unsigned,
}

impl<'text> FeatureEntry<'text> {
    /// Read one entry of a feature string.
    ///
    /// # Errors
    /// The fault that makes `raw` no entry, checked in the order a user fixes
    /// them: an entry with no name first, then its whitespace, then its sign.
    pub fn parse(raw: &'text str) -> Result<Self, FeatureEntryFault> {
        if raw.trim().is_empty() {
            return Err(FeatureEntryFault::NoName);
        }
        if raw.trim() != raw {
            return Err(FeatureEntryFault::Padded);
        }

        let (switch, name) = match raw.strip_prefix(ENABLE_SIGN) {
            Some(name) => (FeatureSwitch::Enable, name),
            None => match raw.strip_prefix(DISABLE_SIGN) {
                Some(name) => (FeatureSwitch::Disable, name),
                None => return Err(FeatureEntryFault::Unsigned),
            },
        };
        match name.is_empty() {
            true => Err(FeatureEntryFault::NoName),
            false => Ok(Self { switch, name }),
        }
    }
}

/// The well-formed entries of a feature string, in order. A faulty entry is
/// skipped: the driver has refused the value it sits in.
pub fn well_formed_entries(list: &str) -> impl Iterator<Item = FeatureEntry<'_>> {
    list.split(',')
        .filter_map(|raw| FeatureEntry::parse(raw).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_reads_the_switch_and_the_name() {
        assert_eq!(
            FeatureEntry::parse("+avx2"),
            Ok(FeatureEntry {
                switch: FeatureSwitch::Enable,
                name: "avx2",
            })
        );
        assert_eq!(
            FeatureEntry::parse("-fma"),
            Ok(FeatureEntry {
                switch: FeatureSwitch::Disable,
                name: "fma",
            })
        );
    }

    #[test]
    fn test_parse_a_doubled_sign_keeps_the_second_as_part_of_the_name() {
        let entry = FeatureEntry::parse("++avx2").expect("the shape is an entry");
        assert_eq!(entry.name, "+avx2");
    }

    #[test]
    fn test_parse_refuses_an_entry_with_no_name() {
        for raw in ["", "  ", "+", "-"] {
            assert_eq!(
                FeatureEntry::parse(raw),
                Err(FeatureEntryFault::NoName),
                "{raw:?}"
            );
        }
    }

    #[test]
    fn test_parse_refuses_whitespace_around_an_entry() {
        for raw in [" +fma", "+fma ", "\t-avx2"] {
            assert_eq!(
                FeatureEntry::parse(raw),
                Err(FeatureEntryFault::Padded),
                "{raw:?}"
            );
        }
    }

    #[test]
    fn test_parse_refuses_a_name_with_no_sign() {
        assert_eq!(
            FeatureEntry::parse("avx2"),
            Err(FeatureEntryFault::Unsigned)
        );
    }

    #[test]
    fn test_well_formed_entries_skips_what_the_driver_refuses() {
        let names: Vec<&str> = well_formed_entries("+avx2, +fma,,fma,-sse2,")
            .map(|entry| entry.name)
            .collect();
        assert_eq!(names, ["avx2", "sse2"]);
    }
}
