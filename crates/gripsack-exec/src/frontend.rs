//! Frontend runtime + embedded source (0005 §3 step 3, plan/0013
//! D2/D3): the TypeScript frontend evaluates under a sandboxed deno
//! subprocess. Only the pinned, sha256-verified deno runtime provisions;
//! the frontend SOURCE — the driver and
//! @gripsack/core — is embedded in this binary and materialized under
//! `$GRIPSACK_HOME/frontend/ts-<version>/`, so the DSL version always
//! matches the core. A repo's own `node_modules/@gripsack/core`
//! install still wins when the driver resolves one (the
//! deliberate-pin rule, unchanged).

use std::io;
use std::path::{Path, PathBuf};

use gripsack_fetch::DENO_RELEASE;

mod embedded {
    pub(crate) use crate::embedded_frontend::FRONTEND_FILES;
}

/// The deno runtime for the frontend. Precedence:
///
/// 1. `GRIPSACK_DENO` — the deliberate override (site denos with
///    config the pinned download lacks; the doctor reports it);
/// 2. the pinned, sha256-verified download — the DEFAULT. Two
///    "identical" machines must eval through the same runtime; a
///    PATH deno used to win here silently, skewing exactly the
///    piece the pin exists to constrain;
/// 3. a deno on PATH (major ≥ 2) — last-resort fallback, used only
///    when the pinned one is unavailable (musl host, failed
///    download), and LOUD: a run-log warning, never a silent skew.
pub fn ensure_deno(home: &Path, context: &gripsack_fetch::FetchContext) -> io::Result<PathBuf> {
    if let Ok(deno) = std::env::var("GRIPSACK_DENO") {
        return Ok(PathBuf::from(deno));
    }
    if let Some(deno) = pinned_deno(home, context)? {
        return Ok(deno);
    }
    if let Some((deno, version)) = deno_on_path() {
        tracing::warn!(
            runtime = %version,
            "pinned deno unavailable — using deno {version} from PATH; \
             set GRIPSACK_DENO to make this deliberate"
        );
        return Ok(deno);
    }
    Err(io::Error::other(
        "no usable deno: the pinned runtime is unavailable on this platform and \
         none is on PATH — set GRIPSACK_DENO to point at one (see `grip doctor`)",
    ))
}

/// Installation directory for the pinned evaluator, whether provisioned or not.
pub fn deno_install_directory(home: &Path) -> PathBuf {
    home.join("tools")
        .join(format!("deno-{}", DENO_RELEASE.version))
}

/// Select an already-present runtime without downloading or executing it.
pub(crate) fn existing_deno(home: &Path) -> io::Result<PathBuf> {
    if let Some(path) = std::env::var_os("GRIPSACK_DENO") {
        return Ok(PathBuf::from(path));
    }
    let pinned = deno_install_directory(home).join("deno");
    if pinned.is_file() {
        return Ok(pinned);
    }
    if let Some(paths) = std::env::var_os("PATH") {
        for directory in std::env::split_paths(&paths) {
            let candidate = directory.join("deno");
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "saved apply requires the previously approved runtime; run explicit live planning to provision it",
    ))
}

/// The pinned runtime: already provisioned, or downloaded (flock'd,
/// sha256-verified). Ok(None) when this platform can't have it
/// (musl) or the download failed and a caller fallback should get a
/// chance — the download error is preserved for the no-fallback case
/// by the caller re-trying and surfacing it.
fn pinned_deno(home: &Path, context: &gripsack_fetch::FetchContext) -> io::Result<Option<PathBuf>> {
    // The pinned Linux runtime requires glibc. Fail before acquisition
    // rather than letting the loader produce an opaque execution error.
    if crate::facts::detect().libc.as_deref() == Some("musl") {
        return Err(io::Error::other(
            "the eval sandbox requires glibc Linux x86_64 (see `grip doctor`)",
        ));
    }
    let dir = deno_install_directory(home);
    let deno = dir.join("deno");
    if deno.exists() {
        return Ok(Some(deno));
    }
    // two concurrent applies may both provision: serialize the
    // download, then re-check — the loser of the race just uses the
    // winner's binary (e2e: concurrent applies, os error 26/2)
    let _provision_lock = crate::util::FlockGuard::acquire(home, "provision-deno")?;
    if deno.exists() {
        return Ok(Some(deno));
    }
    // dogfood: per-platform pinned + sha256-verified through our own
    // fetcher (host.rs)
    let (url, sha) = gripsack_fetch::resolve_host_asset(&DENO_RELEASE).map_err(io::Error::other)?;
    let spec = gripsack_ir::FetchSpec::Tarball {
        url,
        api_url: None,
        sha256: Some(sha.to_string()),
    };
    let parent = home.join("tools");
    std::fs::create_dir_all(&parent)?;
    let temporary = tempfile::Builder::new()
        .prefix(".deno-")
        .tempdir_in(&parent)?;
    let staging = temporary.path();
    match context
        .fetch(&spec, staging, None)
        .map_err(io::Error::other)
    {
        Ok(_) => {
            // the zip holds `deno` at the root (verified against the
            // v2.9.6 asset layout at pin time)
            std::fs::create_dir_all(&dir)?;
            std::fs::rename(staging.join("deno"), &deno)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&deno, std::fs::Permissions::from_mode(0o755))?;
            }
            Ok(Some(deno))
        }
        Err(e) => {
            // the caller falls back to a PATH deno (loudly); if there
            // is none, this error is the real cause — re-surface it
            if deno_on_path().is_some() {
                Ok(None)
            } else {
                Err(e)
            }
        }
    }
}

/// The minimum deno major a PATH fallback must report — the spawn
/// contract is written against deno 2.
const DENO_MIN_MAJOR: u64 = 2;
/// A runnable deno on PATH reporting a version >= DENO_MIN_MAJOR,
/// with that version string for the fallback warning.
fn deno_on_path() -> Option<(PathBuf, String)> {
    let out = std::process::Command::new("deno")
        .arg("--version")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    // "deno 2.9.6 (release, …)" — the token after the name
    let version = String::from_utf8_lossy(&out.stdout)
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .map(str::to_string)?;
    let major = version.split('.').next()?.parse::<u64>().ok()?;
    (major >= DENO_MIN_MAJOR).then_some((PathBuf::from("deno"), version))
}

/// Can this build supply the TypeScript sources without a repository install?
pub fn has_embedded_frontend() -> bool {
    !embedded::FRONTEND_FILES.is_empty()
}

/// The embedded frontend, materialized under
/// `$GRIPSACK_HOME/frontend/ts-<version>-<digest>/` — the typescript source
/// tree (driver + @gripsack/core) compiled into the binary, plus the
/// frontend's deno.json import map when the tree ships one. None when
/// this binary lacks the embed (crates.io builds don't carry the
/// repo's typescript tree). Per-file atomic writes with a marker
/// landing last: two concurrent grips can interleave, but never
/// observe a torn file; a partial materialization is redone next run.
/// `ts-<version>-<digest>`: the embedded tree's content is part of the
/// name, so a build whose SDK changed without a version bump (a dev or
/// candidate build) never reuses a stale materialization of the same
/// version.
pub fn ts_frontend_dir_name(core_version: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    for (rel, source) in embedded::FRONTEND_FILES {
        for part in [rel.as_bytes(), source.as_bytes()] {
            hasher.update((part.len() as u64).to_le_bytes());
            hasher.update(part);
        }
    }
    let digest = hasher.finalize();
    let short: String = digest[..6].iter().map(|b| format!("{b:02x}")).collect();
    format!("ts-{core_version}-{short}")
}

pub fn ensure_ts_frontend(home: &Path, core_version: &str) -> io::Result<Option<PathBuf>> {
    if !has_embedded_frontend() {
        return Ok(None);
    }
    let frontend = home.join("frontend");
    let versioned = ts_frontend_dir_name(core_version);
    let dir = frontend.join(&versioned);
    if dir.join(".complete").exists() {
        point_current(&frontend, &versioned);
        return Ok(Some(dir));
    }
    // same concurrent-apply race as ensure_deno: another grip may be
    // EXECUTING these files while we write them (ETXTBSY)
    let _materialize_lock = crate::util::FlockGuard::acquire(home, "provision-frontend")?;
    if dir.join(".complete").exists() {
        point_current(&frontend, &versioned);
        return Ok(Some(dir));
    }
    for (rel, source) in embedded::FRONTEND_FILES {
        let dest = dir.join(rel);
        gripsack_host::fs::atomic_write_at(&dest, source.as_bytes())?;
    }
    gripsack_host::fs::atomic_write_at(&dir.join(".complete"), b"ok\n")?;
    point_current(&frontend, &versioned);
    Ok(Some(dir))
}

/// `$GRIPSACK_HOME/frontend/current` → the materialized
/// `ts-<version>` (0045): a stable path for editor tooling — tsconfig
/// `paths` or a `node_modules/@gripsack/core` symlink — so the
/// version segment never leaks into repo config. Relative target,
/// flipped by atomic rename (same rule as generations' `current`).
/// An editor convenience, never eval's load path: failures warn.
#[cfg(unix)]
fn point_current(frontend: &Path, versioned: &str) {
    if let Err(e) = point_current_inner(frontend, versioned) {
        tracing::warn!(
            "frontend/current link not updated ({e}) — editor tooling may resolve a stale frontend"
        );
    }
}

#[cfg(unix)]
fn point_current_inner(frontend: &Path, versioned: &str) -> io::Result<()> {
    let current = frontend.join("current");
    if std::fs::read_link(&current).is_ok_and(|target| target == Path::new(versioned)) {
        return Ok(());
    }
    let tmp = frontend.join(".current.tmp");
    let _ = std::fs::remove_file(&tmp);
    std::os::unix::fs::symlink(versioned, &tmp)?;
    std::fs::rename(&tmp, &current)?;
    Ok(())
}

#[cfg(not(unix))]
fn point_current(_frontend: &Path, _versioned: &str) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_deno_version_gate_matches_major() {
        for (line, ok) in [
            (
                "deno 2.9.6 (release, x86_64-unknown-linux-gnu) v8 13.x",
                true,
            ),
            ("deno 3.0.0 (release, aarch64-apple-darwin) v8 14.x", true),
            ("deno 1.46.3 (release, x86_64-unknown-linux-gnu) v8", false),
            ("garbage", false),
        ] {
            // mirror deno_on_path's parse over a fixed first line
            let major = line
                .split_whitespace()
                .nth(1)
                .and_then(|v| v.split('.').next())
                .and_then(|m| m.parse::<u64>().ok());
            assert_eq!(
                major.is_some_and(|m| m >= DENO_MIN_MAJOR),
                ok,
                "line: {line}"
            );
        }
    }

    #[test]
    fn embed_materializes_tree_and_marker() {
        let home = tempfile::tempdir().unwrap();
        let dir = ensure_ts_frontend(home.path(), "9.9.9")
            .unwrap()
            .expect("embed present");
        assert!(dir.join(".complete").exists());
        // the driver is part of the embedded tree
        assert!(
            dir.join("src/cli.ts").is_file(),
            "driver src/cli.ts materialized"
        );
        // repeat is a no-op that still resolves
        let again = ensure_ts_frontend(home.path(), "9.9.9")
            .unwrap()
            .expect("embed present");
        assert_eq!(again, dir);
    }

    #[cfg(unix)]
    #[test]
    fn materialize_flips_the_stable_current_link() {
        let home = tempfile::tempdir().unwrap();
        let dir = ensure_ts_frontend(home.path(), "9.9.9")
            .unwrap()
            .expect("embed present");
        let current = home.path().join("frontend/current");
        assert_eq!(
            std::fs::read_link(&current).unwrap(),
            Path::new(&ts_frontend_dir_name("9.9.9")),
            "current points at the materialized version"
        );
        assert!(
            current.join("package.json").is_file(),
            "resolves through the link"
        );
        // an upgrade re-points the link; the old tree survives (a
        // running older grip may still be executing from it)
        ensure_ts_frontend(home.path(), "9.9.10")
            .unwrap()
            .expect("embed present");
        assert_eq!(
            std::fs::read_link(&current).unwrap(),
            Path::new(&ts_frontend_dir_name("9.9.10"))
        );
        assert!(dir.join(".complete").exists());
    }
}
