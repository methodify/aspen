// The two things a change to the whole organization needs (w-fc7e): a
// sign-in from the last minutes, and the document as it is now.
import { createContext, useCallback, useContext, useEffect, useState, type ReactNode } from "react";
import { onController, orgAdmin, freshFor, refusedFor, signInAgainUrl, type NewSignIn } from "./orgAdmin";
import { said } from "./orgApi";
import { controller } from "./orgConsole";

interface Fresh {
  fresh: boolean;
  url: string;
  look: () => void;
}
const Ctx = createContext<Fresh>({ fresh: false, url: "", look: () => {} });

/** Knows until when the person's sign-in counts as new. It looks again
 *  when they come back from another tab. */
export function NewSignInProvider({ children }: { children: ReactNode }) {
  const [s, setS] = useState<NewSignIn | null>(null);
  const [, tick] = useState(0);
  const look = useCallback(() => void orgAdmin.newSignIn().then(setS).catch(() => {}), []);
  useEffect(() => {
    look();
    const back = () => document.visibilityState === "visible" && look();
    document.addEventListener("visibilitychange", back);
    return () => document.removeEventListener("visibilitychange", back);
  }, [look]);
  const left = freshFor(s);
  useEffect(() => {
    if (!left) return;
    const t = window.setTimeout(() => tick((n) => n + 1), left + 200);
    return () => window.clearTimeout(t);
  }, [s, left]);
  const here = location.pathname + location.search + location.hash;
  const url = signInAgainUrl(controller?.api ?? "", s?.path ?? "/sign-in?fresh=1", here);
  return <Ctx.Provider value={{ fresh: left > 0, url, look }}>{children}</Ctx.Provider>;
}

/** The button that opens a change, or the way to sign in again when the
 *  change needs that first. */
export function OpenChange({ act, needs, only, children, ...rest }: { act: string; needs: string[]; /** Another button beside it shows the way to sign in. */ only?: boolean; children: ReactNode; className?: string; onClick: () => void }) {
  const { fresh, url } = useContext(Ctx);
  if (needs.includes(act) && !fresh)
    return only ? null : (
      <span className="org-again">
        <a className="btn sm" href={url} title="This reaches everyone in the organization, so it needs a sign-in from the last 15 minutes. You come back here.">Sign in again to change this</a>
      </span>
    );
  return <button type="button" {...rest} className={rest.className ?? "btn sm"}>{children}</button>;
}

/** Whether `act` has to wait for a new sign-in. */
export function useStale(act: string, needs: string[] | undefined): boolean {
  const { fresh } = useContext(Ctx);
  return !!needs?.includes(act) && !fresh;
}

/** What went wrong with a change. When the sign-in got too old while a form
 *  was open, a new one goes in another tab, so that nothing typed is lost. */
export function ChangeError({ error }: { error: unknown }) {
  const { url } = useContext(Ctx);
  // `Moved` says this one, beside what to do about it.
  if (error === null || error === undefined || refusedFor(error, "changed")) return null;
  if (refusedFor(error, "sign_in_again"))
    return (
      <div className="error-bar" role="alert">
        Your sign-in is more than 15 minutes old. <a href={url} target="_blank" rel="noopener">Sign in again in a new tab</a>, then come back and select the button once more. What you typed stays here.
      </div>
    );
  return <div className="error-bar" role="alert">{said(error)}</div>;
}

/** Run one change, and keep what went wrong whole. */
export function useAct() {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>(null);
  const { look } = useContext(Ctx);
  const run = async (f: () => Promise<unknown>): Promise<boolean> => {
    setBusy(true);
    setError(null);
    try {
      await f();
      return true;
    } catch (e) {
      setError(e);
      if (refusedFor(e, "sign_in_again")) look();
      return false;
    } finally {
      setBusy(false);
    }
  };
  return { busy, error, run, clear: () => setError(null) };
}

/** Someone else set the document while a form over it was open. */
export function Moved({ what, onKeep, onReset }: { what: string; onKeep: () => void; onReset: () => void }) {
  return (
    <div className="org-moved" role="alert">
      <p>Someone else changed {what} while you had this open. The card above shows what counts now.</p>
      <div className="org-foot">
        <button type="button" className="btn sm" onClick={onReset}>Start from what's there now</button>
        <button type="button" className="btn ghost sm" onClick={onKeep}>Keep what I typed</button>
      </div>
    </div>
  );
}

/** A file on the controller. */
export const FileLink = ({ path, children }: { path: string; children: ReactNode }) => (
  <a className="btn ghost sm" href={onController(path)} target="_blank" rel="noopener">{children}</a>
);

/** A time as "3m ago", or the day it's given as. */
export function When({ at }: { at: string }) {
  const t = at.includes("T") ? Date.parse(at) : NaN;
  if (Number.isNaN(t)) return <>{at}</>;
  const s = (Date.now() - t) / 1000;
  const ago = s < 120 ? "just now" : s < 5400 ? `${Math.round(s / 60)} minutes ago` : s < 129600 ? `${Math.round(s / 3600)} hours ago` : at.slice(0, 10);
  return <span title={new Date(t).toLocaleString()}>{ago}</span>;
}

/** A filter for a list that's long enough to need one. */
export function Find({ value, onChange, of, what }: { value: string; onChange: (v: string) => void; of: number; what: string }) {
  if (of <= 8 && !value) return null;
  return <input className="org-find" type="search" value={value} onChange={(e) => onChange(e.target.value)} placeholder={what} aria-label={what} />;
}
export const has = (find: string, ...of: (string | null | undefined)[]) => of.some((x) => (x ?? "").toLowerCase().includes(find.trim().toLowerCase()));
