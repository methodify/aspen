//! Where a node's backups go (docs/BACKUP.md): a folder, another machine of
//! the same person's, or cloud storage (S3 and Azure). Each has the same few
//! things to do with files in `packs` and `backups`, and everything in them
//! is sealed before it gets here.

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest as _, Sha256};

use crate::node::NodeInner;

/// How to reach cloud storage: the keys are the storage's own, and only
/// this node has them (`backup.json`, readable by its user alone).
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Cloud {
    /// An S3 service other than Amazon's, or a store with an address of its
    /// own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    /// S3's access key id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// S3's secret access key, or Azure's account key or SAS token.
    #[serde(default)]
    pub secret: String,
}

impl std::fmt::Debug for Cloud {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cloud")
            .field("endpoint", &self.endpoint)
            .field("region", &self.region)
            .finish_non_exhaustive()
    }
}

/// Whether an address is cloud storage's, or another machine's, not a
/// folder's.
pub fn is_far(dir: &Path) -> bool {
    dir.to_str().is_some_and(|d| {
        ["s3://", "azure://", "node:"]
            .iter()
            .any(|p| d.starts_with(p))
    })
}

#[derive(Clone)]
pub enum Place {
    Folder(PathBuf),
    Peer(Arc<Peer>),
    Cloud(Arc<Store>, String),
}

pub struct Peer {
    inner: Arc<NodeInner>,
    node: String,
    rt: tokio::runtime::Handle,
}

pub struct Store {
    azure: bool,
    /// The bucket, or the account and the container.
    name: String,
    /// Without a slash at its end; requests add `/<path>`.
    url: String,
    region: String,
    cloud: Cloud,
    http: ureq::Agent,
}

impl From<&Path> for Place {
    fn from(p: &Path) -> Self {
        Self::Folder(p.to_owned())
    }
}
impl From<&PathBuf> for Place {
    fn from(p: &PathBuf) -> Self {
        Self::Folder(p.clone())
    }
}
impl From<&Place> for Place {
    fn from(p: &Place) -> Self {
        p.clone()
    }
}

/// A name that's safe in a path and an address.
fn plain(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('.')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

/// Where a pack is written before it goes to its place.
pub fn scratch() -> Result<tempfile::NamedTempFile> {
    tempfile::NamedTempFile::with_prefix("aspen-pack-").context("making a temporary file")
}

const CHUNK: usize = 4 * 1024 * 1024;

impl Place {
    /// The place an address names. `node:<name>` needs the running node.
    pub fn at(dir: &Path, cloud: Option<&Cloud>, inner: Option<&Arc<NodeInner>>) -> Result<Self> {
        if !is_far(dir) {
            return Ok(Self::Folder(dir.to_owned()));
        }
        let text = dir.to_str().unwrap_or_default();
        if let Some(node) = text.strip_prefix("node:") {
            let inner = inner.with_context(|| {
                format!(
                    "these backups are on {node}. While Aspen runs, start one in Settings, \
                     Backup, or with `aspen backup --all`"
                )
            })?;
            return Ok(Self::Peer(Arc::new(Peer {
                inner: inner.clone(),
                node: node.to_owned(),
                rt: tokio::runtime::Handle::current(),
            })));
        }
        let (scheme, rest) = text.split_once("://").context("not an address")?;
        let azure = scheme == "azure";
        let mut parts: Vec<&str> = rest.split('/').filter(|p| !p.is_empty()).collect();
        if let Some(p) = parts.iter().find(|p| !plain(p)) {
            bail!("{p:?} can't be in the address: use letters, digits, and . _ -");
        }
        let n = if azure { 2 } else { 1 };
        if parts.len() < n {
            bail!("give it as s3://<bucket>/<folder> or azure://<account>/<container>/<folder>");
        }
        let prefix = parts.split_off(n).join("/");
        let cloud = cloud.cloned().unwrap_or_default();
        if cloud.secret.trim().is_empty() || (!azure && cloud.id.is_none()) {
            bail!("the storage's keys are missing");
        }
        let region = cloud.region.clone().unwrap_or_else(|| "us-east-1".into());
        let own = cloud
            .endpoint
            .as_deref()
            .map(|e| e.trim().trim_end_matches('/'))
            .filter(|e| !e.is_empty());
        if let Some(e) = own {
            let u = url::Url::parse(e).context("the storage's address isn't a URL")?;
            let near = matches!(u.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"));
            // A SAS token goes along with each request as it is.
            if u.scheme() != "https" && !(u.scheme() == "http" && (near || !azure)) {
                bail!("the storage's address must start with https://");
            }
        }
        let url = match (azure, own) {
            (true, Some(e)) => format!("{e}/{}", parts[1]),
            (true, None) => format!("https://{}.blob.core.windows.net/{}", parts[0], parts[1]),
            (false, Some(e)) => format!("{e}/{}", parts[0]),
            // A certificate doesn't cover a bucket with a dot in its name.
            (false, None) if parts[0].contains('.') => {
                format!("https://s3.{region}.amazonaws.com/{}", parts[0])
            }
            (false, None) => format!("https://{}.s3.{region}.amazonaws.com", parts[0]),
        };
        Ok(Self::Cloud(
            Arc::new(Store {
                azure,
                name: parts[0].to_owned(),
                url,
                region,
                cloud,
                http: http(None)?,
            }),
            prefix,
        ))
    }

    /// A node's own folder in it. A peer keeps one for each node itself.
    pub fn join(&self, part: &str) -> Self {
        match self {
            Self::Folder(d) => Self::Folder(d.join(part)),
            Self::Peer(p) => Self::Peer(p.clone()),
            Self::Cloud(s, prefix) if prefix.is_empty() => Self::Cloud(s.clone(), part.to_owned()),
            Self::Cloud(s, prefix) => Self::Cloud(s.clone(), format!("{prefix}/{part}")),
        }
    }

    /// As a person reads it.
    pub fn label(&self) -> String {
        match self {
            Self::Folder(d) => d.display().to_string(),
            Self::Peer(p) => format!("node:{}", p.node),
            Self::Cloud(s, prefix) if s.azure => {
                let c = s.url.rsplit('/').next().unwrap_or_default();
                format!("azure://{}/{c}/{prefix}", s.name)
            }
            Self::Cloud(s, prefix) => format!("s3://{}/{prefix}", s.name),
        }
    }

    /// The names and sizes of what's in `packs` or `backups`. A folder that
    /// isn't there has nothing in it.
    pub fn list(&self, sub: &str) -> Result<Vec<(String, u64)>> {
        match self {
            Self::Folder(d) => {
                let list = match std::fs::read_dir(d.join(sub)) {
                    Ok(l) => l,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
                    Err(e) => return Err(e).with_context(|| format!("reading {}", d.display())),
                };
                let mut out = Vec::new();
                for e in list {
                    let e = e?;
                    if let (Ok(name), Ok(m)) = (e.file_name().into_string(), e.metadata()) {
                        out.push((name, m.len()));
                    }
                }
                Ok(out)
            }
            Self::Peer(p) => Ok(serde_json::from_value(
                p.call(json!({ "do": "list", "sub": sub }))?["files"].clone(),
            )?),
            Self::Cloud(s, prefix) => Ok(s.list(&at(prefix, sub), false)?.0),
        }
    }

    /// The folders in it that have backups.
    pub fn parts(&self) -> Result<Vec<String>> {
        let all = match self {
            Self::Folder(d) => std::fs::read_dir(d)
                .with_context(|| format!("reading {}", d.display()))?
                .flatten()
                .filter(|e| e.path().join("backups").is_dir())
                .filter_map(|e| e.file_name().into_string().ok())
                .collect(),
            Self::Peer(_) => vec![],
            Self::Cloud(s, prefix) => s.list(prefix, true)?.1,
        };
        Ok(all.into_iter().filter(|p| plain(p)).collect())
    }

    pub fn get(&self, sub: &str, name: &str) -> Result<Vec<u8>> {
        match self {
            Self::Folder(d) => {
                let p = d.join(sub).join(name);
                std::fs::read(&p).with_context(|| format!("opening {}", p.display()))
            }
            Self::Cloud(s, prefix) => s.get(&at(prefix, &format!("{sub}/{name}")), None),
            Self::Peer(_) => {
                let mut out = Vec::new();
                loop {
                    let b = self.range(sub, name, out.len() as u64, CHUNK)?;
                    let last = b.len() < CHUNK;
                    out.extend(b);
                    if last {
                        return Ok(out);
                    }
                }
            }
        }
    }

    /// Up to `len` bytes from `from`: fewer at the file's end.
    pub fn range(&self, sub: &str, name: &str, from: u64, len: usize) -> Result<Vec<u8>> {
        match self {
            Self::Folder(d) => {
                let p = d.join(sub).join(name);
                let what = || format!("opening {}", p.display());
                let mut f = std::fs::File::open(&p).with_context(what)?;
                f.seek(SeekFrom::Start(from))?;
                let mut out = Vec::new();
                f.take(len as u64).read_to_end(&mut out)?;
                Ok(out)
            }
            Self::Peer(p) => {
                let mut out = Vec::new();
                while out.len() < len {
                    let want = CHUNK.min(len - out.len());
                    let v = p.call(json!({
                        "do": "get", "sub": sub, "name": name,
                        "at": from + out.len() as u64, "len": want,
                    }))?;
                    let b = B64.decode(v["data"].as_str().context("no data came")?)?;
                    let n = b.len();
                    out.extend(b);
                    if n < want {
                        break;
                    }
                }
                Ok(out)
            }
            Self::Cloud(s, prefix) => {
                s.get(&at(prefix, &format!("{sub}/{name}")), Some((from, len)))
            }
        }
    }

    /// Put a finished file in its place, whole or not at all. In a folder,
    /// `from` is beside it already.
    pub fn put(&self, sub: &str, name: &str, from: &Path) -> Result<()> {
        match self {
            Self::Folder(d) => Ok(std::fs::rename(from, d.join(sub).join(name))?),
            Self::Peer(p) => {
                let mut f = std::fs::File::open(from)?;
                let size = f.metadata()?.len();
                let (mut sent, mut buf) = (0u64, vec![0u8; CHUNK]);
                loop {
                    let n = CHUNK.min((size - sent) as usize);
                    f.read_exact(&mut buf[..n])?;
                    p.call(json!({
                        "do": "put", "sub": sub, "name": name, "at": sent,
                        "data": B64.encode(&buf[..n]), "end": sent + n as u64 == size,
                    }))?;
                    sent += n as u64;
                    if sent == size {
                        return Ok(());
                    }
                }
            }
            Self::Cloud(s, prefix) => s.put(&at(prefix, &format!("{sub}/{name}")), from),
        }
    }

    pub fn write(&self, sub: &str, name: &str, bytes: &[u8]) -> Result<()> {
        if let Self::Folder(d) = self {
            aspen_core::wholefile::write(&d.join(sub).join(name), bytes)?;
            return Ok(());
        }
        let mut t = scratch()?;
        t.write_all(bytes)?;
        t.flush()?;
        self.put(sub, name, t.path())
    }

    pub fn remove(&self, sub: &str, name: &str) -> Result<()> {
        match self {
            Self::Folder(d) => Ok(std::fs::remove_file(d.join(sub).join(name))?),
            Self::Peer(p) => p
                .call(json!({ "do": "remove", "sub": sub, "name": name }))
                .map(|_| ()),
            Self::Cloud(s, prefix) => s.remove(&at(prefix, &format!("{sub}/{name}"))),
        }
    }

    /// Whether a node may write, read, and delete here: tried for real, so
    /// a wrong key is said now and not at night.
    pub fn try_out(&self) -> Result<()> {
        let name = format!("try-{}", aspen_wire::identity::random_id());
        self.write("backups", &name, b"aspen")?;
        let got = self.get("backups", &name);
        self.remove("backups", &name)?;
        if got? != b"aspen" {
            bail!("the storage gave back something else than was written");
        }
        Ok(())
    }
}

fn at(prefix: &str, rest: &str) -> String {
    if prefix.is_empty() {
        rest.to_owned()
    } else {
        format!("{prefix}/{rest}")
    }
}

impl Peer {
    fn call(&self, body: Value) -> Result<Value> {
        let mesh = self.inner.mesh().context("this node isn't in a mesh")?;
        let ask = mesh.api_call(
            &self.node,
            "node_backup_keep",
            "",
            body,
            Duration::from_secs(120),
        );
        self.rt
            .block_on(ask)
            .with_context(|| format!("backups on {}", self.node))
    }
}

/// What another machine of the same person's asks of this one: keep its
/// files beside this node's own. The folder is named for the certificate it
/// linked with, so a machine reaches only its own.
pub fn keep_for(inner: &NodeInner, body: &Value) -> Result<Value> {
    let c = crate::caller::current().context("only another machine asks this")?;
    let cert = inner
        .mesh()
        .and_then(|m| m.peer_cert(&c.peer_name()))
        .filter(|_| c.console.is_none() && !c.local)
        .context("only another machine asks this")?;
    let data_dir = inner.data_dir.as_deref().context("node has no data dir")?;
    let dir = crate::backup::Config::load(data_dir)?
        .dir
        .filter(|d| !is_far(d))
        .with_context(|| {
            format!(
                "{} has no backup folder of its own. Pick one there first",
                inner.node_name()
            )
        })?;
    crate::backup::usable(data_dir, &dir)?;
    let mine = dir.join(crate::backup::part(&cert.node, &cert.ed_public));
    keep(&mine, body)
}

fn keep(mine: &Path, body: &Value) -> Result<Value> {
    let place = Place::from(mine);
    let sub = body["sub"].as_str().unwrap_or_default();
    if !["packs", "backups"].contains(&sub) {
        bail!("no such folder");
    }
    let name = body["name"].as_str().unwrap_or_default();
    let what = body["do"].as_str().unwrap_or_default();
    if what != "list" && !plain(name) {
        bail!("no such file");
    }
    let from = body["at"].as_u64().unwrap_or(0);
    match what {
        "list" => Ok(json!({ "files": place.list(sub)? })),
        "get" => {
            let len = (body["len"].as_u64().unwrap_or(0) as usize).min(CHUNK);
            Ok(json!({ "data": B64.encode(place.range(sub, name, from, len)?) }))
        }
        "remove" => {
            place.remove(sub, name)?;
            Ok(json!({ "ok": true }))
        }
        "put" => {
            let data = B64.decode(body["data"].as_str().context("no data came")?)?;
            std::fs::create_dir_all(mine.join(sub))?;
            let tmp = mine.join(sub).join(format!("{name}.part"));
            let mut f = std::fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .open(&tmp)?;
            // A call that's sent again writes the same bytes again.
            if f.metadata()?.len() < from {
                bail!("a piece of the file is missing");
            }
            f.set_len(from)?;
            f.seek(SeekFrom::Start(from))?;
            f.write_all(&data)?;
            if body["end"] == true {
                f.sync_all()?;
                drop(f);
                place.put(sub, name, &tmp)?;
            }
            Ok(json!({ "ok": true }))
        }
        _ => bail!("no such call"),
    }
}

/// Trust the certificates the program carries, and those in `SSL_CERT_FILE`:
/// a company's proxy may have its own. `limit` is for a whole request;
/// without one, a request goes on while data moves.
pub fn http(limit: Option<Duration>) -> Result<ureq::Agent> {
    use rustls::pki_types::pem::PemObject;
    let mut roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    if let Some(f) = std::env::var("SSL_CERT_FILE")
        .ok()
        .filter(|f| !f.is_empty())
    {
        for c in rustls::pki_types::CertificateDer::pem_file_iter(&f)
            .with_context(|| format!("reading {f}"))?
            .flatten()
        {
            let _ = roots.add(c);
        }
    }
    let tls = rustls::ClientConfig::builder_with_provider(crate::tls::provider())
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let b = ureq::AgentBuilder::new().tls_config(Arc::new(tls));
    Ok(match limit {
        Some(t) => b.timeout(t),
        None => b
            .timeout_connect(Duration::from_secs(15))
            .timeout_read(Duration::from_secs(60))
            .timeout_write(Duration::from_secs(60)),
    }
    .build())
}

/// What went wrong with a connection, without the address: it can hold a
/// SAS token.
pub fn why(e: &ureq::Transport) -> String {
    let mut s = e.kind().to_string();
    if let Some(m) = e.message() {
        s.push_str(&format!(": {m}"));
    }
    if let Some(c) = std::error::Error::source(e) {
        s.push_str(&format!(": {c}"));
    }
    s
}

/// The `Authorization` of a request to Azure, signed with the account's key.
/// `headers` are the `x-ms-` ones, sorted; `query` is sorted too.
#[allow(clippy::too_many_arguments)]
pub fn shared_key(
    key: &str,
    account: &str,
    verb: &str,
    path: &str,
    query: &[(&str, &str)],
    headers: &[(String, String)],
    if_none_match: &str,
    length: u64,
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
    let key = B64
        .decode(key.trim())
        .context("that isn't a storage account key")?;
    Ok(format!(
        "SharedKey {account}:{}",
        B64.encode(hmac(&key, s.as_bytes()))
    ))
}

fn hmac(key: &[u8], text: &[u8]) -> Vec<u8> {
    let mut m = Hmac::<Sha256>::new_from_slice(key).expect("any length works");
    m.update(text);
    m.finalize().into_bytes().to_vec()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// As both signatures want it: everything but letters, digits, and `-._~`.
fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// S3's signature, version 4. `headers` are sorted, in small letters, and
/// have `host`; `query` is encoded and sorted. `time` is `20130524T000000Z`.
#[allow(clippy::too_many_arguments)]
fn sign_v4(
    (id, secret): (&str, &str),
    region: &str,
    time: &str,
    verb: &str,
    path: &str,
    query: &str,
    headers: &[(String, String)],
    body_sha: &str,
) -> String {
    let names: Vec<&str> = headers.iter().map(|h| h.0.as_str()).collect();
    let names = names.join(";");
    let mut s = format!("{verb}\n{path}\n{query}\n");
    for (k, v) in headers {
        s.push_str(&format!("{k}:{v}\n"));
    }
    s.push_str(&format!("\n{names}\n{body_sha}"));
    let day = &time[..8];
    let scope = format!("{day}/{region}/s3/aws4_request");
    let text = format!(
        "AWS4-HMAC-SHA256\n{time}\n{scope}\n{}",
        hex(&Sha256::digest(s.as_bytes()))
    );
    let mut k = hmac(format!("AWS4{secret}").as_bytes(), day.as_bytes());
    for part in [region, "s3", "aws4_request"] {
        k = hmac(&k, part.as_bytes());
    }
    format!(
        "AWS4-HMAC-SHA256 Credential={id}/{scope},SignedHeaders={names},Signature={}",
        hex(&hmac(&k, text.as_bytes()))
    )
}

/// The text of each `<tag>` in an answer. The names in it are ours, so they
/// have nothing that XML would write in another way.
fn tags<'a>(xml: &'a str, tag: &str) -> Vec<&'a str> {
    let (open, close) = (format!("<{tag}>"), format!("</{tag}>"));
    xml.split(&open)
        .skip(1)
        .filter_map(|s| s.split(&close).next())
        .collect()
}

type Listed = (Vec<(String, u64)>, Vec<String>);

impl Store {
    /// One request, tried again when the storage is busy or the line breaks.
    fn call(
        &self,
        verb: &str,
        path: &str,
        query: &[(&str, &str)],
        range: Option<(u64, usize)>,
        file: Option<&Path>,
    ) -> Result<ureq::Response> {
        let mut tries = 0;
        loop {
            tries += 1;
            let wait = || std::thread::sleep(Duration::from_secs(tries * tries));
            match self.once(verb, path, query, range, file)? {
                Ok(r) => return Ok(r),
                Err(ureq::Error::Status(code, _)) if tries < 4 && (code >= 500 || code == 429) => {
                    wait()
                }
                Err(ureq::Error::Transport(_)) if tries < 4 => wait(),
                Err(ureq::Error::Transport(e)) => bail!("the storage didn't answer: {}", why(&e)),
                Err(ureq::Error::Status(code, r)) => {
                    let head = r.header("x-ms-error-code").map(str::to_owned);
                    let text = r.into_string().unwrap_or_default();
                    let said = head.or_else(|| tags(&text, "Code").first().map(|s| (*s).into()));
                    let said = said.unwrap_or_else(|| format!("status {code}"));
                    match said.as_str() {
                        "AccessDenied"
                        | "InvalidAccessKeyId"
                        | "SignatureDoesNotMatch"
                        | "AuthenticationFailed"
                        | "AuthorizationFailure"
                        | "AuthorizationPermissionMismatch" => {
                            bail!("the storage refused the keys ({said})")
                        }
                        "NoSuchBucket" | "ContainerNotFound" => {
                            bail!("the storage has no bucket or container with that name")
                        }
                        _ => bail!("the storage answered {said} ({code})"),
                    }
                }
            }
        }
    }

    #[allow(clippy::result_large_err)]
    fn once(
        &self,
        verb: &str,
        path: &str,
        query: &[(&str, &str)],
        range: Option<(u64, usize)>,
        file: Option<&Path>,
    ) -> Result<std::result::Result<ureq::Response, ureq::Error>> {
        let mut query = query.to_vec();
        query.sort();
        let asked: Vec<String> = query
            .iter()
            .map(|(k, v)| format!("{}={}", enc(k), enc(v)))
            .collect();
        let asked = asked.join("&");
        let mut url = self.url.clone();
        if !path.is_empty() {
            url.push_str(&format!("/{path}"));
        }
        let u = url::Url::parse(&url)?;
        let len = file.map(std::fs::metadata).transpose()?.map(|m| m.len());
        let mut headers: Vec<(String, String)> = Vec::new();
        let mut add = |k: &str, v: String| headers.push((k.to_owned(), v));
        if let Some((from, n)) = range {
            let v = format!("bytes={from}-{}", from + n as u64 - 1);
            add(if self.azure { "x-ms-range" } else { "range" }, v);
        }
        let mut auth = None;
        if self.azure {
            add("x-ms-date", crate::when::http_date());
            add("x-ms-version", "2021-12-02".into());
            if file.is_some() {
                add("x-ms-blob-type", "BlockBlob".into());
            }
            headers.sort();
            let secret = self.cloud.secret.trim();
            if secret.contains("sig=") {
                url.push_str(&format!("?{}", secret.trim_start_matches('?')));
                if !asked.is_empty() {
                    url.push_str(&format!("&{asked}"));
                }
            } else {
                auth = Some(shared_key(
                    secret,
                    &self.name,
                    verb,
                    u.path(),
                    &query,
                    &headers,
                    "",
                    len.unwrap_or(0),
                )?);
                if !asked.is_empty() {
                    url.push_str(&format!("?{asked}"));
                }
            }
        } else {
            let mut sum = Sha256::new();
            if let Some(f) = file {
                std::io::copy(&mut std::fs::File::open(f)?, &mut sum)?;
            }
            let sum = hex(&sum.finalize());
            let time = jiff::Timestamp::now()
                .strftime("%Y%m%dT%H%M%SZ")
                .to_string();
            let host = u.host_str().unwrap_or_default();
            add(
                "host",
                u.port().map_or(host.to_owned(), |p| format!("{host}:{p}")),
            );
            add("x-amz-content-sha256", sum.clone());
            add("x-amz-date", time.clone());
            headers.sort();
            auth = Some(sign_v4(
                (
                    self.cloud.id.as_deref().unwrap_or_default().trim(),
                    self.cloud.secret.trim(),
                ),
                &self.region,
                &time,
                verb,
                u.path(),
                &asked,
                &headers,
                &sum,
            ));
            if !asked.is_empty() {
                url.push_str(&format!("?{asked}"));
            }
        }
        let mut r = self.http.request(verb, &url);
        for (k, v) in headers.iter().filter(|h| h.0 != "host") {
            r = r.set(k, v);
        }
        if let Some(a) = &auth {
            r = r.set("Authorization", a);
        }
        Ok(match (file, len) {
            (Some(f), Some(n)) => r
                .set("Content-Length", &n.to_string())
                .send(std::fs::File::open(f)?),
            _ => r.call(),
        })
    }

    fn put(&self, path: &str, from: &Path) -> Result<()> {
        self.call("PUT", path, &[], None, Some(from)).map(|_| ())
    }

    fn get(&self, path: &str, range: Option<(u64, usize)>) -> Result<Vec<u8>> {
        // A line that breaks halfway through is tried again too.
        let mut tries = 0;
        loop {
            tries += 1;
            let r = self
                .call("GET", path, &[], range, None)
                .with_context(|| format!("reading {path}"))?;
            let want = r
                .header("Content-Length")
                .and_then(|n| n.parse::<usize>().ok());
            let mut out = Vec::new();
            let got = r.into_reader().read_to_end(&mut out);
            match got {
                Ok(_) if want.is_none_or(|n| n == out.len()) => return Ok(out),
                _ if tries < 4 => std::thread::sleep(Duration::from_secs(tries)),
                Err(e) => return Err(anyhow!(e).context(format!("reading {path}"))),
                Ok(_) => bail!("reading {path}: the storage stopped halfway"),
            }
        }
    }

    fn remove(&self, path: &str) -> Result<()> {
        self.call("DELETE", path, &[], None, None).map(|_| ())
    }

    /// The files directly under a folder, and with `dirs` its folders.
    fn list(&self, path: &str, dirs: bool) -> Result<Listed> {
        let prefix = if path.is_empty() {
            String::new()
        } else {
            format!("{path}/")
        };
        let (mut files, mut folders) = (Vec::new(), Vec::new());
        let mut next = String::new();
        loop {
            let mut q = vec![("delimiter", "/"), ("prefix", prefix.as_str())];
            if self.azure {
                q.extend([("comp", "list"), ("restype", "container")]);
                if !next.is_empty() {
                    q.push(("marker", &next));
                }
            } else {
                q.push(("list-type", "2"));
                if !next.is_empty() {
                    q.push(("continuation-token", &next));
                }
            }
            // The bucket itself: with a name in the host, its path is `/`.
            let xml = self.call("GET", "", &q, None, None)?;
            let mut text = String::new();
            xml.into_reader().read_to_string(&mut text)?;
            let (file, size, name, dir, more) = if self.azure {
                ("Blob", "Content-Length", "Name", "BlobPrefix", "NextMarker")
            } else {
                (
                    "Contents",
                    "Size",
                    "Key",
                    "CommonPrefixes",
                    "NextContinuationToken",
                )
            };
            let own = |s: &str| {
                s.strip_prefix(&prefix)
                    .map(|n| n.trim_end_matches('/').to_owned())
            };
            for b in tags(&text, file) {
                let key = tags(b, name).first().and_then(|k| own(k));
                let n = tags(b, size).first().and_then(|n| n.parse().ok());
                if let (Some(k), Some(n)) = (key, n) {
                    files.push((k, n));
                }
            }
            if dirs {
                let name = if self.azure { "Name" } else { "Prefix" };
                for d in tags(&text, dir) {
                    folders.extend(tags(d, name).first().and_then(|k| own(k)));
                }
            }
            match tags(&text, more).first() {
                Some(m) if !m.is_empty() => next = (*m).to_owned(),
                _ => return Ok((files, folders)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn s3s_own_example_of_a_signature() {
        // "GET Object" in Amazon's documentation of the signature.
        let empty = hex(&Sha256::digest(b""));
        let h: Vec<(String, String)> = [
            ("host", "examplebucket.s3.amazonaws.com"),
            ("range", "bytes=0-9"),
            ("x-amz-content-sha256", &empty),
            ("x-amz-date", "20130524T000000Z"),
        ]
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .to_vec();
        let s = sign_v4(
            (
                "AKIAIOSFODNN7EXAMPLE",
                "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
            ),
            "us-east-1",
            "20130524T000000Z",
            "GET",
            "/test.txt",
            "",
            &h,
            &empty,
        );
        assert!(
            s.ends_with("f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41"),
            "{s}"
        );
    }

    #[test]
    fn a_request_to_azure_has_the_accounts_name_and_changes_with_its_parts() {
        let key = B64.encode("secret");
        let h = [("x-ms-date".to_owned(), "d".to_owned())];
        let s = |verb: &str| shared_key(&key, "acct", verb, "/c/b", &[], &h, "", 0).unwrap();
        assert!(s("PUT").starts_with("SharedKey acct:"));
        assert_ne!(s("PUT"), s("GET"));
        assert!(shared_key("not base64!", "a", "GET", "/", &[], &h, "", 0).is_err());
    }

    #[test]
    fn an_address_is_checked() {
        let keys = Cloud {
            id: Some("i".into()),
            secret: "s".into(),
            ..Default::default()
        };
        let at = |d: &str, c: &Cloud| Place::at(Path::new(d), Some(c), None);
        assert_eq!(
            at("s3://b/x/y/", &keys).unwrap().join("p").label(),
            "s3://b/x/y/p"
        );
        assert_eq!(
            at("azure://a/c", &keys).unwrap().join("p").label(),
            "azure://a/c/p"
        );
        for bad in ["s3://", "azure://a", "s3://b/../c", "s3://b/a b", "node:x"] {
            assert!(at(bad, &keys).is_err(), "{bad}");
        }
        assert!(at("s3://b", &Cloud::default()).is_err());
        let plain_http = Cloud {
            endpoint: Some("http://example.com".into()),
            ..keys
        };
        assert!(at("azure://a/c", &plain_http).is_err());
        assert!(!is_far(Path::new("/mnt/s3")));
        assert!(!format!("{plain_http:?}").contains("\"s\""));
    }

    #[test]
    fn a_machine_keeps_anothers_files_in_pieces() {
        let t = tempfile::tempdir().unwrap();
        let put = |at: u64, data: &str, end: bool| {
            keep(
                t.path(),
                &json!({ "do": "put", "sub": "packs", "name": "a.pack", "at": at,
                         "data": B64.encode(data), "end": end }),
            )
        };
        put(0, "one ", false).unwrap();
        put(0, "one ", false).unwrap(); // again
        assert!(put(9, "x", false).is_err(), "a gap");
        put(4, "two", true).unwrap();
        let list = keep(t.path(), &json!({ "do": "list", "sub": "packs" })).unwrap();
        assert_eq!(list["files"], json!([["a.pack", 7]]));
        let ask = json!({ "do": "get", "sub": "packs", "name": "a.pack", "at": 4, "len": 50 });
        let got = keep(t.path(), &ask).unwrap();
        assert_eq!(got["data"], B64.encode("two"));
        for (sub, name) in [
            ("packs", "../x"),
            ("..", "a"),
            ("packs", ".hidden"),
            ("packs", ""),
        ] {
            assert!(keep(t.path(), &json!({ "do": "get", "sub": sub, "name": name })).is_err());
        }
        keep(
            t.path(),
            &json!({ "do": "remove", "sub": "packs", "name": "a.pack" }),
        )
        .unwrap();
        assert!(!t.path().join("packs/a.pack").exists());
    }
}
