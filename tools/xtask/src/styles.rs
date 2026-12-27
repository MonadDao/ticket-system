//! Build only from the local, reviewed CSS and Rust views. The release artifact
//! is tracked so an offline Cargo build needs neither Node nor a CSS compiler.

use std::{env, fs, io::Write, path::Path, process::Command};

use anyhow::{Context, Result, ensure};
use tempfile::NamedTempFile;

const STYLESHEET: &str = "crates/web/styles/generated/workspace.css";
const VERSION: &str = "/*! tailwindcss v4.3.5 |";

fn compile() -> Result<Vec<u8>> {
    let tool = env::var_os("TICKET_TAILWINDCSS").unwrap_or_else(|| "tailwindcss".into());
    let output = Command::new(tool)
        .args(["--input", "crates/web/styles/app.css", "--minify"])
        .output()
        .context("install Tailwind CSS 4.3.5 or set TICKET_TAILWINDCSS (docs/web.md)")?;
    ensure!(
        output.status.success(),
        "Tailwind CSS failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    validate(output.stdout)
}

fn validate(mut css: Vec<u8>) -> Result<Vec<u8>> {
    ensure!(
        css.starts_with(VERSION.as_bytes()),
        "expected the pinned Tailwind CSS 4.3.5 compiler"
    );
    if !css.ends_with(b"\n") {
        css.push(b'\n');
    }
    let text = std::str::from_utf8(&css)?;
    for forbidden in ["@import", "@apply", "@source", "@tailwind", "url("] {
        ensure!(!text.contains(forbidden), "unexpected CSS: {forbidden}");
    }
    Ok(css)
}

pub(super) fn build() -> Result<()> {
    save(Path::new(STYLESHEET), &compile()?)
}

fn save(path: &Path, css: &[u8]) -> Result<()> {
    let dir = path.parent().context("CSS directory")?;
    fs::create_dir_all(dir)?;
    let mut file = NamedTempFile::new_in(dir)?;
    file.write_all(css)?;
    file.persist(path)?;
    eprintln!("✓ {} ({} bytes)", path.display(), css.len());
    Ok(())
}

pub(super) fn verify() -> Result<()> {
    check(Path::new(STYLESHEET), &compile()?)
}

fn check(path: &Path, css: &[u8]) -> Result<()> {
    ensure!(
        fs::read(path).is_ok_and(|saved| saved == css),
        "bundled CSS differs from the Rust views or theme; run cargo verify styles"
    );
    eprintln!("✓ Tailwind and Basecoat bundle matches the current sources");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_and_stale_bundles_fail_without_rewriting_the_file() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("generated/workspace.css");
        let css = validate(format!("{VERSION} MIT */.btn{{display:flex}}").into_bytes())?;
        assert!(css.ends_with(b"\n"));
        assert_eq!(validate(css.clone())?, css);
        assert!(check(&path, &css).is_err());
        save(&path, &css)?;
        check(&path, &css)?;
        assert!(check(&path, b"changed").is_err());
        assert_eq!(fs::read(&path)?, css);
        Ok(())
    }

    #[test]
    fn reject_wrong_compiler_external_resources_and_uncompiled_rules() {
        assert!(validate(b"/*! tailwindcss v4.0.0 | MIT */".to_vec()).is_err());
        for rule in ["@import", "@apply", "@source", "@tailwind", "url("] {
            assert!(validate(format!("{VERSION} MIT */{rule}").into_bytes()).is_err());
        }
    }
}
