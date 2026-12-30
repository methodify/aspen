// How this browser takes speech: which key, when text appears, and in what
// language. Kept in the browser, because a keyboard is.
import { useSyncExternalStore } from "react";
import { scoped } from "../profiles";
import type { How } from "./dictation";

export interface SpeechPrefs extends How {
  /** A KeyboardEvent's `code`, or empty for no key. */
  key: string;
}

/** What the model knows. */
export const LANGUAGES: [string, string][] = [
  ["ar", "Arabic"],
  ["de", "German"],
  ["el", "Greek"],
  ["en", "English"],
  ["es", "Spanish"],
  ["fr", "French"],
  ["it", "Italian"],
  ["ja", "Japanese"],
  ["ko", "Korean"],
  ["nl", "Dutch"],
  ["pl", "Polish"],
  ["pt", "Portuguese"],
  ["vi", "Vietnamese"],
  ["zh", "Chinese"],
];

const mac = typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.userAgent);

/** Keys that type nothing by themselves, so holding one leaves no mark. */
export const KEYS: [string, string][] = mac
  ? [["AltRight", "Right Option"], ["MetaRight", "Right Command"], ["ControlRight", "Right Control"], ["ShiftRight", "Right Shift"], ["F9", "F9"]]
  : [["ControlRight", "Right Ctrl"], ["AltRight", "Right Alt"], ["ShiftRight", "Right Shift"], ["F9", "F9"]];

export const keyName = (code: string): string => KEYS.find(([c]) => c === code)?.[1] ?? code;

const KEY = "aspen.speech";

export function defaults(language: string): SpeechPrefs {
  const l = language.slice(0, 2).toLowerCase();
  return { live: true, verbatim: false, language: LANGUAGES.some(([c]) => c === l) ? l : null, key: KEYS[0]![0] };
}

let kept: { raw: string | null; prefs: SpeechPrefs } | null = null;

export function speechPrefs(): SpeechPrefs {
  let raw: string | null = null;
  try {
    raw = localStorage.getItem(scoped(KEY));
  } catch {
    // no storage: the defaults
  }
  if (kept && kept.raw === raw) return kept.prefs;
  let had: Partial<SpeechPrefs> = {};
  try {
    had = JSON.parse(raw ?? "{}") as Partial<SpeechPrefs>;
  } catch {
    // not ours: the defaults
  }
  kept = { raw, prefs: { ...defaults(navigator.language ?? "en"), ...had } };
  return kept.prefs;
}

export function setSpeechPrefs(p: Partial<SpeechPrefs>): void {
  localStorage.setItem(scoped(KEY), JSON.stringify({ ...speechPrefs(), ...p }));
  window.dispatchEvent(new Event("aspen:speech"));
}

function subscribe(f: () => void): () => void {
  window.addEventListener("aspen:speech", f);
  window.addEventListener("storage", f);
  return () => {
    window.removeEventListener("aspen:speech", f);
    window.removeEventListener("storage", f);
  };
}

export const useSpeechPrefs = (): SpeechPrefs => useSyncExternalStore(subscribe, speechPrefs);
