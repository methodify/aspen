// Where a machine's backups go (docs/BACKUP.md): a folder of its own,
// another of your machines, or cloud storage.
import { useState } from "react";
import { api, type BackupState } from "../api";
import { Modal } from "../channels";
import { errText } from "./kit";

type Kind = "dir" | "node" | "s3" | "azure";

export const placeKind = (dir: string | null): Kind => (dir?.startsWith("s3://") ? "s3" : dir?.startsWith("azure://") ? "azure" : dir?.startsWith("node:") ? "node" : "dir");

/** Where they go, for people. */
export function placeWords(dir: string): string {
  return placeKind(dir) === "node" ? `On ${dir.slice(5)}, beside its own` : dir;
}

const KINDS: Record<Kind, string> = { dir: "A folder", node: "Another of your machines", s3: "Amazon S3, or a store like it", azure: "Azure Blob Storage" };

export function PlaceDialog({ node, name, s, peers, onBrowse, onClose, onDone }: { node?: string; name: string; s: BackupState; peers: string[]; onBrowse: () => void; onClose: () => void; onDone: () => void }) {
  const was = placeKind(s.dir);
  const [kind, setKind] = useState<Kind>(was);
  const at = (k: Kind, scheme: string) => (was === k ? s.dir!.slice(scheme.length) : "");
  const [dir, setDir] = useState(was === "dir" ? (s.dir ?? "") : "");
  const [peer, setPeer] = useState(was === "node" ? s.dir!.slice(5) : (peers[0] ?? ""));
  const [path, setPath] = useState(at("s3", "s3://") || at("azure", "azure://"));
  const [region, setRegion] = useState(s.cloud?.region ?? "");
  const [endpoint, setEndpoint] = useState(s.cloud?.endpoint ?? "");
  const [id, setId] = useState(s.cloud?.id ?? "");
  const [secret, setSecret] = useState("");
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const cloud = kind === "s3" || kind === "azure";
  const kept = cloud && kind === was && id === (s.cloud?.id ?? "") && endpoint === (s.cloud?.endpoint ?? "");
  const ready = kind === "dir" ? dir.trim() : kind === "node" ? peer : path.trim() && (secret.trim() || kept) && (kind === "azure" || id.trim());
  const save = async () => {
    setBusy(true);
    setErr(null);
    const to = kind === "dir" ? dir.trim() : kind === "node" ? `node:${peer}` : `${kind}://${path.trim().replace(/^\/+|\/+$/g, "")}`;
    try {
      await api.saveBackup(
        { dir: to, ...(cloud ? { cloud: { endpoint: endpoint.trim() || null, region: region.trim() || null, id: kind === "s3" ? id.trim() : null, secret: secret.trim() } } : {}) },
        node,
      );
      onDone();
    } catch (e) {
      setErr(`Not saved: ${errText(e)}`);
      setBusy(false);
    }
  };
  const field = (key: string, label: string, value: string, put: (v: string) => void, more: { hint?: string; placeholder?: string; type?: string } = {}) => (
    <div>
      <label htmlFor={`bk-p-${key}`}>{label}</label>
      <input id={`bk-p-${key}`} className="mono" type={more.type ?? "text"} value={value} placeholder={more.placeholder} autoComplete="off" spellCheck={false} onChange={(e) => put(e.target.value)} />
      {more.hint && <small>{more.hint}</small>}
    </div>
  );
  return (
    <Modal title={`Where ${name}'s backups go`} onClose={onClose}>
      <form
        className="set-copy bk-open"
        onSubmit={(e) => {
          e.preventDefault();
          void save();
        }}
      >
        <div>
          <label htmlFor="bk-kind">Kind of place</label>
          <select id="bk-kind" value={kind} onChange={(e) => { setKind(e.target.value as Kind); setErr(null); }}>
            {(Object.keys(KINDS) as Kind[]).filter((k) => k !== "node" || peers.length > 0 || was === "node").map((k) => <option key={k} value={k}>{KINDS[k]}</option>)}
          </select>
        </div>
        {kind === "dir" && (
          <>
            {field("dir", "Folder", dir, setDir, { placeholder: "/mnt/backups", hint: `An external disk, a network share, or a folder that OneDrive or another service syncs. ${name} gets its own folder in it.` })}
            {!s.home && <button type="button" className="btn" onClick={onBrowse}>Browse</button>}
          </>
        )}
        {kind === "node" && (
          <div>
            <label htmlFor="bk-peer">Machine</label>
            <select id="bk-peer" value={peer} onChange={(e) => setPeer(e.target.value)}>
              {[...new Set([...(was === "node" ? [s.dir!.slice(5)] : []), ...peers])].map((p) => <option key={p} value={p}>{p}</option>)}
            </select>
            <small>{name} sends its backups there, and they're kept beside that machine's own. That machine has to be on at the time, and can't open them.</small>
          </div>
        )}
        {kind === "s3" && (
          <>
            {field("path", "Bucket and folder", path, setPath, { placeholder: "my-bucket/aspen" })}
            {field("region", "Region", region, setRegion, { placeholder: "us-east-1" })}
            {field("id", "Access key ID", id, setId)}
            {field("secret", "Secret access key", secret, setSecret, { type: "password", hint: kept ? "Leave this empty to keep the one it has." : undefined })}
            {field("end", "Address, if it isn't Amazon's", endpoint, setEndpoint, { placeholder: "https://…" })}
          </>
        )}
        {kind === "azure" && (
          <>
            {field("path", "Storage account, container, and folder", path, setPath, { placeholder: "account/container/aspen" })}
            {field("secret", "Account key or SAS token", secret, setSecret, { type: "password", hint: kept ? "Leave this empty to keep the one it has." : "A SAS token for the container needs read, write, delete, and list." })}
          </>
        )}
        {cloud && <p className="set-note">{name} keeps these keys in its own data folder. What it sends is encrypted before it leaves, and the storage can't read it.</p>}
        {err && <p className="set-said bad" role="alert">{err}</p>}
        <div className="set-acts">
          <button type="button" className="btn" onClick={onClose}>Cancel</button>
          <button type="submit" className="btn primary" disabled={!ready || busy}>{busy ? "Trying it…" : "Use this"}</button>
        </div>
      </form>
    </Modal>
  );
}
