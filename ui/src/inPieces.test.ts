import { describe, expect, it } from "vitest";
import { inPieces } from "./api";

const MB = 1024 * 1024;

function file(size: number) {
  const bytes = new Uint8Array(size);
  for (let i = 0; i < size; i++) bytes[i] = (i * 31 + (i >> 12)) & 255;
  return bytes;
}

describe("a file in pieces", () => {
  it("comes back whole and in order, however the pieces arrive", async () => {
    const want = file(5 * MB + 17);
    const seen: number[] = [];
    const got = await inPieces(
      async (from, to) => {
        await new Promise((r) => setTimeout(r, from === MB ? 20 : 1));
        return { status: 206, blob: new Blob([want.slice(from, to)], { type: "audio/wav" }) };
      },
      want.length,
      (n) => void seen.push(n),
    );
    expect(got.type).toBe("audio/wav");
    expect(Buffer.from(await got.arrayBuffer()).equals(Buffer.from(want))).toBe(true);
    expect(seen.at(-1)).toBe(want.length);
  });

  it("takes the whole file from a node that doesn't know pieces", async () => {
    let asks = 0;
    const got = await inPieces(async () => (asks++, { status: 200, blob: new Blob([file(3 * MB)]) }), 3 * MB);
    expect(got.size).toBe(3 * MB);
    expect(asks).toBe(1);
  });

  it("says so when the file changed on the way", async () => {
    const piece = async (from: number, to: number) => ({ status: 206, blob: new Blob([file(from === MB ? 5 : to - from)]) });
    await expect(inPieces(piece, 3 * MB)).rejects.toThrow(/changed while it downloaded/);
  });

  it("stops asking when nobody wants it any more", async () => {
    let asks = 0;
    const piece = async (from: number, to: number) => (asks++, { status: 206, blob: new Blob([file(to - from)]) });
    await expect(inPieces(piece, 40 * MB, () => false)).rejects.toThrow("stopped");
    expect(asks).toBe(1);
  });
});
