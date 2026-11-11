//! `axle-toolchain` — fetches what a Windows link needs and Axle cannot ship.
//!
//! The import libraries of the Windows SDK and the MSVC runtime belong to
//! Microsoft: they are downloaded from Microsoft's servers, on the user's
//! machine, after the user accepts Microsoft's licence. This binary does that
//! and nothing else, and it is a binary of its own so that the compiler never
//! links a network client — `axle toolchain install` runs it, and the compiler
//! then reads the directory it wrote.
//!
//! Entry: an output directory, an architecture, and the licence answer. Exit:
//! the directory holds `crt/lib/<arch>`, `sdk/lib/um/<arch>` and
//! `sdk/lib/ucrt/<arch>`, or the process ends non-zero with the reason on
//! stderr and the directory is not to be trusted.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

mod fetch;
mod license;

use fetch::{InstallError, InstallRequest};

#[derive(Parser)]
#[command(
    name = "axle-toolchain",
    version,
    about = "Fetch the system libraries a Windows link needs"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Download the Windows SDK and MSVC runtime import libraries from
    /// Microsoft into a sysroot directory
    Install {
        /// The directory to write the sysroot into. Created when absent.
        #[arg(long, value_name = "DIR")]
        output: PathBuf,

        /// The architecture to fetch libraries for: `x86_64` or `aarch64`.
        #[arg(long, value_name = "ARCH", default_value = fetch::DEFAULT_ARCH)]
        arch: String,

        /// Accept Microsoft's licence without being asked. Without it the
        /// licence is shown and the answer is read from the terminal.
        #[arg(long)]
        accept_license: bool,
    },
}

fn main() -> ExitCode {
    let Cli { command } = Cli::parse();
    let outcome = match command {
        Command::Install {
            output,
            arch,
            accept_license,
        } => install(output, &arch, accept_license),
    };
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(refusal) => {
            eprintln!("error: {refusal}");
            ExitCode::FAILURE
        }
    }
}

fn install(output: PathBuf, arch: &str, accept_license: bool) -> Result<(), InstallError> {
    let request = InstallRequest::new(output, arch)?;
    if !accept_license {
        license::ask()?;
    }
    request.fetch()
}
