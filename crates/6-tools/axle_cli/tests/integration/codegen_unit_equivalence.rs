//! One property: **a program built as one object file and as several behaves
//! the same.**
//!
//! A split build changes the linkage of every user function, replicates the
//! `alwaysinline` bodies into each unit, and gives one unit the arena cursor and
//! the hash key that the others reference. Every one of those is a way to get a
//! program that still links and no longer runs: two arena cursors over one chunk
//! pool hand out overlapping memory, two hash keys make a map insert unfindable,
//! and a body defined twice or not at all is a link failure at best.
//!
//! None of that shows up in any other guard. The run-only corpus builds at one
//! unit count; the IR-text guards read a single module. This is the pair, and it
//! is the anti-double-free tripwire again: a leak or a double free introduced by
//! the split shows up here as a differing exit code.
//!
//! Exit code and stdout, byte for byte, one unit against several — the same
//! comparison and the same exclusion of stderr as
//! [`opt_floor_equivalence`](super::opt_floor_equivalence).

use std::fs;

use axle_cli::pipeline::PipelineOptions;

use crate::parallel::{parallel_map_weighted, worker_count};
use crate::scratch::ScratchExe;
use crate::support::{
    collect_axle_files, compile_sample_to_exe_with, expected_exit_code, live_log,
    normalize_exit_code, workspace_root,
};

/// Per-run watchdog, matching the run-only corpus's ceiling: a deadlocking
/// sample would otherwise freeze its worker forever.
const RUN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

/// The split count this guard compares against one. Four rather than two
/// because three of the hazards — a body owned by no unit, a shared global with
/// two definitions, an `alwaysinline` callee left un-inlinable — get more likely
/// as the partition gets finer, and small samples would otherwise land every
/// function in one unit and compare a split build against itself.
const SPLIT_UNITS: usize = 4;

/// One sample to build both ways, materialised once so a worker never re-reads
/// the file.
struct Target {
    name: String,
    source: String,
    source_path: String,
}

/// What one build of one sample did.
struct Observed {
    exit: Option<i32>,
    stdout: Vec<u8>,
}

/// Compile `t` at `units` codegen units, run it under the watchdog, and report
/// what a caller of the program would see.
///
/// A timeout reports `exit: None`, which differs from every real exit code — so
/// a split that turns a terminating program into a hanging one is a difference
/// rather than a hung suite.
fn observe(t: &Target, units: usize) -> Observed {
    use std::process::{Command, Stdio};

    let exe = compile_sample_to_exe_with(
        &t.name,
        &t.source,
        &t.source_path,
        PipelineOptions {
            codegen_units: Some(units),
            ..PipelineOptions::default()
        },
    );
    let mut child = match Command::new(exe.path())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => panic!("failed to spawn {} at {} units: {}", t.name, units, e),
    };
    let deadline = std::time::Instant::now() + RUN_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Observed {
                        exit: None,
                        stdout: Vec::new(),
                    };
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Err(e) => panic!("wait {} at {} units: {}", t.name, units, e),
        }
    }
    let out = child
        .wait_with_output()
        .unwrap_or_else(|e| panic!("wait_with_output {} at {} units: {}", t.name, units, e));
    Observed {
        exit: normalize_exit_code(out.status.code()),
        stdout: out.stdout,
    }
}

/// Render a byte stream for a failure report: lossy UTF-8, truncated, because a
/// sample that prints a megabyte would bury the one line that differs.
fn render(bytes: &[u8]) -> String {
    const LIMIT: usize = 400;
    let text = String::from_utf8_lossy(bytes);
    if text.len() <= LIMIT {
        text.into_owned()
    } else {
        format!("{}… ({} bytes total)", &text[..LIMIT], bytes.len())
    }
}

/// Every runnable sample must behave identically as one object file and as
/// several.
#[test]
fn test_codegen_units_split_build_matches_the_single_module_build() {
    let samples_dir = workspace_root().join("tests/samples/compile_pass");
    let targets: Vec<Target> = collect_axle_files(&samples_dir)
        .into_iter()
        .filter_map(|path| {
            let source = fs::read_to_string(&path).ok()?;
            // The same header the run-only corpus selects on: a sample without
            // it declares no runtime behaviour to compare.
            expected_exit_code(&source)?;
            Some(Target {
                name: path
                    .strip_prefix(&samples_dir)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .to_string(),
                source,
                source_path: path.to_string_lossy().to_string(),
            })
        })
        .collect();

    assert!(
        !targets.is_empty(),
        "no `// EXPECTED_EXIT` sample found under {} — this guard would compare \
         nothing and pass vacuously",
        samples_dir.display()
    );
    live_log(&format!(
        "codegen-unit equivalence: {} samples × (1 vs {}) units on {} workers",
        targets.len(),
        SPLIT_UNITS,
        worker_count()
    ));

    // `SPLIT_UNITS` permits, not one: the split half of this comparison runs
    // that many LLVM contexts at once, and the pool's ceiling is threads.
    let differences: Vec<String> = parallel_map_weighted(&targets, SPLIT_UNITS, |t| {
        let single = observe(t, 1);
        let split = observe(t, SPLIT_UNITS);
        if single.exit == split.exit && single.stdout == split.stdout {
            return None;
        }
        Some(format!(
            "  {}\n    1 unit:  exit {:?}\n    {} units: exit {:?}\n    1 unit stdout:  {}\n    {} units stdout: {}",
            t.name,
            single.exit,
            SPLIT_UNITS,
            split.exit,
            render(&single.stdout),
            SPLIT_UNITS,
            render(&split.stdout),
        ))
    })
    .into_iter()
    .flatten()
    .collect();

    assert!(
        differences.is_empty(),
        "{} sample(s) behave differently when the program is split across {} codegen \
         units. Either a body is defined by the wrong number of units, or a global the \
         binary must share was duplicated:\n{}",
        differences.len(),
        SPLIT_UNITS,
        differences.join("\n")
    );
}

/// The same binary, twice: splitting must be a function of the program alone.
///
/// Determinism is what makes every other reading of a split build meaningful —
/// a partition that depended on a hash map's iteration order would give a
/// different binary per run and turn any later bisect into noise.
///
/// Both builds go to the **same output path**, because the linker writes that
/// path into the image: two builds to two scratch names differ in bytes that
/// have nothing to do with the partition.
#[test]
fn test_codegen_units_split_build_is_byte_identical_across_runs() {
    use axle_cli::pipeline::compile_to_binary_with_opts;

    let samples_dir = workspace_root().join("tests/samples/compile_pass");
    let sample = samples_dir.join("codegen_units/cross_unit_calls.axle");
    let source =
        fs::read_to_string(&sample).unwrap_or_else(|e| panic!("read {}: {}", sample.display(), e));
    let source_path = sample.to_string_lossy().to_string();

    let out_dir = std::env::temp_dir()
        .join("axle_samples_exec")
        .join("cu_determinism");
    let _ = fs::create_dir_all(&out_dir);
    let name = if cfg!(windows) {
        format!("cu_det_{}.exe", std::process::id())
    } else {
        format!("cu_det_{}", std::process::id())
    };
    let exe = ScratchExe::new(out_dir.join(name));
    let out = exe.path().to_string_lossy().to_string();

    let build = || {
        let _ = fs::remove_file(exe.path());
        compile_to_binary_with_opts(
            &source,
            &source_path,
            &out,
            PipelineOptions {
                codegen_units: Some(SPLIT_UNITS),
                ..PipelineOptions::default()
            },
        )
        .unwrap_or_else(|_| panic!("split build of {} failed", sample.display()));
        fs::read(exe.path()).unwrap_or_else(|e| panic!("read built exe: {}", e))
    };

    let first = build();
    let second = build();
    assert!(
        !first.is_empty(),
        "the built executable is empty — this guard would compare nothing"
    );
    assert_eq!(
        first.len(),
        second.len(),
        "two builds of one program produced executables of different sizes"
    );
    let first = mask_build_timestamp(first);
    let second = mask_build_timestamp(second);
    assert!(
        first == second,
        "two builds of one program produced different executables: the partition          is not a function of the program"
    );
}

/// Zero the one field a linker writes from the wall clock, so what is left is
/// the program.
///
/// PE's COFF header carries a `TimeDateStamp` four bytes past the `PE\0\0`
/// signature, and `lld-link` fills it in unless asked not to — two builds
/// seconds apart differ there and nowhere else. ELF and Mach-O carry no such
/// field, so this is a no-op on them. Masking rather than tolerating a byte
/// budget: a partition that varied would move far more than four bytes, and a
/// budget would have to be picked rather than derived.
fn mask_build_timestamp(mut image: Vec<u8>) -> Vec<u8> {
    const DOS_E_LFANEW: usize = 0x3c;
    const PE_SIGNATURE: &[u8; 4] = b"PE\0\0";
    const TIMESTAMP_OFFSET: usize = 8;
    const TIMESTAMP_LEN: usize = 4;

    let Some(field) = image.get(DOS_E_LFANEW..DOS_E_LFANEW + 4) else {
        return image;
    };
    let mut raw = [0u8; 4];
    raw.copy_from_slice(field);
    let pe = u32::from_le_bytes(raw) as usize;
    if image.get(pe..pe + 4) != Some(PE_SIGNATURE.as_slice()) {
        return image;
    }
    let start = pe + TIMESTAMP_OFFSET;
    if let Some(stamp) = image.get_mut(start..start + TIMESTAMP_LEN) {
        stamp.fill(0);
    }
    image
}

/// The masker must actually find a PE header and zero its stamp.
///
/// Without this the determinism guard above cannot tell "the two builds agree"
/// from "the mask matched nothing and both images came back as they were" — the
/// second reading is what a wrong signature gives, and it holds right up until
/// two builds land in different seconds.
#[test]
fn test_mask_build_timestamp_zeroes_the_coff_stamp() {
    // A minimal PE prologue: the DOS stub's `e_lfanew` at 0x3c points at the
    // signature, then Machine + NumberOfSections, then the stamp.
    let mut image = vec![0u8; 0x80];
    let pe_at: u32 = 0x40;
    image[0x3c..0x40].copy_from_slice(&pe_at.to_le_bytes());
    image[0x40..0x44].copy_from_slice(b"PE\0\0");
    image[0x44..0x48].copy_from_slice(&[0x64, 0x86, 0x03, 0x00]);
    image[0x48..0x4c].copy_from_slice(&0xDEAD_BEEF_u32.to_le_bytes());
    let tail: Vec<u8> = image[0x4c..].to_vec();

    let masked = mask_build_timestamp(image.clone());

    assert_eq!(
        &masked[0x48..0x4c],
        &[0, 0, 0, 0],
        "the TimeDateStamp must be zeroed"
    );
    assert_eq!(
        &masked[0x44..0x48],
        &[0x64, 0x86, 0x03, 0x00],
        "nothing before the stamp may move"
    );
    assert_eq!(
        &masked[0x4c..],
        &tail[..],
        "nothing after it may move either"
    );
}

/// A non-PE image is handed back untouched — the guard runs on ELF and Mach-O
/// too, where there is no such field to find.
#[test]
fn test_mask_build_timestamp_leaves_a_non_pe_image_alone() {
    let elf = vec![0x7f, b'E', b'L', b'F', 0, 0, 0, 0];
    assert_eq!(mask_build_timestamp(elf.clone()), elf);
}
