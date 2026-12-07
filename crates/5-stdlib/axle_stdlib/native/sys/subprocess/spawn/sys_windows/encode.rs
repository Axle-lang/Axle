//! What `CreateProcessW` is handed instead of an argument vector: one command
//! line, and one environment block.
//!
//! Windows has no `argv`. A process receives a single string and splits it
//! itself, so the *caller* has to write the quoting the callee will undo —
//! and the rule it undoes it by is the C runtime's, which every language's
//! startup code implements. Getting it wrong does not fail: it runs the
//! program with different arguments than the ones that were written, which is
//! why this lives in its own module with its own tests rather than inline at
//! the spawn.
//!
//! Entry: `&str`s owned by the builder. Exit: NUL-terminated UTF-16 buffers,
//! or `None` for text this interface cannot carry — an interior NUL, which is
//! where a string would silently end.

use std::collections::BTreeMap;

/// `text` as a NUL-terminated UTF-16 buffer, or `None` when it carries an
/// interior NUL — which the OS would read as the end of the string, running
/// something other than what was asked for.
pub(super) fn wide(text: &str) -> Option<Vec<u16>> {
    if text.contains('\u{0}') {
        return None;
    }
    let mut out: Vec<u16> = text.encode_utf16().collect();
    out.push(0);
    Some(out)
}

/// The command line `CreateProcessW` parses back into an argument vector.
///
/// The program is quoted unconditionally: a path with a space in it is the
/// ordinary case on this platform, and an unquoted one is read as two
/// arguments.
pub(super) fn command_line(command: &str, args: &[String]) -> Option<Vec<u16>> {
    let mut out: Vec<u16> = Vec::new();
    append_argument(&mut out, command, Quoting::Always)?;
    // Which parser reads these back decides how they must be written — see
    // `routes_through_cmd`. The program name itself is quoted the ordinary way
    // either way: it is a path the OS resolves, not text the interpreter acts
    // on.
    let batch = routes_through_cmd(command);
    for arg in args {
        out.push(u16::from(b' '));
        if batch {
            append_cmd_argument(&mut out, arg)?;
        } else {
            append_argument(&mut out, arg, Quoting::WhenNeeded)?;
        }
    }
    out.push(0);
    Some(out)
}
/// Whether `CreateProcessW` will route this target through `cmd.exe`.
///
/// A `.bat` / `.cmd` is not an image the loader can start: the OS hands it to
/// the command interpreter, whose parser runs **before** the C runtime's and
/// obeys none of its rules. Everything [`append_argument`] does is undone
/// there, so the target decides which encoder an argument gets.
///
/// Win32 drops trailing dots and spaces from the last path component, so
/// `build.bat.` names the same file as `build.bat` and must be read the same.
fn routes_through_cmd(command: &str) -> bool {
    let lower = command.trim_end_matches(['.', ' ']).to_ascii_lowercase();
    lower.ends_with(".bat") || lower.ends_with(".cmd")
}

/// Append one argument for a target the command interpreter will re-parse.
///
/// `cmd.exe` acts on `&`, `|`, `<`, `>`, `(`, `)`, `^` and `%` before any
/// argument splitting happens, and backslash escaping means nothing to it. An
/// argument carrying one of them is therefore not an argument: `addArg("x&
/// calc")` against `build.bat` runs `calc`. That is CVE-2024-24576's shape.
///
/// Two answers, and the split is what can be undone reliably:
///
/// * A metacharacter is escaped with `^`, which the interpreter strips before
///   acting, and the argument arrives whole.
/// * `%` is **refused**, along with `\r` and `\n`. `%VAR%` expands inside
///   quotes and outside them alike and `^%` does not stop it, so there is no
///   spelling that carries a literal percent through; a newline ends the
///   command line rather than sitting in it. Refusing gives the caller an
///   error it can act on, where guessing gives it a different command than
///   the one it wrote — the failure this whole module exists to prevent.
fn append_cmd_argument(out: &mut Vec<u16>, arg: &str) -> Option<()> {
    if arg.contains(['\u{0}', '\r', '\n', '%']) {
        return None;
    }
    const QUOTE: u16 = b'"' as u16;
    const CARET: u16 = b'^' as u16;

    // Quoted whatever it holds: the interpreter splits on unquoted whitespace
    // too, and a quoted empty argument is the only way to pass one at all.
    out.push(CARET);
    out.push(QUOTE);
    for unit in arg.encode_utf16() {
        let ch = char::from_u32(u32::from(unit));
        let meta = matches!(
            ch,
            Some('&') | Some('|') | Some('<') | Some('>') | Some('(') | Some(')') | Some('^')
        );
        if meta {
            out.push(CARET);
        }
        if unit == QUOTE {
            // A quote would end the run the interpreter is reading; `^"`
            // carries it and keeps the rest of the argument inside.
            out.push(CARET);
        }
        out.push(unit);
    }
    out.push(CARET);
    out.push(QUOTE);
    Some(())
}

/// Whether an argument is wrapped in quotes even when nothing forces it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Quoting {
    /// Quote it whatever it contains — what the program name gets.
    Always,
    /// Quote only when the argument would otherwise be split or vanish.
    WhenNeeded,
}

/// Append one argument, escaped so the C runtime's parser recovers it byte
/// for byte.
///
/// The rule it inverts: a run of backslashes is literal unless a `"` follows
/// it, in which case the run is doubled and the quote escaped. A run at the
/// very end of a quoted argument is followed by the closing quote, so it is
/// doubled too.
fn append_argument(out: &mut Vec<u16>, arg: &str, quoting: Quoting) -> Option<()> {
    if arg.contains('\u{0}') {
        return None;
    }
    const QUOTE: u16 = b'"' as u16;
    const BACKSLASH: u16 = b'\\' as u16;
    let quoted = quoting == Quoting::Always || arg.is_empty() || arg.contains([' ', '\t']);
    if quoted {
        out.push(QUOTE);
    }
    let mut backslashes = 0usize;
    for unit in arg.encode_utf16() {
        if unit == BACKSLASH {
            backslashes += 1;
        } else {
            if unit == QUOTE {
                // The run is about to precede a quote: double it, then escape
                // the quote itself with one more.
                for _ in 0..=backslashes {
                    out.push(BACKSLASH);
                }
            }
            backslashes = 0;
        }
        out.push(unit);
    }
    if quoted {
        // The closing quote is about to follow this run, so it counts as a
        // run before a quote and doubles for the same reason.
        for _ in 0..backslashes {
            out.push(BACKSLASH);
        }
        out.push(QUOTE);
    }
    Some(())
}

/// The child's environment block: every `NAME=VALUE` of `parent`, with
/// `overrides` layered on top, terminated by an empty entry.
///
/// Sorted, and keyed on the upper-cased name: environment names are
/// case-insensitive on this platform, so `Path` and `PATH` are one variable
/// and an override written either way has to replace the other. The order is
/// what `CreateProcessW` documents an environment block as being in.
///
/// `None` when an override carries an interior NUL — the byte an entry ends
/// at, so one inside a value would truncate the block.
pub(super) fn environment_block(
    parent: &[Vec<u16>],
    overrides: &[(String, String)],
) -> Option<Vec<u16>> {
    let mut table: BTreeMap<Vec<u16>, Vec<u16>> = BTreeMap::new();
    for entry in parent {
        table.insert(upper_name(entry), entry.clone());
    }
    for (key, value) in overrides {
        if key.contains('\u{0}') || value.contains('\u{0}') {
            return None;
        }
        let mut entry: Vec<u16> = key.encode_utf16().collect();
        entry.push(u16::from(b'='));
        entry.extend(value.encode_utf16());
        table.insert(upper_name(&entry), entry);
    }
    let mut block: Vec<u16> = Vec::new();
    for entry in table.values() {
        block.extend_from_slice(entry);
        block.push(0);
    }
    // An empty entry closes the block. A block with no entries at all is
    // still two units, because the reader stops at an entry of length zero.
    block.push(0);
    Some(block)
}

/// The upper-cased name of a `NAME=VALUE` entry.
///
/// The scan starts at index 1, not 0: the per-drive working directories the
/// shell keeps are spelled `=C:=C:\some\dir`, so an entry may legitimately
/// *begin* with the separator and its name is `=C:`.
fn upper_name(entry: &[u16]) -> Vec<u16> {
    let separator = u16::from(b'=');
    let end = entry
        .iter()
        .skip(1)
        .position(|&u| u == separator)
        .map(|i| i + 1)
        .unwrap_or(entry.len());
    entry
        .get(..end)
        .unwrap_or(entry)
        .iter()
        .map(|&u| match u8::try_from(u) {
            Ok(byte) => u16::from(byte.to_ascii_uppercase()),
            Err(_) => u,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(command: &str, args: &[&str]) -> Option<String> {
        let owned: Vec<String> = args.iter().map(|a| (*a).to_string()).collect();
        command_line(command, &owned).map(|w| String::from_utf16_lossy(&w[..w.len() - 1]))
    }

    #[test]
    fn test_a_batch_target_escapes_the_interpreter_metacharacters() {
        // `CreateProcessW` hands a `.bat` to `cmd.exe`, whose parser runs
        // before any argument splitting and obeys no backslash rule. An
        // unescaped `&` here is a second command, not text — CVE-2024-24576.
        let got = line("build.bat", &["x&calc"]).expect("a batch argument encodes");
        assert!(
            got.contains("^&"),
            "the interpreter's `&` must be escaped, got: {got}"
        );
        assert!(
            !got.contains("x&calc"),
            "the raw metacharacter must not survive, got: {got}"
        );
    }

    #[test]
    fn test_the_same_argument_to_an_exe_keeps_the_c_runtime_rule() {
        // The target decides the encoder: an `.exe` is read back by the C
        // runtime, which does not act on `&`, so escaping it there would
        // change the argument the program receives.
        let got = line("build.exe", &["x&calc"]).expect("an exe argument encodes");
        assert!(got.contains("x&calc"), "got: {got}");
        assert!(
            !got.contains("^&"),
            "an exe argument must not be caret-escaped, got: {got}"
        );
    }

    #[test]
    fn test_a_batch_argument_carrying_a_percent_is_refused() {
        // `%VAR%` expands inside quotes and outside them alike, and `^%` does
        // not stop it — there is no spelling that carries a literal percent
        // through the interpreter. A refusal the caller can act on beats a
        // command other than the one it wrote.
        assert!(line("build.bat", &["%PATH%"]).is_none());
        assert!(line("build.cmd", &["a%b"]).is_none());
        // The same text is ordinary for an image the loader starts.
        assert!(line("build.exe", &["%PATH%"]).is_some());
    }

    #[test]
    fn test_a_batch_argument_carrying_a_newline_is_refused() {
        // A newline ends the command line rather than sitting in it.
        assert!(line("run.CMD", &["a\nb"]).is_none());
        assert!(line("run.bat", &["a\rb"]).is_none());
    }

    #[test]
    fn test_the_batch_extension_is_matched_without_regard_to_case() {
        // The loader does not care, so neither may this.
        assert!(routes_through_cmd("Build.BAT"));
        assert!(routes_through_cmd(r"C:\tools\Deploy.Cmd"));
        assert!(!routes_through_cmd("build.exe"));
        assert!(!routes_through_cmd("bat"));
    }

    #[test]
    fn test_a_batch_target_with_trailing_dots_or_spaces_is_still_a_batch() {
        // Win32 strips them, so the loader still starts `build.bat` through
        // `cmd.exe`; the encoder has to agree or `&` is a second command.
        for target in ["build.bat.", "build.bat ", "build.cmd. .", "build.bat..."] {
            let got = line(target, &["x&calc"]).expect("a batch argument encodes");
            assert!(
                got.contains("^&"),
                "{target:?} must use the batch encoder, got: {got}"
            );
        }
        assert!(!routes_through_cmd("build.exe."));
        assert!(!routes_through_cmd("..."));
    }

    fn rendered(command: &str, args: &[&str]) -> String {
        let owned: Vec<String> = args.iter().map(|a| (*a).to_string()).collect();
        let line = command_line(command, &owned).expect("no interior NUL in this input");
        let without_terminator = line.get(..line.len() - 1).unwrap_or(&line);
        String::from_utf16_lossy(without_terminator)
    }

    #[test]
    fn test_command_line_quotes_the_program_unconditionally() {
        assert_eq!(rendered("cmd", &[]), "\"cmd\"");
    }

    #[test]
    fn test_command_line_leaves_a_plain_argument_unquoted() {
        assert_eq!(rendered("p", &["plain"]), "\"p\" plain");
    }

    #[test]
    fn test_command_line_quotes_an_argument_containing_a_space() {
        assert_eq!(rendered("p", &["two words"]), "\"p\" \"two words\"");
    }

    /// An empty argument must survive as an empty argument rather than
    /// disappearing from the vector the child rebuilds.
    #[test]
    fn test_command_line_keeps_an_empty_argument() {
        assert_eq!(rendered("p", &["", "after"]), "\"p\" \"\" after");
    }

    /// A quote inside an argument is escaped, and the backslash run before it
    /// is doubled — the rule the C runtime's parser inverts.
    #[test]
    fn test_command_line_escapes_a_quote_and_the_run_before_it() {
        assert_eq!(rendered("p", &["a\"b"]), "\"p\" a\\\"b");
        assert_eq!(rendered("p", &["a\\\"b"]), "\"p\" a\\\\\\\"b");
    }

    /// A trailing backslash run is followed by the closing quote, so it
    /// doubles too. Without this the closing quote is escaped and the
    /// argument swallows the rest of the line.
    #[test]
    fn test_command_line_doubles_a_trailing_backslash_run_inside_quotes() {
        assert_eq!(rendered("p", &["dir\\"]), "\"p\" dir\\");
        assert_eq!(rendered("p", &["a dir\\"]), "\"p\" \"a dir\\\\\"");
    }

    #[test]
    fn test_command_line_refuses_an_argument_with_an_interior_nul() {
        let args = vec!["a\u{0}b".to_string()];
        assert!(command_line("p", &args).is_none());
    }

    #[test]
    fn test_wide_refuses_an_interior_nul_and_terminates_what_it_accepts() {
        assert!(wide("a\u{0}b").is_none());
        assert_eq!(wide("hi"), Some(vec![b'h' as u16, b'i' as u16, 0]));
    }

    fn entry(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    fn entries_of(block: &[u16]) -> Vec<String> {
        block
            .split(|&u| u == 0)
            .filter(|part| !part.is_empty())
            .map(String::from_utf16_lossy)
            .collect()
    }

    #[test]
    fn test_environment_block_layers_an_override_over_the_parent() {
        let parent = vec![entry("A=1"), entry("B=2")];
        let overrides = vec![("B".to_string(), "changed".to_string())];
        let block = environment_block(&parent, &overrides).expect("no NUL in this input");
        assert_eq!(entries_of(&block), vec!["A=1", "B=changed"]);
    }

    /// Names are case-insensitive here, so an override spelled differently
    /// from the inherited entry must still replace it rather than sit beside
    /// it — two `PATH`s and the child reads whichever comes first.
    #[test]
    fn test_environment_block_override_replaces_a_differently_cased_name() {
        let parent = vec![entry("Path=inherited")];
        let overrides = vec![("PATH".to_string(), "replaced".to_string())];
        let block = environment_block(&parent, &overrides).expect("no NUL in this input");
        assert_eq!(entries_of(&block), vec!["PATH=replaced"]);
    }

    /// The per-drive working directories the shell keeps begin with the
    /// separator; their name is `=C:` and not the empty string, or they would
    /// all collapse onto one entry.
    #[test]
    fn test_environment_block_keeps_each_per_drive_entry() {
        let parent = vec![entry("=C:=C:\\one"), entry("=D:=D:\\two")];
        let block = environment_block(&parent, &[]).expect("no NUL in this input");
        assert_eq!(entries_of(&block), vec!["=C:=C:\\one", "=D:=D:\\two"]);
    }

    #[test]
    fn test_environment_block_ends_with_an_empty_entry() {
        let block = environment_block(&[entry("A=1")], &[]).expect("no NUL in this input");
        assert_eq!(block.last(), Some(&0u16));
        assert_eq!(block.len(), "A=1".len() + 2);
    }

    #[test]
    fn test_environment_block_refuses_an_override_with_an_interior_nul() {
        let overrides = vec![("K".to_string(), "a\u{0}b".to_string())];
        assert!(environment_block(&[], &overrides).is_none());
    }
}
