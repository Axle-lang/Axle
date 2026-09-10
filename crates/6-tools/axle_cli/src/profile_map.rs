//! The function table a profile is read against.
//!
//! Entry: the lowered `HirProgram` and the sources it came from. Exit: one
//! text file beside the binary, `id \t name \t file \t line`.
//!
//! # Why a file beside the binary and not inside it
//!
//! A profiling build needs names for the frames it records; a release binary
//! needs nothing of the sort. Putting the table in the executable would make
//! every user pay for a reader that does not exist, which is why this
//! compiler emits no DWARF and why the answer here is a sidecar: the binary a
//! release ships is byte-for-byte the one it would have shipped, and the
//! table is a file the profiler reads and nothing else opens.
//!
//! # Why the driver writes it
//!
//! The ids are the compiler's — codegen stamps `HirFunction::id` into the
//! hook call — and the file and line are the `SourceMap`'s, which lives here.
//! Codegen has the first and not the second; the driver has both. So this is
//! the only place the two can be joined, and it is written at the moment the
//! artefact is.

use std::io::Write;
use std::path::Path;

use axle_hir::HirProgram;

use crate::errors::SourceIndex;

/// Extension appended to the artefact's own path.
pub const MAP_EXTENSION: &str = "axlemap";

/// Format marker, so a reader can refuse a file it does not understand.
const HEADER: &str = "# axle-map 1";

/// Write the table for `hir` beside `output`.
///
/// Best-effort: a table that could not be written costs the report its names,
/// not the profile itself, and a build must not fail because a diagnostic
/// sidecar could not be placed.
pub fn write(hir: &HirProgram, sources: &SourceIndex, output: &Path) {
    let path = output.with_extension(MAP_EXTENSION);
    let Ok(mut file) = std::fs::File::create(&path) else {
        return;
    };
    let mut out = String::with_capacity(hir.functions.len() * 64);
    out.push_str(HEADER);
    out.push('\n');
    for f in &hir.functions {
        let (file_path, line) = sources.locate(f.span);
        out.push_str(&format!(
            "{}\t{}\t{}\t{}\n",
            f.id.0,
            f.name,
            file_path,
            line.map_or(0, |l| l)
        ));
    }
    let _ = file.write_all(out.as_bytes());
}

/// One function, as the report names it.
#[derive(Debug, Clone)]
pub struct MappedFn {
    pub name: String,
    pub file: String,
    pub line: u32,
}

/// Read a table back. `None` when the file is absent or is not one.
///
/// A malformed line is skipped rather than refused: the table is a
/// convenience, and one unreadable row should cost one function its name and
/// not the whole report its names.
pub fn read(path: &Path) -> Option<Vec<Option<MappedFn>>> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut lines = text.lines();
    if lines.next()? != HEADER {
        return None;
    }
    let mut table: Vec<Option<MappedFn>> = Vec::new();
    for line in lines {
        let mut parts = line.split('\t');
        let (Some(id), Some(name), Some(file), Some(line_no)) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let Ok(id) = id.parse::<usize>() else {
            continue;
        };
        if table.len() <= id {
            table.resize(id + 1, None);
        }
        table[id] = Some(MappedFn {
            name: name.to_string(),
            file: file.to_string(),
            line: line_no.parse().unwrap_or(0),
        });
    }
    Some(table)
}

#[cfg(test)]
mod tests {
    use super::{read, MAP_EXTENSION};

    #[test]
    fn test_read_of_a_table_indexes_by_id() {
        let dir = std::env::temp_dir().join(format!("axlemap_{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("scratch dir");
        let path = dir.join(format!("t.{MAP_EXTENSION}"));
        std::fs::write(
            &path,
            "# axle-map 1\n0\tmain\tsrc/main.axle\t4\n2\tGrid.churn\tsrc/grid.axle\t11\n",
        )
        .expect("write");
        let table = read(&path).expect("a well-formed table reads");
        assert_eq!(table.len(), 3);
        assert_eq!(table[0].as_ref().map(|f| f.name.as_str()), Some("main"));
        // The gap is a hole, not a shift: ids index the table directly.
        assert!(table[1].is_none());
        assert_eq!(table[2].as_ref().map(|f| f.line), Some(11));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_read_refuses_a_file_that_is_not_a_table() {
        let dir = std::env::temp_dir().join(format!("axlemap_bad_{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("scratch dir");
        let path = dir.join("t.txt");
        std::fs::write(&path, "something else\n").expect("write");
        assert!(read(&path).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_read_skips_a_malformed_row_and_keeps_the_rest() {
        let dir = std::env::temp_dir().join(format!("axlemap_skip_{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("scratch dir");
        let path = dir.join("t.txt");
        std::fs::write(&path, "# axle-map 1\ngarbage\n1\tf\ta.axle\t2\n").expect("write");
        let table = read(&path).expect("the header is well formed");
        assert_eq!(table[1].as_ref().map(|f| f.name.as_str()), Some("f"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
