//! `grip store-verify [--repair]`: audit retained deployment and native payload
//! identities without evaluating a workspace or consulting a host lockfile.
//! Historical deployment receipts retain their original hash domains.

use crate::ctx::ExecError;
use crate::report::Tone;
use crate::workspace::integrity::{self, Finding, RootAuthority};
use std::{collections::BTreeMap, path::PathBuf};

/// Audit generation-carried hashes and native artifact receipts. Repair removes
/// corrupt objects for reconstruction on the next ordinary apply/build.
/// Requires a [`LifecycleSession`] (0045 F4): repair deletes store
/// paths, so it runs under the same serialization as apply/gc —
/// expressed in the signature, not left to the caller.
pub fn verify_store(
    session: &crate::LifecycleSession,
    repair: bool,
) -> Result<Vec<(String, Tone, String)>, ExecError> {
    verify_store_reporting(session, repair, &mut |_| {}).map(|verification| verification.reports)
}

/// A verification phase about to start, with the entries it will examine
/// (#422): a long scan says what it is doing instead of sitting silent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerifyPhase {
    /// Deployments carried by every retained generation.
    Generations { generations: usize },
    /// Native workspace roots (package receipts and their payloads).
    NativeRoots { roots: usize },
}

/// Findings plus how many entries were examined, for the summary line.
pub struct StoreVerification {
    pub reports: Vec<(String, Tone, String)>,
    pub verified: usize,
}

/// [`verify_store`] with phase notifications and the examined-entry count.
pub fn verify_store_reporting(
    session: &crate::LifecycleSession,
    repair: bool,
    on_phase: &mut dyn FnMut(VerifyPhase),
) -> Result<StoreVerification, ExecError> {
    let mut out = Vec::new();
    let mut verified = 0;
    let home = session.home();
    let current = gripsack_host::store::current_generation(home)?;
    let mut native_roots: BTreeMap<PathBuf, RootAuthority> =
        crate::workspace::roots::inventory(&gripsack_host::fs::open(home)?, home)?
            .into_iter()
            .map(|root| (PathBuf::from(root), RootAuthority::Workspace))
            .collect();
    // enumeration errors are real (0027 §2) — verify must not read
    // "cannot list generations" as "nothing to verify"
    let generations = gripsack_host::store::list_generations(home)?;
    on_phase(VerifyPhase::Generations {
        generations: generations.len(),
    });
    for n in generations {
        let manifest = match gripsack_host::store::read_manifest(home, n) {
            Ok(m) => m,
            Err(e) => {
                // a corrupt generation must surface, not read as "ok" —
                // gc fails closed; verify at least says what it skipped
                out.push((
                    "*".into(),
                    Tone::Warned,
                    format!("generation {n} manifest unreadable: {e}"),
                ));
                continue;
            }
        };
        for (name, state) in &manifest.deployments {
            verified += 1;
            for root in &state.build_closure {
                if !native_roots.contains_key(root) {
                    native_roots.insert(root.clone(), RootAuthority::Unclassified);
                }
            }
            let path = &state.store_path;
            if !path.exists() {
                out.push((
                    name.clone(),
                    Tone::Warned,
                    format!("store path missing: {}", path.display()),
                ));
                continue;
            }
            // Per-entry hashes retain each deployment's recorded hash domain.
            // The recorded hash is what DEPLOY produced: merge entries
            // record the trimmed block's bytes hash, templates the
            // rendered output's — recomputing the same value keeps the
            // check honest (a raw file hash can never match those).
            let mut handled = false;
            for entry in &state.entries {
                // Only the active generation claims the live destination.
                // Drift is not store corruption: --repair must never remove a
                // valid store artifact because its deployed file was chmodded.
                if current == Some(n)
                    && let Some(expected) = entry.file_mode
                    && matches!(
                        entry.ownership.policy(),
                        gripsack_host::store::Ownership::Template
                            | gripsack_host::store::Ownership::Merge
                    )
                    && let Ok(Some(crate::deploy::Observation::File { mode, .. })) =
                        crate::deploy::observe_readonly(&entry.key())
                    && mode != expected
                {
                    out.push((
                        name.clone(),
                        Tone::Warned,
                        format!(
                            "drift: {} mode 0{mode:o} differs from recorded 0{expected:o}",
                            entry.to
                        ),
                    ));
                }
                // a preserved-drift entry records an OBSERVATION, not
                // a store deployment (0029 §2) — there is no store
                // content claim to verify
                if entry.preserved_drift {
                    continue;
                }
                let src = path.join(&entry.from);
                let metadata = match std::fs::symlink_metadata(&src) {
                    Ok(metadata) if metadata.is_file() => metadata,
                    _ => continue,
                };
                #[cfg(unix)]
                let source_exec = {
                    use std::os::unix::fs::PermissionsExt;
                    metadata.permissions().mode() & 0o111 != 0
                };
                #[cfg(not(unix))]
                let source_exec = {
                    let _ = metadata;
                    false
                };
                let source_exec_changed = matches!(
                    entry.ownership.policy(),
                    gripsack_host::store::Ownership::TrackedCopy
                        | gripsack_host::store::Ownership::Template
                ) && entry
                    .source_executable
                    .is_some_and(|expected| expected != source_exec);
                // each arm recomputes in the entry's manifest domain
                // (0043): merge blocks are bytes-only; whole-file outputs
                // include permissions. Historical receipts retain their domain.
                // owned links record the payload's store identity
                let actual = match entry.ownership.policy() {
                    gripsack_host::store::Ownership::Merge => std::fs::read(&src).ok().map(|b| {
                        let text = String::from_utf8_lossy(&b);
                        // historical block domains: trailing newlines trimmed
                        // (pre-0.19), then trim + CRLF → LF (0.19–0.52, which
                        // differs from the kernel's normal form only where it
                        // was unstable, plan/0056 FND-4)
                        let trimmed = text.trim_end_matches('\n');
                        let older = text.trim_end_matches(['\r', '\n']).replace("\r\n", "\n");
                        [trimmed.as_bytes(), older.as_bytes()]
                            .into_iter()
                            .map(gripsack_host::store::canonical_bytes_hash)
                            .find(|hash| hash.as_str() == entry.hash.as_str())
                            .unwrap_or_else(|| crate::managed_blocks::content_hash(&text))
                            .to_string()
                    }),
                    gripsack_host::store::Ownership::Template => std::fs::read(&src)
                        .ok()
                        .and_then(|b| {
                            crate::template::render_template(
                                &b,
                                &entry.vars,
                                &entry.from.to_string_lossy(),
                            )
                            .ok()
                        })
                        .map(|rendered| {
                            let legacy = gripsack_host::store::canonical_bytes_hash(&rendered);
                            if legacy.as_str() == entry.hash.as_str() {
                                legacy.to_string()
                            } else {
                                let mode = entry.file_mode.unwrap_or(if source_exec {
                                    0o755
                                } else {
                                    0o644
                                });
                                gripsack_host::store::canonical_bytes_identity(&rendered, mode)
                                    .to_string()
                            }
                        }),
                    gripsack_host::store::Ownership::Owned => {
                        gripsack_host::store::canonical_file_hash(&src)
                            .ok()
                            .map(|h| h.to_string())
                    }
                    gripsack_host::store::Ownership::TrackedCopy => {
                        std::fs::read(&src).ok().map(|bytes| {
                            // Pre-0041 copy receipts hashed the nominal source mode,
                            // even for private takeovers. The new source field marks
                            // receipts whose hash includes the actual landed mode.
                            let mode = entry
                                .source_executable
                                .and(entry.file_mode)
                                .unwrap_or(if source_exec { 0o755 } else { 0o644 });
                            gripsack_host::store::canonical_bytes_identity(&bytes, mode).to_string()
                        })
                    }
                };
                if let Some(h) = &actual
                    && (source_exec_changed || h.as_str() != entry.hash.as_str())
                {
                    let detail = if source_exec_changed {
                        format!("corrupt: {} source executable bit changed", src.display())
                    } else {
                        format!(
                            "corrupt: {} tampered (recorded {} ≠ {})",
                            src.display(),
                            hex_head(entry.hash.as_str()),
                            hex_head(h)
                        )
                    };
                    return_corrupt(&mut out, repair, home, path, name, &detail)?;
                    handled = true;
                    break;
                }
            }
            if handled {
                continue; // removed (or reported) — nothing more to hash
            }
            // Whole-tree expectations travel with the generation.
            if let Some(expected) = &state.tree256 {
                let actual = gripsack_host::store::canonical_tree_hash(path)?;
                if actual.as_str() != expected.as_str() {
                    return_corrupt(
                        &mut out,
                        repair,
                        home,
                        path,
                        name,
                        &format!(
                            "corrupt: {} hashes {} but the manifest records {} — `grip store-verify --repair` removes it",
                            path.display(),
                            hex_head(actual.as_str()),
                            hex_head(expected)
                        ),
                    )?;
                }
            }
        }
    }
    on_phase(VerifyPhase::NativeRoots {
        roots: native_roots.len(),
    });
    verified += native_roots.len();
    let findings = integrity::inspect(home, &native_roots)?;
    let native_repair = repair
        && !findings
            .iter()
            .any(|finding| matches!(finding, Finding::Unverifiable { .. }));
    if repair && !native_repair {
        out.push((
            "workspace".into(),
            Tone::Warned,
            "native repair refused: retained receipt or payload evidence is incomplete".into(),
        ));
    }
    for finding in findings {
        match finding {
            Finding::Corrupt { root, detail } => {
                return_corrupt(
                    &mut out,
                    native_repair,
                    home,
                    &root,
                    "workspace",
                    &format!("corrupt: {}: {detail}", root.display()),
                )?;
            }
            Finding::Unverifiable { root, detail } => {
                out.push((
                    "workspace".into(),
                    Tone::Warned,
                    format!("cannot verify {}: {detail}", root.display()),
                ));
            }
        }
    }
    Ok(StoreVerification {
        reports: out,
        verified,
    })
}
/// Report (or repair) a corrupt store path. Repair removes it — the
/// next apply re-fetches from the pin. The path comes from a manifest,
/// which is disk state, not memory: repair refuses to remove anything
/// that does not sit inside `$home/store` — a tampered manifest must
/// not turn `--repair` into an arbitrary directory delete.
fn return_corrupt(
    out: &mut Vec<(String, Tone, String)>,
    repair: bool,
    home: &std::path::Path,
    path: &std::path::Path,
    name: &str,
    summary: &str,
) -> Result<(), ExecError> {
    if repair {
        if gripsack_host::store::paths::validate_store_root(home, path).is_err() {
            out.push((
                name.to_string(),
                Tone::Warned,
                format!(
                    "refusing to repair {}: outside {}",
                    path.display(),
                    home.join(gripsack_host::store::STORE_DIR).display()
                ),
            ));
            return Ok(());
        }
        let home = gripsack_host::fs::open(home)?;
        let store = gripsack_host::fs::open_dir_nofollow(
            &home,
            std::path::Path::new(gripsack_host::store::STORE_DIR),
        )?;
        let object = std::path::Path::new(path.file_name().expect("admitted direct store child"));
        if !store.symlink_metadata(object)?.is_dir() {
            out.push((
                name.to_owned(),
                Tone::Warned,
                format!(
                    "refusing to repair {}: store object is not a real directory",
                    path.display()
                ),
            ));
            return Ok(());
        }
        gripsack_host::fs::remove_sealed_tree(&store, object)?;
        out.push((
            name.to_string(),
            Tone::Done,
            format!("removed corrupt {} (re-fetched next apply)", path.display()),
        ));
    } else {
        out.push((name.to_string(), Tone::Warned, summary.to_string()));
    }
    Ok(())
}

/// First 16 chars of a hash string — manifests are disk state, and a
/// tampered short hash must not panic the slice.
fn hex_head(hash: &str) -> &str {
    match hash.get(..16) {
        Some(head) => head,
        None => hash,
    }
}
