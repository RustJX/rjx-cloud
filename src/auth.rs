//! Browser consent with a loopback callback. CLI sessions are independent of
//! the browser session.
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use http_body_util::Full;
use hyper::{Method, Request, Response, body::Bytes, server::conn::http1, service::service_fn};
use hyper_util::rt::TokioIo;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    cell::RefCell,
    convert::Infallible,
    fs::File,
    io::{Read, Write},
    process::{Command, Stdio},
    time::Duration,
};
use tokio::{net::TcpListener, time::timeout};

mod account;
mod store;
pub use account::{history, projects, rollback, upload};

const CLOUD: &str = "https://cloud.rustjx.com";

fn origin(value: &str) -> Result<&str> {
    if value == CLOUD {
        return Ok(value);
    }
    let port = value
        .strip_prefix("http://127.0.0.1:")
        .or_else(|| value.strip_prefix("http://localhost:"))
        .context("RJX_CLOUD_URL must be the Cloud origin or a loopback development server")?;
    ensure!(
        port.parse::<u16>()
            .is_ok_and(|n| n >= 1024 && n.to_string() == port),
        "invalid local auth port"
    );
    Ok(value)
}

fn random() -> Result<String> {
    let mut bytes = [0u8; 32];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

pub(super) fn valid(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

#[derive(Deserialize)]
struct Identity {
    email: String,
    token: Option<String>,
    #[serde(flatten)]
    access: Option<Access>,
}

#[derive(Deserialize)]
struct Access {
    can_deploy: bool,
    plan: String,
    max_source_bytes: usize,
}

impl Access {
    fn summary(&self) -> Result<String> {
        let plan = match self.plan.as_str() {
            "free" => "Free",
            "pro" => "Pro",
            _ => bail!("unknown RJX Cloud plan"),
        };
        ensure!(self.max_source_bytes > 0, "invalid source limit");
        let permission = if self.can_deploy {
            "enabled"
        } else {
            "disabled"
        };
        Ok(format!(
            "{plan} · deploy {permission} · {} MiB source limit",
            self.max_source_bytes / (1024 * 1024)
        ))
    }
    fn check(&self, size: usize) -> Result<()> {
        ensure!(
            self.can_deploy,
            "Deploy access is disabled. Share your GitHub username with the pilot operator at https://cloud.rustjx.com."
        );
        ensure!(
            size <= self.max_source_bytes,
            "Bundle is {size} bytes. {} allows {} bytes. Reduce the bundle or contact the operator.",
            self.plan,
            self.max_source_bytes
        );
        Ok(())
    }
}

fn client(seconds: u64) -> ureq::Agent {
    #[allow(
        deprecated,
        reason = "The standalone musl build uses ring without post-quantum key exchange"
    )]
    let _ = rustls::crypto::ring::default_provider().install_default();
    ureq::Agent::config_builder()
        .max_redirects(0)
        .http_status_as_error(false)
        .proxy(None)
        .timeout_global(Some(Duration::from_secs(seconds)))
        .build()
        .new_agent()
}

fn api(
    origin: &str,
    endpoint: &str,
    token: Option<&str>,
    body: Option<serde_json::Value>,
) -> Result<Option<Identity>> {
    let client = client(15);
    let url = format!("{origin}/api/cli/{endpoint}");
    let mut response = match (endpoint, token, body) {
        ("token", None, Some(input)) => client
            .post(url)
            .header("Content-Type", "application/json")
            .send(input.to_string()),
        ("whoami", Some(key), None) => client
            .get(url)
            .header("Authorization", format!("Bearer {key}"))
            .call(),
        ("logout", Some(key), None) => client
            .post(url)
            .header("Authorization", format!("Bearer {key}"))
            .send_empty(),
        _ => bail!("unexpected CLI command"),
    }
    .context("could not reach RJX Cloud")?;
    match response.status().as_u16() {
        204 if endpoint == "logout" => Ok(None),
        401 if endpoint == "whoami" => Ok(None),
        401 if endpoint == "token" => {
            bail!("authorization expired or already used, run rjx login again")
        }
        200 if endpoint != "logout" => {
            let bytes = response
                .body_mut()
                .with_config()
                .limit(4096)
                .read_to_vec()?;
            let identity: Identity = serde_json::from_slice(&bytes)?;
            ensure!(
                !identity.email.is_empty() && !identity.email.chars().any(char::is_control),
                "invalid account response"
            );
            Ok(Some(identity))
        }
        code => bail!("RJX Cloud rejected {endpoint} (HTTP {code})"),
    }
}

fn callback<B>(request: &Request<B>, port: u16, state: &str) -> Option<Option<String>> {
    if request.method() != Method::GET
        || request.uri().path() != "/callback"
        || request.uri().authority().is_some()
        || request.headers().get("host")?.to_str().ok()? != format!("127.0.0.1:{port}")
    {
        return None;
    }
    let input = request
        .uri()
        .query()?
        .strip_prefix(&format!("state={state}&"))?;
    if input == "error=access_denied" {
        return Some(None);
    }
    let code = input.strip_prefix("code=")?;
    valid(code).then(|| Some(code.to_owned()))
}

async fn wait_for_code(listener: TcpListener, port: u16, state: &str) -> Result<String> {
    loop {
        let (stream, _) = listener.accept().await?;
        let result = RefCell::new(None);
        let service = service_fn(|request| {
            let (status, text) = match callback(&request, port, state) {
                None => (400, "Invalid login request."),
                Some(value) => {
                    let text = if value.is_some() {
                        "Authorization received. Return to your terminal."
                    } else {
                        "Authorization cancelled."
                    };
                    result.replace(Some(value));
                    (200, text)
                }
            };
            std::future::ready(Ok::<_, Infallible>(
                Response::builder()
                    .status(status)
                    .header("Content-Type", "text/plain; charset=utf-8")
                    .header("Referrer-Policy", "no-referrer")
                    .header("Cache-Control", "no-store")
                    .header(
                        "Content-Security-Policy",
                        "default-src 'none'; frame-ancestors 'none'",
                    )
                    .body(Full::new(Bytes::from_static(text.as_bytes())))
                    .unwrap(),
            ))
        });
        let _ = timeout(
            Duration::from_secs(3),
            http1::Builder::new()
                .keep_alive(false)
                .max_buf_size(8192)
                .serve_connection(TokioIo::new(stream), service),
        )
        .await;
        if let Some(value) = result.into_inner() {
            return value.context("authorization cancelled");
        }
    }
}

fn open_browser(url: &str) {
    let opener = if cfg!(target_os = "macos") {
        "/usr/bin/open"
    } else {
        "/usr/bin/xdg-open"
    };
    let _ = Command::new(opener)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

fn configured_origin() -> Result<String> {
    let value = std::env::var("RJX_CLOUD_URL").unwrap_or_else(|_| CLOUD.to_owned());
    Ok(origin(&value)?.to_owned())
}

pub async fn login(no_browser: bool) -> Result<()> {
    let origin = configured_origin()?;
    if let Some(key) = store::load(&origin)? {
        if let Some(identity) = api(&origin, "whoami", Some(&key), None)? {
            println!(
                "Already signed in as {}. Run rjx logout to switch accounts.",
                identity.email
            );
            return Ok(());
        }
        store::clear(&origin)?;
    }
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    let state = random()?;
    let verifier = random()?;
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let url = format!("{origin}/login/cli?port={port}&state={state}&challenge={challenge}");
    println!(
        "Confirm code {} in your browser on this computer.\n{url}",
        state[..8].to_ascii_uppercase()
    );
    std::io::stdout().flush()?;
    if !no_browser {
        open_browser(&url)
    }
    let code = timeout(
        Duration::from_secs(300),
        wait_for_code(listener, port, &state),
    )
    .await
    .context("login timed out after five minutes")??;
    let identity = api(
        &origin,
        "token",
        None,
        Some(serde_json::json!({"verifier":verifier,"code":code,"port":port})),
    )?
    .context("missing CLI account")?;
    let key = identity
        .token
        .filter(|s| valid(s))
        .context("invalid session token")?;
    if let Err(error) = store::save(&origin, &key) {
        let _ = api(&origin, "logout", Some(&key), None);
        return Err(error.context("cannot save CLI session"));
    }
    println!("Signed in as {}", identity.email);
    Ok(())
}

pub fn session(logout: bool) -> Result<()> {
    let origin = configured_origin()?;
    let key = store::load(&origin)?.context("not signed in, run rjx login")?;
    if logout {
        api(&origin, "logout", Some(&key), None)?;
        store::clear(&origin)?;
        println!("Signed out of RJX Cloud");
    } else if let Some(identity) = api(&origin, "whoami", Some(&key), None)? {
        println!("{}", identity.email);
        let access = identity
            .access
            .context("server did not report deployment limits")?;
        println!("{}", access.summary()?);
    } else {
        store::clear(&origin)?;
        bail!("session expired or revoked, run rjx login");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn deploy_requires_access_and_an_inclusive_account_limit() {
        for (plan, limit) in [("free", 5 * 1024 * 1024), ("pro", 500 * 1024 * 1024)] {
            let identity: Identity = serde_json::from_value(serde_json::json!({
                "email": "owner@example.com", "can_deploy": true,
                "plan": plan, "max_source_bytes": limit
            }))
            .unwrap();
            let mut access = identity.access.unwrap();
            assert!(access.check(limit).is_ok());
            assert!(access.check(limit + 1).is_err());
            access.can_deploy = false;
            assert!(access.check(64).is_err());
        }
    }

    #[test]
    fn restrict_auth_origins() {
        for value in [
            "https://example.org",
            "http://localhost:3017/",
            "http://127.0.0.1:3017@evil.com",
            "http://localhost:80",
            "http://localhost:3017?x=1",
        ] {
            assert!(origin(value).is_err());
        }
        assert!(origin(CLOUD).is_ok());
        assert!(origin("http://127.0.0.1:3017").is_ok());
    }
    #[test]
    fn callback_requires_exact_state_and_listener() {
        let state = "a".repeat(64);
        let code = "b".repeat(64);
        let request = Request::get(format!("/callback?state={state}&code={code}"))
            .header("host", "127.0.0.1:9876")
            .body(())
            .unwrap();
        assert_eq!(callback(&request, 9876, &state), Some(Some(code)));
        assert_eq!(callback(&request, 9876, "bad"), None);
        assert_eq!(callback(&request, 1234, &state), None);
    }
}
