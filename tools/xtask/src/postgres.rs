//! Only start new, socket-only clusters. Never inherit credentials or database targets.
use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs};

use anyhow::{Context, Result, ensure};
use tempfile::TempDir;

use crate::run;

fn bin_dir() -> Result<PathBuf> {
    if let Some(path) = env::var_os("TICKET_PG_BIN") {
        return Ok(PathBuf::from(path));
    }
    let output = Command::new("pg_config")
        .arg("--bindir")
        .output()
        .context("install PostgreSQL server tools or set TICKET_PG_BIN")?;
    ensure!(output.status.success(), "pg_config --bindir failed");
    Ok(PathBuf::from(String::from_utf8(output.stdout)?.trim()))
}

struct Cluster {
    bin: PathBuf,
    dir: TempDir,
}

impl Cluster {
    fn command(&self, name: &str) -> Command {
        let mut cmd = Command::new(self.bin.join(name));
        cmd.env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("LC_ALL", "C")
            .env("PGHOST", self.dir.path())
            .env("PGPORT", "5432")
            .env("PGDATABASE", "postgres")
            .env("PGUSER", "test_app")
            .env("PGDATA", self.dir.path().join("data"));
        cmd
    }

    fn start(&self) -> Result<()> {
        run(self.command("initdb").args([
            "--auth-host=reject",
            "--auth-local=trust",
            "--username=test_owner",
            "--no-locale",
            "--encoding=UTF8",
            "--no-sync",
        ]))?;
        let options = format!(
            "-c listen_addresses='' -k {} -c unix_socket_permissions=0700 -c statement_timeout=15000",
            self.dir.path().display()
        );
        let log = self.dir.path().join("postgres.log");
        run(self
            .command("pg_ctl")
            .args(["start", "-w", "-t", "30", "-o", &options, "-l"])
            .arg(&log))
        .with_context(|| fs::read_to_string(log).unwrap_or_default())
    }

    fn sql(&self, user: &str, file: &str) -> Result<()> {
        run(self
            .command("psql")
            .args(["-X", "-v", "ON_ERROR_STOP=1", "-U", user, "-f", file]))
    }

    fn tests(&self) -> Result<()> {
        self.sql("test_owner", "tests/postgres/schema.sql")?;
        self.sql("test_app", "tests/postgres/isolation.sql")?;
        run(self.command("pgbench").args([
            "--no-vacuum",
            "--client=2",
            "--transactions=1",
            "--file=tests/postgres/concurrent.sql",
        ]))?;
        self.sql("test_app", "tests/postgres/verify.sql")
    }

    fn stop(self) -> Result<()> {
        if self.dir.path().join("data/postmaster.pid").exists()
            && let Err(err) = run(self.command("pg_ctl").args(["stop", "-w", "-m", "fast"]))
        {
            let path = self.dir.keep();
            return Err(err.context(format!("failed to stop cluster in {}", path.display())));
        }
        self.dir.close()?;
        Ok(())
    }
}

pub(super) fn verify() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let bin = bin_dir()?;
    for tool in ["initdb", "postgres", "pg_ctl", "psql", "pgbench"] {
        ensure!(
            bin.join(tool).is_file(),
            "missing {tool} in {} (set TICKET_PG_BIN)",
            bin.display()
        );
    }
    // Use a short, generated socket name even on macOS where TMPDIR may be long.
    let dir = tempfile::Builder::new()
        .prefix("ticket-pg-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(Path::new("/tmp"))?;
    let cluster = Cluster { bin, dir };
    let result = cluster.start().and_then(|()| cluster.tests());
    cluster.stop()?;
    result?;
    eprintln!("✓ tenant isolation, admin retention and one committed close");
    Ok(())
}
