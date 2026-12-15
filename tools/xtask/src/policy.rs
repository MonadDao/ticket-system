use std::{fs, process::Command};

use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;

fn manifest(path: &str) -> Result<toml::Table> {
    fs::read_to_string(path)
        .with_context(|| format!("cannot read manifest {path}"))?
        .parse()
        .with_context(|| format!("invalid manifest {path}"))
}

pub(super) fn verify() -> Result<()> {
    let root = manifest("Cargo.toml")?;
    ensure!(
        root.get("workspace")
            .and_then(|v| v.get("lints"))
            .and_then(|v| v.get("rust"))
            .and_then(|v| v.get("unsafe_code"))
            .and_then(toml::Value::as_str)
            == Some("forbid"),
        "workspace must forbid unsafe_code"
    );

    let output = Command::new("cargo")
        .args(["metadata", "--locked", "--no-deps", "--format-version=1"])
        .output()?;
    ensure!(
        output.status.success(),
        "cargo metadata: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let metadata: Value = serde_json::from_slice(&output.stdout)?;
    for package in metadata["packages"]
        .as_array()
        .context("missing packages")?
    {
        let name = package["name"].as_str().context("missing name")?;
        let path = package["manifest_path"].as_str().context("missing path")?;
        let member = manifest(path)?;
        let deps = package["dependencies"].as_array().context("missing deps")?;
        check_member(name, path, &member, deps)?;
    }
    eprintln!("✓ workspace settings, lints and crate dependencies");
    Ok(())
}

fn check_member(
    name: &str,
    path: &str,
    member: &toml::Table,
    dependencies: &[Value],
) -> Result<()> {
    for key in ["edition", "rust-version", "license", "publish"] {
        ensure!(
            member
                .get("package")
                .and_then(|v| v.get(key))
                .and_then(|v| v.get("workspace"))
                .and_then(toml::Value::as_bool)
                == Some(true),
            "{path} must inherit [package] {key}.workspace = true"
        );
    }
    ensure!(
        member
            .get("lints")
            .and_then(|v| v.get("workspace"))
            .and_then(toml::Value::as_bool)
            == Some(true),
        "{path} must inherit [lints] workspace = true"
    );
    let allowed: &[&str] = match name {
        "ticket-domain" | "ticket-auth" | "ticket-xtask" => &[],
        "ticket-web" | "ticket-connectors" => &["ticket-application"],
        "ticket-application" => &["ticket-domain", "ticket-auth"],
        "ticket-postgres" => &["ticket-application", "ticket-domain", "ticket-auth"],
        "ticket-server" => &[
            "ticket-web",
            "ticket-connectors",
            "ticket-auth",
            "ticket-application",
            "ticket-postgres",
        ],
        _ => bail!("declare layer rules for {name}"),
    };
    for dep in dependencies {
        // Cargo gives the real package name even for renamed and target-specific deps.
        let target = dep["name"].as_str().context("missing dependency name")?;
        if dep["path"].is_string() || target.starts_with("ticket-") {
            ensure!(allowed.contains(&target), "forbidden: {name} → {target}");
        }
        if name == "ticket-web" {
            ensure!(
                !matches!(target, "sqlx" | "postgres" | "tokio-postgres"),
                "web must use application services for database access"
            );
        }
        if name == "ticket-domain" {
            ensure!(
                target == "proptest" && dep["kind"] == "dev",
                "review new domain dependency: {target}"
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const MEMBER: &str = r#"
        [package]
        edition.workspace = true
        rust-version.workspace = true
        license.workspace = true
        publish.workspace = true

        [lints]
        workspace = true
    "#;

    #[test]
    fn every_member_must_opt_in_to_lints() -> Result<()> {
        let mut inherited: toml::Table = MEMBER.parse()?;
        check_member("ticket-domain", "test", &inherited, &[])?;
        assert!(inherited.remove("lints").is_some());
        assert!(check_member("ticket-domain", "test", &inherited, &[]).is_err());
        Ok(())
    }

    #[test]
    fn package_settings_cannot_drift_from_the_workspace() -> Result<()> {
        for key in ["rust-version", "edition", "license", "publish"] {
            let mut member: toml::Table = MEMBER.parse()?;
            let package = member
                .get_mut("package")
                .and_then(toml::Value::as_table_mut)
                .context("test fixture needs a package")?;
            assert!(package.remove(key).is_some());
            assert!(
                check_member("ticket-web", "test", &member, &[]).is_err(),
                "{key}"
            );
        }
        Ok(())
    }

    #[test]
    fn renamed_conditional_build_dependencies_are_still_checked() -> Result<()> {
        let member = MEMBER.parse()?;
        let allowed = json!({"name": "ticket-application", "path": "crates/application"});
        check_member("ticket-web", "test", &member, &[allowed])?;
        for name in ["ticket-postgres", "sqlx"] {
            let dep =
                json!({"name": name, "rename": "repo", "kind": "build", "target": "cfg(unix)"});
            assert!(check_member("ticket-web", "test", &member, &[dep]).is_err());
        }
        Ok(())
    }
}
