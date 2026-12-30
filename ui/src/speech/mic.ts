// The microphone, open only while someone speaks.
import { Resampler } from "./resample";

export interface Mic {
  /** Close it. What was still on its way arrives first. */
  close: () => Promise<void>;
}

/** Why there is no microphone here, or none. */
export function noMic(): string | null {
  if (!window.isSecureContext) return "Your browser gives the microphone only to a page on localhost or at an https address. Open the console at one of those.";
  if (!navigator.mediaDevices?.getUserMedia || typeof AudioWorkletNode === "undefined") return "This browser can't record sound for the console.";
  return null;
}

function why(e: unknown): Error {
  const name = e instanceof DOMException ? e.name : "";
  if (name === "NotAllowedError") return new Error("The browser doesn't let the console use the microphone. To allow it, change the page's permissions in the browser.");
  if (name === "NotFoundError") return new Error("There is no microphone here.");
  if (name === "NotReadableError") return new Error("Another program is using the microphone, or it doesn't answer.");
  return e instanceof Error ? e : new Error(String(e));
}

/** Call it from the key press or the tap itself: a phone's browser starts
 *  sound only then. `heard` gets samples and how loud they are, 0 to 1;
 *  `lost` hears that the microphone went away. */
export async function openMic(heard: (samples: Int16Array, loud: number) => void, lost: () => void): Promise<Mic> {
  const no = noMic();
  if (no) throw new Error(no);
  const ctx = new AudioContext();
  let stream: MediaStream | null = null;
  try {
    void ctx.resume();
    stream = await navigator.mediaDevices.getUserMedia({
      audio: { channelCount: 1, echoCancellation: true, noiseSuppression: true, autoGainControl: true },
    });
    await ctx.audioWorklet.addModule(`${import.meta.env.BASE_URL}mic.js`);
    // Before anyone clicked in the page, some browsers start no sound until
    // the microphone is open, and some not even then.
    await Promise.race([ctx.resume(), new Promise((r) => window.setTimeout(r, 2000))]);
    if (ctx.state !== "running") throw new Error("The browser starts the microphone only after you click in the page. Click in it once, then speak.");
    const from = ctx.createMediaStreamSource(stream);
    const node = new AudioWorkletNode(ctx, "aspen-mic", { numberOfOutputs: 1 });
    const rs = new Resampler(ctx.sampleRate);
    node.port.onmessage = (e: MessageEvent<Float32Array>) => {
      let sum = 0;
      for (const v of e.data) sum += v * v;
      heard(rs.push(e.data), Math.min(1, Math.sqrt(sum / e.data.length) * 6));
    };
    from.connect(node);
    // Some browsers run only what leads to the speakers. It stays silent.
    node.connect(ctx.destination);
    const track = stream.getAudioTracks()[0];
    track?.addEventListener("ended", lost);
    const s = stream;
    return {
      close: async () => {
        track?.removeEventListener("ended", lost);
        // People let go of the key on their last word.
        await new Promise((r) => window.setTimeout(r, 200));
        s.getTracks().forEach((t) => t.stop());
        node.port.onmessage = null;
        heard(rs.end(), 0);
        await ctx.close().catch(() => {});
      },
    };
  } catch (e) {
    stream?.getTracks().forEach((t) => t.stop());
    void ctx.close().catch(() => {});
    throw why(e);
  }
}
