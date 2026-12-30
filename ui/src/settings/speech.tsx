// Speech to text: the machine that reads it, and how this browser takes it
// (docs/SPEECH.md).
import { useEffect } from "react";
import { api, type SpeechStatus } from "../api";
import { usePoll } from "../hooks";
import { KEYS, keyName, LANGUAGES, setSpeechPrefs, useSpeechPrefs } from "../speech/prefs";
import { noMic } from "../speech/mic";
import { percent } from "../speech/talk";
import { Act, Card, Choose, Pick, Row, Switch } from "./kit";
import { nodeArg, saveTo, useAllSettings, useMachines, whyNot, type Machine } from "./machines";

const gb = (n: number) => `${(n / 1e9).toFixed(1)} GB`;

export function Speech() {
  const { list } = useMachines();
  const { all, reload } = useAllSettings(list);
  const self = list.find((m) => m.self);
  if (!self) return null;
  const mine = all?.find((x) => x.m.self);
  const name = mine?.settings?.speech?.node;
  const reader: Machine = name ? (list.find((m) => m.node === name) ?? { node: name, self: false, up: false }) : self;
  const names = [...new Set([...list.filter((m) => m.up || m.node === reader.node).map((m) => m.node), reader.node])];
  return (
    <>
      <Card title="Your machine">
        <Row id="speech-node" help="A machine with a graphics card is the fastest. When you pick another machine, your voice goes to it over the mesh, encrypted.">
          <Pick<string>
            value={reader.node}
            disabled={!mine?.settings}
            options={names.map((n): [string, string] => [n, n])}
            save={async (v) => {
              await saveTo(self, { speech: { node: v === self.node ? null : v } });
              await reload();
            }}
          />
        </Row>
        <Reader key={reader.node} m={reader} cpu={!!all?.find((x) => x.m.node === reader.node)?.settings?.speech?.cpu} reload={reload} />
      </Card>
      <Browser />
    </>
  );
}

/** How it is on the machine that reads, in words. */
function how(s: SpeechStatus): string | undefined {
  if (s.state === "getting") return s.got ? `Downloading: ${percent(s)} of ${gb(s.size)}.` : "The download is starting.";
  if (s.state === "failed") return `Not ready: ${s.error ?? "the model isn't there"}.`;
  if (s.state === "ready" && s.error) return `The last time, it failed: ${s.error}.`;
  if (s.state === "ready") return s.on_gpu === null ? "Ready." : `Ready, on ${s.gpu ?? "the processor"}.`;
  return undefined;
}

function Reader({ m, cpu, reload }: { m: Machine; cpu: boolean; reload: () => Promise<void> }) {
  const { data: s, error, refresh } = usePoll(() => api.speech(m.node), 5_000);
  const getting = s?.state === "getting";
  useEffect(() => {
    if (!getting) return;
    const t = window.setInterval(() => void refresh(), 1_000);
    return () => window.clearInterval(t);
  }, [getting, refresh]);
  const on = !!s && s.state !== "off";
  const save = async (speech: { on?: boolean; cpu?: boolean | null }) => {
    await saveTo(m, { speech });
    await Promise.all([refresh(), reload()]);
  };
  const off = !m.up ? `${m.node} is off or can't be reached.` : error && !s ? whyNot(m, error) : s ? how(s) : undefined;
  return (
    <>
      <Row
        id="speech-on"
        help={`The first time, ${m.node} downloads a speech model of 0.9 GB from Hugging Face, and the program that runs it from Aspen's release. After that it needs no network.`}
        off={off}
      >
        {s?.state === "failed" && <Act label="Try again" run={() => save({ on: true })} />}
        {s?.state === "off" && s.here && (
          <Act
            label="Delete the model"
            run={async () => {
              await api.dropSpeech(nodeArg(m));
              await refresh();
            }}
          />
        )}
        <Switch on={on} disabled={!s} save={(v) => save({ on: v })} />
      </Row>
      <Row
        id="speech-gpu"
        help={`Off, or without one, ${m.node}'s processor reads your words. That takes some seconds more.`}
        off={s?.gpu_failed ? `The model stopped on ${m.node}'s graphics card, so the processor reads until Aspen starts again.` : undefined}
      >
        <Switch on={!cpu} disabled={!s} save={(v) => save({ cpu: v ? null : true })} />
      </Row>
    </>
  );
}

function Browser() {
  const p = useSpeechPrefs();
  const no = noMic();
  return (
    <Card title="In this browser">
      <Row
        id="speech-live"
        off={no ?? undefined}
        help="As you speak, words appear about a second later and can still change until you finish. When you finish, all of it is read once more, so the text you get is the same either way."
      >
        <Choose<string> value={p.live ? "live" : "end"} options={[["live", "As you speak"], ["end", "When you finish"]]} save={(v) => setSpeechPrefs({ live: v === "live" })} />
      </Row>
      <Row
        id="speech-key"
        help={p.key ? `In an agent's page, hold ${keyName(p.key)} while you speak, then let go. Any other key cancels. You can also press the microphone in the message box, on a phone too.` : "To speak, press the microphone in the message box."}
      >
        <Pick<string> value={p.key} options={[...KEYS, ["", "No key"]]} save={(key) => setSpeechPrefs({ key })} />
      </Row>
      <Row id="speech-language" help="For a few words, the model does better when it knows the language.">
        <Pick<string> value={p.language ?? ""} options={[["", "Find out by listening"], ...LANGUAGES]} save={(v) => setSpeechPrefs({ language: v || null })} />
      </Row>
      <Row id="speech-verbatim">
        <Switch on={p.verbatim} save={(verbatim) => setSpeechPrefs({ verbatim })} />
      </Row>
    </Card>
  );
}
