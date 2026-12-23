//! The agy adapter (PROPOSALS-2026-12-S §S2): finding the binary, its
//! version, the modes, spawn, and the store.

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Result;
use async_trait::async_trait;
use tokio::sync::mpsc;

use aspen_core::{
    AgentAdapter, Harness, HarnessCapabilities, PermissionMode, Posture, SessionEvent,
    SessionHandle, SessionStore, SpawnSpec,
};

use crate::caps::{version_at_least, AgentInit};
use crate::flavor::{Agy, Flavor};
use crate::session::{AcpConfig, AcpSession, Bridge};
use crate::store::{harness_root, AcpStore};

pub struct AgyAdapter {
    flavor: Arc<dyn Flavor>,
    bin: Option<PathBuf>,
    store: Arc<AcpStore>,
    /// `agy --version` as last read.
    version: Arc<std::sync::RwLock<Option<String>>>,
}

/// The first `name` (or `name.exe`) in these folders.
fn find_in(name: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    for d in dirs {
        for n in [name.to_owned(), format!("{name}.exe")] {
            let p = d.join(&n);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

/// Resolve agy: a path or name in `ASPEN_AGY_BIN`, else PATH, else the
/// installer's `~/.local/bin` (a node started outside a login shell often
/// lacks it on PATH).
pub fn resolve(over: Option<&str>) -> Option<PathBuf> {
    if let Some(b) = over.map(str::trim).filter(|b| !b.is_empty()) {
        let p = PathBuf::from(b);
        if p.components().count() > 1 {
            return p.is_file().then_some(p);
        }
        return resolve_named(b);
    }
    resolve_named("agy")
}

fn resolve_named(name: &str) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    if let Some(h) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        dirs.push(PathBuf::from(h).join(".local").join("bin"));
    }
    find_in(name, &dirs)
}

impl AgyAdapter {
    pub fn new(over: Option<&str>) -> AgyAdapter {
        let flavor: Arc<dyn Flavor> = Arc::new(Agy);
        let bin = resolve(over);
        let mut store = AcpStore::new(Harness::Agy);
        if let Some(b) = &bin {
            crate::usage::set_bin(b.clone());
            store = store.with_native(crate::native::NativeLister::new(flavor.clone(), b.clone()));
        }
        let me = AgyAdapter {
            flavor,
            bin,
            store: Arc::new(store),
            version: Default::default(),
        };
        me.probe_version();
        me
    }

    fn probe_version(&self) {
        let cell = self.version.clone();
        let Some(bin) = self.bin.clone() else {
            return;
        };
        std::thread::spawn(move || {
            let v = probe(&bin);
            *cell.write().unwrap() = v;
        });
    }

    /// Is agy installed here?
    pub fn available(&self) -> bool {
        self.bin.is_some()
    }

    /// Why agy can't run here, when it can't: missing, or below the floor.
    pub fn unusable(&self) -> Option<String> {
        if self.bin.is_none() {
            return Some("agy is not installed on this node".into());
        }
        match self.version.read().unwrap().clone() {
            Some(v) if !version_at_least(&v, self.flavor.min_version()) => Some(format!(
                "agy {} or later is required; this node has {v}. Run `agy update`.",
                self.flavor.min_version()
            )),
            _ => None,
        }
    }
}

fn probe(bin: &std::path::Path) -> Option<String> {
    let o = aspen_core::quiet_command(bin)
        .arg("--version")
        .env("AGY_CLI_DISABLE_AUTO_UPDATE", "true")
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    String::from_utf8_lossy(&o.stdout)
        .split_whitespace()
        .find(|w| w.chars().next().is_some_and(|c| c.is_ascii_digit()))
        .map(str::to_owned)
}

#[async_trait]
impl AgentAdapter for AgyAdapter {
    fn harness(&self) -> Harness {
        Harness::Agy
    }
    fn capabilities(&self) -> HarnessCapabilities {
        // What agy 1.6.1 advertises; a live session reports its own.
        crate::session::capabilities(&AgentInit {
            protocol_version: 1,
            load: true,
            resume: true,
            close: true,
            list: true,
            fork: true,
            image: true,
            ..Default::default()
        })
    }
    fn permission_modes(&self) -> Vec<PermissionMode> {
        self.flavor.modes()
    }
    fn mode_for_posture(&self, posture: Posture) -> Option<String> {
        self.flavor.mode_for_posture(posture)
    }
    async fn spawn(
        &self,
        spec: SpawnSpec,
    ) -> Result<(Arc<dyn SessionHandle>, mpsc::Receiver<SessionEvent>)> {
        if let Some(why) = self.unusable() {
            anyhow::bail!(why);
        }
        let bin = self.bin.clone().expect("checked by unusable");
        let modes = self.flavor.modes();
        let mode = spec
            .mode
            .clone()
            .filter(|m| modes.iter().any(|x| &x.id == m))
            .or_else(|| spec.posture.and_then(|p| self.mode_for_posture(p)));
        let cfg = AcpConfig {
            repo: spec.repo.clone(),
            aspen_id: spec.session_id,
            resume: spec.resume.clone(),
            fork: spec.fork,
            model: spec.model.clone(),
            mode,
            charter: spec.charter.clone(),
            effort: spec.effort.clone(),
            env: spec.env.clone(),
            extra_args: spec.extra_args.clone(),
            bin: bin.to_string_lossy().into_owned(),
            agent: spec.agent.clone(),
            bridge: spec.node_api.clone().map(|api| Bridge {
                node_api: api,
                token: spec.bridge_token.clone(),
                // Under a host, the bridge runs from the host's own copy
                // (the updater renames the node's binary).
                aspen_bin: spec
                    .host
                    .as_ref()
                    .map(|h| h.exe.clone())
                    .or_else(|| std::env::current_exe().ok())
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "aspen".into()),
            }),
            host: spec.host.clone(),
            journal_root: harness_root(Harness::Agy),
        };
        let broker: Arc<dyn aspen_core::PermissionBroker> = match spec.broker.clone() {
            Some(b) => b,
            None => Arc::new(aspen_core::PolicyBroker(spec.policy)),
        };
        let (s, rx) = AcpSession::start(self.flavor.clone(), cfg, broker).await?;
        Ok((s, rx))
    }
    async fn attach(
        &self,
        conn: aspen_core::host::HostConn,
        spec: SpawnSpec,
    ) -> Result<(Arc<dyn SessionHandle>, mpsc::Receiver<SessionEvent>)> {
        let broker: Arc<dyn aspen_core::PermissionBroker> = match spec.broker.clone() {
            Some(b) => b,
            None => Arc::new(aspen_core::PolicyBroker(spec.policy)),
        };
        let (s, rx) = AcpSession::attach(
            self.flavor.clone(),
            spec.session_id,
            conn,
            broker,
            harness_root(Harness::Agy),
        )?;
        Ok((s, rx))
    }
    fn store(&self) -> Arc<dyn SessionStore> {
        self.store.clone()
    }
    fn version(&self) -> Option<String> {
        self.version.read().unwrap().clone()
    }
    fn read_version(&self) -> Option<String> {
        let v = self.bin.as_deref().and_then(probe);
        *self.version.write().unwrap() = v.clone();
        v
    }
    fn update_command(&self) -> Option<std::process::Command> {
        let mut c = aspen_core::quiet_command(self.bin.as_ref()?);
        c.arg("update");
        Some(c)
    }
    fn binary(&self) -> &'static str {
        "agy"
    }
    fn unusable(&self) -> Option<String> {
        AgyAdapter::unusable(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_binary_is_found_in_its_folder() {
        let t = tempfile::tempdir().unwrap();
        let a = t.path().join("a");
        let b = t.path().join("b");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(b.join("agy"), b"").unwrap();
        assert_eq!(find_in("agy", &[a.clone(), b.clone()]), Some(b.join("agy")));
        assert_eq!(find_in("agy", &[a]), None);
        let p = b.join("agy");
        assert_eq!(resolve(Some(p.to_str().unwrap())), Some(p));
    }
}
