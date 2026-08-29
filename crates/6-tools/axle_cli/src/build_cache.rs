//! Layer: L4 — driver-side incremental-build groundwork.
//!
//! Phase-1 slice of the incremental build: a coarse, content-addressed build
//! cache that lets `axle build
//! --incremental` skip codegen + link when *nothing that determines the
//! output* changed since the last successful build.
//!
//! This is deliberately whole-artefact, not the per-`FunctionId` query
//! system the audit targets: it either rebuilds everything or nothing. The
//! win is real (a no-op re-`build` of an unchanged program skips the
//! expensive codegen + `lld` link) and the correctness contract is small
//! enough to state in full — the key folds in every input that can change
//! the emitted bytes:
//!
//! - the fully-resolved source (sibling modules already merged in),
//! - the input path, output path, and emit kind,
//! - every codegen-affecting option (opt level, target triple, CPU /
//!   feature strings, PIE, link libraries and search paths),
//! - the embedded-stdlib source fingerprint
//!   ([`axle_stdlib::STDLIB_SOURCE_FINGERPRINT`]),
//! - the compiler executable's own mtime — so *any* rebuilt `axle`
//!   (a codegen or runtime change that relinks the binary) invalidates
//!   the cache even when no source or option moved.
//!
//! The cache can only ever cause a **rebuild that was not strictly
//! necessary**, never a stale artefact: a missing / unreadable stamp, a
//! missing output, or any doubt degrades to "rebuild". It is opt-in
//! (`--incremental`) and off by default, so the sample corpus and the
//! default `build` path are byte-for-byte unaffected.
//!
//! Entry: [`up_to_date`] (skip decision) / [`record`] (post-build stamp).

use crate::pipeline::{EmitKind, PipelineOptions};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// FNV-1a 64-bit offset basis — matches the stdlib fingerprint so the two
/// content hashes read the same way in a dump.
const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
/// FNV-1a 64-bit prime.
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

/// Directory (relative to the artefact's parent) holding the per-output
/// stamp files. Kept beside the binary, as the §15.2 design specifies.
const CACHE_DIR: &str = ".axle-cache";

/// Fold `bytes` into an FNV-1a 64 accumulator.
fn fnv1a(mut hash: u64, bytes: &[u8]) -> u64 {
    for b in bytes {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

/// Stable one-word tag for an emit kind, folded into the build key so a
/// `--emit` change never reuses another kind's stamp.
fn emit_tag(emit: EmitKind) -> &'static str {
    match emit {
        EmitKind::Binary => "binary",
        EmitKind::Llvm => "llvm",
        EmitKind::LlvmRaw => "llvm-raw",
        EmitKind::Bitcode => "bitcode",
        EmitKind::Asm => "asm",
        EmitKind::Object => "object",
        EmitKind::Hir => "hir",
        EmitKind::Ast => "ast",
        EmitKind::Header => "header",
    }
}

/// mtime of the running compiler, as raw nanoseconds since the epoch.
///
/// A relinked `axle` (any codegen / runtime / stdlib-embed change) gets a
/// fresh mtime, so the key changes and the cache invalidates. Unreadable →
/// `0`, which only makes the key *less* specific in the safe direction
/// (a shared constant still differs across genuinely different inputs, and
/// the caller treats any read failure as "rebuild" elsewhere).
fn compiler_identity() -> u64 {
    let Ok(exe) = std::env::current_exe() else {
        return 0;
    };
    file_mtime_nanos(&exe).unwrap_or(0)
}

/// mtime of `path` as nanoseconds since the Unix epoch, if readable.
fn file_mtime_nanos(path: &Path) -> Option<u64> {
    let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok()?;
    let dur = modified.duration_since(SystemTime::UNIX_EPOCH).ok()?;
    u64::try_from(dur.as_nanos()).ok()
}

/// One length-prefixed field folded into the running hash. The length
/// goes in first so concatenation ambiguities — `["ab"]` against
/// `["a", "b"]` — cannot collide.
fn field(hash: u64, bytes: &[u8]) -> u64 {
    fnv1a(fnv1a(hash, &(bytes.len() as u64).to_le_bytes()), bytes)
}

/// The unit: each file's path and the text the compiler consumes.
///
/// `sema_source` rather than `original`, because that is what codegen
/// sees — an edit confined to a suppressed `use` line changes neither.
/// The path is folded too: the same texts under different module names
/// are a different program.
fn fold_unit(hash: u64, files: &[axle_project::UnitFile]) -> u64 {
    files.iter().fold(hash, |h, f| {
        let h = field(h, f.path.to_string_lossy().as_bytes());
        field(h, f.sema_source.as_bytes())
    })
}

/// Content-addressed key of every input that determines this build's
/// output bytes. Two builds share a key exactly when they must produce the
/// same artefact.
///
/// Framed field-by-field (a length-prefixed feed) so concatenation
/// ambiguities — `link_libs = ["ab"]` vs `["a", "b"]` — cannot collide.
pub fn build_key(
    files: &[axle_project::UnitFile],
    path: &str,
    output: &str,
    emit: EmitKind,
    opts: &PipelineOptions,
) -> String {
    let mut hash = FNV_OFFSET_BASIS;
    hash = field(hash, env!("AXLE_VERSION_STRING").as_bytes());
    hash = field(hash, axle_stdlib::STDLIB_SOURCE_FINGERPRINT.as_bytes());
    hash = field(hash, &compiler_identity().to_le_bytes());
    hash = fold_unit(hash, files);
    hash = field(hash, path.as_bytes());
    hash = field(hash, output.as_bytes());
    hash = field(hash, emit_tag(emit).as_bytes());
    hash = field(hash, &[opts.opt_level as u8]);
    hash = field(hash, &[u8::from(opts.pie)]);
    let triple = opts.target.as_ref().map(|t| t.triple()).unwrap_or("");
    hash = field(hash, triple.as_bytes());
    hash = field(hash, opts.target_cpu.as_deref().unwrap_or("").as_bytes());
    hash = field(
        hash,
        opts.target_features.as_deref().unwrap_or("").as_bytes(),
    );
    for lib in &opts.link_libs {
        hash = field(hash, lib.as_bytes());
    }
    // A framing byte separating the two ordered lists so a lib named like a
    // path (or vice versa) cannot alias across the boundary.
    hash = field(hash, b"|paths|");
    for dir in &opts.lib_paths {
        hash = field(hash, dir.as_bytes());
    }
    format!("{:016x}", hash)
}

/// Path of the stamp file for `output` under its sibling cache directory.
fn stamp_path(output: &str) -> PathBuf {
    let out = Path::new(output);
    let dir = out.parent().unwrap_or_else(|| Path::new("."));
    let name = out
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "artefact".to_string());
    dir.join(CACHE_DIR).join(format!("{name}.stamp"))
}

/// Is the artefact at `output` already the product of a build with this
/// exact `key`?
///
/// True only when the stamp exists, holds `key` verbatim, **and** the
/// output artefact is still on disk. Any failure to read either side is
/// `false` — a cache miss triggers a rebuild, never a stale skip.
pub fn up_to_date(output: &str, key: &str) -> bool {
    if !Path::new(output).exists() {
        return false;
    }
    match std::fs::read_to_string(stamp_path(output)) {
        Ok(stored) => stored.trim() == key,
        Err(_) => false,
    }
}

/// Persist `key` as the stamp for a just-built `output`. A failure to write
/// the stamp is not fatal — it only forfeits the next skip — so the error
/// is returned for the caller to note, never to abort the build.
///
/// # Errors
///
/// The `io::Error` from creating the cache directory or writing the stamp
/// file, so the caller can warn without failing an otherwise-good build.
pub fn record(output: &str, key: &str) -> std::io::Result<()> {
    let stamp = stamp_path(output);
    if let Some(parent) = stamp.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(stamp, key)
}

#[cfg(test)]
mod tests {
    /// A one-file unit, which is what every key test compares.
    fn unit_of(src: &str) -> Vec<axle_project::UnitFile> {
        vec![axle_project::UnitFile {
            path: std::path::PathBuf::from("m.axle"),
            original: src.to_string(),
            sema_source: src.to_string(),
        }]
    }

    use super::*;
    use axle_codegen::TargetSpec;

    fn base_opts() -> PipelineOptions {
        PipelineOptions::default()
    }

    #[test]
    fn test_build_key_is_stable_for_identical_inputs() {
        let a = build_key(
            &unit_of("fn main(){}"),
            "m.axle",
            "m",
            EmitKind::Binary,
            &base_opts(),
        );
        let b = build_key(
            &unit_of("fn main(){}"),
            "m.axle",
            "m",
            EmitKind::Binary,
            &base_opts(),
        );
        assert_eq!(a, b, "same inputs must yield the same key");
        assert_eq!(a.len(), 16, "key is a 16-hex-digit FNV-1a 64 digest");
    }

    #[test]
    fn test_build_key_changes_when_source_changes() {
        let a = build_key(
            &unit_of("fn main(){}"),
            "m.axle",
            "m",
            EmitKind::Binary,
            &base_opts(),
        );
        let b = build_key(
            &unit_of("fn main(){ }"),
            "m.axle",
            "m",
            EmitKind::Binary,
            &base_opts(),
        );
        assert_ne!(a, b, "a source edit must invalidate the key");
    }

    #[test]
    fn test_build_key_changes_when_opt_level_changes() {
        let mut hi = base_opts();
        hi.opt_level = axle_codegen::OptLevel::O3;
        let a = build_key(&unit_of("s"), "m.axle", "m", EmitKind::Binary, &base_opts());
        let b = build_key(&unit_of("s"), "m.axle", "m", EmitKind::Binary, &hi);
        assert_ne!(a, b, "-O change must invalidate the key");
    }

    #[test]
    fn test_build_key_changes_when_emit_changes() {
        let a = build_key(&unit_of("s"), "m.axle", "m", EmitKind::Binary, &base_opts());
        let b = build_key(&unit_of("s"), "m.axle", "m", EmitKind::Llvm, &base_opts());
        assert_ne!(a, b, "--emit change must invalidate the key");
    }

    #[test]
    fn test_build_key_changes_when_target_changes() {
        let mut cross = base_opts();
        cross.target = TargetSpec::from_triple_str("aarch64-apple-darwin");
        assert!(cross.target.is_some(), "fixture triple must parse");
        let a = build_key(&unit_of("s"), "m.axle", "m", EmitKind::Binary, &base_opts());
        let b = build_key(&unit_of("s"), "m.axle", "m", EmitKind::Binary, &cross);
        assert_ne!(a, b, "cross-target must invalidate the key");
    }

    #[test]
    fn test_build_key_distinguishes_lib_list_framing() {
        let mut one = base_opts();
        one.link_libs = vec!["ab".to_string()];
        let mut two = base_opts();
        two.link_libs = vec!["a".to_string(), "b".to_string()];
        let a = build_key(&unit_of("s"), "m.axle", "m", EmitKind::Binary, &one);
        let b = build_key(&unit_of("s"), "m.axle", "m", EmitKind::Binary, &two);
        assert_ne!(a, b, "length-framed fields must not collide on concat");
    }

    #[test]
    fn test_up_to_date_is_false_without_the_output_artefact() {
        // No file at this path → never a skip, whatever the stamp says.
        assert!(!up_to_date(
            "definitely/absent/artefact-xyz",
            "0123456789abcdef"
        ));
    }

    #[test]
    fn test_record_then_up_to_date_roundtrips() {
        let dir = std::env::temp_dir().join(format!("axle-cache-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let output = dir.join("prog");
        std::fs::write(&output, b"binary").expect("write artefact");
        let out = output.to_string_lossy().to_string();
        let key = "deadbeefcafef00d";

        assert!(!up_to_date(&out, key), "no stamp yet");
        record(&out, key).expect("record stamp");
        assert!(up_to_date(&out, key), "stamp matches this key");
        assert!(
            !up_to_date(&out, "0000000000000000"),
            "a different key is not up to date"
        );

        // Removing the artefact but keeping the stamp must not skip.
        std::fs::remove_file(&output).expect("rm artefact");
        assert!(!up_to_date(&out, key), "missing artefact forces a rebuild");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
