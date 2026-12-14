//! Keep bearer credentials out of project files, arguments and environment variables.
use anyhow::{Result, ensure};
const SERVICE: &str = "com.rustjx.cloud.cli";

#[cfg(target_os = "macos")]
mod vault {
    use super::*;
    use security_framework::passwords::{
        delete_generic_password, get_generic_password, set_generic_password,
    };
    const NOT_FOUND: i32 = -25300;

    pub fn load(origin: &str) -> Result<Option<String>> {
        match get_generic_password(SERVICE, origin) {
            Ok(bytes) => Ok(Some(String::from_utf8(bytes)?)),
            Err(e) if e.code() == NOT_FOUND => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    pub fn save(origin: &str, key: &str) -> Result<()> {
        Ok(set_generic_password(SERVICE, origin, key.as_bytes())?)
    }

    pub fn clear(origin: &str) -> Result<()> {
        match delete_generic_password(SERVICE, origin) {
            Err(e) if e.code() == NOT_FOUND => Ok(()),
            result => Ok(result?),
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod vault {
    use super::*;
    use anyhow::Context;
    use std::{
        io::Write,
        process::{Command, Stdio},
    };

    fn run(origin: &str, action: &str, input: Option<&str>) -> Result<Option<String>> {
        let mut command = Command::new("/usr/bin/secret-tool");
        command.arg(action);
        if input.is_some() {
            command.arg("--label=RJX Cloud CLI");
        }
        let mut child = command
            .args(["service", SERVICE, "origin", origin])
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("install libsecret-tools and enable Secret Service")?;
        let write = input.map(|key| child.stdin.take().unwrap().write_all(key.as_bytes()));
        let output = child.wait_with_output()?;
        write.transpose()?;
        if action == "lookup" && output.status.code() == Some(1) && output.stderr.is_empty() {
            return Ok(None);
        }
        ensure!(
            output.status.success(),
            "Secret Service {action} failed, check the desktop keyring"
        );
        Ok(if action == "lookup" {
            Some(String::from_utf8(output.stdout)?.trim_end().to_owned())
        } else {
            None
        })
    }

    pub fn load(origin: &str) -> Result<Option<String>> {
        run(origin, "lookup", None)
    }
    pub fn save(origin: &str, key: &str) -> Result<()> {
        run(origin, "store", Some(key))?;
        Ok(())
    }
    pub fn clear(origin: &str) -> Result<()> {
        run(origin, "clear", None)?;
        Ok(())
    }
}

// The automated loopback integration test must never open the user's keyring.
#[cfg(debug_assertions)]
fn test_path(origin: &str) -> Result<Option<std::path::PathBuf>> {
    use sha2::{Digest, Sha256};
    use std::{fs, os::unix::fs::MetadataExt, path::PathBuf};
    let Some(dir) = std::env::var_os("RJX_DEV_SESSION_DIR") else {
        return Ok(None);
    };
    ensure!(
        origin.starts_with("http://127.0.0.1:"),
        "test storage requires loopback"
    );
    let meta = fs::symlink_metadata(&dir)?;
    ensure!(
        meta.is_dir() && meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o777 == 0o700,
        "expected private test directory"
    );
    Ok(Some(
        PathBuf::from(dir).join(format!("{:x}", Sha256::digest(origin))),
    ))
}

pub(super) fn load(origin: &str) -> Result<Option<String>> {
    #[cfg(debug_assertions)]
    if let Some(path) = test_path(origin)? {
        use std::{
            fs::OpenOptions,
            io::{ErrorKind, Read},
            os::unix::fs::OpenOptionsExt,
        };
        let file = match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path)
        {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            other => other?,
        };
        let mut key = String::new();
        file.take(65).read_to_string(&mut key)?;
        ensure!(super::valid(&key), "invalid test credential");
        return Ok(Some(key));
    }
    let key = vault::load(origin)?;
    ensure!(
        key.as_deref().is_none_or(super::valid),
        "invalid stored credential"
    );
    Ok(key)
}

pub(super) fn save(origin: &str, key: &str) -> Result<()> {
    #[cfg(debug_assertions)]
    if let Some(path) = test_path(origin)? {
        use std::{fs::OpenOptions, io::Write, os::unix::fs::OpenOptionsExt};
        OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path)?
            .write_all(key.as_bytes())?;
        return Ok(());
    }
    vault::save(origin, key)
}

pub(super) fn clear(origin: &str) -> Result<()> {
    #[cfg(debug_assertions)]
    if let Some(path) = test_path(origin)? {
        return Ok(std::fs::remove_file(path)?);
    }
    vault::clear(origin)
}
