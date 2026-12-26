// The recovery key of backups, made in the browser: the machines are given
// only its public half (aspen-wire/src/recovery.rs has the format).
import { x25519 } from "@noble/curves/ed25519";
import { sha256 } from "@noble/hashes/sha2";
import { b64e } from "./tunnel";

const ALPHABET = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const CHARS = 56;

function checksum(secret: Uint8Array): Uint8Array {
  const mark = new TextEncoder().encode("aspen-recovery-key-v1\0");
  const all = new Uint8Array(mark.length + secret.length);
  all.set(mark);
  all.set(secret, mark.length);
  return sha256(all).slice(0, 3);
}

/** The key as its owner writes it down: 14 groups of 4. */
export function keyText(secret: Uint8Array): string {
  const bytes = [...secret, ...checksum(secret)];
  let acc = 0;
  let bits = 0;
  let out = "";
  for (const b of bytes) {
    acc = ((acc << 8) | b) & 0xffff;
    bits += 8;
    while (bits >= 5) {
      bits -= 5;
      out += ALPHABET[(acc >> bits) & 31];
    }
  }
  return out.match(/.{4}/g)!.join("-");
}

export const newKey = (): Uint8Array => x25519.utils.randomPrivateKey();

/** The half a machine keeps, as the API takes it. */
export const publicHalf = (secret: Uint8Array): string => b64e(x25519.getPublicKey(secret));

/** Read a key someone typed. Throws with the reason when it isn't one. */
export function parseKey(text: string): Uint8Array {
  const bytes: number[] = [];
  let acc = 0;
  let bits = 0;
  let n = 0;
  for (const raw of text.toUpperCase().replace(/[\s-]/g, "")) {
    const c = raw === "O" ? "0" : raw === "I" || raw === "L" ? "1" : raw;
    const v = ALPHABET.indexOf(c);
    if (v < 0) throw new Error(`A recovery key has no “${raw}” in it.`);
    acc = ((acc << 5) | v) & 0xffff;
    bits += 5;
    n += 1;
    if (bits >= 8) {
      bits -= 8;
      bytes.push((acc >> bits) & 255);
    }
  }
  if (n !== CHARS) throw new Error(`A recovery key has ${CHARS} letters and digits, and this has ${n}.`);
  const secret = Uint8Array.from(bytes.slice(0, 32));
  if (checksum(secret).some((b, i) => b !== bytes[32 + i])) throw new Error("This isn't a recovery key, or a letter in it is wrong.");
  return secret;
}
