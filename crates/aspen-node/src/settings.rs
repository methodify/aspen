//! Node settings: user-set defaults kept in <data-dir>/settings.json.
//!
//! Today that is per-harness default CLI args (only "claude" exists). Args
//! are a literal string, whitespace-split with quoting; templating waits
//! until a real shape for replacement params emerges.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// The console origins a node answers cross-origin by default: the
/// hosted console (PROPOSALS-2026-09-D.md §3).
pub const DEFAULT_CONSOLE_ORIGINS: &str = "https://methodify.github.io";

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Settings {
    /// Per-harness defaults, keyed by harness name ("claude").
    #[serde(default)]
    pub harness: BTreeMap<String, HarnessSettings>,
    /// How `aspen up` should start when flags don't say otherwise.
    #[serde(default)]
    pub daemon: DaemonDefaults,
    /// "open" (default): sends outside declared topology deliver with a
    /// note. "closed": they are refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topology: Option<String>,
    /// Self-update policy (docs/SERVICING.md §2).
    #[serde(default)]
    pub update: UpdateSettings,
    /// Plugin library (docs/PLUGINS.md).
    #[serde(default)]
    pub plugins: PluginSettings,
    /// The owner's name, shown where the console said "operator"
    /// (PROPOSALS-2026-12-I Part 2 §5.2). Unset: git's `user.name`, else
    /// the login name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_name: Option<String>,
    /// Extra federation dial URLs this node advertises to peers (a tailnet
    /// name, a port-forward…), comma-separated. Rides the roster.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub advertise: Option<String>,
    /// Console origins allowed to call this node's API cross-origin
    /// (PROPOSALS-2026-09-D.md §3): the hosted console on Pages by
    /// default; comma-separated. `-` clears to the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub console_origins: Option<String>,
    /// Extra names this node's TLS certificate should cover (docs/TLS.md),
    /// comma-separated: a DNS name or private address the console will
    /// type that the node cannot discover itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls_names: Option<String>,
    /// Outbound notifications (docs/NOTIFICATIONS.md).
    #[serde(default)]
    pub notify: NotifySettings,
    /// Transcript replication, opt-in (docs/REPLICATION.md).
    #[serde(default)]
    pub replication: crate::replicate::ReplicationSettings,
    /// Memory convergence, opt-in (docs/MEMORY.md).
    #[serde(default)]
    pub memory: crate::memory::MemorySettings,
    /// Speech to text, opt-in (docs/SPEECH.md).
    #[serde(default)]
    pub speech: crate::speech::SpeechSettings,
    /// Count and time how this node behaves, on this node
    /// (docs/MEASUREMENTS.md). None → true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measure: Option<bool>,
}

/// Change some of a running node's settings, from its console or another
/// node's. Two changes at once keep both.
pub fn change(
    inner: &std::sync::Arc<crate::node::NodeInner>,
    patch: &serde_json::Value,
) -> Result<()> {
    // A machine's owner names themself; nobody else does.
    if patch.get("owner_name").is_some() && crate::caller::current().is_some_and(|c| !c.owner) {
        anyhow::bail!("only {}'s owner sets their name there", inner.node_name());
    }
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let dir = inner.data_dir.as_deref().context("node has no data dir")?;
    let new = load(dir).patched(patch)?;
    new.validate()?;
    save(dir, &new)?;
    inner.measure.set_on(new.measures());
    crate::caller::forget_owner_name();
    if patch.get("speech").is_some() {
        crate::speech::follow(inner);
    }
    Ok(())
}

/// Where notices go beyond the console: a webhook URL that receives each
/// notice as JSON by POST, and/or a command given the JSON on stdin.
/// `kinds` limits which kinds fire (default: question, permission, exited).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NotifySettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webhook: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kinds: Option<Vec<String>>,
}

impl NotifySettings {
    pub fn fires(&self, kind: &str) -> bool {
        match &self.kinds {
            Some(k) => k.iter().any(|x| x == kind || x == "*"),
            None => matches!(kind, "question" | "permission" | "exited"),
        }
    }
    pub fn configured(&self) -> bool {
        self.webhook
            .as_deref()
            .is_some_and(|w| !w.trim().is_empty())
            || self
                .command
                .as_deref()
                .is_some_and(|c| !c.trim().is_empty())
    }
}

impl Settings {
    /// These settings with a patch over them. A section (`replication`,
    /// `update`) is patched field by field, so a caller that sets one field
    /// keeps the ones it doesn't know about. Null clears a field.
    pub fn patched(&self, patch: &serde_json::Value) -> Result<Settings> {
        let patch = patch.as_object().context("settings must be an object")?;
        let mut all = serde_json::to_value(self)?;
        for (key, new) in patch {
            match (all.get_mut(key).and_then(|v| v.as_object_mut()), new) {
                (Some(section), serde_json::Value::Object(fields)) => {
                    section.extend(fields.iter().map(|(k, v)| (k.clone(), v.clone())));
                }
                _ => all[key.as_str()] = new.clone(),
            }
        }
        serde_json::from_value(all).context("bad settings shape")
    }

    /// Whether a console may send this patch to a node it isn't connected
    /// to. How a node starts, listens, and lets consoles in is changed on
    /// that machine, and so is a command it runs.
    pub fn check_afar(patch: &serde_json::Value) -> Result<()> {
        const MAY: [&str; 9] = [
            "measure",
            "memory",
            "notify",
            "owner_name",
            "plugins",
            "replication",
            "speech",
            "topology",
            "update",
        ];
        for key in patch.as_object().into_iter().flat_map(|p| p.keys()) {
            if !MAY.contains(&key.as_str()) {
                anyhow::bail!("{key} can be changed only on that machine, with aspen config");
            }
        }
        if patch["notify"].get("command").is_some() {
            anyhow::bail!(
                "a command for notices can be changed only in a console connected to that machine"
            );
        }
        Ok(())
    }

    /// Whether these can be saved, so that a mistake shows now and not at
    /// the next start or the next check.
    pub fn validate(&self) -> Result<()> {
        for (harness, h) in &self.harness {
            split_args(&h.args, None).with_context(|| harness.clone())?;
        }
        match self.topology.as_deref() {
            None | Some("open" | "closed") => {}
            Some(other) => anyhow::bail!("topology takes open or closed (got {other:?})"),
        }
        if self.replication.keep_days == Some(0) {
            anyhow::bail!("copies are kept at least 1 day");
        }
        self.update.validate()
    }

    pub fn measures(&self) -> bool {
        self.measure.unwrap_or(true)
    }

    pub fn tls_names(&self) -> Vec<String> {
        self.tls_names
            .as_deref()
            .unwrap_or("")
            .split(',')
            .map(str::trim)
            .filter(|u| !u.is_empty())
            .map(str::to_owned)
            .collect()
    }

    pub fn advertise_urls(&self) -> Vec<String> {
        self.advertise
            .as_deref()
            .unwrap_or("")
            .split(',')
            .map(str::trim)
            .filter(|u| !u.is_empty())
            .map(str::to_owned)
            .collect()
    }
}

/// The update policy: three knobs plus a snooze. Every field optional so an
/// unset policy is the safe default (check, notify, never apply).
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct UpdateSettings {
    /// "notify" (default) | "auto".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// "HH:MM-HH:MM" in node-local time; auto only fires inside it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<String>,
    /// Minimum release age before auto applies it ("24h", "90m").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub soak: Option<String>,
    /// A version to ignore (badge quiet, auto skips it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skip: Option<String>,
    /// false = never check the release channel. None → true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<bool>,
}

impl UpdateSettings {
    pub fn auto(&self) -> bool {
        self.mode.as_deref() == Some("auto")
    }
    pub fn checks(&self) -> bool {
        self.check.unwrap_or(true)
    }
    pub fn soak_secs(&self) -> Option<u64> {
        self.soak.as_deref().and_then(|s| parse_duration(s).ok())
    }
    /// Reject bad values now so `aspen config` / PUT /api/settings fail
    /// loudly instead of a policy silently never firing.
    pub fn validate(&self) -> Result<()> {
        if let Some(m) = &self.mode {
            if m != "notify" && m != "auto" {
                anyhow::bail!("update mode takes notify or auto (got {m:?})");
            }
        }
        if let Some(w) = &self.window {
            parse_window(w)?;
        }
        if let Some(s) = &self.soak {
            parse_duration(s)?;
        }
        Ok(())
    }
    /// Is the local clock inside the window (or is there no window)?
    pub fn in_window_now(&self) -> bool {
        let Some(w) = &self.window else { return true };
        let Ok((from, to)) = parse_window(w) else {
            return true;
        };
        let m = crate::when::local_minute();
        if from <= to {
            m >= from && m < to
        } else {
            // wraps midnight: 22:00-06:00
            m >= from || m < to
        }
    }
}

/// "24h" / "90m" / "3600s" / "2d" → seconds.
pub fn parse_duration(s: &str) -> Result<u64> {
    let s = s.trim();
    let (num, unit) = s.split_at(s.trim_end_matches(|c: char| c.is_ascii_alphabetic()).len());
    let n: u64 = num
        .trim()
        .parse()
        .map_err(|_| anyhow::anyhow!("bad duration {s:?} (use 24h, 90m, 30s, 2d)"))?;
    let mult = match unit.trim() {
        "s" => 1,
        "m" | "min" => 60,
        "h" | "" => 3600,
        "d" => 86400,
        other => anyhow::bail!("bad duration unit {other:?} in {s:?} (s, m, h, d)"),
    };
    Ok(n * mult)
}

/// "02:00-06:00" → (minutes from midnight, minutes from midnight).
pub fn parse_window(s: &str) -> Result<(u32, u32)> {
    let bad = || anyhow::anyhow!("bad window {s:?} (use HH:MM-HH:MM, e.g. 02:00-06:00)");
    let (a, b) = s.trim().split_once('-').ok_or_else(bad)?;
    let hm = |t: &str| -> Result<u32> {
        let (h, m) = t.trim().split_once(':').ok_or_else(bad)?;
        let h: u32 = h.parse().map_err(|_| bad())?;
        let m: u32 = m.parse().map_err(|_| bad())?;
        if h > 23 || m > 59 {
            return Err(bad());
        }
        Ok(h * 60 + m)
    };
    let (from, to) = (hm(a)?, hm(b)?);
    if from == to {
        anyhow::bail!("window {s:?} is empty");
    }
    Ok((from, to))
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct DaemonDefaults {
    /// Start headless by default (no console). None = unset (→ false).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headless: Option<bool>,
    /// Default listen address, e.g. "127.0.0.1:7420". None = unset (→ the
    /// built-in default, which depends on headless).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listen: Option<String>,
    /// A separate https listener (docs/TLS.md), e.g. "0.0.0.0:7443". None:
    /// https is served on the main listener, sniffed per connection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls_listen: Option<String>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct HarnessSettings {
    /// Extra CLI args appended to every session of this harness,
    /// e.g. "--chrome". Applied before any per-session args.
    #[serde(default)]
    pub args: String,
}

pub fn load(data_dir: &Path) -> Settings {
    std::fs::read_to_string(data_dir.join("settings.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn save(data_dir: &Path, settings: &Settings) -> Result<()> {
    std::fs::create_dir_all(data_dir)?;
    aspen_core::wholefile::write(
        &data_dir.join("settings.json"),
        serde_json::to_string_pretty(settings)?,
    )?;
    Ok(())
}

/// Flags the protocol client owns; user args must not fight it for them.
const RESERVED: &[&str] = &[
    "--print",
    "-p",
    "--output-format",
    "--input-format",
    "--include-partial-messages",
    "--replay-user-messages",
    "--session-id",
    "--resume",
    "-r",
    "--fork-session",
    "--permission-prompt-tool",
    "--permission-mode",
    "--model",
    "--dangerously-skip-permissions",
    "--verbose",
];

/// Split an args string (defaults + per-session), rejecting reserved flags.
pub fn split_args(defaults: &str, session: Option<&str>) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for chunk in [Some(defaults), session].into_iter().flatten() {
        out.extend(
            shell_words::split(chunk)
                .map_err(|e| anyhow::anyhow!("bad quoting in harness args {chunk:?}: {e}"))?,
        );
    }
    for arg in &out {
        let bare = arg.split('=').next().unwrap_or(arg);
        if RESERVED.contains(&bare) {
            anyhow::bail!(
                "harness arg {arg:?} conflicts with a protocol-owned flag ({bare}); \
                 aspen manages that one itself"
            );
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct PluginSettings {
    /// Minutes between marketplace syncs (default 60).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync_minutes: Option<u64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_patch_keeps_the_rest_of_its_section() {
        let had: Settings = serde_json::from_value(serde_json::json!({
            "replication": { "to": "a", "repos": ["hub"], "accept": false, "keep_days": 90 },
            "notify": { "webhook": "http://x", "command": "c" },
            "harness": { "claude": { "args": "--one" }, "codex": { "args": "--two" } },
            "owner_name": "Ana",
        }))
        .unwrap();
        let now = had
            .patched(&serde_json::json!({
                "replication": { "to": null },
                "notify": { "webhook": null },
                "harness": { "claude": { "args": "--three" } },
                "memory": { "sync": true },
            }))
            .unwrap();
        assert_eq!(now.replication.to, None);
        assert_eq!(now.replication.repos, Some(vec!["hub".to_owned()]));
        assert_eq!(now.replication.accept, Some(false));
        assert_eq!(now.replication.keep_days, Some(90));
        assert_eq!(now.notify.webhook, None);
        assert_eq!(now.notify.command.as_deref(), Some("c"));
        assert_eq!(now.harness["claude"].args, "--three");
        assert_eq!(now.harness["codex"].args, "--two");
        assert_eq!(now.memory.sync, Some(true));
        assert_eq!(now.owner_name.as_deref(), Some("Ana"));

        let now = had
            .patched(&serde_json::json!({ "owner_name": null }))
            .unwrap();
        assert_eq!(now.owner_name, None);
        assert!(had.patched(&serde_json::json!([])).is_err());
        assert!(had
            .patched(&serde_json::json!({ "replication": { "keep_days": "x" } }))
            .is_err());

        for (patch, ok) in [
            (
                serde_json::json!({ "memory": { "sync": true }, "owner_name": "Ana" }),
                true,
            ),
            (serde_json::json!({ "notify": { "webhook": "x" } }), true),
            (serde_json::json!({ "notify": { "command": "x" } }), false),
            (
                serde_json::json!({ "daemon": { "listen": "0.0.0.0:1" } }),
                false,
            ),
            (serde_json::json!({ "console_origins": "*" }), false),
        ] {
            assert_eq!(Settings::check_afar(&patch).is_ok(), ok, "{patch}");
        }
        let bad = had
            .patched(&serde_json::json!({ "topology": "ajar" }))
            .unwrap();
        assert!(bad.validate().is_err());
    }

    #[test]
    fn durations() {
        assert_eq!(parse_duration("24h").unwrap(), 86400);
        assert_eq!(parse_duration("90m").unwrap(), 5400);
        assert_eq!(parse_duration("30s").unwrap(), 30);
        assert_eq!(parse_duration("2d").unwrap(), 172800);
        assert!(parse_duration("soon").is_err());
        assert!(parse_duration("5w").is_err());
    }

    #[test]
    fn windows() {
        assert_eq!(parse_window("02:00-06:00").unwrap(), (120, 360));
        assert_eq!(parse_window("22:00-06:00").unwrap(), (1320, 360));
        assert!(parse_window("2-6").is_err());
        assert!(parse_window("25:00-06:00").is_err());
        assert!(parse_window("03:00-03:00").is_err());
    }

    #[test]
    fn validate_policy() {
        let mut p = UpdateSettings::default();
        assert!(p.validate().is_ok());
        assert!(!p.auto());
        assert!(p.checks());
        p.mode = Some("auto".into());
        p.window = Some("01:00-05:00".into());
        p.soak = Some("24h".into());
        assert!(p.validate().is_ok());
        assert_eq!(p.soak_secs(), Some(86400));
        p.mode = Some("yolo".into());
        assert!(p.validate().is_err());
    }
}
