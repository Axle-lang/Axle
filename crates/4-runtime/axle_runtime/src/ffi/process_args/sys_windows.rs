//! The Windows half of [`super`]: the raw command line, split the way the
//! platform documents.
//!
//! Windows hands a process one string, not a vector, so the split is this
//! module's. It follows the rules `CommandLineToArgvW` is specified by, and
//! does not **call** it: that entry point lives in `shell32`, and naming it
//! from the object every compiled program links would put a `shell32` import
//! in each of their import tables — a smaller version of the very cost this
//! folder exists to remove. `GetCommandLineW` is `kernel32`, which every
//! program already carries.
//!
//! The **W** entry point and not the ANSI one: the ANSI form renders the line
//! through the process code page, which is lossy for any path or argument
//! outside it, and this crate's strings are UTF-8.

/// Longest command line this seam will read, in UTF-16 code units.
///
/// A bound on the scan for the terminator rather than a limit Windows imposes
/// — the platform's own cap is well below it. It exists so a corrupted pointer
/// cannot turn the scan into an unbounded read.
const MAX_COMMAND_LINE_UNITS: usize = 64 * 1024;

extern "system" {
    /// The whole command line of this process, NUL-terminated. The buffer
    /// belongs to the system and stays valid for the life of the process.
    fn GetCommandLineW() -> *const u16;
}

/// The command line, `argv[0]` first, or empty when the platform hands back
/// nothing.
pub(super) fn capture() -> Vec<String> {
    // SAFETY: a no-argument call returning a pointer to a system-owned,
    // NUL-terminated buffer live for the process. Null is not a documented
    // result and is treated as "no answer" rather than dereferenced.
    let line = unsafe { GetCommandLineW() };
    if line.is_null() {
        return Vec::new();
    }
    let mut units = Vec::new();
    for offset in 0..MAX_COMMAND_LINE_UNITS {
        // SAFETY: `line` is non-null and NUL-terminated; the loop stops at the
        // terminator, and the bound stops it anyway should the buffer not
        // carry one.
        let unit = unsafe { *line.add(offset) };
        if unit == 0 {
            break;
        }
        units.push(unit);
    }
    split(&units)
        .into_iter()
        // Dropped rather than replaced when the argument is not well-formed
        // UTF-16: a mangled argument would still match a flag name and could
        // be acted on, where an absent one simply is not found. Same policy as
        // the unix seam's.
        .filter_map(|arg| String::from_utf16(&arg).ok())
        .collect()
}

/// `true` for the two characters Windows separates arguments on.
fn is_separator(unit: u16) -> bool {
    unit == u16::from(b' ') || unit == u16::from(b'\t')
}

const QUOTE: u16 = b'"' as u16;
const BACKSLASH: u16 = b'\\' as u16;

/// Split a command line into its arguments, per the rules `CommandLineToArgvW`
/// is specified by.
///
/// `argv[0]` is deliberately not parsed like the rest: the platform reads it
/// as everything up to the first separator, or — when the line opens with a
/// quote — everything up to the closing quote, with **no** backslash escaping.
/// A program installed under a path containing a backslash before a quote is
/// exactly where treating it like an ordinary argument goes wrong.
fn split(line: &[u16]) -> Vec<Vec<u16>> {
    let mut args = Vec::new();
    let mut at = skip_separators(line, 0);
    if at < line.len() {
        let (program, next) = split_program(line, at);
        args.push(program);
        at = next;
    }
    loop {
        at = skip_separators(line, at);
        if at >= line.len() {
            return args;
        }
        let (arg, next) = split_argument(line, at);
        args.push(arg);
        at = next;
    }
}

/// The first index at or after `from` that is not a separator.
fn skip_separators(line: &[u16], from: usize) -> usize {
    let mut at = from;
    while line.get(at).copied().is_some_and(is_separator) {
        at += 1;
    }
    at
}

/// `argv[0]` and the index just past it. See [`split`] for why it has its own
/// rules.
fn split_program(line: &[u16], from: usize) -> (Vec<u16>, usize) {
    let mut arg = Vec::new();
    let mut at = from;
    if line.get(at) == Some(&QUOTE) {
        at += 1;
        while let Some(&unit) = line.get(at) {
            at += 1;
            if unit == QUOTE {
                return (arg, at);
            }
            arg.push(unit);
        }
        return (arg, at);
    }
    while let Some(&unit) = line.get(at) {
        if is_separator(unit) {
            break;
        }
        arg.push(unit);
        at += 1;
    }
    (arg, at)
}

/// One argument after `argv[0]`, and the index just past it.
///
/// The backslash rule, which is the whole of the subtlety: a run of `2n`
/// backslashes before a quote is `n` backslashes and the quote toggles quoting;
/// a run of `2n+1` is `n` backslashes and a **literal** quote. A run not
/// followed by a quote is literal in full.
fn split_argument(line: &[u16], from: usize) -> (Vec<u16>, usize) {
    let mut arg = Vec::new();
    let mut at = from;
    let mut quoted = false;
    while let Some(&unit) = line.get(at) {
        if !quoted && is_separator(unit) {
            break;
        }
        if unit == BACKSLASH {
            let run_start = at;
            while line.get(at) == Some(&BACKSLASH) {
                at += 1;
            }
            let run = at - run_start;
            if line.get(at) == Some(&QUOTE) {
                arg.extend(core::iter::repeat_n(BACKSLASH, run / 2));
                at += 1;
                if run % 2 == 1 {
                    arg.push(QUOTE);
                } else {
                    quoted = !quoted;
                }
            } else {
                arg.extend(core::iter::repeat_n(BACKSLASH, run));
            }
            continue;
        }
        if unit == QUOTE {
            quoted = !quoted;
            at += 1;
            continue;
        }
        arg.push(unit);
        at += 1;
    }
    (arg, at)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Split `text` and render the arguments, so a case reads as what a user
    /// typed and what the program should receive.
    fn parts(text: &str) -> Vec<String> {
        let units: Vec<u16> = text.encode_utf16().collect();
        split(&units)
            .into_iter()
            .map(|arg| String::from_utf16(&arg).unwrap_or_default())
            .collect()
    }

    /// The ordinary shape: a program and two flags, separated by runs of
    /// whitespace of any width.
    #[test]
    fn test_split_separates_on_runs_of_whitespace() {
        assert_eq!(parts("prog --flag value"), ["prog", "--flag", "value"]);
        assert_eq!(parts("  prog\t\t--flag  "), ["prog", "--flag"]);
        assert_eq!(parts(""), Vec::<String>::new());
        assert_eq!(parts("   "), Vec::<String>::new());
    }

    /// A quoted run is one argument, separators and all, and the quotes
    /// themselves are not part of it. An empty pair is a real, empty argument.
    #[test]
    fn test_split_keeps_a_quoted_run_whole() {
        assert_eq!(parts(r#"prog "two words""#), ["prog", "two words"]);
        assert_eq!(parts(r#"prog "" tail"#), ["prog", "", "tail"]);
        assert_eq!(parts(r#"prog a"b c"d"#), ["prog", "ab cd"]);
    }

    /// The backslash rule. A doubled run before a quote halves and the quote
    /// still toggles; an odd run halves and the quote survives as text; a run
    /// with no quote after it is literal in full — which is every Windows path.
    #[test]
    fn test_split_applies_the_backslash_rule_only_before_a_quote() {
        assert_eq!(parts(r#"prog c:\dir\file"#), ["prog", r"c:\dir\file"]);
        assert_eq!(parts(r#"prog \"quoted\""#), ["prog", r#""quoted""#]);
        assert_eq!(parts(r#"prog "a\\" b"#), ["prog", r"a\", "b"]);
        assert_eq!(parts(r#"prog "a\\\" b""#), ["prog", r#"a\" b"#]);
    }

    /// `argv[0]` is not parsed like the rest: a quote opens it and the next
    /// quote closes it, with no backslash escaping in between. Parsing it like
    /// an ordinary argument mangles exactly the installed paths that end in a
    /// backslash before the closing quote.
    #[test]
    fn test_split_reads_the_program_by_its_own_rules() {
        assert_eq!(
            parts(r#""c:\program files\a.exe" --flag"#),
            [r"c:\program files\a.exe", "--flag"]
        );
        assert_eq!(parts(r#""c:\dir\\" tail"#), [r"c:\dir\\", "tail"]);
        assert_eq!(parts(r#"a\b.exe --flag"#), [r"a\b.exe", "--flag"]);
    }
}
