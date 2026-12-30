//! A node in an organization (proposals/2026-12-K-aspen-login-contract.md):
//! `aspen login <url>` asks the organization's controller for a
//! certificate, a person approves the machine in a browser, and the node
//! joins the organization as one more mesh membership with the `roles`
//! policy. The daemon then renews the certificate with the controller every
//! `renew_every` seconds, and marks the membership **needs sign-in** when the
//! controller asks for one. Local work never stops for any of this.
//!
//! The controller is reached over plain HTTPS with `ureq`. The https
//! certificate of the login address is what the first contact trusts; from
//! then on the node pins the organization's root key, and every certificate
//! it installs must verify against that root.

use crate::mesh::{MeshConfig, MeshFiles};
use anyhow::{anyhow, bail, Context, Result};
use aspen_wire::fleet::Accepted;
use aspen_wire::identity::{JoinRequest, NodeCert, NodeIdentity, Signed};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;

/// What a membership made with `aspen login` keeps about its controller
/// (`MeshConfig.controller`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Controller {
    /// The address the person gave `aspen login`.
    pub url: String,
    /// Where the controller's API lives (the well-known `api`).
    pub api: String,
    /// The organization's display name.
    #[serde(default)]
    pub name: String,
    /// Seconds between renewals.
    pub renew_every: u64,
    /// When the last renewal (or the login) succeeded.
    #[serde(default)]
    pub renewed_at: u64,
    /// Set when the controller answered `needs_sign_in`: the person runs
    /// `aspen login` again, and renewal keeps trying meanwhile. The message
    /// is the controller's, written for a person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub needs_sign_in: Option<String>,
    /// Set when the controller (at renewal) or its relay said this
    /// machine is out: `removed`, `unknown_machine`, or `person_inactive`.
    /// Renewal stops and the node stops dialing the organization's relays
    /// until `aspen login` runs again. The message is the node's, for a
    /// person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped: Option<String>,
    /// The code behind `stopped`, so the console can word it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_code: Option<String>,
    /// Set when the controller answered `terms`: it renews no more until
    /// this machine's owner accepts the organization's terms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terms_refused: Option<Refused>,
    /// Set when the controller answered `behind`: it renews no more until
    /// this machine has the versions its fleet notice names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub behind_refused: Option<Refused>,
    /// A development controller: its root key is a development one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dev: bool,
}

/// A refusal to renew that lasts until something is done on this machine:
/// the controller's message, for a person, and when.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Refused {
    pub message: String,
    pub at: u64,
}

/// `GET <url>/.well-known/aspen-grove`.
#[derive(Debug, Clone, Deserialize)]
pub struct WellKnown {
    pub v: u32,
    pub org: String,
    #[serde(default)]
    pub name: String,
    pub root: WellKnownRoot,
    #[serde(default)]
    pub issuers: Vec<Signed>,
    #[serde(default)]
    pub formats: Value,
    pub api: String,
    #[serde(default)]
    pub relays: Vec<String>,
    #[serde(default)]
    pub dev: bool,
    /// The organization's terms in force ([`crate::terms`]).
    #[serde(default)]
    pub terms: Option<Signed>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct WellKnownRoot {
    pub alg: String,
    #[serde(with = "aspen_wire::b64")]
    pub public: Vec<u8>,
    #[serde(default)]
    pub fingerprint: String,
}

/// The answer to `/device/start`.
#[derive(Debug, Clone, Deserialize)]
pub struct DeviceStart {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    #[serde(default)]
    pub verification_uri_complete: Option<String>,
    pub expires_in: u64,
    #[serde(default = "five")]
    pub interval: u64,
}

fn five() -> u64 {
    5
}

/// The certificate and what goes with it: the approved answer to
/// `/device/poll` (with `status`) and the answer to `/cert/renew`.
#[derive(Debug, Clone, Deserialize)]
pub struct Bundle {
    pub cert: NodeCert,
    #[serde(default)]
    pub issuers: Vec<Signed>,
    pub org: BundleOrg,
    #[serde(default)]
    pub relays: Vec<String>,
    pub renew_every: u64,
    /// The organization's newest revocation notice, signed by an issuer.
    #[serde(default)]
    pub revocations: Option<Signed>,
    /// The newest role list of each project this machine's person is on,
    /// or was removed from in the last 7 days.
    #[serde(default)]
    pub roles: Vec<Signed>,
    /// The organization's terms in force, and its fleet notice.
    #[serde(default)]
    pub terms: Option<Signed>,
    #[serde(default)]
    pub fleet: Option<Signed>,
    /// The patterns the organization requires of its projects.
    #[serde(default)]
    pub required: Option<Signed>,
    /// The catalogs of the organization's libraries.
    #[serde(default)]
    pub catalogs: Vec<Signed>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct BundleOrg {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(with = "aspen_wire::b64")]
    pub root_public: Vec<u8>,
}

/// A controller's refusal: `{"error": code, "message": text}`.
#[derive(Debug, Clone)]
pub struct Refusal {
    pub status: u16,
    pub code: String,
    pub message: String,
    /// Seconds to wait before trying again (`busy`, `no_issuer`).
    pub retry_after: Option<u64>,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.message.is_empty() {
            write!(f, "the controller refused ({}): {}", self.status, self.code)
        } else {
            write!(f, "{}", self.message)
        }
    }
}

impl std::error::Error for Refusal {}

/// Seconds to wait when the controller asks a caller to slow down (429
/// `slow_down`: too many calls came from this address), or `None` for any
/// other error.
fn slow_down(e: &anyhow::Error) -> Option<u64> {
    let r = refusal(e).filter(|r| r.code == "slow_down")?;
    Some(r.retry_after.unwrap_or(5).clamp(1, 60))
}

/// Make a call that a person or a starting workspace waits for, and make it
/// again for up to 2 minutes while the controller asks to slow down.
/// Blocks.
pub fn patiently<T>(mut call: impl FnMut() -> Result<T>) -> Result<T> {
    let until = std::time::Instant::now() + Duration::from_secs(120);
    loop {
        let e = match call() {
            Ok(v) => return Ok(v),
            Err(e) => e,
        };
        let Some(wait) = slow_down(&e).map(Duration::from_secs) else {
            return Err(e);
        };
        if std::time::Instant::now() + wait > until {
            return Err(e);
        }
        std::thread::sleep(wait);
    }
}

/// How long to wait before asking `/device/poll` again after an error, or
/// `None` when the error ends the login. A network failure, a controller
/// that is restarting (5xx), and `slow_down` all pass.
pub fn poll_again_in(e: &anyhow::Error) -> Option<u64> {
    match refusal(e) {
        None => Some(0),
        Some(r) if r.status >= 500 => Some(r.retry_after.unwrap_or(0).min(60)),
        Some(_) => slow_down(e),
    }
}

/// The controller's refusal behind an error, if that's what it was.
pub fn refusal(e: &anyhow::Error) -> Option<&Refusal> {
    e.downcast_ref::<Refusal>()
}

/// The fingerprint a person compares in the browser: the first 16 bytes of
/// the SHA-256 of the key, as hex in groups of four joined by hyphens. The
/// node always computes it from its own key.
pub fn fingerprint(public: &[u8]) -> String {
    use sha2::Digest;
    let d = sha2::Sha256::digest(public);
    let hex: String = d[..16].iter().map(|b| format!("{b:02x}")).collect();
    hex.as_bytes()
        .chunks(4)
        .map(|c| std::str::from_utf8(c).unwrap_or(""))
        .collect::<Vec<_>>()
        .join("-")
}

/// Plain http is accepted only on this machine (a rig controller); any
/// other address must be https, because its certificate is what the first
/// contact trusts.
fn check_scheme(url: &str) -> Result<()> {
    let u = url::Url::parse(url).with_context(|| format!("{url} isn't an address"))?;
    match u.scheme() {
        "https" => Ok(()),
        "http" => {
            let local = match u.host() {
                Some(url::Host::Domain(d)) => d == "localhost" || d.ends_with(".localhost"),
                Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
                Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
                None => false,
            };
            if local {
                Ok(())
            } else {
                bail!("{url} uses http; an organization's controller must use https")
            }
        }
        other => bail!("{url}: {other} isn't http or https"),
    }
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(20))
        .user_agent(concat!("aspen/", env!("CARGO_PKG_VERSION")))
        .build()
}

fn answer(r: std::result::Result<ureq::Response, ureq::Error>) -> Result<Value> {
    match r {
        Ok(resp) => Ok(resp.into_json()?),
        Err(ureq::Error::Status(status, resp)) => {
            let v: Value = resp.into_json().unwrap_or_default();
            Err(Refusal {
                status,
                code: v["error"].as_str().unwrap_or("refused").to_owned(),
                message: v["message"].as_str().unwrap_or("").to_owned(),
                retry_after: v["retry_after"].as_u64(),
            }
            .into())
        }
        Err(e) => Err(anyhow!("couldn't reach the controller: {e}")),
    }
}

fn post(url: &str, body: &Value) -> Result<Value> {
    check_scheme(url)?;
    answer(agent().post(url).send_json(body.clone()))
}

fn api_url(api: &str, path: &str) -> String {
    format!("{}{path}", api.trim_end_matches('/'))
}

/// Read and check the well-known document.
pub fn well_known(url: &str) -> Result<WellKnown> {
    check_scheme(url)?;
    let at = format!("{}/.well-known/aspen-grove", url.trim_end_matches('/'));
    let v = answer(agent().get(&at).call())?;
    let wk: WellKnown =
        serde_json::from_value(v).with_context(|| format!("{at} isn't an Aspen controller"))?;
    if wk.v != 1 {
        bail!(
            "the controller speaks version {} of the login contract; this node speaks 1",
            wk.v
        );
    }
    if wk.root.alg != "ed25519" || wk.root.public.len() != 32 {
        bail!(
            "the organization's root key is {} — this node knows ed25519 only",
            wk.root.alg
        );
    }
    let certs = wk.formats.get("cert").and_then(|c| c.as_array());
    if certs.is_some_and(|c| !c.iter().any(|x| x.as_u64() == Some(2))) {
        bail!("the controller doesn't issue version 2 certificates");
    }
    check_scheme(&wk.api)?;
    Ok(wk)
}

/// A call to the controller that this machine proves with its key. `fields`
/// are the call's own. The body has them, the renewal `request` every
/// controller reads, and `call`: the same fields signed for this route and
/// this controller, which a newer controller reads instead (w-c092).
fn ask(
    api: &str,
    route: &str,
    id: &NodeIdentity,
    org: &str,
    fields: serde_json::Map<String, Value>,
) -> Result<Value> {
    post(&api_url(api, route), &body(api, route, id, org, fields)?)
}

fn body(
    api: &str,
    route: &str,
    id: &NodeIdentity,
    org: &str,
    fields: serde_json::Map<String, Value>,
) -> Result<Value> {
    let call = id.sign_call(org, api, route, Value::Object(fields.clone()))?;
    let mut b = fields;
    b.insert("request".into(), json!(id.renew_request(org, None)?));
    b.insert("call".into(), json!(call));
    Ok(Value::Object(b))
}

/// `POST <api>/device/start`. `service` asks to join as a machine of the
/// organization's (`project-home`), approved only by an administrator.
/// `terms` are the ones this machine's owner accepted.
pub fn device_start(
    api: &str,
    id: &NodeIdentity,
    org: &str,
    service: Option<&str>,
    terms: Option<&Accepted>,
) -> Result<DeviceStart> {
    let mut fields = serde_json::Map::new();
    if let Some(s) = service {
        fields.insert("service".into(), json!(s));
    }
    if let Some(t) = terms {
        fields.insert("terms".into(), json!(t));
    }
    let v = ask(api, "/device/start", id, org, fields)?;
    Ok(serde_json::from_value(v)?)
}

/// One answer from `/device/poll`.
pub enum Poll {
    Pending,
    Denied,
    Expired,
    Approved(Box<Bundle>),
}

pub fn device_poll(api: &str, device_code: &str) -> Result<Poll> {
    let v = post(
        &api_url(api, "/device/poll"),
        &json!({ "device_code": device_code }),
    )?;
    Ok(match v["status"].as_str().unwrap_or("") {
        "pending" => Poll::Pending,
        "denied" => Poll::Denied,
        "expired" => Poll::Expired,
        "approved" => Poll::Approved(Box::new(serde_json::from_value(v)?)),
        other => bail!("the controller answered {other:?}"),
    })
}

/// `POST <api>/cert/renew`.
pub fn cert_renew(api: &str, id: &NodeIdentity, org: &str) -> Result<Bundle> {
    let v = ask(api, "/cert/renew", id, org, Default::default())?;
    Ok(serde_json::from_value(v)?)
}

/// `GET <api>/revocations`: the organization's newest notice, if any.
pub fn revocations(api: &str) -> Result<Option<Signed>> {
    let url = api_url(api, "/revocations");
    check_scheme(&url)?;
    let v = answer(agent().get(&url).call())?;
    Ok(serde_json::from_value(v["notice"].clone()).ok())
}

/// `POST <api>/workspace/enroll`: a workspace's node enrolls with the
/// one-time token its container was started with. The answer is the bundle
/// an approved machine gets, with a `workspace` certificate.
pub fn workspace_enroll(api: &str, id: &NodeIdentity, org: &str, token: &str) -> Result<Bundle> {
    let fields = [("token".to_owned(), json!(token))].into_iter().collect();
    let v = ask(api, "/workspace/enroll", id, org, fields)?;
    Ok(serde_json::from_value(v)?)
}

/// `POST <api>/workspace/report`: whether the workspace is busy and `why`
/// (`turn`, `sign_in`, `background`, or null), and when to
/// start the workspace again. Answers how long the workspace may sit idle
/// before the controller stops it.
pub fn workspace_report(
    api: &str,
    id: &NodeIdentity,
    org: &str,
    busy: Option<&str>,
    wake_at: Option<f64>,
) -> Result<Option<u64>> {
    let fields = [
        ("busy".to_owned(), json!(busy.is_some())),
        ("why".to_owned(), json!(busy)),
        ("wake_at".to_owned(), json!(wake_at.map(|t| t as u64))),
    ]
    .into_iter()
    .collect();
    let v = ask(api, "/workspace/report", id, org, fields)?;
    Ok(v["stops_after_idle"].as_u64())
}

/// `POST <api>/machine/report`: what this machine runs (`fleet.rs`). The
/// answer brings the documents in force.
pub fn machine_report(
    api: &str,
    id: &NodeIdentity,
    org: &str,
    report: Value,
) -> Result<ReportAnswer> {
    let fields = [("report".to_owned(), report)].into_iter().collect();
    let v = ask(api, "/machine/report", id, org, fields)?;
    // A part this node can't read is left out: the report was taken.
    Ok(ReportAnswer {
        terms: serde_json::from_value(v["terms"].clone()).unwrap_or_default(),
        fleet: serde_json::from_value(v["fleet"].clone()).unwrap_or_default(),
        issuers: serde_json::from_value(v["issuers"].clone()).unwrap_or_default(),
        catalogs: serde_json::from_value(v["catalogs"].clone()).unwrap_or_default(),
        required: serde_json::from_value(v["required"].clone()).unwrap_or_default(),
    })
}

/// What the controller answers to a report.
#[derive(Debug, Default)]
pub struct ReportAnswer {
    pub terms: Option<Signed>,
    pub fleet: Option<Signed>,
    pub issuers: Vec<Signed>,
    pub catalogs: Vec<Signed>,
    pub required: Option<Signed>,
}

/// `POST <api>/catalog`: what this machine's person published in a library,
/// or withdrew. The answer has the library's catalog, and the versions the
/// controller didn't take.
pub fn catalog_ask(
    api: &str,
    id: &NodeIdentity,
    org: &str,
    library: &str,
    add: Value,
    withdraw: Value,
) -> Result<CatalogAnswer> {
    let fields = [
        ("collection".to_owned(), json!(library)),
        ("add".to_owned(), add),
        ("withdraw".to_owned(), withdraw),
    ]
    .into_iter()
    .collect();
    Ok(serde_json::from_value(ask(
        api, "/catalog", id, org, fields,
    )?)?)
}

#[derive(Debug, Deserialize)]
pub struct CatalogAnswer {
    pub catalog: Signed,
    #[serde(default)]
    pub refused: Vec<NotTaken>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct NotTaken {
    pub name: String,
    pub version: u32,
    #[serde(default)]
    pub error: String,
}

/// A machine's call about a join (docs/JOIN.md in aspen-grove): `permit`,
/// `state`, `project`, `withdraw`, `undo`, or `machines`.
pub fn join(api: &str, id: &NodeIdentity, org: &str, what: &str, fields: Value) -> Result<Value> {
    let fields = fields.as_object().cloned().unwrap_or_default();
    ask(api, &format!("/join/{what}"), id, org, fields)
}

/// `POST <api>/roles`: the role lists of the projects this machine's
/// person is on (or was removed from in the last 7 days). The proof is the
/// same as renewal's.
pub fn roles(api: &str, id: &NodeIdentity, org: &str) -> Result<Vec<Signed>> {
    let v = ask(api, "/roles", id, org, Default::default())?;
    Ok(serde_json::from_value(v["roles"].clone()).unwrap_or_default())
}

/// How often a node asks its organization's controller for a newer
/// revocation notice. Renewal can be a day apart; a removed machine's
/// direct links should drop within minutes.
pub const REVOCATIONS_EVERY: u64 = 300;

fn fetched_at() -> &'static std::sync::Mutex<std::collections::HashMap<String, u64>> {
    static F: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, u64>>> =
        std::sync::OnceLock::new();
    F.get_or_init(Default::default)
}

/// How often a node reads an organization's well-known document again for
/// an issuer it doesn't know (w-52eb). Each read brings every statement the
/// controller publishes, so one limit for the organization is enough, and
/// a relay that sends bad documents can't cause more.
const STATEMENTS_EVERY: std::time::Duration = std::time::Duration::from_secs(60);

type LastRead = std::sync::Arc<tokio::sync::Mutex<Option<std::time::Instant>>>;

/// When each organization's statements were last read. Held during a read,
/// so documents that arrive meanwhile wait for it and use what it brings.
fn statements_read(org: &str) -> LastRead {
    static R: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, LastRead>>> =
        std::sync::OnceLock::new();
    let mut m = R.get_or_init(Default::default).lock().unwrap();
    m.entry(org.to_owned()).or_default().clone()
}

/// Whether any of `docs` for `org` waits on an issuer statement this node
/// doesn't hold.
pub fn wants_statement<'a>(
    inner: &crate::node::NodeInner,
    org: &str,
    docs: impl IntoIterator<Item = &'a Signed>,
) -> bool {
    let Some(cfg) = inner
        .mesh()
        .and_then(|m| m.configs().into_iter().find(|c| c.mesh == org))
    else {
        return false;
    };
    let now = crate::mesh::now_secs();
    docs.into_iter()
        .any(|d| d.wants_statement(&cfg.root_public, &cfg.issuers, now))
}

/// The statements an organization's controller publishes, when it is still
/// that organization with the pinned root.
fn published_statements(ctl: &Controller, org: &str, root: &[u8]) -> Result<Vec<Signed>> {
    let wk = well_known(&ctl.url)?;
    if wk.org != org || wk.root.public != root {
        bail!("the controller names another organization or root key than the one pinned at login");
    }
    Ok(wk.issuers)
}

/// Before taking `docs` (from `org`'s controller or its relay): when an
/// issuer this node doesn't know signed one of them, read the controller's
/// statements again and keep each that the pinned root signed. A
/// controller that changes its key can then send a removal at once, not at
/// this node's next renewal.
pub async fn learn_issuers(
    inner: &std::sync::Arc<crate::node::NodeInner>,
    org: &str,
    docs: &[&Signed],
) {
    if !wants_statement(inner, org, docs.iter().copied()) {
        return;
    }
    let last = statements_read(org);
    let mut last = last.lock().await;
    // Another document's read may have brought it while this one waited.
    if !wants_statement(inner, org, docs.iter().copied())
        || last.is_some_and(|t| t.elapsed() < STATEMENTS_EVERY)
    {
        return;
    }
    let Some(cfg) = inner
        .mesh()
        .and_then(|m| m.configs().into_iter().find(|c| c.mesh == org))
    else {
        return;
    };
    let Some(ctl) = cfg.controller.clone().filter(|c| c.stopped.is_none()) else {
        return;
    };
    *last = Some(std::time::Instant::now());
    let (org2, root) = (org.to_owned(), cfg.root_public.clone());
    let got = tokio::task::spawn_blocking(move || published_statements(&ctl, &org2, &root))
        .await
        .unwrap_or_else(|e| Err(anyhow!("fetch task failed: {e}")));
    match got {
        Ok(list) => {
            let took = crate::federation::take_issuers_in(inner, org, &list);
            tracing::info!(mesh = %org, took, "read the controller's issuer statements again: a document names an issuer this node doesn't know");
        }
        Err(e) => {
            tracing::warn!(mesh = %org, error = %format!("{e:#}"), "couldn't read the controller's issuer statements")
        }
    }
}

/// Ask each organization's controller for its newest revocation notice
/// and this machine's role lists, every `REVOCATIONS_EVERY` seconds.
/// Called on the certificate tick.
pub async fn fetch_notices(inner: &std::sync::Arc<crate::node::NodeInner>) {
    let Some(mesh) = inner.mesh() else { return };
    let now = crate::mesh::now_secs();
    for cfg in mesh.configs() {
        let Some(ctl) = cfg.controller.clone() else {
            continue;
        };
        if ctl.stopped.is_some() {
            continue;
        }
        {
            let mut f = fetched_at().lock().unwrap();
            if f.get(&cfg.mesh)
                .is_some_and(|t| now < t.saturating_add(REVOCATIONS_EVERY))
            {
                continue;
            }
            f.insert(cfg.mesh.clone(), now);
        }
        let api = ctl.api.clone();
        let (api2, mesh2, org) = (api.clone(), mesh.clone(), cfg.mesh.clone());
        let lists = tokio::task::spawn_blocking(move || roles(&api2, &mesh2.identity, &org))
            .await
            .unwrap_or_else(|e| Err(anyhow!("fetch task failed: {e}")));
        match lists {
            Ok(l) => {
                learn_issuers(inner, &cfg.mesh, &l.iter().collect::<Vec<_>>()).await;
                crate::federation::take_roles_in(inner, &cfg.mesh, &l);
            }
            Err(e) => match refusal(&e).map(|r| r.code.clone()) {
                Some(c) if halts(&c) => halt(inner, &cfg.mesh, &c),
                _ => {
                    tracing::debug!(mesh = %cfg.mesh, error = %e, "couldn't fetch the organization's role lists")
                }
            },
        }
        let got = tokio::task::spawn_blocking(move || revocations(&api))
            .await
            .unwrap_or_else(|e| Err(anyhow!("fetch task failed: {e}")));
        match got {
            Ok(Some(n)) => {
                learn_issuers(inner, &cfg.mesh, &[&n]).await;
                if let Err(e) = crate::federation::take_notice_in(inner, &cfg.mesh, &n) {
                    tracing::warn!(mesh = %cfg.mesh, error = %e, "ignoring the controller's revocation notice: it doesn't verify");
                }
            }
            Ok(None) => {}
            Err(e) => {
                tracing::debug!(mesh = %cfg.mesh, error = %e, "couldn't fetch the organization's revocation notice")
            }
        }
    }
}

/// Check a bundle against the pinned root: the organization's root equals
/// it, and the certificate verifies against it and names this node's name
/// and keys (`me`, from `NodeIdentity::join_request`). Returns the
/// certificate.
pub fn check_bundle(
    me: &JoinRequest,
    org: &str,
    pinned_root: &[u8],
    b: &Bundle,
) -> Result<NodeCert> {
    if b.org.root_public != pinned_root {
        bail!("the controller's answer names a different root key than the one pinned at login; nothing was installed");
    }
    if b.org.id != org || b.cert.mesh != org {
        bail!(
            "the certificate is for {:?}, not the organization {org:?}",
            b.cert.mesh
        );
    }
    let c = &b.cert;
    c.verify_with(pinned_root, &b.issuers)
        .context("the certificate doesn't verify against the organization's root")?;
    if c.node != me.node || c.ed_public != me.ed_public || c.x_public != me.x_public {
        bail!("the certificate names another machine's name or keys");
    }
    if c.root_public != pinned_root {
        bail!("the certificate names a different root key");
    }
    Ok(c.clone())
}

/// Install a checked bundle: the certificate in `identity.json`, and the
/// membership (pinned root, issuer statements, relays, `roles` policy, and
/// the controller) in `mesh.json` when this is the node's first mesh or its
/// primary, else in `meshes/<org>.json`. Returns a summary.
pub fn install(files: &MeshFiles, cert: NodeCert, b: &Bundle, ctl: Controller) -> Result<String> {
    let _one = crate::mesh::files_lock();
    let mut id = files
        .load_identity()?
        .ok_or_else(|| anyhow!("no identity here"))?;
    let org = cert.mesh.clone();
    let primary = files.load_mesh()?.filter(|_| id.cert.is_some());
    let as_primary = primary.as_ref().is_none_or(|p| p.mesh == org);
    let existing = if as_primary {
        primary.clone()
    } else {
        files
            .load_extra_meshes()?
            .into_iter()
            .find(|m| m.mesh == org)
    };
    let mut m = existing.unwrap_or_else(|| MeshConfig {
        mesh: org.clone(),
        root_public: b.org.root_public.clone(),
        peers: vec![],
        relay: None,
        relays: vec![],
        policy: None,
        tls_ca: None,
        revocations: None,
        directory: None,
        roles: Default::default(),
        issuers: Vec::new(),
        controller: None,
    });
    if m.root_public != b.org.root_public {
        bail!("this node already belongs to a mesh named {org:?} with another root key; leave it first (aspen mesh leave)");
    }
    m.policy = Some("roles".into());
    for s in &b.issuers {
        let _ = m.take_issuer(s);
    }
    if let Some(s) = &cert.issuer_statement {
        let _ = m.take_issuer(s);
    }
    for r in &b.relays {
        m.add_relay(r);
    }
    if let Some(n) = &b.revocations {
        if let Err(e) = m.take_notice(n) {
            tracing::warn!(mesh = %org, error = %e, "ignoring a revocation notice in the bundle that doesn't verify");
        }
    }
    for r in &b.roles {
        if let Err(e) = m.take_roles(r) {
            tracing::warn!(mesh = %org, error = %e, "ignoring a role list in the bundle that doesn't verify");
        }
    }
    m.controller = Some(ctl);
    if let Some(t) = &b.terms {
        if let Err(e) = crate::terms::take(&files.data_dir, &org, &m.root_public, &m.issuers, t) {
            tracing::warn!(mesh = %org, error = %format!("{e:#}"), "ignoring the organization's terms in the bundle: they don't verify");
        }
    }
    if let Some(n) = &b.fleet {
        let took = crate::terms::take_fleet(&files.data_dir, &org, &m.root_public, &m.issuers, n);
        if let Err(e) = took {
            tracing::warn!(mesh = %org, error = %format!("{e:#}"), "ignoring the organization's fleet notice in the bundle: it doesn't verify");
        }
    }
    for c in &b.catalogs {
        let took = crate::catalog::take(&files.data_dir, &org, &m.root_public, &m.issuers, c);
        if let Err(e) = took {
            tracing::warn!(mesh = %org, error = %format!("{e:#}"), "ignoring a library's catalog in the bundle: it doesn't verify");
        }
    }
    if let Some(r) = &b.required {
        let took = crate::required::take(&files.data_dir, &org, &m.root_public, &m.issuers, r);
        if let Err(e) = took {
            tracing::warn!(mesh = %org, error = %format!("{e:#}"), "ignoring the organization's required patterns in the bundle: they don't verify");
        }
    }
    if crate::terms::is_own(&cert.kind()) {
        if let Err(e) = crate::terms::accept_own(&files.data_dir, &org, &m.root_public) {
            tracing::warn!(mesh = %org, error = %e, "couldn't take the organization's terms");
        }
    }
    if as_primary {
        id.install_cert(cert)?;
        files.save_identity(&id)?;
        files.save_mesh(&m)?;
    } else {
        id.install_extra_cert(cert)?;
        files.save_identity(&id)?;
        files.save_extra_mesh(&m)?;
    }
    Ok(format!(
        "joined {} as '{}'{}",
        if b.org.name.is_empty() {
            &org
        } else {
            &b.org.name
        },
        id.node,
        if as_primary {
            ""
        } else {
            " (one more mesh membership, policy roles)"
        }
    ))
}

// ------------------------------------------------------------ renewal

fn retry_at() -> &'static std::sync::Mutex<std::collections::HashMap<String, u64>> {
    static R: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, u64>>> =
        std::sync::OnceLock::new();
    R.get_or_init(Default::default)
}

/// Whether a membership's certificate should be renewed now: every
/// `renew_every` seconds, and whenever it is half gone or expired.
pub fn renewal_due(ctl: &Controller, cert: Option<&NodeCert>, now: u64) -> bool {
    if ctl.stopped.is_some() {
        return false;
    }
    let Some(c) = cert else { return true };
    let expired = c.body().is_none_or(|b| now > b.not_after);
    expired || c.due(now) || now >= ctl.renewed_at.saturating_add(ctl.renew_every.max(60))
}

/// Renew every membership made with `aspen login` that is due. Called on
/// the daemon's certificate tick (15 s); costs nothing until one is due.
pub async fn renew_due(inner: &std::sync::Arc<crate::node::NodeInner>) {
    let Some(mesh) = inner.mesh() else { return };
    let Some(dir) = inner.data_dir.clone() else {
        return;
    };
    let now = crate::mesh::now_secs();
    let configs = mesh.configs();
    for cfg in configs {
        let Some(ctl) = cfg.controller.clone() else {
            continue;
        };
        let cert = mesh.cert_for(&cfg.mesh);
        // Accepting the terms is what a refused renewal waited for.
        let accepted = ctl.terms_refused.as_ref().is_some_and(|r| {
            crate::terms::state(&dir, &cfg.mesh, &cfg.root_public)
                .accepted
                .is_some_and(|k| k.at >= r.at)
        });
        // An update that ended may be what the organization waited for.
        let updated = ctl
            .behind_refused
            .as_ref()
            .is_some_and(|r| update_ended_at(inner) >= r.at as f64);
        if accepted || updated {
            let mut ctl = ctl.clone();
            ctl.terms_refused = None;
            ctl.behind_refused = None;
            keep_controller(&mesh, &dir, &cfg.mesh, ctl);
            retry_at().lock().unwrap().remove(&cfg.mesh);
        } else if !renewal_due(&ctl, cert.as_ref(), now) {
            continue;
        }
        if retry_at()
            .lock()
            .unwrap()
            .get(&cfg.mesh)
            .is_some_and(|t| now < *t)
        {
            continue;
        }
        let me = mesh.identity.join_request();
        let mesh2 = mesh.clone();
        let org = cfg.mesh.clone();
        let root = cfg.root_public.clone();
        let api = ctl.api.clone();
        let got = tokio::task::spawn_blocking(move || -> Result<(NodeCert, Bundle)> {
            let b = cert_renew(&api, &mesh2.identity, &org)?;
            let c = check_bundle(&me, &org, &root, &b)?;
            Ok((c, b))
        })
        .await
        .unwrap_or_else(|e| Err(anyhow!("renewal task failed: {e}")));
        let files = MeshFiles::new(&dir);
        match got {
            Ok((cert, b)) => {
                // Within half the period the controller answers with the
                // certificate this node holds. One that is due all the same
                // (a short one, or this clock is wrong) waits it out, and
                // isn't asked for on every tick.
                let floor = (b.renew_every / 2).clamp(30, 300);
                retry_at()
                    .lock()
                    .unwrap()
                    .insert(cfg.mesh.clone(), now + floor);
                let mut ctl = ctl.clone();
                ctl.renewed_at = now;
                ctl.renew_every = b.renew_every;
                ctl.needs_sign_in = None;
                ctl.terms_refused = None;
                ctl.behind_refused = None;
                match install(&files, cert.clone(), &b, ctl) {
                    Ok(_) => {
                        mesh.take_renewed(&cert, &files);
                        // The bundle may name a relay this node has no
                        // client on yet: start one now, not at the next
                        // restart.
                        crate::federation::ensure_dialers(inner.clone());
                        // The bundle's notice may revoke a linked peer, and
                        // its role lists may add or remove a project.
                        crate::federation::trust_sweep(inner);
                        let inner2 = inner.clone();
                        tokio::task::spawn_blocking(move || {
                            crate::holders::apply_removals(&inner2);
                            crate::boards::name_own_agents(&inner2, None)
                        });
                        let until = cert.body().map(|b| b.not_after).unwrap_or(0);
                        tracing::info!(mesh = %cfg.mesh, until, "renewed this node's certificate with the organization's controller");
                        let _ = inner.store.record_event(
                            crate::servicing::NODE_AGENT,
                            "cert_renewed",
                            json!({ "mesh": cfg.mesh, "until": until }),
                        );
                        crate::federation::broadcast_roster(inner);
                    }
                    Err(e) => {
                        tracing::warn!(mesh = %cfg.mesh, error = %e, "couldn't install the renewed certificate");
                        retry_at()
                            .lock()
                            .unwrap()
                            .insert(cfg.mesh.clone(), now + 600);
                    }
                }
            }
            Err(e) => {
                let r = refusal(&e);
                let code = r.map(|r| r.code.clone());
                let text = format!("{e:#}");
                tracing::warn!(mesh = %cfg.mesh, error = %text, "renewal with the organization's controller failed");
                if let Some(c) = code.as_deref().filter(|c| halts(c)) {
                    halt(inner, &cfg.mesh, c);
                    continue;
                }
                let wait = match code.as_deref() {
                    Some("needs_sign_in") => ctl.renew_every.max(60),
                    Some("terms" | "behind") => 3600,
                    _ => r.and_then(|r| r.retry_after).unwrap_or(600),
                };
                retry_at()
                    .lock()
                    .unwrap()
                    .insert(cfg.mesh.clone(), now.saturating_add(wait));
                if let Some(c) = code.as_deref().filter(|c| matches!(*c, "terms" | "behind")) {
                    let mut ctl = ctl.clone();
                    let refused = Some(Refused {
                        message: text.clone(),
                        at: now,
                    });
                    if c == "terms" {
                        ctl.terms_refused = refused;
                    } else {
                        ctl.behind_refused = refused;
                    }
                    keep_controller(&mesh, &dir, &cfg.mesh, ctl);
                    // The controller judges by the report, and its answer
                    // brings the terms or the notice this node may miss.
                    crate::fleet::report_soon(&cfg.mesh);
                    let _ = inner.store.record_event(
                        crate::servicing::NODE_AGENT,
                        "renewal_waits",
                        json!({ "mesh": cfg.mesh, "for": c, "message": text }),
                    );
                } else if code.as_deref() == Some("needs_sign_in") {
                    let mut ctl = ctl.clone();
                    ctl.needs_sign_in = Some(text.clone());
                    keep_controller(&mesh, &dir, &cfg.mesh, ctl);
                    let _ = inner.store.record_event(
                        crate::servicing::NODE_AGENT,
                        "needs_sign_in",
                        json!({ "mesh": cfg.mesh, "message": text }),
                    );
                }
            }
        }
    }
}

/// Whether a refusal (at renewal, or in a relay's `Rejected`) means this
/// machine is out of the organization until `aspen login` runs again.
pub fn halts(code: &str) -> bool {
    matches!(code, "removed" | "unknown_machine" | "person_inactive")
}

/// What the node tells its person when the organization says it is out.
pub fn halt_text(code: &str, node: &str, org: &str) -> String {
    match code {
        "removed" => format!("{node} was removed from {org}. To add it again, run aspen login."),
        "unknown_machine" => {
            format!("{org} has no record of {node}. To add it, run aspen login.")
        }
        _ => format!(
            "The person {node} belongs to can no longer use Aspen in {org}. To use {node} there again, ask an administrator of {org}, then run aspen login."
        ),
    }
}

/// Mark a membership made with `aspen login` as out of its organization:
/// renewal stops and the node stops dialing the organization's relays
/// until `aspen login` reloads the membership. Does nothing for a
/// membership with no controller, or one already stopped for this code.
pub fn halt(inner: &std::sync::Arc<crate::node::NodeInner>, org: &str, code: &str) {
    let Some(mesh) = inner.mesh() else { return };
    let Some(mut ctl) = mesh
        .configs()
        .into_iter()
        .find(|c| c.mesh == org)
        .and_then(|c| c.controller)
    else {
        return;
    };
    if ctl.stopped_code.as_deref() == Some(code) {
        return;
    }
    let name = if ctl.name.is_empty() {
        org.to_owned()
    } else {
        ctl.name.clone()
    };
    let text = halt_text(code, &mesh.identity.node, &name);
    ctl.stopped = Some(text.clone());
    ctl.stopped_code = Some(code.to_owned());
    ctl.needs_sign_in = None;
    ctl.terms_refused = None;
    ctl.behind_refused = None;
    retry_at().lock().unwrap().remove(org);
    if let Some(dir) = inner.data_dir.as_deref() {
        if let Err(e) = save_controller(&MeshFiles::new(dir), org, ctl.clone()) {
            tracing::warn!(error = %e, "couldn't record the controller's answer");
        }
    }
    mesh.set_controller(org, ctl);
    tracing::warn!(mesh = %org, code, "out of the organization: renewal and its relays stop until aspen login");
    let _ = inner.store.record_event(
        crate::servicing::NODE_AGENT,
        "renewal_stopped",
        json!({ "mesh": org, "code": code, "message": text }),
    );
}

/// Renew a membership at the next certificate tick (a relay said its
/// certificate doesn't stand now).
pub fn renew_soon(inner: &std::sync::Arc<crate::node::NodeInner>, org: &str) {
    let Some(mesh) = inner.mesh() else { return };
    let Some(mut ctl) = mesh
        .configs()
        .into_iter()
        .find(|c| c.mesh == org)
        .and_then(|c| c.controller)
    else {
        return;
    };
    retry_at().lock().unwrap().remove(org);
    ctl.renewed_at = 0;
    mesh.set_controller(org, ctl);
}

/// When the last update of Aspen or of a runtime ended here.
fn update_ended_at(inner: &crate::node::NodeInner) -> f64 {
    let last = inner.servicing.last_outcome.lock().unwrap();
    let aspen = last.as_ref().map(|o| o.finished_at);
    drop(last);
    crate::runtimes::mine(inner)
        .into_iter()
        .filter_map(|r| r.run?.finished_at)
        .chain(aspen)
        .fold(0.0, f64::max)
}

/// Change a membership's controller section, live and in its file.
fn keep_controller(
    mesh: &crate::federation::MeshState,
    dir: &std::path::Path,
    org: &str,
    ctl: Controller,
) {
    if let Err(e) = save_controller(&MeshFiles::new(dir), org, ctl.clone()) {
        tracing::warn!(error = %e, "couldn't record the controller's answer");
    }
    mesh.set_controller(org, ctl);
}

/// Write a membership's controller section back to its file.
fn save_controller(files: &MeshFiles, mesh: &str, ctl: Controller) -> Result<()> {
    let _one = crate::mesh::files_lock();
    if let Some(mut m) = files.load_mesh()?.filter(|m| m.mesh == mesh) {
        m.controller = Some(ctl);
        return files.save_mesh(&m);
    }
    let mut m = files
        .load_extra_meshes()?
        .into_iter()
        .find(|m| m.mesh == mesh)
        .ok_or_else(|| anyhow!("no membership in {mesh}"))?;
    m.controller = Some(ctl);
    files.save_extra_mesh(&m)
}

/// What the console and `aspen status` show for a membership's controller.
pub fn status_json(ctl: &Controller, cert: Option<&NodeCert>) -> Value {
    json!({
        "url": ctl.url,
        "name": ctl.name,
        "renew_every": ctl.renew_every,
        "renewed_at": ctl.renewed_at,
        "until": cert.and_then(|c| c.body()).map(|b| b.not_after),
        "needs_sign_in": ctl.needs_sign_in,
        "stopped": ctl.stopped,
        "stopped_code": ctl.stopped_code,
        "terms_refused": ctl.terms_refused.as_ref().map(|r| &r.message),
        "behind_refused": ctl.behind_refused.as_ref().map(|r| &r.message),
        "dev": ctl.dev,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use aspen_wire::identity::{Issuer, IssuerStatement, MeshRoot, NodeIdentity, Person};

    #[test]
    fn fingerprint_is_sixteen_bytes_in_groups_of_four() {
        let f = fingerprint(&[1u8; 32]);
        assert_eq!(f.len(), 39);
        assert_eq!(f.split('-').count(), 8);
        assert!(f.split('-').all(|g| g.len() == 4));
        assert_ne!(f, fingerprint(&[2u8; 32]));
    }

    fn refused(status: u16, code: &str, retry_after: Option<u64>) -> anyhow::Error {
        Refusal {
            status,
            code: code.into(),
            message: String::new(),
            retry_after,
        }
        .into()
    }

    /// A login that someone is about to approve goes on through a limit or
    /// a restart, and ends for a refusal that is about it.
    #[test]
    fn a_login_waits_through_what_passes() {
        assert_eq!(poll_again_in(&anyhow!("no network")), Some(0));
        assert_eq!(poll_again_in(&refused(429, "slow_down", Some(9))), Some(9));
        assert_eq!(poll_again_in(&refused(429, "slow_down", None)), Some(5));
        assert_eq!(poll_again_in(&refused(502, "refused", None)), Some(0));
        assert_eq!(poll_again_in(&refused(404, "unknown_code", None)), None);
        assert_eq!(
            poll_again_in(&refused(429, "too_many_waiting", Some(600))),
            None
        );
    }

    #[test]
    fn a_call_is_made_again_only_when_asked_to_slow_down() {
        let mut n = 0;
        let got = patiently(|| {
            n += 1;
            if n == 1 {
                return Err(refused(429, "slow_down", Some(1)));
            }
            Ok(n)
        });
        assert_eq!(got.unwrap(), 2);
        let mut n = 0;
        let got: Result<()> = patiently(|| {
            n += 1;
            Err(refused(429, "too_many_waiting", Some(1)))
        });
        assert!(got.is_err() && n == 1);
    }

    #[test]
    fn http_only_on_this_machine() {
        assert!(check_scheme("https://grove.example.com").is_ok());
        assert!(check_scheme("http://127.0.0.1:7900").is_ok());
        assert!(check_scheme("http://localhost:7900").is_ok());
        assert!(check_scheme("http://grove.example.com").is_err());
        assert!(check_scheme("ftp://127.0.0.1").is_err());
    }

    fn org_bundle(root: &MeshRoot, id: &NodeIdentity) -> Bundle {
        let key = NodeIdentity::create("issuer");
        let now = crate::mesh::now_secs();
        let st = IssuerStatement::ed25519(
            &key.ed_public,
            &["cert", "notice", "roles"],
            now - 60,
            now + 3600,
        )
        .unwrap();
        let signed = root.vouch(&st).unwrap();
        let iss = Issuer::new(&key.ed_secret, &st.id, &root.mesh, &root.root_public)
            .unwrap()
            .with_statement(signed.clone());
        let person = Person {
            id: "p1".into(),
            name: "Ana".into(),
        };
        let cert = iss
            .certify_v2(
                &id.join_request(),
                "node",
                Some(person),
                Some("p0"),
                7 * 86400,
            )
            .unwrap();
        Bundle {
            cert,
            issuers: vec![signed],
            org: BundleOrg {
                id: root.mesh.clone(),
                name: "Rig".into(),
                root_public: root.root_public.clone(),
            },
            relays: vec!["ws://127.0.0.1:7901/relay".into()],
            renew_every: 86400,
            revocations: Some(
                iss.sign_notice(&aspen_wire::identity::Notice {
                    mesh: root.mesh.clone(),
                    serial: 1,
                    revoked: vec!["some-other-serial".into()],
                    min_cert: 2,
                    issued_at: now,
                })
                .unwrap(),
            ),
            terms: None,
            fleet: None,
            catalogs: vec![],
            required: None,
            roles: vec![iss
                .sign_roles(&aspen_wire::identity::RoleList {
                    v: 1,
                    org: root.mesh.clone(),
                    project: "aa11bb22".into(),
                    serial: 1,
                    issued_at: now,
                    not_after: now + 7 * 86400,
                    roles: aspen_wire::identity::starting_roles(),
                    members: vec![aspen_wire::identity::RoleMember {
                        person: "p1".into(),
                        name: "Ana".into(),
                        role: "builder".into(),
                        via: None,
                    }],
                    service: vec![],
                    settings: Default::default(),
                })
                .unwrap()],
        }
    }

    #[test]
    fn a_bundle_is_checked_against_the_pinned_root() {
        let root = MeshRoot::create("rig");
        let id = NodeIdentity::create("n1");
        let b = org_bundle(&root, &id);
        assert!(check_bundle(&id.join_request(), "rig", &root.root_public, &b).is_ok());
        // Another root pinned at login.
        let other = MeshRoot::create("rig");
        assert!(check_bundle(&id.join_request(), "rig", &other.root_public, &b).is_err());
        // Another organization.
        assert!(check_bundle(&id.join_request(), "acme", &root.root_public, &b).is_err());
        // Another machine.
        let id2 = NodeIdentity::create("n1");
        assert!(check_bundle(&id2.join_request(), "rig", &root.root_public, &b).is_err());
    }

    #[test]
    fn install_joins_as_another_membership_with_the_roles_policy() {
        let dir = tempfile::tempdir().unwrap();
        let files = MeshFiles::new(dir.path());
        // A personal mesh first.
        let home = MeshRoot::create("home");
        let mut id = NodeIdentity::create("n1");
        id.install_cert(home.certify(&id.join_request()).unwrap())
            .unwrap();
        files.save_identity(&id).unwrap();
        files
            .save_mesh(&MeshConfig {
                mesh: "home".into(),
                root_public: home.root_public.clone(),
                peers: vec![],
                relay: None,
                relays: vec![],
                policy: None,
                tls_ca: None,
                revocations: None,
                directory: None,
                roles: Default::default(),
                issuers: Vec::new(),
                controller: None,
            })
            .unwrap();
        let org = MeshRoot::create("rig");
        let b = org_bundle(&org, &id);
        let cert = check_bundle(&id.join_request(), "rig", &org.root_public, &b).unwrap();
        let ctl = Controller {
            url: "http://127.0.0.1:7900".into(),
            api: "http://127.0.0.1:7900".into(),
            renew_every: 86400,
            ..Default::default()
        };
        install(&files, cert, &b, ctl).unwrap();
        // The personal mesh stays the primary.
        assert_eq!(files.load_mesh().unwrap().unwrap().mesh, "home");
        let extra = files.load_extra_meshes().unwrap();
        assert_eq!(extra.len(), 1);
        assert_eq!(extra[0].mesh, "rig");
        assert_eq!(extra[0].policy.as_deref(), Some("roles"));
        assert_eq!(extra[0].issuers.len(), 1);
        assert!(extra[0].controller.is_some());
        // The bundle's notice, signed by the issuer, is kept with the
        // membership; it doesn't revoke this node.
        assert_eq!(extra[0].notice().map(|n| n.serial), Some(1));
        // And its role lists, signed by the issuer too.
        assert_eq!(extra[0].role_list("aa11bb22").map(|r| r.serial), Some(1));
        assert!(extra[0].admits(&b.cert).is_ok());
        let id = files.load_identity().unwrap().unwrap();
        assert!(id.cert_for("rig").is_some());
        assert!(id.cert_for("home").is_some());
    }

    #[test]
    fn a_call_carries_its_fields_signed_and_as_before() {
        let id = NodeIdentity::create("n1");
        let api = "https://grove.example/api";
        let fields: serde_json::Map<_, _> = [
            ("busy".to_owned(), json!(true)),
            ("why".to_owned(), json!("turn")),
        ]
        .into_iter()
        .collect();
        let b = body(api, "/workspace/report", &id, "acme", fields).unwrap();
        // What a controller from before signed calls reads.
        assert_eq!((&b["busy"], &b["why"]), (&json!(true), &json!("turn")));
        let r: aspen_wire::identity::RenewRequest =
            serde_json::from_value(b["request"].clone()).unwrap();
        r.verify().unwrap();
        let s: Signed = serde_json::from_value(b["call"].clone()).unwrap();
        let c = aspen_wire::identity::Call::open(&s, api, "/workspace/report").unwrap();
        assert_eq!(c.fields, json!({ "busy": true, "why": "turn" }));
        assert_eq!(c.org, "acme");
    }

    #[test]
    fn renewal_is_due_on_schedule_half_life_or_expiry() {
        let ctl = Controller {
            renew_every: 86400,
            renewed_at: 1_000_000,
            ..Default::default()
        };
        assert!(renewal_due(&ctl, None, 1_000_001));
        let root = MeshRoot::create("rig");
        let id = NodeIdentity::create("n1");
        let b = org_bundle(&root, &id);
        let now = crate::mesh::now_secs();
        let fresh = Controller {
            renew_every: 86400,
            renewed_at: now,
            ..Default::default()
        };
        assert!(!renewal_due(&fresh, Some(&b.cert), now + 10));
        assert!(renewal_due(&fresh, Some(&b.cert), now + 86400));
        let stopped = Controller {
            stopped: Some("x".into()),
            ..fresh.clone()
        };
        assert!(!renewal_due(&stopped, Some(&b.cert), now + 86400 * 30));
    }

    #[test]
    fn out_of_the_organization_codes_halt_and_read_plainly() {
        assert!(halts("removed") && halts("unknown_machine") && halts("person_inactive"));
        assert!(!halts("needs_sign_in") && !halts("cert_expired") && !halts("busy"));
        assert_eq!(
            halt_text("removed", "g1", "Rig"),
            "g1 was removed from Rig. To add it again, run aspen login."
        );
        assert!(halt_text("unknown_machine", "g1", "Rig").starts_with("Rig has no record of g1."));
        assert!(halt_text("person_inactive", "g1", "Rig").contains("ask an administrator of Rig"));
    }
}
