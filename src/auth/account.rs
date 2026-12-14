use super::{client, configured_origin, store, valid};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::Value;

fn credentials() -> Result<(String, String)> {
    let origin = configured_origin()?;
    let token = store::load(&origin)?.context("not signed in, run rjx login")?;
    Ok((origin, token))
}

fn json(mut res: ureq::http::Response<ureq::Body>, expected: u16) -> Result<Value> {
    let status = res.status().as_u16();
    let data = res.body_mut().with_config().limit(65536).read_to_vec()?;
    if status != expected {
        let value: Value = serde_json::from_slice(&data).unwrap_or_default();
        bail!(
            "Cloud request failed ({status}): {}",
            value["error"]
                .as_str()
                .filter(|s| !s.chars().any(char::is_control))
                .unwrap_or("check service configuration")
        );
    }
    Ok(serde_json::from_slice(&data)?)
}

#[derive(Deserialize)]
struct Project {
    slug: String,
    id: String,
}

pub fn projects(name: Option<String>) -> Result<()> {
    let (origin, token) = credentials()?;
    let agent = client(15);
    let url = format!("{origin}/api/cli/projects");
    let auth = format!("Bearer {token}");
    let rows: Vec<Project> = if let Some(name) = name {
        ensure!(crate::label(&name), "invalid project name");
        let res = agent
            .post(format!("{url}/{name}"))
            .header("Authorization", auth)
            .send_empty()?;
        vec![serde_json::from_value(json(res, 201)?)?]
    } else {
        let res = agent.get(url).header("Authorization", auth).call()?;
        serde_json::from_value(json(res, 200)?["projects"].take())?
    };
    if rows.is_empty() {
        println!("No projects yet. Run rjx project create <name>.");
    }
    for row in rows {
        ensure!(
            crate::label(&row.slug)
                && row.id.len() == 36
                && row.id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'),
            "invalid project response"
        );
        println!("{}  {}", row.slug, row.id);
    }
    Ok(())
}

pub fn upload(project: &str, digest: &str, previous: Option<&str>, data: &[u8]) -> Result<Value> {
    send(project, digest, previous, data, None)
}

fn send(
    project: &str,
    digest: &str,
    previous: Option<&str>,
    data: &[u8],
    target: Option<&str>,
) -> Result<Value> {
    let (origin, token) = credentials()?;
    let mut grant = client(15)
        .post(format!("{origin}/api/cli/projects/{project}/authorize"))
        .header("Authorization", format!("Bearer {token}"))
        .header("X-RJX-SHA256", digest)
        .header("X-RJX-Size", data.len().to_string());
    if let Some(id) = previous {
        grant = grant.header("X-RJX-Previous", id);
    }
    let action = if let Some(release) = target {
        grant = grant.header("X-RJX-Rollback", release);
        "rollback"
    } else {
        "builds"
    };
    let body = json(grant.send_empty()?, 200)?;
    let ticket = body["grant"]
        .as_str()
        .filter(|s| valid(s))
        .context("invalid build grant")?;
    let mut upload = client(435)
        .post(format!("{origin}/api/deploy/projects/{project}/{action}"))
        .header("Authorization", format!("Bearer {ticket}"))
        .header("Content-Type", "application/octet-stream")
        .header("X-RJX-SHA256", digest);
    if let Some(id) = previous {
        upload = upload.header("X-RJX-Previous", id);
    }
    let receipt = json(
        upload
            .send(data)
            .context("upload interrupted, check active route before retrying")?,
        201,
    )?;
    ensure!(
        receipt["previous"] == serde_json::json!(previous),
        "previous deployment mismatch"
    );
    Ok(receipt)
}

pub fn rollback(project: &str, target: &str, previous: &str) -> Result<()> {
    use sha2::{Digest, Sha256};
    let release = |id: &str| {
        id.len() == 28
            && id.starts_with("rel-")
            && id[4..]
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    };
    ensure!(
        crate::label(project) && release(target) && release(previous) && target != previous,
        "invalid project or release"
    );
    let digest = format!("{:x}", Sha256::digest(target.as_bytes()));
    let body = send(
        project,
        &digest,
        Some(previous),
        target.as_bytes(),
        Some(target),
    )?;
    ensure!(
        body["host"] == format!("{project}.rjx.app")
            && body["deployment"] == target
            && body["sha256"].as_str().is_some_and(valid),
        "rollback receipt mismatch"
    );
    println!("{project}.rjx.app -> {target} (restored)");
    Ok(())
}

pub fn history(project: &str, all: bool, logs: Option<Option<String>>) -> Result<()> {
    ensure!(crate::label(project), "invalid project");
    let (origin, token) = credentials()?;
    let res = client(15)
        .get(format!("{origin}/api/cli/projects/{project}/history"))
        .header("Authorization", format!("Bearer {token}"))
        .call()?;
    let body = json(res, 200)?;
    let rows = body["history"]
        .as_array()
        .context("missing deployment history")?;
    if !all
        && logs.is_none()
        && let Some(id) = body["last_ready"].as_str()
    {
        println!("Last successful release: {}", id.escape_default());
    }
    let filter = logs.as_ref().and_then(|v| v.as_deref());
    let mut found = false;
    for job in rows {
        if filter.is_some_and(|id| job["id"] != id && job["deployment"] != id) {
            continue;
        }
        let field = |key: &str| job[key].as_str().unwrap_or("-").escape_default();
        println!(
            "{}  {}  {}  {}  {}",
            field("started"),
            field("kind"),
            field("state"),
            field("deployment"),
            field("id")
        );
        found = true;
        if logs.is_some() {
            for entry in job["logs"].as_array().context("missing logs")? {
                println!(
                    "{}  {}",
                    entry["at"].as_str().unwrap_or("-").escape_default(),
                    entry["message"].as_str().unwrap_or("-").escape_default()
                );
            }
        }
        if !all {
            break;
        }
    }
    ensure!(
        found || filter.is_none(),
        "operation not found in recent history"
    );
    if !found {
        println!("No deployments yet.")
    }
    Ok(())
}
