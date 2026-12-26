// SPDX-License-Identifier: GPL-3.0-or-later
use anyhow::{Context, Result};
use clap::Parser;
use std::{path::PathBuf, process::ExitCode};
use wiiform::{
    recipe::Menu,
    workflow::{self, BootPolicy, BuildOptions, Cache, FileOrStdin, LockOptions},
};

#[derive(Debug, Parser)]
#[command(
    name = "wiiform",
    version,
    about = "Build and verify a Wii NAND restore bundle from a seed and recipe"
)]
struct Cli {
    /// Plaintext console seed YAML: a path, which may be a pipe such as
    /// <(age -d seed.age), or - to read from stdin.
    #[arg(long)]
    seed: FileOrStdin,

    /// Declarative Wiiform recipe YAML, likewise. Its WAD paths are relative to
    /// the recipe file, or to the working directory for stdin. Only one of the
    /// seed and the recipe can be -.
    #[arg(long)]
    recipe: FileOrStdin,

    /// New directory for the results: sd/ to copy to the SD card's root (nand.bin
    /// and its matching keys.bin for BootMii, and the recipe's sd files), and
    /// usb/ for a USB drive when the recipe has usb files.
    #[arg(long, value_name = "DIR")]
    output: PathBuf,

    /// Boot-area validation policy.
    #[arg(long, value_enum, default_value = "stock")]
    boot_policy: BootPolicy,

    /// Override the recipe menu with 4.3E, 4.3U, or 4.3J.
    #[arg(long, value_enum)]
    menu: Option<Menu>,

    /// Stops if wiiform.lock lacks one of the card's or the drive's GitHub
    /// sources, rather than adding it.
    #[arg(long)]
    locked: bool,

    /// The recipe's name in wiiform.lock, for a recipe that is not a file
    /// (stdin, or a pipe such as <(sops -d …)): the lock is then in the
    /// working directory. Without it, such a recipe builds without a lock.
    #[arg(long, value_name = "NAME")]
    lock_as: Option<String>,
}

fn run(cli: Cli) -> Result<()> {
    let options = BuildOptions {
        seed: cli.seed,
        recipe: cli.recipe,
        output: cli.output,
        cache: Cache::from_environment()?,
        boot_policy: cli.boot_policy,
        menu: cli.menu,
        lock: LockOptions {
            lock_as: cli.lock_as,
            locked: cli.locked,
        },
    };
    workflow::build(&options).context("Wiiform build failed")?;
    println!("Built NAND restore bundle at {}", options.output.display());
    Ok(())
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    wiiform::cli::run("wiiform", || run(cli))
}
