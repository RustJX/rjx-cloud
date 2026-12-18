use anyhow::{Result, ensure};
use std::{
    fs::{self, OpenOptions},
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

pub const MAX_SOURCE: usize = 500 * 1024 * 1024;
const MAX_FILES: usize = 1024;
const TOP: &[&str] = &[
    "Cargo.toml",
    "Cargo.lock",
    "build.rs",
    "package.json",
    "package-lock.json",
    "tsconfig.json",
    ".rustjx.config",
];
const DIRS: &[&str] = &["src", "app", "assets", "public"];
const REQUIRED: &[&str] = &[
    "Cargo.toml",
    "Cargo.lock",
    "package.json",
    "src/main.rs",
    "app/page.tsx",
    "app/style.css",
];
const MAGIC: &[u8] = b"RJXS\x01";

fn binary(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && !s.starts_with('-')
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

fn allowed(s: &str) -> bool {
    if TOP.contains(&s) {
        return true;
    }
    let Some((dir, tail)) = s.split_once('/') else {
        return false;
    };
    DIRS.contains(&dir)
        && s.len() <= 256
        && tail.split('/').count() <= 16
        && tail.split('/').all(|c| {
            !c.is_empty()
                && !c.starts_with('.')
                && c != "node_modules"
                && c != "target"
                && !c.contains(['\\', ':'])
                && !c.chars().any(char::is_control)
        })
        && ![".pem", ".key", ".p12", ".pfx", ".env", ".keystore"]
            .iter()
            .any(|e| s.to_ascii_lowercase().ends_with(e))
}

fn collect(root: &Path, rel: &str, entries: &mut Vec<String>) -> Result<()> {
    let path = root.join(rel);
    let st = match path.symlink_metadata() {
        Ok(st) => st,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        rel.len() <= 256 && rel.split('/').count() <= 17,
        "source path too long"
    );
    if st.is_dir() {
        ensure!(!TOP.contains(&rel), "unexpected directory");
        for entry in fs::read_dir(path)? {
            let name = entry?
                .file_name()
                .into_string()
                .map_err(|_| anyhow::anyhow!("source name is not UTF-8"))?;
            if name.starts_with('.') || matches!(name.as_str(), "target" | "node_modules") {
                continue;
            }
            collect(root, &format!("{rel}/{name}"), entries)?;
        }
    } else {
        ensure!(
            st.is_file() && st.nlink() == 1 && allowed(rel),
            "unsupported source path {rel}"
        );
        ensure!(entries.len() < MAX_FILES, "too many source files");
        entries.push(rel.to_owned());
    }
    Ok(())
}

pub fn pack(root: &Path, bin: &str) -> Result<Vec<u8>> {
    ensure!(binary(bin), "invalid Cargo binary name");
    let mut entries = Vec::new();
    for f in TOP.iter().chain(DIRS) {
        collect(root, f, &mut entries)?;
    }
    entries.sort();
    for required in REQUIRED {
        ensure!(entries.iter().any(|v| v == required), "missing {required}");
    }
    let mut out = MAGIC.to_vec();
    out.push(bin.len() as u8);
    out.extend(bin.as_bytes());
    out.extend((entries.len() as u16).to_be_bytes());
    let base = root.canonicalize()?;
    for name in entries {
        let path = base.join(&name);
        ensure!(
            path.canonicalize()? == path,
            "source must stay inside project"
        );
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)?;
        let st = file.metadata()?;
        ensure!(
            st.is_file() && st.nlink() == 1 && st.len() <= MAX_SOURCE as u64,
            "invalid source file"
        );
        let len = st.len() as usize;
        ensure!(
            out.len() + 6 + name.len() + len <= MAX_SOURCE,
            "source bundle exceeds 500 MiB"
        );
        out.extend((name.len() as u16).to_be_bytes());
        out.extend(name.as_bytes());
        out.extend((len as u32).to_be_bytes());
        ensure!(
            file.take(len as u64 + 1).read_to_end(&mut out)? == len,
            "source file changed"
        );
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_and_reproducible() -> Result<()> {
        let d = tempfile::tempdir()?;
        let root = d.path();
        for path in REQUIRED {
            let file = root.join(path);
            fs::create_dir_all(file.parent().unwrap())?;
            fs::write(file, "test")?;
        }
        let data = pack(root, "example")?;
        assert!(data.starts_with(MAGIC));
        fs::write(root.join(".env"), "ignored")?;
        fs::write(root.join("src/.env.local"), "ignored")?;
        assert_eq!(data, pack(root, "example")?);
        fs::write(root.join("app/page.tsx"), "changed")?;
        assert_ne!(data, pack(root, "example")?);
        std::os::unix::fs::symlink("page.tsx", root.join("app/link"))?;
        assert!(pack(root, "example").is_err());
        Ok(())
    }
    #[test]
    fn rejects_sensitive_and_unexpected_paths() {
        for name in [
            "app/../x",
            "assets/.hidden",
            "src/main.pem",
            "app/token.KEY",
            "other/file",
        ] {
            assert!(!allowed(name));
        }
    }
}
