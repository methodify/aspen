//! Rig helper for issuer keys (2026-12-I formats, "The chain"). An
//! organization's controller signs with an issuer key; this stands in for
//! it on a test mesh. Not part of any product surface.
//!
//! ```text
//! issuer_rig vouch <root.key> <issuer.json> [uses] [seconds]
//!     Make an issuer key, have the root vouch for it (uses default
//!     cert,roles,notice; lifetime default 86400), and keep both in
//!     issuer.json. Prints the signed statement as JSON.
//! issuer_rig certify <issuer.json> <enroll blob> <kind> <person id|-> [bare|org|admin|short]
//!     Certify the enrolling node. Prints an `aspen:cert:` blob that
//!     `aspen mesh join` takes. `bare` leaves the statement out of the
//!     certificate, so only a node that keeps the statement accepts it.
//!     The person is also named as the mesh's owner; with `org` nobody is,
//!     as an organization's controller does it. `admin` is `org` with the
//!     mark of an administrator's console (w-19a1). `short` lasts 5 seconds.
//! issuer_rig notice <issuer.json> <serial> <certificate serial or key fingerprint,...>
//!     Sign a revocation notice. Prints the signed document as JSON.
//! issuer_rig terms <issuer.json> <serial> <name=value,...> [accept by|-] [required] [note]
//!     Sign the organization's terms with a key that has the use `fleet`.
//!     Prints the signed document as JSON.
//! issuer_rig fleet <issuer.json> <serial> <aspen|claude|codex|agy=version,...> [by|-] [urgent,required] [note]
//!     Sign a fleet notice, the same way.
//! ```

use anyhow::{anyhow, bail, Context, Result};
use aspen_wire::b64;
use aspen_wire::identity::{
    from_blob, to_blob, Issuer, IssuerStatement, JoinRequest, MeshRoot, Notice, Person, Signed,
};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
struct IssuerFile {
    #[serde(with = "b64")]
    secret: Vec<u8>,
    id: String,
    org: String,
    #[serde(with = "b64")]
    root_public: Vec<u8>,
    statement: Signed,
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("vouch") => {
            let root: MeshRoot = serde_json::from_slice(
                &std::fs::read(args.get(1).ok_or_else(|| anyhow!("root.key path"))?)
                    .context("reading root.key")?,
            )?;
            let out = args.get(2).ok_or_else(|| anyhow!("issuer.json path"))?;
            let uses: Vec<&str> = args
                .get(3)
                .map(|u| u.split(',').collect())
                .unwrap_or_else(|| vec!["cert", "roles", "notice"]);
            let life: u64 = args.get(4).map(|s| s.parse()).transpose()?.unwrap_or(86400);
            let key = ed25519_dalek::SigningKey::from_bytes(&aspen_wire::random());
            let n = now();
            let st = IssuerStatement::ed25519(&key.verifying_key().to_bytes(), &uses, n - 60, n + life)?;
            let signed = root.vouch(&st)?;
            let f = IssuerFile {
                secret: key.to_bytes().to_vec(),
                id: st.id.clone(),
                org: root.mesh.clone(),
                root_public: root.root_public.clone(),
                statement: signed.clone(),
            };
            std::fs::write(out, serde_json::to_vec_pretty(&f)?)?;
            println!("{}", serde_json::to_string(&signed)?);
            eprintln!("issuer {} for mesh {} ({}), until {}", st.id, root.mesh, uses.join(","), st.not_after);
        }
        Some("certify") => {
            let f: IssuerFile = serde_json::from_slice(&std::fs::read(
                args.get(1).ok_or_else(|| anyhow!("issuer.json path"))?,
            )?)?;
            let req: JoinRequest =
                from_blob("enroll", args.get(2).ok_or_else(|| anyhow!("enroll blob"))?)?;
            let kind = args.get(3).ok_or_else(|| anyhow!("kind"))?;
            let person = match args.get(4).map(String::as_str) {
                None => bail!("person id, or - for none"),
                Some("-") => None,
                Some(id) => Some(Person {
                    id: id.to_owned(),
                    name: id.to_owned(),
                }),
            };
            let bare = args.get(5).is_some_and(|a| a == "bare");
            let life = if args.get(5).is_some_and(|a| a == "short") {
                5
            } else {
                86400
            };
            let mut iss = Issuer::new(&f.secret, &f.id, &f.org, &f.root_public)?;
            if !bare {
                iss = iss.with_statement(f.statement.clone());
            }
            let org = args.get(5).is_some_and(|a| a == "org");
            let owner = person.as_ref().filter(|_| !org).map(|p| p.id.clone());
            let cert = match (args.get(5).is_some_and(|a| a == "admin"), person) {
                // An administrator's console (w-19a1).
                (true, Some(p)) => iss.certify_admin_console(&req, p, None, 86400)?,
                (_, person) => iss.certify_v2(&req, kind, person, owner.as_deref(), life)?,
            };
            println!("{}", to_blob("cert", &cert)?);
        }
        Some("notice") => {
            let f: IssuerFile = serde_json::from_slice(&std::fs::read(
                args.get(1).ok_or_else(|| anyhow!("issuer.json path"))?,
            )?)?;
            let n = Notice {
                mesh: f.org.clone(),
                serial: args.get(2).ok_or_else(|| anyhow!("serial"))?.parse()?,
                revoked: args
                    .get(3)
                    .ok_or_else(|| anyhow!("what it revokes"))?
                    .split(',')
                    .map(str::to_owned)
                    .collect(),
                min_cert: 2,
                issued_at: now(),
            };
            let iss = Issuer::new(&f.secret, &f.id, &f.org, &f.root_public)?;
            println!("{}", serde_json::to_string(&iss.sign_notice(&n)?)?);
        }
        Some("terms") => {
            let f: IssuerFile = serde_json::from_slice(&std::fs::read(
                args.get(1).ok_or_else(|| anyhow!("issuer.json path"))?,
            )?)?;
            let pairs = args.get(3).ok_or_else(|| anyhow!("name=value,..."))?;
            let t = aspen_wire::fleet::Terms {
                v: 1,
                org: f.org.clone(),
                serial: args.get(2).ok_or_else(|| anyhow!("serial"))?.parse()?,
                issued_at: now(),
                terms: pairs
                    .split(',')
                    .filter_map(|p| p.split_once('='))
                    .map(|(k, v)| (k.to_owned(), v.to_owned()))
                    .collect(),
                accept_by: args.get(4).and_then(|a| a.parse().ok()),
                required: args.get(5).is_some_and(|a| a == "required"),
                note: args.get(6).cloned().unwrap_or_default(),
            };
            let iss = Issuer::new(&f.secret, &f.id, &f.org, &f.root_public)?;
            println!("{}", serde_json::to_string(&iss.sign_terms(&t)?)?);
        }
        Some("fleet") => {
            let f: IssuerFile = serde_json::from_slice(&std::fs::read(
                args.get(1).ok_or_else(|| anyhow!("issuer.json path"))?,
            )?)?;
            let mut runtimes: std::collections::BTreeMap<String, String> = args
                .get(3)
                .ok_or_else(|| anyhow!("name=version,..."))?
                .split(',')
                .filter_map(|p| p.split_once('='))
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .collect();
            let flags = args.get(5).map(String::as_str).unwrap_or("");
            let n = aspen_wire::fleet::FleetNotice {
                v: 1,
                org: f.org.clone(),
                serial: args.get(2).ok_or_else(|| anyhow!("serial"))?.parse()?,
                issued_at: now(),
                aspen: runtimes.remove("aspen"),
                runtimes,
                by: args.get(4).and_then(|a| a.parse().ok()),
                urgent: flags.contains("urgent"),
                required: flags.contains("required"),
                note: args.get(6).cloned().unwrap_or_default(),
            };
            let iss = Issuer::new(&f.secret, &f.id, &f.org, &f.root_public)?;
            println!("{}", serde_json::to_string(&iss.sign_fleet(&n)?)?);
        }
        // roles <issuer.json> <project> <serial> <person=role,...> [home node]: sign a
        // project's role list, with the starting roles.
        Some("roles") => {
            let f: IssuerFile = serde_json::from_slice(&std::fs::read(
                args.get(1).ok_or_else(|| anyhow!("issuer.json path"))?,
            )?)?;
            let l = aspen_wire::identity::RoleList {
                v: 1,
                org: f.org.clone(),
                project: args.get(2).ok_or_else(|| anyhow!("project id"))?.clone(),
                serial: args.get(3).ok_or_else(|| anyhow!("serial"))?.parse()?,
                issued_at: now(),
                not_after: now() + 86400,
                roles: aspen_wire::identity::starting_roles(),
                members: args
                    .get(4)
                    .ok_or_else(|| anyhow!("person=role,..."))?
                    .split(',')
                    .filter_map(|p| p.split_once('='))
                    .map(|(p, r)| aspen_wire::identity::RoleMember {
                        person: p.to_owned(),
                        name: p.to_owned(),
                        role: r.to_owned(),
                        via: None,
                    })
                    .collect(),
                service: args
                    .get(5)
                    .map(|n| aspen_wire::identity::ServiceEntry {
                        name: n.clone(),
                        service: "project-home".into(),
                    })
                    .into_iter()
                    .collect(),
                settings: Default::default(),
            };
            let iss = Issuer::new(&f.secret, &f.id, &f.org, &f.root_public)?;
            println!("{}", serde_json::to_string(&iss.sign_roles(&l)?)?);
        }
        // catalog <issuer.json> <file>: sign a catalog, given as JSON.
        Some("catalog") => {
            let f: IssuerFile = serde_json::from_slice(&std::fs::read(
                args.get(1).ok_or_else(|| anyhow!("issuer.json path"))?,
            )?)?;
            let c: aspen_wire::catalog::Catalog = serde_json::from_slice(&std::fs::read(
                args.get(2).ok_or_else(|| anyhow!("catalog.json path"))?,
            )?)?;
            let iss = Issuer::new(&f.secret, &f.id, &f.org, &f.root_public)?;
            println!("{}", serde_json::to_string(&iss.sign_catalog(&c)?)?);
        }
        // required <issuer.json> <file>: sign a list of required patterns.
        Some("required") => {
            let f: IssuerFile = serde_json::from_slice(&std::fs::read(
                args.get(1).ok_or_else(|| anyhow!("issuer.json path"))?,
            )?)?;
            let r: aspen_wire::required::Required = serde_json::from_slice(&std::fs::read(
                args.get(2).ok_or_else(|| anyhow!("required.json path"))?,
            )?)?;
            let iss = Issuer::new(&f.secret, &f.id, &f.org, &f.root_public)?;
            println!("{}", serde_json::to_string(&iss.sign_required(&r)?)?);
        }
        _ => bail!("usage: issuer_rig vouch <root.key> <issuer.json> [uses] [seconds] | certify <issuer.json> <enroll blob> <kind> <person|-> [bare|org|admin|short] | notice <issuer.json> <serial> <revoked,...> | terms <issuer.json> <serial> <name=value,...> [accept by|-] [required] [note] | fleet <issuer.json> <serial> <name=version,...> [by|-] [urgent,required] [note] | roles <issuer.json> <project> <serial> <person=role,...> [home node] | catalog <issuer.json> <catalog.json> | required <issuer.json> <required.json>"),
    }
    Ok(())
}
