//! Layer: L4 — the driver-side whole-artefact build cache.
//!
//! A coarse, content-addressed build cache that lets `axle build
//! --incremental` skip codegen + link when *nothing that determines the
//! output* changed since the last successful build. It is deliberately
//! whole-artefact, not per-`FunctionId`: it either rebuilds everything or
//! nothing, and the key folds in every input that can change the emitted
//! bytes:
//!
//! - the fully-resolved source (sibling modules already merged in) — on the
//!   multi-crate path, every member crate's source **and its position in the
//!   dependency order**, since the same texts linked in another order are a
//!   different program,
//! - the input path, output path, and emit kind,
//! - every codegen-affecting option (opt level, target triple, CPU /
//!   feature strings, PIE, link libraries and search paths, allocation
//!   counting, codegen-unit count — the machine's parallelism when the count
//!   is derived, since the partition follows it — and the `AXLE_DEBUG_INFO`
//!   environment the linker reads its strip decision from),
//! - the embedded-stdlib source fingerprint
//!   ([`axle_stdlib::STDLIB_SOURCE_FINGERPRINT`]),
//! - the compiler executable's own mtime — so *any* rebuilt `axle`
//!   (a codegen or stdlib-embed change that relinks the binary) invalidates
//!   the cache even when no source or option moved,
//! - the mtime and size of every archive the binary is linked against,
//!   resolved by the same lookup the linker uses — a `cargo build -p
//!   axle_runtime` rewrites an archive without relinking `axle`, so the
//!   executable's identity alone would serve a binary linked against the
//!   previous runtime. Resolving them costs a path probe per archive on every
//!   incremental build, hits included; a `touch` misses the cache, which is
//!   the cheap direction,
//! - on a Windows target, the sysroot the link resolves its system libraries
//!   through: the paths the environment and the managed install name, and the
//!   directories the winning source adds to the link line.
//!
//! The cache can only ever cause a **rebuild that was not strictly
//! necessary**, never a stale artefact: a missing / unreadable stamp, a
//! missing output, or any doubt degrades to "rebuild". It is opt-in
//! (`--incremental`) and off by default, so the sample corpus and the
//! default `build` path are byte-for-byte unaffected.
//!
//! Entry: [`build_key`] / [`workspace_key`] (what identifies this build),
//! [`up_to_date`] (skip decision), [`record`] (post-build stamp).

use std::path::{Path, PathBuf};
use std::time::SystemTime;
use std::{env, fs, io, thread};

use axle_common::target::Target;
use axle_hir_core::ids::CrateId;

use axle_link::system_libs::{HostPaths, SystemLibSource, SystemLibs};
use axle_link::RuntimeArchives;

use axle_project::manifest::CrateKind;
use axle_project::unit::CrateUnit;

use crate::pipeline::{EmitKind, PipelineOptions};

/// FNV-1a 64-bit offset basis — matches the stdlib fingerprint so the two
/// content hashes read the same way in a dump.
const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
/// FNV-1a 64-bit prime.
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

/// Directory (relative to the artefact's parent) holding the per-output
/// stamp files, so a stamp never outlives the artefact it describes.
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
        EmitKind::Decisions => "decisions",
        EmitKind::Checks => "checks",
    }
}

/// mtime of the running compiler, as raw nanoseconds since the epoch.
///
/// A relinked `axle` (any codegen or stdlib-embed change) gets a fresh
/// mtime, so the key changes and the cache invalidates; the archives the
/// binary links against are rebuilt without relinking `axle` and carry
/// their own identity ([`fold_archives`]). Unreadable →
/// `0`, which only makes the key *less* specific in the safe direction
/// (a shared constant still differs across genuinely different inputs, and
/// the caller treats any read failure as "rebuild" elsewhere).
fn compiler_identity() -> u64 {
    let Ok(exe) = env::current_exe() else {
        return 0;
    };
    file_mtime_nanos(&exe).unwrap_or(0)
}

/// mtime of `path` as nanoseconds since the Unix epoch, if readable.
fn file_mtime_nanos(path: &Path) -> Option<u64> {
    let modified = fs::metadata(path).and_then(|m| m.modified()).ok()?;
    let dur = modified.duration_since(SystemTime::UNIX_EPOCH).ok()?;
    u64::try_from(dur.as_nanos()).ok()
}

/// Fold one length-prefixed field into the accumulator.
///
/// The length prefix is the whole framing discipline: without it
/// `link_libs = ["ab"]` and `["a", "b"]` feed identical bytes and collide,
/// which is a stale hit — the one failure this cache must not have.
fn field(hash: u64, bytes: &[u8]) -> u64 {
    let with_len = fnv1a(hash, &(bytes.len() as u64).to_le_bytes());
    fnv1a(with_len, bytes)
}

/// The toolchain half of every key: which compiler, built from which stdlib,
/// linking which archives.
///
/// Folded first so a rebuilt `axle` invalidates every stamp on disk, whichever
/// build path wrote it.
fn fold_toolchain(hash: u64, opts: &PipelineOptions) -> u64 {
    let hash = field(hash, env!("AXLE_VERSION_STRING").as_bytes());
    let hash = field(hash, axle_stdlib::STDLIB_SOURCE_FINGERPRINT.as_bytes());
    let hash = field(hash, &compiler_identity().to_le_bytes());
    let hash = fold_archives(hash, opts);
    fold_system_libs(
        hash,
        &opts.effective_target(),
        &HostPaths::from_environment(),
    )
}

/// Every archive the binary is linked against, each by path and by
/// [`fold_file_identity`], resolved for the build's target the way the linker
/// resolves them.
///
/// An archive the lookup cannot find folds as a fixed marker rather than
/// failing here: that build stops at the link pre-flight with the typed
/// `RuntimeLibNotFound`, and a build that fails writes no stamp.
fn fold_archives(mut hash: u64, opts: &PipelineOptions) -> u64 {
    let Ok(archives) = RuntimeArchives::locate(&opts.effective_target()) else {
        return field(hash, b"|archives-unresolved|");
    };
    for path in &archives.paths {
        hash = field(hash, path.as_bytes());
        hash = fold_file_identity(hash, Path::new(path));
    }
    hash
}

/// Where a Windows link finds the system libraries, as the link resolves it:
/// the sysroot the environment names, the one Axle manages, and the
/// directories the winning source adds to the line.
///
/// The archives above are Axle's own; these are the SDK and C runtime import
/// libraries, and a different sysroot serves different ones under the same
/// archives. A lookup that refuses folds a fixed marker, because that build
/// stops at the link pre-flight and writes no stamp. A target that is not
/// Windows links none of them and folds nothing.
fn fold_system_libs(hash: u64, target: &Target, host: &HostPaths) -> u64 {
    if !target.is_windows() {
        return hash;
    }
    let hash = fold_optional_path(hash, host.sysroot_override.as_deref());
    let hash = fold_optional_path(hash, host.managed_sysroot.as_deref());
    match SystemLibs::locate(target, host) {
        Ok(libs) => {
            let source: &[u8] = match libs.source {
                SystemLibSource::Override => b"override",
                SystemLibSource::Managed => b"managed",
                SystemLibSource::Linker => b"linker",
            };
            libs.dirs.iter().fold(field(hash, source), |hash, dir| {
                field(hash, dir.to_string_lossy().as_bytes())
            })
        }
        Err(_) => field(hash, b"|system-libs-unresolved|"),
    }
}

/// A path that may be absent, framed so absence and a path cannot collide.
fn fold_optional_path(hash: u64, path: Option<&Path>) -> u64 {
    match path {
        Some(path) => field(field(hash, b"|set|"), path.to_string_lossy().as_bytes()),
        None => field(hash, b"|unset|"),
    }
}

/// Fold what identifies a file's content cheaply: its modification time and
/// its size, each as a framed field of its own. Zero for either when
/// unreadable — the same answer [`compiler_identity`] gives, and the same
/// direction: a doubt is a rebuild.
fn fold_file_identity(hash: u64, path: &Path) -> u64 {
    let hash = field(hash, &file_mtime_nanos(path).unwrap_or(0).to_le_bytes());
    let len = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    field(hash, &len.to_le_bytes())
}

/// How many codegen units this build will actually use, as far as the key is
/// concerned: the pinned count, or the parallelism the derived count follows.
fn effective_codegen_units(opts: &PipelineOptions) -> u64 {
    match opts.codegen_units {
        Some(pinned) => pinned as u64,
        None => thread::available_parallelism().map_or(0, |n| n.get() as u64),
    }
}

/// Whether the linker will be asked to keep symbol / debug information.
/// Read here rather than folded as a raw variable so the one environment the
/// link line depends on is named once.
fn debug_info_requested() -> bool {
    env::var_os(axle_link::ENV_AXLE_DEBUG_INFO).is_some()
}

/// The unit: each file's path and the text the compiler consumes.
///
/// `sema_source` rather than `original`, because that is what codegen
/// sees — an edit confined to a suppressed `use` line changes neither.
/// The path is folded too: the same texts under different module names
/// are a different program.
fn fold_unit(hash: u64, files: &[axle_project::unit::UnitFile]) -> u64 {
    files.iter().fold(hash, |h, f| {
        let h = field(h, f.path.to_string_lossy().as_bytes());
        field(h, f.sema_source.as_bytes())
    })
}

/// The request half of every key: where the artefact goes, in what shape, and
/// under which codegen options.
///
/// Shared by both build paths so an option that changes the emitted bytes is
/// added once and covers them both — a field folded on one path only is a
/// stale hit on the other, and nothing about the artefact would say so.
fn fold_request(mut hash: u64, output: &str, emit: EmitKind, opts: &PipelineOptions) -> u64 {
    hash = field(hash, output.as_bytes());
    hash = field(hash, emit_tag(emit).as_bytes());
    hash = field(hash, &[opts.opt_level as u8]);
    hash = field(hash, &[u8::from(opts.pie)]);
    // `--alloc-stats` rewrites the program — the allocator entries and the
    // exit are redirected to counting stand-ins — so an instrumented binary
    // and a plain one are different artefacts. Left out of the key, whichever
    // ran first is served to the other.
    hash = field(hash, &[u8::from(opts.alloc_stats)]);
    // The profiler's entry / exit hooks are emitted into every function, so a
    // hooked binary and a plain one are different artefacts for one output path.
    hash = field(hash, &[u8::from(opts.profile)]);
    // `--codegen-units N` decides how many object files the program is built
    // from: same behaviour, different bytes, so a pinned count must not share
    // a stamp with the split build's. An unpinned count follows the machine's
    // parallelism, which is what gets folded for it — else a stamp written
    // under one CPU quota answers under another. The flag beside the count
    // tells a pinned `8` from a derived `8`.
    hash = field(hash, &[u8::from(opts.codegen_units.is_some())]);
    hash = field(hash, &effective_codegen_units(opts).to_le_bytes());
    // The strip decision and the Windows `/DEBUG` sidecar are read from the
    // environment at link time, so the environment is part of the link line.
    hash = field(hash, &[u8::from(debug_info_requested())]);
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
    hash
}

/// Content-addressed key of every input that determines this build's
/// output bytes. Two builds share a key exactly when they must produce the
/// same artefact.
///
/// Framed field-by-field (a length-prefixed feed) so concatenation
/// ambiguities — `link_libs = ["ab"]` vs `["a", "b"]` — cannot collide.
pub fn build_key(
    files: &[axle_project::unit::UnitFile],
    output: &str,
    emit: EmitKind,
    opts: &PipelineOptions,
) -> String {
    let mut hash = fold_toolchain(FNV_OFFSET_BASIS, opts);
    // The path domain tag: a one-crate build and a workspace build cannot
    // reach the same digest even when every other field agrees, so neither
    // can ever read the other's stamp.
    hash = field(hash, b"|single|");
    hash = fold_unit(hash, files);
    hash = fold_request(hash, output, emit, opts);
    format!("{:016x}", hash)
}

/// Stable one-word tag for a crate kind — a `lib` and a `bin` of the same
/// source are compiled differently, so the kind is part of the identity.
fn crate_kind_tag(kind: CrateKind) -> &'static str {
    match kind {
        CrateKind::Bin => "bin",
        CrateKind::Lib => "lib",
    }
}

/// [`build_key`] for the multi-crate path: the same toolchain and request
/// fields, over **every** member crate rather than one merged source.
///
/// Each crate contributes its position, id, name, kind, dependency edges and
/// resolved source. Order is part of the identity — the same texts arranged
/// into a different dependency order are a different program, since sema
/// resolves cross-crate `use` and mangles symbols against that order — and the
/// fold is order-sensitive on its own; the position and the id are fed anyway,
/// so the dependence is stated here rather than left resting on the hash's
/// algebra, and so a divergence between a crate's position and the `CrateId`
/// sema mangles against cannot pass unseen.
///
/// `root` is folded too: which member owns `main` decides what gets linked.
pub fn workspace_key(
    crates: &[CrateUnit],
    root: CrateId,
    path: &str,
    output: &str,
    emit: EmitKind,
    opts: &PipelineOptions,
) -> String {
    let mut hash = fold_toolchain(FNV_OFFSET_BASIS, opts);
    hash = field(hash, b"|workspace|");
    hash = field(hash, path.as_bytes());
    hash = field(hash, &u32::from(root).to_le_bytes());
    hash = field(hash, &(crates.len() as u64).to_le_bytes());
    for (position, c) in crates.iter().enumerate() {
        hash = field(hash, &(position as u64).to_le_bytes());
        hash = field(hash, &u32::from(c.id).to_le_bytes());
        hash = field(hash, c.name.as_bytes());
        hash = field(hash, crate_kind_tag(c.kind).as_bytes());
        for (alias, dep) in &c.deps {
            hash = field(hash, alias.as_bytes());
            hash = field(hash, &u32::from(*dep).to_le_bytes());
        }
        hash = field(hash, b"|src|");
        hash = fold_unit(hash, &c.files);
        // A crate's own `[link]` entries reach `opts` as part of the union the
        // driver builds, but they are folded here as well: the union is a flat
        // list, so moving a library from one member's manifest to another's
        // leaves it unchanged while the build that produced it differs.
        for lib in &c.libs {
            hash = field(hash, lib.as_bytes());
        }
        hash = field(hash, b"|libpaths|");
        for dir in &c.lib_paths {
            hash = field(hash, dir.as_bytes());
        }
    }
    hash = fold_request(hash, output, emit, opts);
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
    match fs::read_to_string(stamp_path(output)) {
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
pub fn record(output: &str, key: &str) -> io::Result<()> {
    let stamp = stamp_path(output);
    if let Some(parent) = stamp.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(stamp, key)
}

#[cfg(test)]
mod tests {
    use std::fs::File;
    use std::process;
    use std::time::Duration;

    use axle_common::target::Target;

    use axle_codegen::OptLevel;

    /// A one-file unit, which is what every key test compares.
    fn unit_of(src: &str) -> Vec<axle_project::unit::UnitFile> {
        vec![axle_project::unit::UnitFile {
            path: PathBuf::from("m.axle"),
            original: src.to_string(),
            sema_source: src.to_string(),
        }]
    }

    use super::*;

    fn base_opts() -> PipelineOptions {
        PipelineOptions::default()
    }

    /// A different sysroot serves different import libraries under the same
    /// archives, so a Windows link's key must move with the sysroot it
    /// resolves through, and a target that links none must not.
    #[test]
    fn test_fold_system_libs_moves_with_the_sysroot_for_a_windows_target() {
        let windows = Target::from_triple("x86_64-pc-windows-msvc").expect("a known triple");
        let linux = Target::from_triple("x86_64-unknown-linux-gnu").expect("a known triple");
        let one = HostPaths {
            sysroot_override: Some(PathBuf::from("sysroot-one")),
            managed_sysroot: None,
        };
        let other = HostPaths {
            sysroot_override: Some(PathBuf::from("sysroot-other")),
            managed_sysroot: None,
        };

        assert_ne!(
            fold_system_libs(FNV_OFFSET_BASIS, &windows, &one),
            fold_system_libs(FNV_OFFSET_BASIS, &windows, &other),
            "another sysroot is another link"
        );
        assert_eq!(
            fold_system_libs(FNV_OFFSET_BASIS, &linux, &one),
            fold_system_libs(FNV_OFFSET_BASIS, &linux, &other),
            "a target that links no system library ignores the sysroot"
        );
    }

    /// The archive half of the key must move when an archive is rewritten: a
    /// rebuilt runtime lands as a file with a new size or a new modification
    /// time, and either alone has to change what the key folds — otherwise a
    /// binary is served that was linked against the previous archive.
    #[test]
    fn test_fold_file_identity_moves_with_size_and_with_mtime() {
        let dir = env::temp_dir().join(format!("axle_cache_identity_{}", process::id()));
        fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("libaxle_runtime.a");

        fs::write(&path, b"one").expect("write");
        let first = fold_file_identity(FNV_OFFSET_BASIS, &path);

        fs::write(&path, b"one-longer").expect("rewrite");
        let grown = fold_file_identity(FNV_OFFSET_BASIS, &path);
        assert_ne!(first, grown, "a size change must move the fold");

        let later = SystemTime::now() + Duration::from_secs(120);
        File::options()
            .write(true)
            .open(&path)
            .and_then(|f| f.set_modified(later))
            .expect("set mtime");
        let touched = fold_file_identity(FNV_OFFSET_BASIS, &path);
        assert_ne!(grown, touched, "an mtime change must move the fold");

        // An unreadable archive folds as the zero pair rather than failing:
        // that build stops at the link pre-flight, and a build that fails
        // writes no stamp.
        let absent = fold_file_identity(FNV_OFFSET_BASIS, &dir.join("absent.a"));
        assert_eq!(
            absent,
            fold_file_identity(FNV_OFFSET_BASIS, &dir.join("gone.a"))
        );
        let _ = fs::remove_dir_all(&dir);
    }

    /// A pinned count and a derived one that happen to be the same number
    /// must not share a stamp: the derived build follows the machine, so the
    /// two were reached by different decisions and can diverge on the next
    /// machine. The flag beside the number is what separates them.
    #[test]
    fn test_build_key_separates_a_pinned_count_from_a_derived_one() {
        let mut pinned = base_opts();
        pinned.codegen_units = Some(effective_codegen_units(&base_opts()) as usize);
        let derived = base_opts();
        assert_eq!(derived.codegen_units, None);
        assert_ne!(
            build_key(&unit_of("fn main(){}"), "m", EmitKind::Binary, &pinned),
            build_key(&unit_of("fn main(){}"), "m", EmitKind::Binary, &derived),
        );
    }

    #[test]
    fn test_build_key_is_stable_for_identical_inputs() {
        let a = build_key(&unit_of("fn main(){}"), "m", EmitKind::Binary, &base_opts());
        let b = build_key(&unit_of("fn main(){}"), "m", EmitKind::Binary, &base_opts());
        assert_eq!(a, b, "same inputs must yield the same key");
        assert_eq!(a.len(), 16, "key is a 16-hex-digit FNV-1a 64 digest");
    }

    #[test]
    fn test_build_key_changes_when_source_changes() {
        let a = build_key(&unit_of("fn main(){}"), "m", EmitKind::Binary, &base_opts());
        let b = build_key(
            &unit_of("fn main(){ }"),
            "m",
            EmitKind::Binary,
            &base_opts(),
        );
        assert_ne!(a, b, "a source edit must invalidate the key");
    }

    #[test]
    fn test_build_key_changes_when_opt_level_changes() {
        let mut hi = base_opts();
        hi.opt_level = OptLevel::O3;
        let a = build_key(&unit_of("s"), "m", EmitKind::Binary, &base_opts());
        let b = build_key(&unit_of("s"), "m", EmitKind::Binary, &hi);
        assert_ne!(a, b, "-O change must invalidate the key");
    }

    #[test]
    fn test_build_key_changes_when_emit_changes() {
        let a = build_key(&unit_of("s"), "m", EmitKind::Binary, &base_opts());
        let b = build_key(&unit_of("s"), "m", EmitKind::Llvm, &base_opts());
        assert_ne!(a, b, "--emit change must invalidate the key");
    }

    #[test]
    fn test_build_key_changes_when_target_changes() {
        let mut cross = base_opts();
        cross.target = Target::from_triple("aarch64-apple-darwin");
        assert!(cross.target.is_some(), "fixture triple must parse");
        let a = build_key(&unit_of("s"), "m", EmitKind::Binary, &base_opts());
        let b = build_key(&unit_of("s"), "m", EmitKind::Binary, &cross);
        assert_ne!(a, b, "cross-target must invalidate the key");
    }

    /// `--alloc-stats` changes what the program *does*: the allocator entries
    /// and the exit are redirected to counting stand-ins. Sharing a key with
    /// the plain build serves one binary where the other was asked for, and
    /// the missing (or unexpected) allocation report is the only sign.
    #[test]
    fn test_build_key_changes_when_alloc_stats_changes() {
        let mut counted = base_opts();
        counted.alloc_stats = true;
        let a = build_key(&unit_of("s"), "m", EmitKind::Binary, &base_opts());
        let b = build_key(&unit_of("s"), "m", EmitKind::Binary, &counted);
        assert_ne!(a, b, "--alloc-stats must invalidate the key");
    }

    /// The profiler hooks are emitted into every function: sharing a key with
    /// the plain build serves the instrumented binary for the plain request.
    #[test]
    fn test_build_key_changes_when_profile_hooks_change() {
        let mut hooked = base_opts();
        hooked.profile = true;
        let a = build_key(&unit_of("s"), "m", EmitKind::Binary, &base_opts());
        let b = build_key(&unit_of("s"), "m", EmitKind::Binary, &hooked);
        assert_ne!(a, b, "--profile-hooks must invalidate the key");
    }

    /// `--codegen-units` changes the artefact's bytes even though it must not
    /// change its behaviour. A caller who pinned `1` — the reference shape
    /// every split build is compared against — must not be handed the split
    /// build a previous invocation left in the cache.
    #[test]
    fn test_build_key_changes_when_codegen_units_changes() {
        let mut pinned = base_opts();
        pinned.codegen_units = Some(1);
        let mut split = base_opts();
        split.codegen_units = Some(4);
        let a = build_key(&unit_of("s"), "m", EmitKind::Binary, &base_opts());
        let b = build_key(&unit_of("s"), "m", EmitKind::Binary, &pinned);
        let c = build_key(&unit_of("s"), "m", EmitKind::Binary, &split);
        assert_ne!(a, b, "pinning a unit count must invalidate the default key");
        assert_ne!(b, c, "two unit counts are two artefacts");
    }

    #[test]
    fn test_build_key_distinguishes_lib_list_framing() {
        let mut one = base_opts();
        one.link_libs = vec!["ab".to_string()];
        let mut two = base_opts();
        two.link_libs = vec!["a".to_string(), "b".to_string()];
        let a = build_key(&unit_of("s"), "m", EmitKind::Binary, &one);
        let b = build_key(&unit_of("s"), "m", EmitKind::Binary, &two);
        assert_ne!(a, b, "length-framed fields must not collide on concat");
    }

    /// One member crate, spelled from its parts so a test can move exactly one.
    fn crate_src(id: u32, name: &str, kind: CrateKind, source: &str) -> CrateUnit {
        CrateUnit {
            id: CrateId::new(id),
            name: name.to_string(),
            kind,
            deps: Vec::new(),
            files: unit_of(source),
            libs: Vec::new(),
            lib_paths: Vec::new(),
            ports: Default::default(),
            seams: Default::default(),
        }
    }

    /// A `lib` a `bin` depends on — the smallest workspace that can be built.
    fn two_crates() -> Vec<CrateUnit> {
        let mut app = crate_src(1, "app", CrateKind::Bin, "fn main() : i32 { return 0; }");
        app.deps = vec![("mathx".to_string(), CrateId::new(0))];
        vec![
            crate_src(
                0,
                "mathx",
                CrateKind::Lib,
                "pub fn t(x : i32) : i32 { return x; }",
            ),
            app,
        ]
    }

    fn ws_key(crates: &[CrateUnit]) -> String {
        workspace_key(
            crates,
            CrateId::new(1),
            "proj",
            "out",
            EmitKind::Binary,
            &base_opts(),
        )
    }

    #[test]
    fn test_workspace_key_is_stable_for_identical_inputs() {
        let a = ws_key(&two_crates());
        let b = ws_key(&two_crates());
        assert_eq!(a, b, "the same workspace must yield the same key");
        assert_eq!(a.len(), 16, "key is a 16-hex-digit FNV-1a 64 digest");
    }

    #[test]
    fn test_workspace_key_changes_when_a_dependency_source_changes() {
        let base = two_crates();
        let mut edited = two_crates();
        edited[0].files[0]
            .sema_source
            .push_str("pub fn u() : i32 { return 1; }");
        assert_ne!(
            ws_key(&base),
            ws_key(&edited),
            "an edit in a dependency crate must invalidate the key"
        );
    }

    #[test]
    fn test_workspace_key_changes_when_the_root_source_changes() {
        let base = two_crates();
        let mut edited = two_crates();
        edited[1].files = unit_of("fn main() : i32 { return 1; }");
        assert_ne!(
            ws_key(&base),
            ws_key(&edited),
            "an edit in the root crate must invalidate the key"
        );
    }

    /// Order is identity. The guard is the property, not one field: the fold is
    /// order-sensitive, so it holds whether the position is fed explicitly or
    /// not — which is exactly why the assertion is written against the answer a
    /// caller reads and not against the shape of the feed.
    #[test]
    fn test_workspace_key_changes_when_the_crate_order_changes() {
        let base = two_crates();
        let mut swapped = two_crates();
        swapped.swap(0, 1);
        assert_ne!(
            ws_key(&base),
            ws_key(&swapped),
            "the same sources in another dependency order are another build"
        );
    }

    #[test]
    fn test_workspace_key_changes_when_a_dependency_alias_changes() {
        let base = two_crates();
        let mut renamed = two_crates();
        renamed[1].deps = vec![("m".to_string(), CrateId::new(0))];
        assert_ne!(
            ws_key(&base),
            ws_key(&renamed),
            "the alias a cross-crate `use` resolves against is part of the build"
        );
    }

    #[test]
    fn test_workspace_key_changes_when_a_crate_kind_changes() {
        let base = two_crates();
        let mut flipped = two_crates();
        flipped[0].kind = CrateKind::Bin;
        assert_ne!(
            ws_key(&base),
            ws_key(&flipped),
            "a lib and a bin of the same text compile differently"
        );
    }

    #[test]
    fn test_workspace_key_changes_when_the_root_crate_changes() {
        let crates = two_crates();
        let a = workspace_key(
            &crates,
            CrateId::new(1),
            "proj",
            "out",
            EmitKind::Binary,
            &base_opts(),
        );
        let b = workspace_key(
            &crates,
            CrateId::new(0),
            "proj",
            "out",
            EmitKind::Binary,
            &base_opts(),
        );
        assert_ne!(a, b, "which member owns `main` decides what is linked");
    }

    /// The driver hands `opts.link_libs` a flat union over every member, so a
    /// library moving from one manifest to another leaves that list untouched.
    /// The per-crate fold is what tells the two workspaces apart.
    #[test]
    fn test_workspace_key_changes_when_a_link_library_moves_between_crates() {
        let mut on_lib = two_crates();
        on_lib[0].libs = vec!["SDL2".to_string()];
        let mut on_bin = two_crates();
        on_bin[1].libs = vec!["SDL2".to_string()];
        let mut opts = base_opts();
        opts.link_libs = vec!["SDL2".to_string()];
        let a = workspace_key(
            &on_lib,
            CrateId::new(1),
            "proj",
            "out",
            EmitKind::Binary,
            &opts,
        );
        let b = workspace_key(
            &on_bin,
            CrateId::new(1),
            "proj",
            "out",
            EmitKind::Binary,
            &opts,
        );
        assert_ne!(a, b, "the union hides which manifest declared the library");
    }

    #[test]
    fn test_workspace_key_changes_when_the_opt_level_changes() {
        let crates = two_crates();
        let mut hi = base_opts();
        hi.opt_level = OptLevel::O3;
        let a = workspace_key(
            &crates,
            CrateId::new(1),
            "proj",
            "out",
            EmitKind::Binary,
            &base_opts(),
        );
        let b = workspace_key(
            &crates,
            CrateId::new(1),
            "proj",
            "out",
            EmitKind::Binary,
            &hi,
        );
        assert_ne!(a, b, "-O change must invalidate the workspace key");
    }

    #[test]
    fn test_workspace_key_changes_when_the_output_path_changes() {
        let crates = two_crates();
        let a = workspace_key(
            &crates,
            CrateId::new(1),
            "proj",
            "out",
            EmitKind::Binary,
            &base_opts(),
        );
        let b = workspace_key(
            &crates,
            CrateId::new(1),
            "proj",
            "other",
            EmitKind::Binary,
            &base_opts(),
        );
        assert_ne!(a, b, "a different artefact path is a different build");
    }

    /// A one-crate build and a workspace build write their stamp beside the
    /// same artefact. If the two digests could meet, one would answer for the
    /// other — the stale hit this cache exists to make impossible.
    #[test]
    fn test_workspace_key_never_matches_the_single_crate_key_for_the_same_source() {
        let source = "fn main() : i32 { return 0; }";
        let single = build_key(&unit_of(source), "out", EmitKind::Binary, &base_opts());
        let crates = vec![crate_src(0, "app", CrateKind::Bin, source)];
        let ws = workspace_key(
            &crates,
            CrateId::new(0),
            "proj",
            "out",
            EmitKind::Binary,
            &base_opts(),
        );
        assert_ne!(single, ws, "the two key domains must not meet");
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
        let dir = env::temp_dir().join(format!("axle-cache-test-{}", process::id()));
        fs::create_dir_all(&dir).expect("temp dir");
        let output = dir.join("prog");
        fs::write(&output, b"binary").expect("write artefact");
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
        fs::remove_file(&output).expect("rm artefact");
        assert!(!up_to_date(&out, key), "missing artefact forces a rebuild");
        let _ = fs::remove_dir_all(&dir);
    }
}
