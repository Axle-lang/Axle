//! The profile a run left behind, joined with the names the build recorded.
//!
//! Entry: the runtime's dump (call paths as function ids) and the build's
//! function table. Exit: folded stacks — `name;name;name <count>` — which is
//! what a flamegraph renderer reads, and the ordered lists the text report
//! prints.
//!
//! # Two readings of one tree
//!
//! The runtime records each call path once, with what it cost in time and in
//! memory. Folding it by `self_ns` gives the CPU flamegraph; folding the same
//! paths by bytes gives the memory one. They are the same shape over the same
//! nodes, which is the point of measuring both through one mechanism: a wide
//! frame in one and a narrow frame in the other is a question worth asking,
//! and it can only be asked when the two agree about what a frame is.
//!
//! # Live bytes, not allocated bytes, for the memory question
//!
//! "Where is the RAM" is answered by what a path still holds, not by what it
//! has ever asked for. A site that allocates and frees a million buffers has
//! an enormous total and retains nothing; a site that allocates one buffer
//! and keeps it is the one filling the machine. Both are reported, and the
//! ordering is by what is live.

use std::path::Path;
use std::{env, fs};

use crate::profile_map::MappedFn;
use crate::project;

/// Format marker the runtime writes.
const HEADER: &str = "# axle-profile 1";

/// One call path, with what it cost.
#[derive(Debug, Clone)]
pub struct PathCost {
    /// Function ids, outermost first.
    pub path: Vec<u32>,
    pub calls: u64,
    pub self_ns: u64,
    pub alloc_bytes: u64,
    pub live_bytes: u64,
    pub peak_live: u64,
}

/// Everything a dump carried.
#[derive(Debug, Clone, Default)]
pub struct Profile {
    pub paths: Vec<PathCost>,
}

impl Profile {
    /// Total nanoseconds attributed to any frame.
    pub fn total_ns(&self) -> u64 {
        self.paths.iter().map(|p| p.self_ns).sum()
    }

    /// Total bytes still held when the program ended.
    pub fn total_live(&self) -> u64 {
        self.paths.iter().map(|p| p.live_bytes).sum()
    }

    /// The sum of every path's own high-water mark.
    ///
    /// A ceiling and not the program's actual peak: two sites that peak at
    /// different moments are added here as if they had peaked together. The
    /// honest whole-program number is the run's peak resident set, which the
    /// report prints beside it.
    pub fn total_peak(&self) -> u64 {
        self.paths.iter().map(|p| p.peak_live).sum()
    }

    /// Total bytes ever asked for.
    pub fn total_alloc(&self) -> u64 {
        self.paths.iter().map(|p| p.alloc_bytes).sum()
    }
}

/// Read a dump. `None` when the file is absent or is not one — which is what
/// a run that never reached an instrumented function leaves behind.
pub fn read(path: &Path) -> Option<Profile> {
    let text = fs::read_to_string(path).ok()?;
    let mut lines = text.lines();
    if lines.next()? != HEADER {
        return None;
    }
    let mut paths = Vec::new();
    for line in lines {
        // `node <ids> calls self_ns alloc live peak`
        let mut parts = line.split(' ');
        if parts.next() != Some("node") {
            continue;
        }
        let Some(ids) = parts.next() else { continue };
        let numbers: Vec<u64> = parts.filter_map(|n| n.parse().ok()).collect();
        // Six fields exactly: a short row is a truncated write, and guessing
        // which of the six is missing would put a byte count in a time column.
        let [calls, self_ns, alloc_bytes, live_bytes, peak_live] = numbers[..] else {
            continue;
        };
        let path: Vec<u32> = ids.split(';').filter_map(|i| i.parse().ok()).collect();
        if path.is_empty() {
            continue;
        }
        paths.push(PathCost {
            path,
            calls,
            self_ns,
            alloc_bytes,
            live_bytes,
            peak_live,
        });
    }
    Some(Profile { paths })
}

/// Which measurement a fold reads off each path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Measure {
    /// Nanoseconds spent in the frame itself.
    SelfTime,
    /// Bytes allocated by the frame and not yet returned.
    LiveBytes,
    /// Bytes the frame ever asked for.
    AllocatedBytes,
    /// The most bytes the frame held at once.
    ///
    /// The answer to "where is the RAM": a site that allocates and frees in a
    /// loop ends at zero live and is still what sets the program's footprint
    /// while it runs. Ordering by what is live *at exit* would rank it last
    /// and rank a leak first, which is a different question.
    PeakLive,
}

impl Measure {
    fn of(self, path: &PathCost) -> u64 {
        match self {
            Measure::SelfTime => path.self_ns,
            Measure::LiveBytes => path.live_bytes,
            Measure::AllocatedBytes => path.alloc_bytes,
            Measure::PeakLive => path.peak_live,
        }
    }
}

/// Fold a profile into the `a;b;c <count>` form a flamegraph renderer reads.
///
/// A path whose measurement is zero is dropped: a renderer draws nothing for
/// it, and keeping it makes a memory graph mostly frames that allocated
/// nothing.
pub fn fold(profile: &Profile, table: &[Option<MappedFn>], measure: Measure) -> String {
    let mut out = String::new();
    for path in &profile.paths {
        let value = measure.of(path);
        if value == 0 {
            continue;
        }
        for (i, id) in path.path.iter().enumerate() {
            if i > 0 {
                out.push(';');
            }
            out.push_str(&name_of(table, *id));
        }
        out.push(' ');
        out.push_str(&value.to_string());
        out.push('\n');
    }
    out
}

/// One row of a text report.
#[derive(Debug, Clone)]
pub struct Row {
    pub name: String,
    pub site: String,
    pub value: u64,
    pub calls: u64,
    pub secondary: u64,
}

/// The heaviest frames by `measure`, summed per function.
///
/// Summed per **function** and not per path: the flamegraph is where the
/// paths are read apart, and a list that repeated `malloc` under nine callers
/// would bury the answer it exists to give.
pub fn top(
    profile: &Profile,
    table: &[Option<MappedFn>],
    measure: Measure,
    limit: usize,
) -> Vec<Row> {
    use std::collections::HashMap;
    let mut per_fn: HashMap<u32, (u64, u64, u64)> = HashMap::new();
    for path in &profile.paths {
        let Some(leaf) = path.path.last() else {
            continue;
        };
        let entry = per_fn.entry(*leaf).or_insert((0, 0, 0));
        entry.0 += measure.of(path);
        entry.1 += path.calls;
        entry.2 += match measure {
            Measure::SelfTime => path.live_bytes,
            _ => path.live_bytes,
        };
    }
    let mut rows: Vec<Row> = per_fn
        .into_iter()
        .filter(|(_, (value, _, _))| *value > 0)
        .map(|(id, (value, calls, secondary))| Row {
            name: name_of(table, id),
            site: site_of(table, id),
            value,
            calls,
            secondary,
        })
        .collect();
    // By value, then by name: equal rows must not swap between runs, or a
    // diff of two reports is noise.
    rows.sort_by(|a, b| b.value.cmp(&a.value).then_with(|| a.name.cmp(&b.name)));
    rows.truncate(limit);
    rows
}

fn name_of(table: &[Option<MappedFn>], id: u32) -> String {
    match table.get(id as usize).and_then(|f| f.as_ref()) {
        Some(f) => f.name.clone(),
        // A function the table does not carry still has a place in the tree;
        // naming it by its id keeps the shape readable instead of collapsing
        // several unknowns into one frame.
        None => format!("fn#{id}"),
    }
}

/// `file:line`, with the path folded the way every other report renders one.
fn site_of(table: &[Option<MappedFn>], id: u32) -> String {
    let Some(f) = table.get(id as usize).and_then(|f| f.as_ref()) else {
        return String::new();
    };
    // Relative to where the user is standing when it can be: an absolute
    // path is most of a terminal line and none of the answer.
    let path = Path::new(&f.file);
    let file = env::current_dir()
        .ok()
        .and_then(|cwd| path.strip_prefix(&cwd).ok())
        .map(|rel| rel.display().to_string())
        .unwrap_or_else(|| project::readable(path));
    if f.line > 0 {
        format!("{file}:{}", f.line)
    } else {
        file
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{fold, top, Measure, PathCost, Profile};
    use crate::profile_map::MappedFn;

    fn table() -> Vec<Option<MappedFn>> {
        vec![
            Some(MappedFn {
                name: "main".into(),
                file: "src/main.axle".into(),
                line: 4,
            }),
            Some(MappedFn {
                name: "mesh".into(),
                file: "src/chunk.axle".into(),
                line: 88,
            }),
        ]
    }

    fn profile() -> Profile {
        Profile {
            paths: vec![
                PathCost {
                    path: vec![0],
                    calls: 1,
                    self_ns: 500,
                    alloc_bytes: 0,
                    live_bytes: 0,
                    peak_live: 0,
                },
                PathCost {
                    path: vec![0, 1],
                    calls: 30,
                    self_ns: 9500,
                    alloc_bytes: 4096,
                    live_bytes: 2048,
                    peak_live: 4096,
                },
            ],
        }
    }

    #[test]
    fn test_fold_names_every_frame_of_the_path() {
        assert_eq!(
            fold(&profile(), &table(), Measure::SelfTime),
            "main 500\nmain;mesh 9500\n"
        );
    }

    #[test]
    fn test_fold_drops_a_path_with_nothing_to_show() {
        // `main` allocated nothing, so it is absent from the memory fold —
        // a renderer draws nothing for a zero and the frame is noise.
        assert_eq!(
            fold(&profile(), &table(), Measure::LiveBytes),
            "main;mesh 2048\n"
        );
    }

    #[test]
    fn test_top_sums_per_function_and_orders_by_the_measure() {
        let rows = top(&profile(), &table(), Measure::SelfTime, 10);
        assert_eq!(rows[0].name, "mesh");
        assert_eq!(rows[0].value, 9500);
        assert_eq!(rows[0].calls, 30);
        // The separator is the platform's: `project::readable` rebuilds the
        // path through a `PathBuf`, so a literal `/` here asserts one
        // operating system and fails on the other.
        let file: PathBuf = ["src", "chunk.axle"].iter().collect();
        assert_eq!(rows[0].site, format!("{}:88", file.display()));
        assert_eq!(rows[1].name, "main");
    }

    #[test]
    fn test_top_by_live_bytes_leaves_out_what_holds_nothing() {
        let rows = top(&profile(), &table(), Measure::LiveBytes, 10);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "mesh");
    }

    #[test]
    fn test_a_function_the_table_does_not_carry_keeps_its_own_frame() {
        let rows = top(&profile(), &[], Measure::SelfTime, 10);
        assert!(rows.iter().any(|r| r.name == "fn#1"));
        assert!(rows.iter().any(|r| r.name == "fn#0"));
    }
}
