//! `aspen litestream -- <command…>`: run the node with its database
//! restored first and copied away by Litestream while it runs, as the only
//! writer of that copy (w-1663, w-451d; docs/SERVICING.md).
//!
//! Two Litestream processes that write to one copy can spoil it, and a
//! platform may start the new container before it stops the old one. So a
//! lease on a blob beside the copy comes first. While another container
//! holds it, this one waits; when this one loses it, it stops.
//!
//! The lease lives here and not in the node: it must be held before the
//! database is restored, and until Litestream has sent the last changes,
//! which is before the node starts and after it has ended.

use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{bail, Context, Result};
use base64::Engine;
use hmac::{Hmac, Mac};
use sha2::Sha256;
use tokio::process::{Child, Command};
use tokio::sync::watch;

/// How long a lease lasts without a renewal, and how often it is renewed.
const LEASE_SECS: u64 = 30;
const RENEW_SECS: u64 = 10;
/// Without a renewal for this long, stop before the lease can run out and
/// go to another container.
const UNSURE_SECS: u64 = 22;
/// How long to wait for another container's lease (`ASPEN_LITESTREAM_WAIT`).
const WAIT_SECS: u64 = 300;
/// How long the node gets to end on a stop, then Litestream.
const NODE_STOP_SECS: u64 = 20;
const COPY_STOP_SECS: u64 = 10;
/// Storage keys: Litestream's to use, kept out of the agents' environment.
const KEYS: [&str; 6] = [
    "LITESTREAM_AZURE_ACCOUNT_KEY",
    "LITESTREAM_AZURE_SAS_TOKEN",
    "LITESTREAM_ACCESS_KEY_ID",
    "LITESTREAM_SECRET_ACCESS_KEY",
    "AWS_ACCESS_KEY_ID",
    "AWS_SECRET_ACCESS_KEY",
];

macro_rules! say {
    ($($t:tt)*) => { eprintln!("aspen-litestream: {}", format!($($t)*)) };
}

fn var(k: &str) -> Option<String> {
    std::env::var(k).ok().filter(|v| !v.is_empty())
}

struct Setup {
    db: PathBuf,
    copy: String,
    /// The workspace has run before (its `mesh.json` is there).
    ran_before: bool,
    start_empty: bool,
    wait: Duration,
}

impl Setup {
    fn from_env(data_dir: &Path) -> Result<Self> {
        let need = |k: &str, why: &str| var(k).with_context(|| format!("set {k}: {why}"));
        let url = need("ASPEN_LITESTREAM_URL", "where the database is copied")?;
        let org = need("ASPEN_ORG", "it names this workspace's copy")?;
        let node = need("ASPEN_NODE", "it names this workspace's copy")?;
        let dir = need("ASPEN_DB_DIR", "the database's folder, on a local disk")?;
        Ok(Self {
            db: Path::new(&dir).join("bus.db"),
            copy: format!("{}/{org}/{node}", url.trim_end_matches('/')),
            ran_before: data_dir.join("mesh.json").exists(),
            start_empty: var("ASPEN_START_EMPTY").as_deref() == Some("1"),
            wait: Duration::from_secs(
                var("ASPEN_LITESTREAM_WAIT")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(WAIT_SECS),
            ),
        })
    }
}

// ------------------------------------------------------------------ lease

/// What a lease call came to, besides an error that is worth another try.
#[derive(Debug, PartialEq)]
enum Asked {
    Yes,
    /// Someone else holds it, or it is no longer ours.
    No,
}

/// A blob beside the copy, whose lease says who may write. Its text names
/// the disk that wrote last.
struct AzureLease {
    account: String,
    /// `/container/path/writer.lock`, percent-encoded.
    path: String,
    /// This process's lease.
    id: String,
    http: ureq::Agent,
    token: std::sync::Mutex<Option<(String, SystemTime)>>,
}

/// `abs://account@container/path` in parts. `None` for another scheme.
fn azure_parts(copy: &str) -> Result<Option<(String, String)>> {
    let Some(rest) = copy.strip_prefix("abs://") else {
        return Ok(None);
    };
    let (account, place) = rest
        .split_once('@')
        .filter(|(a, _)| !a.is_empty())
        .context("ASPEN_LITESTREAM_URL needs the storage account: abs://<account>@<container>")?;
    if account.contains(['/', ':', '?']) || place.contains(['?', '#']) {
        bail!("ASPEN_LITESTREAM_URL must look like abs://<account>@<container>/<folder>");
    }
    let path: Vec<_> = place
        .split('/')
        .filter(|p| !p.is_empty())
        .map(|p| urlencoding::encode(p).into_owned())
        .collect();
    Ok(Some((
        account.to_owned(),
        format!("/{}/writer.lock", path.join("/")),
    )))
}

/// Trust the certificates the program carries, and those in `SSL_CERT_FILE`,
/// as Litestream does: a company's proxy may have its own.
fn http() -> Result<ureq::Agent> {
    use rustls::pki_types::pem::PemObject;
    use tokio_rustls::rustls;
    let mut roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    if let Some(f) = var("SSL_CERT_FILE") {
        for c in rustls::pki_types::CertificateDer::pem_file_iter(&f)
            .with_context(|| format!("reading {f}"))?
            .flatten()
        {
            let _ = roots.add(c);
        }
    }
    let tls = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()?
    .with_root_certificates(roots)
    .with_no_client_auth();
    Ok(ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(8))
        .tls_config(Arc::new(tls))
        .build())
}

/// The `Authorization` of a request signed with the account's key. `headers`
/// are the `x-ms-` ones, sorted; `query` is sorted too.
#[allow(clippy::too_many_arguments)]
fn shared_key(
    key: &str,
    account: &str,
    verb: &str,
    path: &str,
    query: &[(&str, &str)],
    headers: &[(String, String)],
    if_none_match: &str,
    length: usize,
) -> Result<String> {
    let len = if length == 0 {
        String::new()
    } else {
        length.to_string()
    };
    let mut s = format!("{verb}\n\n\n{len}\n\n\n\n\n\n{if_none_match}\n\n\n");
    for (k, v) in headers {
        s.push_str(&format!("{k}:{v}\n"));
    }
    s.push_str(&format!("/{account}{path}"));
    for (k, v) in query {
        s.push_str(&format!("\n{k}:{v}"));
    }
    let b64 = base64::engine::general_purpose::STANDARD;
    let key = b64
        .decode(key.trim())
        .context("LITESTREAM_AZURE_ACCOUNT_KEY isn't a storage account key")?;
    let mut mac = Hmac::<Sha256>::new_from_slice(&key)?;
    mac.update(s.as_bytes());
    Ok(format!(
        "SharedKey {account}:{}",
        b64.encode(mac.finalize().into_bytes())
    ))
}

/// What went wrong with a connection, without the address: it can hold a
/// SAS token.
fn why(e: &ureq::Transport) -> String {
    let mut s = e.kind().to_string();
    if let Some(m) = e.message() {
        s.push_str(&format!(": {m}"));
    }
    if let Some(c) = std::error::Error::source(e) {
        s.push_str(&format!(": {c}"));
    }
    s
}

impl AzureLease {
    /// A token for the storage, by the ways a container signs in: a service
    /// principal, a workload identity, then the platform's managed identity.
    #[allow(clippy::result_large_err)]
    fn token(&self) -> Result<String> {
        if let Some((t, until)) = &*self.token.lock().unwrap() {
            if SystemTime::now() < *until {
                return Ok(t.clone());
            }
        }
        const STORAGE: &str = "https://storage.azure.com/";
        let client = var("AZURE_CLIENT_ID");
        let sign_in = |extra: &[(&str, &str)]| {
            let host = var("AZURE_AUTHORITY_HOST")
                .unwrap_or_else(|| "https://login.microsoftonline.com".into());
            let url = format!(
                "{}/{}/oauth2/v2.0/token",
                host.trim_end_matches('/'),
                var("AZURE_TENANT_ID").unwrap_or_default()
            );
            let scope = format!("{STORAGE}.default");
            let mut form = vec![
                ("grant_type", "client_credentials"),
                ("client_id", client.as_deref().unwrap_or_default()),
                ("scope", scope.as_str()),
            ];
            form.extend_from_slice(extra);
            self.http.post(&url).send_form(&form)
        };
        let known = var("AZURE_TENANT_ID").is_some() && client.is_some();
        let got = if let (true, Some(secret)) = (known, var("AZURE_CLIENT_SECRET")) {
            sign_in(&[("client_secret", &secret)])
        } else if let (true, Some(f)) = (known, var("AZURE_FEDERATED_TOKEN_FILE")) {
            let t = std::fs::read_to_string(&f).with_context(|| format!("reading {f}"))?;
            sign_in(&[
                (
                    "client_assertion_type",
                    "urn:ietf:params:oauth:client-assertion-type:jwt-bearer",
                ),
                ("client_assertion", t.trim()),
            ])
        } else {
            let mut r = match (var("IDENTITY_ENDPOINT"), var("IDENTITY_HEADER")) {
                (Some(at), Some(h)) => self
                    .http
                    .get(&at)
                    .query("api-version", "2019-08-01")
                    .set("X-IDENTITY-HEADER", &h),
                _ => self
                    .http
                    .get("http://169.254.169.254/metadata/identity/oauth2/token")
                    .query("api-version", "2018-02-01")
                    .set("Metadata", "true"),
            }
            .query("resource", STORAGE);
            if let Some(c) = &client {
                r = r.query("client_id", c);
            }
            r.call()
        };
        let v: serde_json::Value = match got {
            Ok(r) => r.into_json()?,
            Err(ureq::Error::Status(code, _)) => {
                bail!("the identity for the storage was refused (status {code})")
            }
            Err(ureq::Error::Transport(e)) => {
                bail!("no identity for the storage: {}", why(&e))
            }
        };
        let t = v["access_token"]
            .as_str()
            .context("the identity's answer has no token")?
            .to_owned();
        let secs = |k: &str| {
            v[k].as_u64()
                .or_else(|| v[k].as_str().and_then(|s| s.parse().ok()))
        };
        let now = SystemTime::now();
        let ends = match (secs("expires_in"), secs("expires_on")) {
            (Some(n), _) => now + Duration::from_secs(n),
            (_, Some(at)) => SystemTime::UNIX_EPOCH + Duration::from_secs(at),
            _ => now,
        };
        let until = ends - Duration::from_secs(300);
        *self.token.lock().unwrap() = Some((t.clone(), until));
        Ok(t)
    }

    /// One call to the lock blob: the status, and the answer's text.
    fn call(
        &self,
        verb: &str,
        lease_call: bool,
        extra: &[(&str, &str)],
        if_none_match: &str,
        body: &str,
    ) -> Result<(u16, String)> {
        let query: &[(&str, &str)] = if lease_call {
            &[("comp", "lease")]
        } else {
            &[]
        };
        let date = chrono::Utc::now()
            .format("%a, %d %b %Y %H:%M:%S GMT")
            .to_string();
        let mut headers: Vec<(String, String)> = extra
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        headers.push(("x-ms-date".into(), date));
        headers.push(("x-ms-version".into(), "2021-12-02".into()));
        let mut url = format!(
            "https://{}.blob.core.windows.net{}",
            self.account, self.path
        );
        if lease_call {
            url.push_str("?comp=lease");
        }
        let auth = if let Some(key) = var("LITESTREAM_AZURE_ACCOUNT_KEY") {
            headers.sort();
            Some(shared_key(
                &key,
                &self.account,
                verb,
                &self.path,
                query,
                &headers,
                if_none_match,
                body.len(),
            )?)
        } else if let Some(sas) = var("LITESTREAM_AZURE_SAS_TOKEN") {
            url.push(if lease_call { '&' } else { '?' });
            url.push_str(sas.trim_start_matches('?'));
            None
        } else {
            Some(format!("Bearer {}", self.token()?))
        };
        let mut r = self.http.request(verb, &url);
        for (k, v) in &headers {
            r = r.set(k, v);
        }
        if !if_none_match.is_empty() {
            r = r.set("If-None-Match", if_none_match);
        }
        if let Some(a) = &auth {
            r = r.set("Authorization", a);
        }
        let got = if verb == "GET" {
            r.call()
        } else {
            r.send_bytes(body.as_bytes())
        };
        match got {
            Ok(r) => Ok((r.status(), r.into_string().unwrap_or_default())),
            Err(ureq::Error::Status(code, r)) => {
                let why = r.header("x-ms-error-code").unwrap_or("").to_owned();
                Ok((code, why))
            }
            Err(ureq::Error::Transport(e)) => {
                bail!("the storage didn't answer: {}", why(&e))
            }
        }
    }

    fn act(&self, action: &str, extra: &[(&str, &str)]) -> Result<(u16, String)> {
        let mut h = vec![("x-ms-lease-action", action)];
        h.extend_from_slice(extra);
        self.call("PUT", true, &h, "", "")
    }

    /// Take the lease. Asking again with the same id is fine: an answer
    /// that got lost doesn't lock this process out.
    fn acquire(&self) -> Result<Asked> {
        let secs = LEASE_SECS.to_string();
        let ask = || {
            self.act(
                "acquire",
                &[
                    ("x-ms-lease-duration", secs.as_str()),
                    ("x-ms-proposed-lease-id", self.id.as_str()),
                ],
            )
        };
        let mut got = ask()?;
        if got.0 == 404 && got.1 == "BlobNotFound" {
            // Two may make it at once: one of them is refused, and both
            // then ask for the lease.
            let made = self.call("PUT", false, &[("x-ms-blob-type", "BlockBlob")], "*", "")?;
            if !matches!(made.0, 201 | 409 | 412) {
                return refused("make the lock", made);
            }
            got = ask()?;
        }
        match got {
            (200 | 201, _) => Ok(Asked::Yes),
            (409, why) if why == "LeaseAlreadyPresent" => Ok(Asked::No),
            other => refused("take the lease", other),
        }
    }

    fn renew(&self) -> Result<Asked> {
        match self.act("renew", &[("x-ms-lease-id", &self.id)])? {
            (200, _) => Ok(Asked::Yes),
            (404 | 409 | 412, _) => Ok(Asked::No),
            other => refused("renew the lease", other),
        }
    }

    fn release(&self) -> Result<()> {
        match self.act("release", &[("x-ms-lease-id", &self.id)])? {
            (200, _) => Ok(()),
            other => refused("release the lease", other),
        }
    }

    /// The disk that wrote to the copy last.
    fn writer(&self) -> Result<Option<String>> {
        match self.call("GET", false, &[], "", "")? {
            (200, text) => Ok(Some(text.trim().to_owned()).filter(|t| !t.is_empty())),
            other => refused("read the lock", other),
        }
    }

    fn set_writer(&self, disk: &str) -> Result<()> {
        let h = [
            ("x-ms-blob-type", "BlockBlob"),
            ("x-ms-lease-id", self.id.as_str()),
        ];
        match self.call("PUT", false, &h, "", disk)? {
            (201, _) => Ok(()),
            other => refused("write the lock", other),
        }
    }
}

fn refused<T>(what: &str, (code, why): (u16, String)) -> Result<T> {
    bail!("the storage refused to {what} (status {code} {why})")
}

/// A lease call off the runtime's workers.
async fn on_lease<T: Send + 'static>(
    l: &Arc<AzureLease>,
    f: impl FnOnce(&AzureLease) -> Result<T> + Send + 'static,
) -> Result<T> {
    let l = l.clone();
    tokio::task::spawn_blocking(move || f(&l)).await?
}

/// Time since a moment, also over a pause of the whole machine, which the
/// steady clock can leave out.
#[derive(Clone, Copy)]
struct Since(Instant, SystemTime);

impl Since {
    fn now() -> Self {
        Self(Instant::now(), SystemTime::now())
    }
    fn elapsed(&self) -> Duration {
        self.0.elapsed().max(self.1.elapsed().unwrap_or_default())
    }
}

/// Renew until the lease is lost; say so on `lost`.
async fn keep(l: Arc<AzureLease>, mut held: Since, lost: watch::Sender<bool>) {
    let mut pause = RENEW_SECS;
    loop {
        tokio::time::sleep(Duration::from_secs(pause)).await;
        let asked = Since::now();
        let left = Duration::from_secs(UNSURE_SECS).saturating_sub(held.elapsed());
        let got = tokio::time::timeout(left, on_lease(&l, |l| l.renew())).await;
        match got {
            Ok(Ok(Asked::Yes)) => {
                held = asked;
                pause = RENEW_SECS;
                continue;
            }
            Ok(Ok(Asked::No)) => say!("the lease on the copy was lost"),
            Ok(Err(e)) if held.elapsed() < Duration::from_secs(UNSURE_SECS - 2) => {
                say!("couldn't renew the lease, trying again: {e:#}");
                pause = 2;
                continue;
            }
            _ => say!("the lease on the copy couldn't be renewed in time"),
        }
        let _ = lost.send(true);
        return;
    }
}

// --------------------------------------------------------------- the disk

/// This disk's name, made once and kept beside the database.
fn disk_id(dir: &Path) -> Result<String> {
    let f = dir.join("copy-writer");
    if let Ok(s) = std::fs::read_to_string(&f) {
        if !s.trim().is_empty() {
            return Ok(s.trim().to_owned());
        }
    }
    let id = uuid::Uuid::new_v4().to_string();
    aspen_core::wholefile::write(&f, id.as_bytes())
        .with_context(|| format!("writing {}", f.display()))?;
    Ok(id)
}

/// The database and what SQLite and Litestream keep beside it.
fn db_files(db: &Path) -> Vec<PathBuf> {
    ["bus.db", "bus.db-wal", "bus.db-shm", ".bus.db-litestream"]
        .iter()
        .map(|n| db.with_file_name(n))
        .filter(|p| p.exists())
        .collect()
}

/// Move the database's files from one folder to another.
fn move_db(db: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    for f in db_files(db) {
        std::fs::rename(&f, to.join(f.file_name().unwrap_or_default()))
            .with_context(|| format!("moving {} to {}", f.display(), to.display()))?;
    }
    Ok(())
}

/// Whether this disk's database is older than the copy: another disk has
/// written there since.
fn stale(writer: Option<&str>, disk: &str) -> bool {
    writer.is_some_and(|w| w != disk)
}

// ------------------------------------------------------------ the children

fn litestream(args: &[&str]) -> Command {
    let mut c = Command::new("litestream"); // quiet: never on Windows
    c.args(args)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    // A signal to this program's whole group doesn't reach it: a second one
    // makes it leave without its last copy.
    #[cfg(unix)]
    c.process_group(0);
    c
}

#[cfg(unix)]
fn signal(child: &Child, sig: i32) {
    if let Some(pid) = child.id() {
        unsafe {
            libc::kill(pid as i32, sig);
        }
    }
}

/// Ask a child to end, and end it when it doesn't in time.
#[cfg(unix)]
async fn end(child: &mut Child, name: &str, secs: u64) -> Option<ExitStatus> {
    signal(child, libc::SIGTERM);
    match tokio::time::timeout(Duration::from_secs(secs), child.wait()).await {
        Ok(s) => s.ok(),
        Err(_) => {
            say!("{name} didn't end in {secs} seconds; stopping it now");
            let _ = child.kill().await;
            None
        }
    }
}

/// True once, when the flag is up.
async fn up(flag: &mut watch::Receiver<bool>) {
    if flag.wait_for(|v| *v).await.is_err() {
        std::future::pending::<()>().await;
    }
}

// ---------------------------------------------------------------- the run

#[cfg(not(unix))]
pub async fn run(_data_dir: &Path, _command: Vec<String>) -> Result<i32> {
    bail!("aspen litestream runs on Linux and macOS")
}

#[cfg(unix)]
pub async fn run(data_dir: &Path, command: Vec<String>) -> Result<i32> {
    use tokio::signal::unix::{signal, SignalKind};
    let set = Setup::from_env(data_dir)?;
    let (stop_tx, mut stop) = watch::channel(false);
    let (mut term, mut int) = (
        signal(SignalKind::terminate())?,
        signal(SignalKind::interrupt())?,
    );
    // Every signal is taken here; only the first one counts.
    tokio::spawn(async move {
        loop {
            tokio::select! { _ = term.recv() => {}, _ = int.recv() => {} }
            let _ = stop_tx.send(true);
        }
    });

    let lease = match azure_parts(&set.copy)? {
        Some((account, path)) => Some(Arc::new(AzureLease {
            account,
            path,
            id: uuid::Uuid::new_v4().to_string(),
            http: http()?,
            token: Default::default(),
        })),
        None => {
            say!("no lease for this kind of storage. Never run two containers for one workspace at once: both would write to the same copy, and it might not restore");
            None
        }
    };
    let (lost_tx, mut lost) = watch::channel(false);
    let mut lost_tx = Some(lost_tx);
    if let Some(l) = &lease {
        let Some(held) = take(l, set.wait, &mut stop).await? else {
            say!("stopped while waiting for the lease");
            return Ok(0);
        };
        tokio::spawn(keep(l.clone(), held, lost_tx.take().unwrap()));
    }
    let out = with_lease(&set, &command, lease.as_ref(), &mut stop, &mut lost).await;
    if let Some(l) = lease.as_ref().filter(|_| !*lost.borrow()) {
        // The next container needn't wait for the lease to run out.
        match on_lease(l, |l| l.release()).await {
            Ok(()) => say!("released the lease"),
            Err(e) => {
                say!("couldn't release the lease; it runs out in {LEASE_SECS} seconds: {e:#}")
            }
        }
    }
    out
}

/// Take the lease, waiting for another container to give it up. `None` when
/// asked to stop meanwhile.
async fn take(
    l: &Arc<AzureLease>,
    wait: Duration,
    stop: &mut watch::Receiver<bool>,
) -> Result<Option<Since>> {
    let began = Since::now();
    let mut told = false;
    loop {
        let asked = Since::now();
        let problem = match on_lease(l, |l| l.acquire()).await {
            Ok(Asked::Yes) => {
                say!("took the lease on the copy");
                return Ok(Some(asked));
            }
            Ok(Asked::No) => {
                if !told {
                    say!("another container holds the lease on this workspace's copy; waiting for it to stop");
                    told = true;
                }
                "another container still holds the lease on this workspace's copy".to_owned()
            }
            Err(e) => {
                say!("couldn't take the lease, trying again: {e:#}");
                format!("{e:#}")
            }
        };
        if began.elapsed() >= wait {
            bail!(
                "gave up after {} seconds, so the node was not started: {problem}",
                wait.as_secs()
            );
        }
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(3)) => {}
            _ = up(stop) => return Ok(None),
        }
    }
}

/// Everything done while the lease is held: restore, run, send the rest.
#[cfg(unix)]
async fn with_lease(
    set: &Setup,
    command: &[String],
    lease: Option<&Arc<AzureLease>>,
    stop: &mut watch::Receiver<bool>,
    lost: &mut watch::Receiver<bool>,
) -> Result<i32> {
    let (db, copy) = (set.db.to_string_lossy().into_owned(), set.copy.as_str());
    let dir = set.db.parent().unwrap_or(Path::new("."));
    let disk = disk_id(dir)?;

    // A container started again on its own disk still has the database, and
    // it is newer than the copy, unless another disk has written since.
    let mut aside = None;
    if let Some(l) = lease {
        let writer = on_lease(l, |l| l.writer()).await?;
        if set.db.exists() && stale(writer.as_deref(), &disk) {
            let to = dir.join(format!("set-aside-{}", chrono::Utc::now().timestamp()));
            move_db(&set.db, &to)?;
            say!("another container has written to the copy since this disk's database was used; moved it to {} to restore the copy", to.display());
            aside = Some(to);
        }
    }

    // A restore that fails ends the start here. The node must not come up
    // empty and have that copied over the good copy.
    let mut restore = litestream(&[
        "restore",
        "-if-db-not-exists",
        "-if-replica-exists",
        "-o",
        &db,
        copy,
    ])
    .spawn()
    .context("starting litestream")?;
    let done = tokio::select! {
        s = restore.wait() => s?,
        _ = up(stop) => { let _ = restore.kill().await; return Ok(0); }
        _ = up(lost) => { let _ = restore.kill().await; return Ok(1); }
    };
    if !done.success() {
        bail!("the database wasn't restored, so the node was not started");
    }
    if let (false, Some(from)) = (set.db.exists(), &aside) {
        say!("there is no copy yet; using this disk's database after all");
        move_db(&from.join("bus.db"), dir)?;
    }
    // No copy is right on a first start only. A workspace that has joined
    // its organization had a database, so its copy is missing or the address
    // is wrong.
    if !set.db.exists() && set.ran_before && !set.start_empty {
        bail!("this workspace has run before, but no copy of its database was found, so the node was not started. Check ASPEN_LITESTREAM_URL. To start with an empty database, set ASPEN_START_EMPTY=1 for one start");
    }
    if let Some(l) = lease {
        on_lease(l, move |l| l.set_writer(&disk)).await?;
    }
    if *lost.borrow() {
        return Ok(1);
    }

    let mut copying = litestream(&["replicate", &db, copy])
        .spawn()
        .context("starting litestream")?;
    let (program, args) = command.split_first().context("no command to run")?;
    let mut node = Command::new(program); // quiet: never on Windows
    node.args(args);
    for k in KEYS {
        node.env_remove(k);
    }
    let mut node = match node.spawn() {
        Ok(n) => n,
        Err(e) => {
            end(&mut copying, "Litestream", COPY_STOP_SECS).await;
            return Err(e).with_context(|| format!("starting {program}"));
        }
    };

    // On a stop, the node ends first. Then Litestream sends the last changes.
    let steps = async {
        let (mut failed, mut left) = (false, None);
        let status = tokio::select! {
            s = node.wait() => s.ok(),
            _ = up(stop) => end(&mut node, "the node", NODE_STOP_SECS).await,
            s = copying.wait() => {
                left = Some(());
                if !*stop.borrow() {
                    failed = true;
                    say!("Litestream ended while the node ran ({}); stopping the node", s.map(|s| s.to_string()).unwrap_or_default());
                }
                end(&mut node, "the node", NODE_STOP_SECS).await
            }
        };
        if left.is_none() {
            end(&mut copying, "Litestream", COPY_STOP_SECS).await;
        }
        // Once more, with nothing writing: a Litestream that got a second
        // signal, or ended early, left changes behind.
        if set.db.exists() {
            let last = litestream(&["replicate", "-once", &db, copy])
                .status()
                .await;
            if last.as_ref().is_ok_and(|s| s.success()) {
                say!("sent the last changes");
            } else {
                failed = true;
                say!("the last changes may not be in the copy");
            }
        }
        let code = status.and_then(|s| s.code()).unwrap_or(1);
        if code == 0 && failed {
            1
        } else {
            code
        }
    };
    let code = tokio::select! {
        c = steps => Some(c),
        _ = up(lost) => None,
    };
    if let Some(c) = code {
        return Ok(c);
    }
    // Another container may be writing: Litestream sends nothing more.
    say!("stopping, because another container may write to the copy now");
    let _ = copying.kill().await;
    end(&mut node, "the node", NODE_STOP_SECS).await;
    Ok(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lock_is_beside_the_copy() {
        let p = |s: &str| azure_parts(s).unwrap();
        assert_eq!(
            p("abs://acct@copies/homes/acme/home one"),
            Some((
                "acct".into(),
                "/copies/homes/acme/home%20one/writer.lock".into()
            ))
        );
        assert_eq!(p("s3://bucket/acme/home"), None);
        assert_eq!(p("file:///copies/acme/home"), None);
        assert!(azure_parts("abs://copies/acme/home").is_err());
        assert!(azure_parts("abs://a@copies?x=1/acme/home").is_err());
    }

    #[test]
    fn only_another_disks_write_makes_a_database_old() {
        assert!(!stale(None, "a"));
        assert!(!stale(Some("a"), "a"));
        assert!(stale(Some("b"), "a"));
    }

    #[test]
    fn a_disk_keeps_its_name() {
        let t = tempfile::tempdir().unwrap();
        let a = disk_id(t.path()).unwrap();
        assert_eq!(disk_id(t.path()).unwrap(), a);
        let u = tempfile::tempdir().unwrap();
        assert_ne!(disk_id(u.path()).unwrap(), a);
    }

    #[test]
    fn a_database_moves_with_what_is_beside_it_and_back() {
        let t = tempfile::tempdir().unwrap();
        let db = t.path().join("bus.db");
        std::fs::write(&db, "x").unwrap();
        std::fs::write(t.path().join("bus.db-wal"), "y").unwrap();
        std::fs::create_dir(t.path().join(".bus.db-litestream")).unwrap();
        std::fs::write(t.path().join("index.db"), "z").unwrap();
        let to = t.path().join("aside");
        move_db(&db, &to).unwrap();
        assert!(db_files(&db).is_empty());
        assert!(t.path().join("index.db").exists());
        move_db(&to.join("bus.db"), t.path()).unwrap();
        assert_eq!(db_files(&db).len(), 3);
    }

    #[test]
    fn a_signed_request_has_the_accounts_name_and_changes_with_its_parts() {
        let key = base64::engine::general_purpose::STANDARD.encode("secret");
        let h = [("x-ms-date".to_owned(), "d".to_owned())];
        let s = |verb: &str| shared_key(&key, "acct", verb, "/c/b", &[], &h, "", 0).unwrap();
        assert!(s("PUT").starts_with("SharedKey acct:"));
        assert_ne!(s("PUT"), s("GET"));
        assert!(shared_key("not base64!", "a", "GET", "/", &[], &h, "", 0).is_err());
    }
}
