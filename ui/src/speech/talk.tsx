// Speak into a message box (docs/SPEECH.md): hold a key, or press the
// microphone. The words show below the draft while they come, and go into it
// at the cursor when you finish. Nothing is sent.
import { useCallback, useEffect, useRef, useState, type RefObject } from "react";
import { Link } from "react-router-dom";
import { api, ApiError, type SpeechStatus } from "../api";
import { usePoll } from "../hooks";
import { Icon } from "../icons";
import { settingPath } from "../settings/catalog";
import { Dictation, putIn, Refused, type Heard } from "./dictation";
import { openMic, type Mic } from "./mic";
import { keyName, speechPrefs, useSpeechPrefs } from "./prefs";
import "./speech.css";

type Phase =
  | { is: "idle" }
  /** The browser is opening the microphone. */
  | { is: "opening" }
  | { is: "listening"; held: boolean }
  /** Finished speaking; the last words are being read. */
  | { is: "reading" };

interface Now {
  d: Dictation;
  mic: Promise<Mic>;
  from: number;
  to: number;
  over: boolean;
}

/** A machine's no, and not a call that got lost on the way. */
const isNo = (e: ApiError): boolean => (e.status >= 400 && e.status < 500) || (/^via node/.test(e.message) && !/timed out|link|reach/.test(e.message));

/** Longer than a key that belongs to a shortcut is held alone. */
const HOLD = 120;

export interface Talk {
  status: SpeechStatus | null;
  phase: Phase;
  heard: Heard | null;
  error: string | null;
  loud: number;
  start: (held: boolean) => void;
  stop: () => void;
  cancel: () => void;
  forget: () => void;
}

export function useTalk({ box, draft, setDraft, active }: { box: RefObject<HTMLTextAreaElement | null>; draft: string; setDraft: (f: (d: string) => string) => void; active: boolean }): Talk {
  const { data: status } = usePoll(() => api.speech().catch(() => null), 60_000);
  const { key } = useSpeechPrefs();
  const [phase, setPhase] = useState<Phase>({ is: "idle" });
  const [heard, setHeard] = useState<Heard | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loud, setLoud] = useState(0);
  const now = useRef<Now | null>(null);
  const length = useRef(draft.length);
  length.current = draft.length;
  const on = status?.state === "ready";

  const finish = useCallback((n: Now) => {
    if (now.current !== n) return;
    now.current = null;
    setPhase({ is: "idle" });
    setHeard(null);
    setLoud(0);
  }, []);

  const cancel = useCallback(() => {
    const n = now.current;
    if (!n) return;
    n.over = true;
    n.d.cancel();
    n.mic.then((m) => m.close()).catch(() => {});
    finish(n);
  }, [finish]);

  const stop = useCallback(() => {
    const n = now.current;
    if (!n || n.over) return;
    n.over = true;
    setPhase({ is: "reading" });
    void (async () => {
      try {
        await (await n.mic).close();
        n.d.end();
        const said = await n.d.text;
        if (now.current !== n) return;
        let at = 0;
        setDraft((d) => {
          const r = putIn(d, Math.min(n.from, d.length), Math.min(n.to, d.length), said);
          at = r.at;
          return r.draft;
        });
        requestAnimationFrame(() => {
          const el = box.current;
          // On a phone, focus would bring the keyboard up.
          if (el && document.activeElement === el) el.setSelectionRange(at, at);
        });
        if (!said.trim()) setError("No words were heard.");
      } catch (e) {
        if (now.current === n) setError(e instanceof Error ? e.message : String(e));
      } finally {
        finish(n);
      }
    })();
  }, [box, finish, setDraft]);

  const start = useCallback(
    (held: boolean) => {
      if (now.current) return;
      setError(null);
      setHeard(null);
      const el = box.current;
      // A box that just opened has its cursor before the draft: the words
      // go after it, as they do when the cursor is elsewhere.
      const at = el && document.activeElement === el && el.selectionEnd > 0;
      const { live, language, verbatim } = speechPrefs();
      const d = new Dictation(
        { live, language, verbatim },
        (b) =>
          api.say(b).catch((e: unknown) => {
            throw e instanceof ApiError && isNo(e) ? new Refused(e.message.replace(/^via node '[^']*': /, "")) : e;
          }),
        setHeard,
      );
      const n: Now = {
        d,
        from: at ? el.selectionStart : length.current,
        to: at ? el.selectionEnd : length.current,
        over: false,
        mic: openMic(
          (samples, l) => {
            d.hear(samples);
            if (now.current === n && !n.over) {
              setLoud(l);
              setPhase((p) => (p.is === "opening" ? { is: "listening", held } : p));
            }
          },
          () => stop(),
        ),
      };
      now.current = n;
      setPhase({ is: "opening" });
      const failed = (e: unknown) => {
        if (now.current !== n) return;
        setError(e instanceof Error ? e.message : String(e));
        cancel();
      };
      n.mic.catch(failed);
      // While someone speaks, a no is told at once and not at the end.
      d.text.catch((e) => {
        if (!n.over) failed(e);
      });
    },
    [box, cancel, stop],
  );

  // The key. Pressing another one while it's down means a shortcut.
  useEffect(() => {
    if (!active || !on || !key) return;
    let wait: number | null = null;
    let down = false;
    const clear = () => {
      if (wait !== null) window.clearTimeout(wait);
      wait = null;
    };
    const press = (e: KeyboardEvent) => {
      if (e.code !== key) {
        clear();
        if (down) {
          down = false;
          cancel();
        }
        return;
      }
      if (e.repeat || down || now.current) return;
      const el = document.activeElement;
      const typing = el instanceof HTMLElement && (el.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(el.tagName));
      if (typing && el !== box.current) return;
      // Alt by itself opens the browser's menu on Windows.
      if (key.startsWith("Alt") || key.startsWith("F")) e.preventDefault();
      clear();
      wait = window.setTimeout(() => {
        wait = null;
        down = true;
        start(true);
      }, HOLD);
    };
    const release = (e: KeyboardEvent) => {
      if (e.code !== key) return;
      if (key.startsWith("Alt")) e.preventDefault();
      clear();
      if (!down) return;
      down = false;
      stop();
    };
    // The key's release goes to whatever window is in front by then.
    const away = () => {
      clear();
      if (!down) return;
      down = false;
      stop();
    };
    window.addEventListener("keydown", press, true);
    window.addEventListener("keyup", release, true);
    window.addEventListener("blur", away);
    return () => {
      clear();
      window.removeEventListener("keydown", press, true);
      window.removeEventListener("keyup", release, true);
      window.removeEventListener("blur", away);
    };
  }, [active, box, cancel, key, on, start, stop]);

  // Leaving the page lets go of the microphone.
  useEffect(() => cancel, [cancel]);

  return { status: status ?? null, phase, heard, error, loud, start, stop, cancel, forget: () => setError(null) };
}

/** The microphone's button. None while speech to text is off. */
export function TalkButton({ talk, disabled }: { talk: Talk; disabled?: boolean }) {
  const { key } = useSpeechPrefs();
  const s = talk.status;
  if (!s || s.state === "off") return null;
  const busy = talk.phase.is !== "idle";
  const why =
    s.state === "getting"
      ? `${s.machine} is downloading the speech model: ${percent(s)}`
      : s.state === "failed"
        ? `The speech model isn't on ${s.machine}. See Settings, Speech to text`
        : null;
  const label = busy ? "stop, and put the words in the message" : "speak your message";
  return (
    <button
      type="button"
      className={`ct-btn ct-mic${talk.phase.is === "listening" ? " on" : ""}`}
      disabled={disabled || !!why || talk.phase.is === "reading"}
      aria-pressed={busy}
      aria-label={label}
      title={why ?? (busy || !key ? label : `${label}. Or hold ${keyName(key)} while you speak`)}
      style={{ "--loud": talk.loud.toFixed(2) } as React.CSSProperties}
      // The cursor stays in the message, which is where the words go.
      onMouseDown={(e) => e.preventDefault()}
      onClick={() => (busy ? talk.stop() : talk.start(false))}
    >
      <Icon name={busy ? "stop" : "mic"} size={17} />
    </button>
  );
}

/** The words while they come, and what went wrong. */
export function TalkWords({ talk }: { talk: Talk }) {
  const { key } = useSpeechPrefs();
  const { phase, heard } = talk;
  if (phase.is === "idle") {
    if (!talk.error) return null;
    return (
      <div className="talk bad" role="alert">
        <span>{talk.error}</span> <Link to={settingPath("speech-on")}>Speech settings</Link>
        <button type="button" className="ct-btn" aria-label="close" onClick={talk.forget}>
          <Icon name="x" size={14} />
        </button>
      </div>
    );
  }
  const words = heard && (heard.settled || heard.guess);
  const say =
    phase.is === "opening"
      ? "Opening the microphone…"
      : heard?.starting
        ? "Loading the speech model, which takes a while the first time. Keep talking."
        : phase.is === "reading"
          ? "Reading your words…"
          : "Listening…";
  return (
    <div className="talk">
      {words && (
        <p className="talk-words" aria-live="polite">
          {heard.settled}
          <span>{heard.guess}</span>
        </p>
      )}
      <p className="talk-say" role="status">
        {say}
        {phase.is === "listening" && <span> {phase.held ? `Let go of ${keyName(key)} to finish. Any other key cancels.` : "Press the button again to finish."}</span>}
        <button type="button" className="ct-btn" onMouseDown={(e) => e.preventDefault()} onClick={talk.cancel}>
          Cancel
        </button>
      </p>
    </div>
  );
}

export const percent = (s: SpeechStatus): string => `${Math.floor((100 * (s.got ?? 0)) / Math.max(1, s.size))}%`;
