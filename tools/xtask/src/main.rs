//! Run the workspace checks behind `cargo verify`.

use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, bail, ensure};

mod policy;
mod postgres;
mod scripts;
mod styles;

fn main() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    std::env::set_current_dir(root)?;
    let mut args = std::env::args_os().skip(1);
    match (args.next(), args.next()) {
        (None, None) => {
            fast()?;
            postgres::verify()
        }
        (Some(mode), None) if mode == "fast" => fast(),
        (Some(mode), None) if mode == "db" => postgres::verify(),
        (Some(mode), None) if mode == "scripts" => scripts::verify(),
        (Some(mode), None) if mode == "styles" => styles::build(),
        (Some(mode), None) if mode == "styles-check" => styles::verify(),
        _ => bail!("usage: cargo verify [fast|db|scripts|styles|styles-check]"),
    }
}

fn fast() -> Result<()> {
    policy::verify()?;
    run(Command::new("cargo").args(["fmt", "--all", "--", "--check"]))?;
    run(Command::new("cargo").args([
        "clippy",
        "--workspace",
        "--locked",
        "--all-targets",
        "--no-deps",
        "--",
        "-F",
        "unsafe-code",
        "-D",
        "warnings",
    ]))?;
    // Building API docs and testing their examples exercise different rustdoc checks.
    run(Command::new("cargo").args(["doc", "--workspace", "--locked", "--no-deps"]))?;
    run(Command::new("cargo").args(["test", "--workspace", "--locked"]))
}

fn run(command: &mut Command) -> Result<()> {
    let tool = command.get_program().to_string_lossy().into_owned();
    eprintln!("→ {tool} {:?}", command.get_args().collect::<Vec<_>>());
    let status = command
        .status()
        .with_context(|| format!("could not launch {tool}"))?;
    ensure!(status.success(), "{tool} failed ({status})");
    Ok(())
}
