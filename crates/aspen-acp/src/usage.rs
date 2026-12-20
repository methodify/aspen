//! agy's usage limits (PROPOSALS-2026-12-S §S5). agy shares a 5-hour and a
//! weekly limit among each group of models and reports them with
//! `agy usage --json`; ACP says nothing about them. After each turn the
//! session asks (through a cache shared by every agy agent on the node) and,
//! when its model's group has run out, raises the same usage-limit event
//! Claude and Codex do, so the node pauses the agent and continues it at
//! the reset when the operator asked.

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::Value;

/// How long one answer serves every agent.
const FRESH: Duration = Duration::from_secs(120);
/// At or below this fraction left, the group is out.
const EMPTY: f64 = 0.001;

static BIN: OnceLock<PathBuf> = OnceLock::new();
static CACHE: Mutex<Option<(Instant, Value)>> = Mutex::new(None);

/// The agy to ask (the adapter's, once per daemon).
pub fn set_bin(bin: PathBuf) {
    let _ = BIN.set(bin);
}

/// One window of one group.
#[derive(Debug, Clone, PartialEq)]
pub struct Bucket {
    /// The group's models, by display name ("Gemini Neon").
    pub models: Vec<String>,
    /// Aspen's name for the window: `five_hour`, `seven_day`, or agy's own.
    pub limit: String,
    pub remaining: f64,
    pub resets_at: Option<f64>,
}

/// The buckets in an `agy usage --json` answer.
pub fn buckets(v: &Value) -> Vec<Bucket> {
    let mut out = Vec::new();
    for g in v
        .pointer("/command/data/groups")
        .and_then(|g| g.as_array())
        .into_iter()
        .flatten()
    {
        // "Models within this group: Gemini Neon, Gemini Carbon, …"
        let models: Vec<String> = g
            .get("description")
            .and_then(|d| d.as_str())
            .and_then(|d| d.split_once(':'))
            .map(|(_, list)| {
                list.split(',')
                    .map(|m| m.trim().trim_end_matches('.').to_owned())
                    .filter(|m| !m.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        for b in g
            .get("buckets")
            .and_then(|b| b.as_array())
            .into_iter()
            .flatten()
        {
            let window = b.get("window").and_then(|w| w.as_str()).unwrap_or("");
            out.push(Bucket {
                models: models.clone(),
                limit: match window {
                    "5h" => "five_hour".into(),
                    "weekly" => "seven_day".into(),
                    "" => "usage".into(),
                    w => w.to_owned(),
                },
                remaining: b
                    .get("remaining_fraction")
                    .and_then(|r| r.as_f64())
                    .unwrap_or(1.0),
                resets_at: b
                    .get("reset_time")
                    .and_then(|r| r.as_str())
                    .and_then(crate::native::epoch_of),
            });
        }
    }
    out
}

/// The window that has run out for this model, if one has: the one that
/// resets last (both out means waiting for both).
pub fn exhausted(buckets: &[Bucket], model_name: &str) -> Option<(String, Option<f64>)> {
    buckets
        .iter()
        .filter(|b| b.remaining <= EMPTY)
        .filter(|b| b.models.iter().any(|m| m.eq_ignore_ascii_case(model_name)))
        .max_by(|a, b| {
            a.resets_at
                .unwrap_or(0.0)
                .total_cmp(&b.resets_at.unwrap_or(0.0))
        })
        .map(|b| (b.limit.clone(), b.resets_at))
}

/// agy's usage, from the cache when it is fresh. None when agy isn't known
/// or doesn't answer.
pub async fn current() -> Option<Value> {
    if let Some((at, v)) = CACHE.lock().unwrap().as_ref() {
        if at.elapsed() < FRESH {
            return Some(v.clone());
        }
    }
    let bin = BIN.get()?.clone();
    let out = tokio::task::spawn_blocking(move || {
        aspen_core::quiet_command(&bin)
            .args(["usage", "--json"])
            .env("AGY_CLI_DISABLE_AUTO_UPDATE", "true")
            .stdin(std::process::Stdio::null())
            .output()
    })
    .await
    .ok()?
    .ok()?;
    let v: Value = serde_json::from_slice(&out.stdout).ok()?;
    if v.get("status").and_then(|s| s.as_str()) != Some("SUCCESS") {
        return None;
    }
    *CACHE.lock().unwrap() = Some((Instant::now(), v.clone()));
    Some(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn answer(gemini_5h: f64) -> Value {
        json!({"status": "SUCCESS", "command": {"name": "usage", "data": {"groups": [
            {"name": "Gemini Models", "description": "Models within this group: Gemini Neon, Gemini Carbon",
             "buckets": [
                {"id": "gemini-weekly", "window": "weekly", "remaining_fraction": 0.99, "reset_time": "2026-12-27T01:17:34Z"},
                {"id": "gemini-5h", "window": "5h", "remaining_fraction": gemini_5h, "reset_time": "2026-12-20T06:17:34Z"}]},
            {"name": "Claude and GPT models", "description": "Models within this group: Claude Opus 5.5, Claude Sonnet 5.5",
             "buckets": [{"id": "3p-5h", "window": "5h", "remaining_fraction": 0}]}
        ]}}})
    }

    #[test]
    fn reads_groups_and_windows() {
        let b = buckets(&answer(0.5));
        assert_eq!(b.len(), 3);
        assert_eq!(b[0].models, vec!["Gemini Neon", "Gemini Carbon"]);
        assert_eq!(b[0].limit, "seven_day");
        assert_eq!(b[1].limit, "five_hour");
        assert_eq!(b[1].resets_at, Some(1_797_747_454.0));
        assert_eq!(b[2].resets_at, None);
    }

    #[test]
    fn only_the_models_group_counts() {
        let b = buckets(&answer(0.5));
        assert_eq!(exhausted(&b, "Gemini Neon"), None);
        assert_eq!(
            exhausted(&b, "Claude Opus 5.5"),
            Some(("five_hour".into(), None))
        );
        let b = buckets(&answer(0.0));
        assert_eq!(
            exhausted(&b, "gemini neon"),
            Some(("five_hour".into(), Some(1_797_747_454.0)))
        );
    }
}
