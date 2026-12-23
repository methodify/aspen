//! `aspen login <url>`: join an organization through its controller
//! (proposals/2026-12-K-aspen-login-contract.md). A shell command, never an
//! API route: trust changes happen in a shell on the machine.

use anyhow::{anyhow, bail, Result};
use aspen_node::grove::{self, Controller, Poll};
use aspen_node::mesh::MeshFiles;
use aspen_node::terms;
use aspen_wire::fleet::{Accepted, Terms};
use aspen_wire::identity::NodeIdentity;

/// Open a page in this machine's browser, when it has one. Failure is fine:
/// the address is printed either way.
fn open_browser(url: &str) {
    let mut cmd = if cfg!(target_os = "windows") {
        let mut c = aspen_core::process::quiet_command("cmd"); // quiet: no window
        c.args(["/c", "start", "", url]);
        c
    } else if cfg!(target_os = "macos") {
        let mut c = aspen_core::process::quiet_command("open"); // quiet: no window
        c.arg(url);
        c
    } else {
        let mut c = aspen_core::process::quiet_command("xdg-open"); // quiet: no window
        c.arg(url);
        c
    };
    let _ = cmd
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

/// What a person reads for a refusal at login.
fn explain(e: anyhow::Error) -> anyhow::Error {
    let Some(r) = grove::refusal(&e) else {
        return e;
    };
    let hint = match r.code.as_str() {
        "stale" => " Check this machine's clock: it's more than 5 minutes from the controller's.",
        "name_taken" => " Another machine has this name. To use another, run aspen login with --node <name> (only before the machine joins its first mesh).",
        "busy" => " Too many machines are waiting for approval. Try again later.",
        "too_many_waiting" => " Approve the machines that wait, or run aspen login again in 10 minutes.",
        "unknown_code" => " Run aspen login again.",
        "no_issuer" => " The controller can't sign certificates right now. Try again later.",
        "terms" => " Run aspen login again to read them.",
        "bad_service" => " This controller doesn't take that kind of machine; it takes --service project-home.",
        _ => "",
    };
    anyhow!("{r}{hint}")
}

pub fn login(
    files: &MeshFiles,
    url: &str,
    node: Option<String>,
    default_node: impl Fn() -> String,
    browser: bool,
    service: Option<&str>,
    accept_terms: Option<u64>,
) -> Result<String> {
    let url = url.trim_end_matches('/');
    let wk = grove::patiently(|| grove::well_known(url))?;
    let org_name = if wk.name.is_empty() {
        wk.org.clone()
    } else {
        wk.name.clone()
    };
    println!("Organization: {org_name} ({})", wk.org);
    println!(
        "Its root key: {} (from {url}; pinned from now on)",
        grove::fingerprint(&wk.root.public)
    );
    if wk.dev {
        println!("This is a development controller: it signs certificates with a development key. Use it only for testing.");
    }

    // What the organization asks of this machine, before anything is sent.
    let root = &wk.root.public;
    match &wk.terms {
        Some(doc) => {
            let now = aspen_node::mesh::now_secs();
            let t = Terms::open(doc, &wk.org, root, &wk.issuers, now).map_err(|e| {
                anyhow!("{org_name}'s terms don't verify, so this machine can't join: {e:#}")
            })?;
            let held = terms::state(&files.data_dir, &wk.org, root).in_effect();
            crate::terms::at_login(
                &t,
                held.as_ref(),
                &org_name,
                service.is_some(),
                accept_terms,
            )?;
        }
        None if service.is_none() => {
            for w in Terms::default().words(&org_name) {
                println!("{w}");
            }
        }
        None => {}
    }
    let accepted = wk.terms.as_ref().and_then(Accepted::of);

    // This node's identity: the same keys and name in every mesh.
    let id = match files.load_identity()? {
        Some(id) => {
            if let Some(n) = node.as_deref().filter(|n| *n != id.node) {
                if id.cert.is_some() {
                    bail!(
                        "this node is already '{}' in mesh '{}', and a node has one name in every mesh; leave out --node {n}",
                        id.node,
                        id.cert.as_ref().map(|c| c.mesh.as_str()).unwrap_or("?")
                    );
                }
                let mut id = id;
                id.node = n.to_owned();
                files.save_identity(&id)?;
                id
            } else {
                id
            }
        }
        None => {
            let id = NodeIdentity::create(&node.unwrap_or_else(default_node));
            files.save_identity(&id)?;
            id
        }
    };

    let ds =
        grove::patiently(|| grove::device_start(&wk.api, &id, &wk.org, service, accepted.as_ref()))
            .map_err(explain)?;
    let page = ds
        .verification_uri_complete
        .clone()
        .unwrap_or_else(|| ds.verification_uri.clone());
    println!();
    println!(
        "To add '{}' to {org_name}, open {} and enter the code {}.",
        id.node, ds.verification_uri, ds.user_code
    );
    if let Some(s) = service {
        println!("It joins as the organization's {s}, with no person. Only an administrator of {org_name} can approve it.");
    }
    println!("This machine's key: {}", grove::fingerprint(&id.ed_public));
    println!("Approve only if the page shows the same key.");
    println!();
    if browser {
        open_browser(&page);
    }

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(ds.expires_in);
    let every = std::time::Duration::from_secs(ds.interval.clamp(1, 60));
    let bundle = loop {
        if std::time::Instant::now() >= deadline {
            bail!("the code expired before anyone approved it; run aspen login again");
        }
        std::thread::sleep(every);
        match grove::device_poll(&wk.api, &ds.device_code) {
            Ok(Poll::Pending) => continue,
            Ok(Poll::Denied) => bail!("the request was denied"),
            Ok(Poll::Expired) => bail!("the code expired; run aspen login again"),
            Ok(Poll::Approved(b)) => break *b,
            Err(e) => match grove::poll_again_in(&e) {
                // It passes: keep polling until the code expires.
                Some(wait) => {
                    eprintln!("{e:#}; still waiting");
                    std::thread::sleep(std::time::Duration::from_secs(wait));
                }
                None => return Err(explain(e)),
            },
        }
    };

    let cert = grove::check_bundle(&id.join_request(), &wk.org, &wk.root.public, &bundle)?;
    let kind = cert.kind();
    match (service, kind.as_str()) {
        (Some(_), "service") | (None, "node") => {}
        (Some(s), k) => bail!("the controller sent a {k} certificate, not a service one for {s}; nothing was installed"),
        (None, k) => bail!("the controller sent a {k} certificate, not a node's; nothing was installed"),
    }
    let ctl = Controller {
        url: url.to_owned(),
        api: wk.api.clone(),
        name: org_name,
        renew_every: bundle.renew_every,
        renewed_at: aspen_node::mesh::now_secs(),
        needs_sign_in: None,
        stopped: None,
        stopped_code: None,
        terms_refused: None,
        behind_refused: None,
        dev: wk.dev,
    };
    let summary = grove::install(files, cert, &bundle, ctl)?;
    // The bundle may bring newer terms than the ones the owner read: those
    // wait for them.
    if let Some(doc) = &wk.terms {
        terms::take(&files.data_dir, &wk.org, root, &wk.issuers, doc)?;
        terms::accept(&files.data_dir, &wk.org, root, doc)?;
    }
    Ok(summary)
}
