//! The RJX Cloud account CLI.
mod auth;
mod source;

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Parser)]
#[command(name = "rjx", version, about = "RJX Cloud client")]
struct Cli {
    #[command(subcommand)]
    command: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Authorize this computer through the RJX Cloud browser login.
    Login {
        /// Print the sign-in link without launching the system browser.
        #[arg(long)]
        no_browser: bool,
    },
    /// Verify the current CLI session with RJX Cloud.
    Whoami,
    /// Revoke this computer's CLI session.
    Logout,
    /// Manage projects owned by this account.
    Project {
        #[command(subcommand)]
        command: ProjectAction,
    },
    /// Show recent account deployments for a project.
    History { project: String },
    /// Show the latest account operation, including failures.
    Status { project: String },
    /// Show sanitized deployment milestones for an operation or release.
    Logs { project: String, id: Option<String> },
    /// Restore a retained account release after verifying the current route.
    Rollback {
        project: String,
        release: String,
        #[arg(long)]
        previous: String,
    },
    /// Inspect the source bundle checksum locally without uploading.
    SourceDigest {
        #[arg(long, default_value = "rjx.json")]
        config: PathBuf,
    },
    /// Upload this source project to RJX Cloud.
    Deploy {
        /// Check account access, project ownership and bundle size without uploading.
        #[arg(long)]
        check: bool,
        #[arg(long, default_value = "rjx.json")]
        config: PathBuf,
        #[arg(long)]
        previous: Option<String>,
    },
}

#[derive(Subcommand)]
enum ProjectAction {
    /// Reserve a project name for this account.
    Create { name: String },
    /// List this account's project names and IDs.
    List,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Project {
    project: String,
    source: String,
}

fn label(name: &str) -> bool {
    (1..=48).contains(&name.len())
        && !name.starts_with('-')
        && !name.ends_with('-')
        && name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

fn bundle(config: &Path) -> Result<(String, Vec<u8>, String)> {
    let path = config
        .canonicalize()
        .context("missing project config (rjx.json)")?;
    let spec: Project = serde_json::from_slice(&fs::read(&path)?)
        .context("rjx.json must contain only project and source")?;
    ensure!(label(&spec.project), "invalid project name");
    let data = source::pack(path.parent().context("invalid config path")?, &spec.source)?;
    let digest = format!("{:x}", Sha256::digest(&data));
    Ok((spec.project, data, digest))
}

fn deploy(config: &Path, previous: Option<&str>, check: bool) -> Result<()> {
    ensure!(previous.is_none_or(label), "invalid previous release");
    let (project, data, digest) = bundle(config)?;
    let body = auth::upload(&project, &digest, previous, &data, check)?;
    if check {
        return Ok(());
    }
    let id = body["deployment"]
        .as_str()
        .context("missing deployment id")?;
    let host = format!("{project}.rjx.app");
    ensure!(
        label(id) && body["host"] == host && body["source_sha256"] == digest,
        "deployment receipt mismatch"
    );
    let output = body["sha256"]
        .as_str()
        .filter(|value| auth::valid(value))
        .context("invalid output digest")?;
    println!("https://{host} -> {id}");
    println!("SHA-256 {output}");
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    match Cli::parse().command {
        Action::Login { no_browser } => auth::login(no_browser).await,
        Action::Whoami => auth::session(false),
        Action::Logout => auth::session(true),
        Action::Project { command } => auth::projects(match command {
            ProjectAction::Create { name } => Some(name),
            ProjectAction::List => None,
        }),
        Action::History { project } => auth::history(&project, true, None),
        Action::Status { project } => auth::history(&project, false, None),
        Action::Logs { project, id } => auth::history(&project, false, Some(id)),
        Action::Rollback {
            project,
            release,
            previous,
        } => auth::rollback(&project, &release, &previous),
        Action::Deploy {
            config,
            previous,
            check,
        } => deploy(&config, previous.as_deref(), check),
        Action::SourceDigest { config } => {
            println!("{}", bundle(&config)?.2);
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_source_projects_are_supported() {
        assert!(Cli::try_parse_from(["rjx", "deploy", "--socket", "foo"]).is_err());
        assert!(
            serde_json::from_str::<Project>(r#"{"project":"demo","artifact":"file"}"#).is_err()
        );
        assert!(!label("../other"));
        assert!(label("my-app"));
    }
}
