//! Check shell entry points and workflow scripts without running their contents.

use std::{fs, path::Path, process::Command};

use anyhow::{Context, Result, ensure};

use crate::run;

pub(super) fn verify() -> Result<()> {
    // actionlint silently skips shell analysis when ShellCheck is unavailable.
    run(Command::new("shellcheck").arg("--version"))?;
    run(Command::new("actionlint").arg("-shellcheck=shellcheck"))?;

    let files = Command::new("git")
        .args([
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
            "--",
            "*.sh",
            "*.bash",
        ])
        .output()?;
    ensure!(files.status.success(), "cannot enumerate shell scripts");
    let paths = std::str::from_utf8(&files.stdout).context("script paths must be UTF-8")?;
    for name in paths.split_terminator('\0') {
        let path = Path::new(name);
        ensure!(
            path.symlink_metadata()?.is_file(),
            "{name} must be a regular file"
        );
        let source = fs::read_to_string(path).with_context(|| format!("cannot read {name}"))?;
        check_header(&source).with_context(|| format!("invalid script {name}"))?;
        run(Command::new("bash").env_remove("BASH_ENV").args([
            "--noprofile",
            "--norc",
            "-n",
            "--",
            name,
        ]))?;
        run(Command::new("shellcheck").args(["--shell=bash", "--", name]))?;
    }
    eprintln!("✓ GitHub Actions and Bash scripts");
    Ok(())
}

fn check_header(source: &str) -> Result<()> {
    ensure!(!source.contains('\r'), "use LF line endings");
    let mut lines = source.lines();
    ensure!(
        lines.next() == Some("#!/usr/bin/env bash"),
        "expected #!/usr/bin/env bash"
    );
    let first = lines
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with('#'));
    ensure!(
        first == Some("set -euo pipefail"),
        "the first command must be set -euo pipefail"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_comments_before_strict_mode() -> Result<()> {
        check_header("#!/usr/bin/env bash\n# Minimal entry point\n\nset -euo pipefail\n")
    }

    #[test]
    fn rejects_wrong_interpreter_line_endings_and_late_strict_mode() {
        for source in [
            "#!/bin/sh\nset -euo pipefail\n",
            "#!/usr/bin/env bash\r\nset -euo pipefail\r\n",
            "#!/usr/bin/env bash\nset -e\n",
            "#!/usr/bin/env bash\nrun_task\nset -euo pipefail\n",
        ] {
            assert!(check_header(source).is_err());
        }
    }
}
