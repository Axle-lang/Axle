//! Clap argument definitions for the `axle` CLI: the top-level parser,
//! the `--emit` value enum (and its mapping to the pipeline
//! [`EmitKind`]), and the subcommand set. Kept separate from `main` so
//! the entry point is just argument wiring plus dispatch.

use std::path::PathBuf;

use clap::{Parser, Subcommand, ValueEnum};

use axle_cli::pipeline::EmitKind;

use crate::commands::{BenchRequest, ToolchainCommand};

#[derive(Parser)]
#[command(name = "axle")]
#[command(about = "The Axle programming language compiler", long_about = None)]
#[command(version = env!("AXLE_VERSION_STRING"))]
pub(crate) struct Cli {
    #[command(subcommand)]
    pub(crate) command: Option<Commands>,
}

#[derive(Copy, Clone, Debug, ValueEnum)]
pub(crate) enum CliEmitKind {
    /// Native executable (default).
    Binary,
    /// Textual LLVM IR (`.ll`), after the LLVM pass pipeline.
    Llvm,
    /// Textual LLVM IR exactly as codegen emits it, before any LLVM pass —
    /// what Axle hands the optimiser, rather than what the optimiser made of it.
    LlvmRaw,
    /// LLVM bitcode (`.bc`).
    Bitcode,
    /// Native assembly text (`.s`).
    Asm,
    /// Native object file (`.o` / `.obj`), pre-link.
    Object,
    /// HIR debug dump, the `{:#?}` rendering.
    Hir,
    /// AST debug dump, the `{:#?}` rendering — the same shape as `hir`.
    Ast,
    /// A C header (`.h`) declaring this program's `extern "C"` exports.
    Header,
    /// The decision journal — what sema concluded and *refused*, at every
    /// instrumented site, with the premise that was missing on each refusal.
    Decisions,
    /// The bounds-check inventory — every guard the program still pays for
    /// (indexed accesses and the guards outside them), where it is written, and
    /// why each analysis refused to prove it.
    Checks,
}

impl From<CliEmitKind> for EmitKind {
    fn from(value: CliEmitKind) -> Self {
        match value {
            CliEmitKind::Binary => EmitKind::Binary,
            CliEmitKind::Llvm => EmitKind::Llvm,
            CliEmitKind::LlvmRaw => EmitKind::LlvmRaw,
            CliEmitKind::Bitcode => EmitKind::Bitcode,
            CliEmitKind::Asm => EmitKind::Asm,
            CliEmitKind::Object => EmitKind::Object,
            CliEmitKind::Hir => EmitKind::Hir,
            CliEmitKind::Header => EmitKind::Header,
            CliEmitKind::Ast => EmitKind::Ast,
            CliEmitKind::Decisions => EmitKind::Decisions,
            CliEmitKind::Checks => EmitKind::Checks,
        }
    }
}

#[derive(Subcommand)]
pub(crate) enum Commands {
    /// Create a new project (manifest + src/main.axle)
    New {
        /// Project name (a directory of this name is created)
        name: String,

        /// Scaffold a library crate (`src/lib.axle`, `kind = "lib"`,
        /// exporting a `pub fn`) instead of an executable.
        #[arg(long)]
        lib: bool,

        /// Scaffold a multi-crate workspace: the root is a binary crate
        /// carrying the `[workspace]`, beside a `core` library it depends on.
        /// Mutually exclusive with `--lib`.
        #[arg(long, conflicts_with = "lib")]
        workspace: bool,
    },

    /// Compile an Axle source file, or a project (a directory, or the
    /// current directory, containing `axle.toml`)
    Build {
        /// Input `.axle` file or project directory. Omitted = the
        /// current directory as a project.
        input: Option<PathBuf>,

        /// Output artefact path
        #[arg(short, long)]
        output: Option<String>,

        /// Link an external library, e.g. `--link-lib SDL2` (repeatable).
        #[arg(long = "link-lib", value_name = "NAME")]
        link_lib: Vec<String>,

        /// Add a library search directory (repeatable).
        #[arg(long = "lib-path", value_name = "DIR")]
        lib_path: Vec<String>,

        /// Legacy bool shortcut for `-O 2`. Kept for backwards
        /// compatibility; prefer `-O <0..3>`.
        #[arg(long)]
        optimize: bool,

        /// Build in release mode: `[profile.release]` governs instead of
        /// `[profile.dev]`, defaulting to the optimised level — the mode a
        /// project ships at.
        #[arg(long)]
        release: bool,

        /// Optimisation level. `0` runs no optimisation at all — neither the
        /// HIR transforms nor the LLVM pipeline — and is the level to compile at
        /// when the question is whether an optimisation is responsible for
        /// something. `1` (the default) runs every HIR transform with only the
        /// canonicalisation pipeline behind them; `2` and `3` add LLVM's own.
        ///
        /// `Option` rather than a default value: an explicit `-O` always wins,
        /// and a build that names none follows the project's `[profile]`
        /// table, or the mode's default.
        #[arg(short = 'O', value_name = "LEVEL")]
        opt_level: Option<u8>,

        /// What artefact to produce.
        #[arg(long, value_enum, default_value_t = CliEmitKind::Binary)]
        emit: CliEmitKind,

        /// Print per-phase timings to stderr (lex / parse / sema).
        /// Same shape as `-v`; explicit flag for users who only want
        /// the timings without the rest of the verbose output.
        #[arg(long)]
        timings: bool,

        /// Count the produced program's allocations and print the tally to
        /// its stderr when it exits — a zero tally included. Counts every
        /// allocator call in the linked program, stdlib bodies included;
        /// allocations the runtime makes internally (`Shared<T>` blocks,
        /// task argument blocks and stacks, strings it builds itself) are
        /// not counted. The counting costs a call and two atomics per
        /// allocation, so measure *time* without it.
        #[arg(long = "alloc-stats")]
        alloc_stats: bool,

        /// Emit the profiler's entry / exit hooks into every function.
        ///
        /// Hidden, and set by `axle profile` on the throwaway binary it
        /// builds. It is a flag rather than an environment variable so the
        /// build cache folds it like every other thing that changes the
        /// emitted code, and so a test can ask for it without touching the
        /// process environment.
        #[arg(long = "profile-hooks", hide = true)]
        profile_hooks: bool,

        /// How many object files to build the program from, concurrently.
        ///
        /// The default follows the program's size and the machine's core
        /// count; a small program stays at one unit, where splitting would
        /// only add the per-unit cost of merging the stdlib. `1` forces the
        /// single-module build — the reference a split build is compared
        /// against, and the shape every non-binary `--emit` uses regardless.
        /// A larger N is a ceiling, not a command: it is lowered to the
        /// compiler's own maximum (8) and to the number of function bodies
        /// there are to split, since every unit runs its own LLVM context on
        /// its own thread.
        #[arg(long = "codegen-units", value_name = "N")]
        codegen_units: Option<usize>,

        /// Verbosity level. `-v` prints per-phase timings (same as
        /// `--timings`); higher counts reserved for future use.
        #[arg(short = 'v', long, action = clap::ArgAction::Count)]
        verbose: u8,

        /// Cross-compilation target triple (e.g.
        /// `x86_64-unknown-linux-gnu`, `aarch64-apple-darwin`).
        /// Defaults to the host. Unrecognised triples are rejected
        /// before codegen runs. `--target help` lists them.
        #[arg(long, value_name = "TRIPLE")]
        target: Option<String>,

        /// Target CPU to tune for (e.g. `znver3`, `skylake`), passed
        /// through to LLVM as the `target-cpu`. Overrides the default,
        /// which is the target triple's portable baseline (`x86-64-v2`
        /// on x86-64, `generic` on AArch64) rather than the build
        /// machine. Pass `native` to tune for the machine compiling —
        /// the only spelling that does, and the one to avoid for a
        /// binary you will ship to other machines. A CPU *feature*
        /// (`avx512`, `+avx2`) is not a processor and is refused: give it
        /// to `--target-features`. `--target-cpu help` lists the
        /// processors of the target.
        #[arg(long = "target-cpu", value_name = "CPU")]
        target_cpu: Option<String>,

        /// Target feature string (e.g. `+avx2,+fma`), passed through to
        /// LLVM as `target-features`. Its own axis: an explicit value
        /// overrides the default feature set while `--target-cpu` (or
        /// the baseline) still chooses the CPU. Each entry carries a sign
        /// (`+avx2` enables, `-avx2` disables) and names a feature the
        /// target defines; `--target-features help` lists them.
        #[arg(
            long = "target-features",
            value_name = "FEATURES",
            allow_hyphen_values = true
        )]
        target_features: Option<String>,

        /// Force a position-independent executable (PIE), re-enabling
        /// ASLR on hardened distros. By default a final Linux executable
        /// links non-PIE for smaller, faster relocations.
        #[arg(long)]
        pie: bool,

        /// Skip codegen + link when nothing that determines the output
        /// changed since the last successful build (a content-addressed
        /// whole-artefact cache under `.axle-cache/`). Off by default;
        /// a cache miss always rebuilds, so it can never serve a stale
        /// artefact.
        #[arg(long)]
        incremental: bool,

        /// Turn these features on in the root crate, comma-separated or
        /// repeated (`--features wayland`). A feature is declared in the
        /// manifest it belongs to; this flag reaches the root crate and
        /// no further, and a dependency's features are asked for in the
        /// `[dependencies]` edge that names it.
        #[arg(long, value_name = "NAMES", value_delimiter = ',')]
        features: Vec<String>,
    },

    /// Compile and run an Axle source file or project
    Run {
        /// Input `.axle` file or project directory. Omitted = the
        /// current directory as a project.
        input: Option<PathBuf>,

        /// Optimisation level. `0` runs no optimisation at all — neither the
        /// HIR transforms nor the LLVM pipeline — and is the level to compile at
        /// when the question is whether an optimisation is responsible for
        /// something. A run that names none follows the project's
        /// `[profile]` table (`--release` selects it), or the mode's
        /// default.
        #[arg(short = 'O', value_name = "LEVEL")]
        opt_level: Option<u8>,

        /// Run in release mode: `[profile.release]` governs instead of
        /// `[profile.dev]`, defaulting to the optimised level.
        #[arg(long)]
        release: bool,

        /// Link an external library, e.g. `--link-lib SDL2` (repeatable).
        #[arg(long = "link-lib", value_name = "NAME")]
        link_lib: Vec<String>,

        /// Add a library search directory (repeatable).
        #[arg(long = "lib-path", value_name = "DIR")]
        lib_path: Vec<String>,

        /// Force a position-independent executable (PIE) for the AOT
        /// binary a project run links, re-enabling ASLR on hardened
        /// distros. No effect on the single-file JIT path.
        #[arg(long)]
        pie: bool,

        /// Turn these features on in the root crate, comma-separated or
        /// repeated.
        #[arg(long, value_name = "NAMES", value_delimiter = ',')]
        features: Vec<String>,

        /// Arguments forwarded verbatim to the program, after `--`
        /// (e.g. `axle run app.axle -- input.txt --fast`). Read by
        /// `std::sys::process` (`argc` / `argAt`). The environment
        /// is inherited by the program as-is.
        #[arg(last = true, value_name = "ARGS")]
        args: Vec<String>,
    },

    /// Check syntax and semantics; `--deep` also lowers the program to LLVM IR
    /// and verifies it, writing nothing
    Check {
        /// Source file (.axle), or a project directory. Omitted = the
        /// project in the current directory.
        input: Option<PathBuf>,

        /// Check the build for this target rather than the host (e.g.
        /// `x86_64-unknown-linux-gnu`). The port that target selects is
        /// the one whose source is analysed, so a machine of one kind
        /// can tell whether another kind's port still compiles — no
        /// code is generated either way.
        #[arg(long, value_name = "TRIPLE")]
        target: Option<String>,

        /// Turn these features on in the root crate, comma-separated or
        /// repeated.
        #[arg(long, value_name = "NAMES", value_delimiter = ',')]
        features: Vec<String>,

        /// After sema, lower the program to LLVM IR with no optimisation and
        /// run the module verifier, so a program sema accepts and codegen
        /// would refuse fails here instead of at the first build. Nothing is
        /// linked or written. Slower than a plain check, which never reaches
        /// codegen.
        #[arg(long)]
        deep: bool,
    },

    /// List a project's ports: which backends it declares, which module
    /// paths cross a port boundary, and what each port still owes
    Ports {
        /// Project directory. Omitted = the project in the current
        /// directory.
        input: Option<PathBuf>,

        /// Report against this target rather than the host — it decides
        /// which port is marked active and which sources are resolved.
        #[arg(long, value_name = "TRIPLE")]
        target: Option<String>,

        /// Turn these features on in the root crate, comma-separated or
        /// repeated. A port whose `when` requires one becomes active.
        #[arg(long, value_name = "NAMES", value_delimiter = ',')]
        features: Vec<String>,
    },

    /// Format Axle source files in place (or check formatting with `--check`)
    Fmt {
        /// Files or directories to format. Omitted = every `.axle` file
        /// under the current directory.
        files: Vec<PathBuf>,

        /// Don't write changes; instead list the files that would be
        /// reformatted and exit non-zero if any differ.
        #[arg(long)]
        check: bool,

        /// Don't write changes; print what would change as a coloured
        /// line diff and exit non-zero if any file differs.
        #[arg(long)]
        diff: bool,

        /// Don't write changes; print a JSON report (one entry per file,
        /// with its diff under `--diff`) for editors and CI.
        #[arg(long)]
        json: bool,
    },

    /// Compile and benchmark an Axle program (and optionally compare with C++/Rust)
    Bench(BenchRequest),

    /// What a link needs on this machine: where the system libraries come
    /// from, and whether a program links
    Toolchain {
        #[command(subcommand)]
        command: ToolchainCommand,
    },

    /// Run a program and report where its time and its memory went.
    ///
    /// Writes two flamegraphs — `<name>.cpu.svg` and `<name>.ram.svg` — and
    /// prints the heaviest functions of each with their file and line.
    ///
    /// A program with a main loop is ended by `--timeout` or by Ctrl-C, and
    /// the report is written either way: that is how a game is profiled, not
    /// a failure of the run.
    Profile {
        /// Input `.axle` file or project directory. Omitted = the
        /// current directory as a project.
        input: Option<PathBuf>,

        /// IR optimization level (0 = off, 3 = aggressive).
        ///
        /// `3` is the program as it ships. Every frame is still named — the
        /// hooks are emitted before the optimiser runs — but a function the
        /// optimiser inlined costs no call, so its share moves to
        /// where the work actually ended up.
        #[arg(short = 'O', value_name = "LEVEL", default_value_t = 3)]
        opt_level: u8,

        /// Sampling frequency in Hz. `--sample` only; the instrumented
        /// default records every call rather than sampling.
        #[arg(long, default_value_t = 999)]
        frequency: u32,

        /// Base path for the flamegraphs. `-o report.svg` writes
        /// `report.cpu.svg` and `report.ram.svg`; the default is the
        /// program's own name.
        #[arg(short = 'o', long)]
        output: Option<PathBuf>,

        /// How long the program may run, in seconds, before it is asked to
        /// stop. A program with a main loop is ended by this or by Ctrl-C,
        /// and the report is written either way.
        #[arg(long, default_value_t = 30)]
        timeout: u64,

        /// How many functions the hot list carries.
        #[arg(long, default_value_t = 15)]
        top: usize,

        /// Turn these features on in the root crate, comma-separated or
        /// repeated.
        #[arg(long, value_name = "NAMES", value_delimiter = ',')]
        features: Vec<String>,

        /// Ask the OS to sample instead of instrumenting the build.
        ///
        /// The default builds with the compiler's entry / exit hooks, which
        /// name every frame — including the ones the optimiser inlined — and
        /// need no kernel permission. `--sample` asks `perf` (Linux) or an
        /// ETW session (Windows) instead: no instrumentation overhead, and
        /// only the frames that still have a symbol.
        #[arg(long)]
        sample: bool,

        /// Arguments forwarded verbatim to the program, after `--`
        /// (e.g. `axle profile -- --snap`). The same forwarding `run` does.
        #[arg(last = true, value_name = "ARGS")]
        args: Vec<String>,
    },
}
