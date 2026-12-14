# RJX Cloud CLI

Deploy a local [RustJX](https://rustjx.com) project to [RJX Cloud](https://cloud.rustjx.com) from macOS or Linux. Deployments currently require pilot access and approval of your project, client IP and source digest.

## Install

Choose one method. The Cargo package is `rjx-cloud` and the executable is `rjx`. Check for an existing `rjx` command before installing.

```sh
cargo install rjx-cloud --locked
```

For a prebuilt executable on Apple Silicon, Intel Mac, or glibc Linux on x86_64 or ARM64, review the [installer](install.sh) and run

```sh
curl -fsSL https://cloud.rustjx.com/install.sh | sh
```

The installer verifies SHA-256 against the [release checksums](https://github.com/RustJX/rjx-cloud/releases/latest). It installs to `~/.local/bin` by default and leaves existing files alone. Add that directory to your PATH or set `RJX_INSTALL_DIR` to an absolute directory. You can also download the matching binary and SHA256SUMS manually from Releases.

Login uses macOS Keychain or Linux Secret Service. On Linux, install `secret-tool` (`libsecret-tools` on Ubuntu) and start a desktop keyring.

## First deployment

```sh
rjx --version
rjx login
rjx whoami
rjx project list
rjx project create my-blog
```

Confirm the code in your browser on the same computer. Use `rjx login --no-browser` to open the link yourself. Skip project creation if you already own the project.

In the app root, create `rjx.json` beside Cargo.toml. Use your reserved project name and the Cargo binary target.

```json
{"project":"my-blog","source":"my-blog-server"}
```

Run `rjx source-digest` to compute the digest locally. Check what will ship before requesting approval. The CLI includes Cargo.toml, Cargo.lock, package.json, supported build and configuration files, and files inside src, app, assets and public. Uncommitted and Git-ignored files in those directories can be included. Keep credentials and private data outside the bundle. A changed source requires new pilot approval.

```sh
rjx deploy
rjx status my-blog
rjx logs my-blog
rjx history my-blog
```

RJX Cloud receives a source bundle over HTTPS using a one-time upload grant. A successful deployment prints the public URL and release ID. If the command times out, check the active release before retrying.

## Update or roll back

Use the exact active release ID as the precondition. Rollback requires a retained release and permission from the service.

```sh
rjx deploy --previous "$CURRENT_RELEASE"
rjx rollback my-blog "$TARGET_RELEASE" --previous "$CURRENT_RELEASE"
```

Run `rjx logout` to revoke this device's session.
