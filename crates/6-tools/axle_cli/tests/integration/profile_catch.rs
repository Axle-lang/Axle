//! A call made after a `catch` is recorded under the function that caught, not
//! under the callee that threw.
//!
//! An exception leaves its callees through the unwind path, which runs no exit
//! hook, so the thrower's frame is still on the profiler's shadow stack when the
//! handler takes control. Without a repair at the handler, everything the catching
//! function calls afterwards lands beneath the dead frame: a path that never
//! happened, and the handling time charged to the function that raised.
//!
//! The witness is the dump the instrumented binary writes at exit, whose paths
//! are function ids; the sidecar table beside the binary names them.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::process::{self, Command};

use axle_common::abi::profile_format;

use crate::support::workspace_root;

const PROGRAM: &str = "exception Boom {\n\
    \x20   constructor(message : string) { super(message); }\n\
    }\n\
    fn thrower(n : i32) : i32 ! Boom { if (n > 0) { throw Boom(\"x\"); } return 1; }\n\
    fn afterwards(n : i32) : i32 {\n\
    \x20   let mut t : i32 = 0;\n\
    \x20   for (i of 0..n) { t = t + i % 3; }\n\
    \x20   return t;\n\
    }\n\
    fn catcher(n : i32) : i32 {\n\
    \x20   let mut r : i32 = 0;\n\
    \x20   try { r = thrower(n); } catch e : Boom { r = 2; }\n\
    \x20   return r + afterwards(n);\n\
    }\n\
    fn main() : i32 { return catcher(1000) % 2; }\n";

/// Function names by id, read from the table the driver writes beside the binary.
fn names(map: &str) -> HashMap<String, String> {
    map.lines()
        .filter_map(|line| {
            let mut columns = line.split('\t');
            Some((columns.next()?.to_owned(), columns.next()?.to_owned()))
        })
        .collect()
}

/// Every call path the run recorded, as function names outermost first.
fn paths(dump: &str, names: &HashMap<String, String>) -> Vec<Vec<String>> {
    dump.lines()
        .filter_map(|line| profile_format::read_node(line).map(|(path, _)| path))
        .map(|path| {
            path.split(profile_format::PATH_SEPARATOR)
                .map(|id| names.get(id).cloned().unwrap_or_else(|| id.to_owned()))
                .collect()
        })
        .collect()
}

#[test]
fn test_profile_a_call_after_a_catch_is_recorded_under_the_catching_function() {
    let base: PathBuf = workspace_root()
        .join("target")
        .join(format!("it_profile_catch_{}", process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).expect("scratch directory");
    let source = base.join("caught.axle");
    fs::write(&source, PROGRAM).expect("source");
    let binary = base.join(format!("caught{}", std::env::consts::EXE_SUFFIX));
    let dump = base.join("dump.txt");

    let build = Command::new(env!("CARGO_BIN_EXE_axle"))
        .arg("build")
        .arg(&source)
        .arg("--profile-hooks")
        .args(["-O", "0"])
        .arg("-o")
        .arg(&binary)
        .output()
        .expect("run axle build");
    assert!(
        build.status.success(),
        "{}{}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );
    let run = Command::new(&binary)
        .env("AXLE_PROFILE_OUT", &dump)
        .output()
        .expect("run the instrumented program");
    assert!(
        run.status.code().is_some(),
        "the program must run to its end"
    );

    let table = names(&fs::read_to_string(base.join("caught.axlemap")).expect("function table"));
    let recorded = paths(&fs::read_to_string(&dump).expect("profile dump"), &table);

    let under = |parent: &str, child: &str| {
        recorded.iter().any(|p| {
            p.windows(2)
                .any(|pair| pair[0] == parent && pair[1] == child)
        })
    };
    assert!(
        under("catcher", "afterwards"),
        "the call after the catch belongs under the catching function: {recorded:?}"
    );
    assert!(
        !under("thrower", "afterwards"),
        "the call after the catch must not be recorded beneath the thrower: {recorded:?}"
    );
    let _ = fs::remove_dir_all(&base);
}
