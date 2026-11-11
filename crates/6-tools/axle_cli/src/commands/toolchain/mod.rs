//! `axle toolchain` — what a link on this machine needs, whether it is there,
//! and how to get it.
//!
//! A Windows image links import libraries that ship with neither Axle nor
//! Windows. On a machine with Visual Studio the linker finds them by itself;
//! on any other, the first build fails, and the question a user has is not
//! "what did the linker say" but "what is this machine missing, and how do I
//! get it". The three subcommands answer that, and they live under `toolchain`
//! and nowhere else:
//!
//! - `status` — where the libraries come from here, then a link to prove it;
//! - `install` — fetch them into the sysroot Axle manages;
//! - `path` — where that sysroot is.

mod install;
mod status;

use axle_codegen::binary::system_libs::HostPaths;
use axle_codegen::TargetSpec;

/// What `axle toolchain` is asked.
#[derive(clap::Subcommand)]
pub(crate) enum ToolchainCommand {
    /// Report where the system libraries of a link come from on this machine,
    /// then link a program to prove it
    Status {
        /// Report for this target rather than the host.
        #[arg(long, value_name = "TRIPLE")]
        target: Option<String>,
    },
    /// Download the Windows SDK and MSVC runtime import libraries from
    /// Microsoft into the sysroot Axle manages
    Install {
        /// Install for this target rather than the host.
        #[arg(long, value_name = "TRIPLE")]
        target: Option<String>,

        /// Accept Microsoft's licence without being asked. Without it the
        /// licence is shown and the answer is read from the terminal.
        #[arg(long)]
        accept_license: bool,
    },
    /// Print the directory of the sysroot Axle manages for this user
    Path,
}

impl ToolchainCommand {
    /// `true` when the request compiles a program, and so reads the standard
    /// library this binary embeds.
    pub(crate) fn compiles(&self) -> bool {
        match self {
            ToolchainCommand::Status { .. } => true,
            ToolchainCommand::Install { .. } | ToolchainCommand::Path => false,
        }
    }
}

/// Run one `axle toolchain` request.
pub(crate) fn toolchain_command(
    command: ToolchainCommand,
    target_of: impl Fn(Option<&str>) -> TargetSpec,
) -> Result<(), String> {
    let host = HostPaths::from_environment();
    match command {
        ToolchainCommand::Status { target } => status::status(&target_of(target.as_deref()), &host),
        ToolchainCommand::Install {
            target,
            accept_license,
        } => install::install(&target_of(target.as_deref()), &host, accept_license),
        ToolchainCommand::Path => managed_path(&host),
    }
}

/// Print the managed sysroot's directory, the one line a script reads.
fn managed_path(host: &HostPaths) -> Result<(), String> {
    let root = host
        .managed_sysroot
        .as_ref()
        .ok_or("this host has no per-user directory for a sysroot")?;
    println!("{}", root.display());
    Ok(())
}
