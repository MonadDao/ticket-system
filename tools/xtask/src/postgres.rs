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
        self.sql("test_app", "tests/postgres/verify.sql")?;
        self.sql("test_owner", "tests/postgres/model_setup.sql")?;
        self.sql(
            "test_owner",
            "crates/postgres/migrations/0002_platform_admin.sql",
        )?;
        self.sql(
            "test_owner",
            "crates/postgres/migrations/0003_platform_sessions.sql",
        )?;
        self.platform_admin_seed()?;
        self.sql("test_owner", "tests/postgres/workspace_setup.sql")?;
        self.sql(
            "ticket_test_workspace",
            "tests/postgres/workspace_isolation.sql",
        )?;
        run(Command::new("cargo")
            .env("TICKET_TEST_PG_SOCKET", self.dir.path())
            .args([
                "test",
                "--locked",
                "-p",
                "ticket-server",
                "postgres_workspace_",
                "--",
                "--ignored",
            ]))?;
        run(Command::new("cargo")
            .env("TICKET_TEST_PG_SOCKET", self.dir.path())
            .args([
                "test",
                "--locked",
                "-p",
                "ticket-server",
                "postgres_model_settings_survive_restart",
                "--",
                "--ignored",
            ]))?;
        self.sql("ticket_model_app", "tests/postgres/model_isolation.sql")?;
        self.sql("test_owner", "tests/postgres/model_verify.sql")
    }

    fn platform_seed_command(&self, username: &str, hash: &str) -> Command {
        let mut command = self.command("psql");
        command
            .env("TICKET_PLATFORM_ADMIN_USERNAME", username)
            .env("TICKET_PLATFORM_ADMIN_HASH", hash)
            .args([
                "-X",
                "-v",
                "VERBOSITY=verbose",
                "-U",
                "test_owner",
                "-f",
                "crates/postgres/seeds/first_platform_admin.sql",
            ]);
        command
    }

    fn denied_platform_seed(&self, username: &str, hash: &str, sqlstate: &str) -> Result<()> {
        let output = self.platform_seed_command(username, hash).output()?;
        let error = String::from_utf8_lossy(&output.stderr);
        ensure!(
            !output.status.success() && error.contains(&format!("ERROR:  {sqlstate}:")),
            "expected seed rejection {sqlstate}, got {error}"
        );
        Ok(())
    }

    fn platform_admin_seed(&self) -> Result<()> {
        let username = "admin";
        let hash = concat!(
            "$argon2id$v=19$m=19456,t=2,p=1$AAAAAAAAAAAAAAAAAAAAAA$",
            "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        );
        let other_hash = concat!(
            "$argon2id$v=19$m=19456,t=2,p=1$BAAAAAAAAAAAAAAAAAAAAA$",
            "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        );
        self.denied_platform_seed("", hash, "23514")?;
        self.denied_platform_seed(username, "synthetic-plaintext", "23514")?;

        let audit_fixture = |statement| {
            run(self.command("psql").args([
                "-X",
                "-v",
                "ON_ERROR_STOP=1",
                "-U",
                "test_owner",
                "-c",
                statement,
            ]))
        };
        audit_fixture(
            "ALTER TABLE ticket_platform.platform_audit
             ADD CONSTRAINT reject_test_seed CHECK (false) NOT VALID",
        )?;
        self.denied_platform_seed(username, hash, "23514")?;
        audit_fixture(
            "ALTER TABLE ticket_platform.platform_audit DROP CONSTRAINT reject_test_seed",
        )?;

        let mut first = self.platform_seed_command(username, hash).spawn()?;
        let second = run(&mut self.platform_seed_command(username, hash));
        ensure!(first.wait()?.success(), "initial platform seed failed");
        second?;

        run(&mut self.platform_seed_command(username, other_hash))?;
        self.denied_platform_seed("other-admin", hash, "23505")?;
        self.sql("test_owner", "tests/postgres/platform_admin_verify.sql")?;
        run(Command::new("cargo")
            .env("TICKET_TEST_PG_SOCKET", self.dir.path())
            .args([
                "test",
                "--locked",
                "-p",
                "ticket-server",
                "platform_login_with_postgres_is_isolated_and_revocable",
                "--",
                "--ignored",
            ]))?;
        self.denied_platform_seed(username, hash, "42501")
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
    eprintln!("✓ tenant isolation, admin retention, workspace restart and atomic ticket changes");
    Ok(())
}
