# Speech to text

Speak into an agent's message box, and a machine of yours turns it into text. The text goes into the
message, where you can change it. It's never sent by itself.

## Use it

1. In **Settings → Speech to text**, turn on **Turn speech into text**. The machine downloads the
   model (0.9 GB) and the program that runs it (about 60 MB).
2. In an agent's page, hold **Right Ctrl** (**Right Option** on a Mac), speak, and let go. Or press
   the microphone in the message box, speak, and press it again. A phone has only the microphone.

If you press another key while you hold the first, nothing is written: it was a shortcut. To drop what
you said, press **Cancel**.

Settings that a browser keeps, because a keyboard belongs to it:

| Setting | What it does |
|---|---|
| **Show the words** | **As you speak**: words appear about a second later, and can still change. **When you finish**: all at once. The text you get in the end is the same. |
| **Hold this key to speak** | A key that types nothing by itself, or none |
| **Language you speak** | 14 languages, or the model finds out. For a few words, name it |
| **Keep every "um" and repeated word** | Off, the model leaves them out |

Settings that a machine keeps:

| Setting | In `settings.json` | What it does |
|---|---|---|
| **Which machine reads it** | `speech.node` | Consoles attached to this machine have another one do it, for example the one with a GPU |
| **Turn speech into text** | `speech.on` | Off by default |
| **Use its graphics card** | `speech.cpu` | `true`: use only the processor |

### What the browser needs

A browser gives the microphone only to a page on `localhost` or at an `https` address. To speak from
another device, open the hosted console, or the node's `https` address (TLS.md).

## Where your voice goes

From the browser to the node it's attached to, and from there to the machine that reads it, over the
mesh's own encryption. That machine keeps the sound in memory until the text is done, and never writes
it to a disk. Nothing goes to a service. The downloads are the only calls to the outside: the model
from `huggingface.co`, at one fixed revision, and `aspen-speech` from Aspen's release. Both are checked
against their SHA-256.

Only a machine's owner can have it read speech.

## How it works

**The model** is Cohere's
[`cohere-transcribe-2.0-nano`](https://huggingface.co/CohereLabs/cohere-transcribe-2.0-nano) (Apache
2.0), with 456 million parameters. `crates/aspen-speech` runs it in Rust with
[Burn](https://burn.dev): on a GPU through wgpu (Vulkan, Metal, or DirectX 12) in 16-bit floating
point, and on the CPU in 32-bit. There is no Python, and nothing else to install.

**A program of its own.** The node starts `aspen-speech` when someone speaks, talks to it over its
input and output (`aspen_core::speech`), and stops it after 20 minutes without speech, which frees its
memory. A GPU driver that crashes takes down only that program. The node then starts it again on the
CPU with the sound that has no text yet, and stays on the CPU until it restarts or someone saves the
speech settings. The program is separate from `aspen` for its size, too: a machine downloads it only
once speech is on. A build of your own works if both programs are in the same folder.

**GPU or CPU.** The program takes the GPU that wgpu prefers. A "GPU" that is only software doesn't
count: WSL has one, and it's slower than the CPU by itself. So under WSL the CPU reads; to use the GPU,
pick the Windows machine in **Which machine reads it**.

**Text while you speak.** The model reads a whole recording, and can't go on from an earlier one. So
the sound since the last cut is read again, about every half second, and each reading is told what the
text begins with. A word is settled when two readings in a row agree on it and on the word after it
([local agreement](https://arxiv.org/abs/2307.14743)). Speech longer than 24 seconds is cut where it's
quietest. When you finish, everything since the last cut is read once more from its start, which
corrects what was settled too early. `live.rs` holds all of this, and its tests need no model.

Without words, the model isn't asked: it would find some in a room's noise. Speech is told from noise by
how much its loudness goes up and down, so a quiet microphone works too.

**The console** records at the browser's own rate, and brings it down to the 16,000 samples a second
that the model hears (`ui/src/speech/resample.ts`). It sends what is new every quarter of a second,
and each answer has the text so far. A piece that got lost is sent again. It works the same through a
relay.

## When something is wrong

`speech.log` in the machine's data folder has the last start of `aspen-speech`: what it reads on, how
long each part took, and each reading's length and time, never the words. The node's own log says when
it stops by itself, and why.

## Measured

2026-12-30, one computer: Ryzen 9 8945HS, GeForce RTX 5060 Ti, Radeon 780M. Seconds to read a
recording of the length named.

| | 10 s | 26 s | To load |
|---|---|---|---|
| GeForce RTX 5060 Ti, Windows | 0.5 | 0.9 | 7 |
| Radeon 780M (in the processor), Windows | 0.6 | 1.1 | 7 |
| CPU, 8 threads, Linux under WSL | 1.5 | 2.7 | 3 |
| CPU, 8 threads, Windows (a MinGW build) | 3.7 | 9.0 | 3 |

The first start on a GPU takes some seconds longer, while the driver compiles the model's programs.
Compared with Cohere's own output for 56 test readings in 14 languages, 51 are the same to the letter,
and the other 5 differ in punctuation only. `cargo run --release -p aspen-speech --example check`
repeats that, and `--example live` says a recording to the model at the speed of a person.
