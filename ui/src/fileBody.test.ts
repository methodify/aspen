import { describe, expect, it } from "vitest";
import { kindOf, mediaType, pageBlob } from "./fileBody";

describe("kindOf", () => {
  it("plays audio and video, whatever the node guessed", () => {
    expect(kindOf("application/octet-stream", "a/take 1.WAV")).toBe("audio");
    expect(kindOf("video/mp4", "clip.mp4")).toBe("video");
    expect(kindOf("video/quicktime", "clip.mov")).toBe("video");
  });
  it("reads TypeScript as text, though a node says it's a video", () => {
    expect(kindOf("video/vnd.dlna.mpeg-tts", "src/app.ts")).toBe("text");
  });
  it("goes by the last part of the name", () => {
    expect(mediaType("song.mp3/readme")).toBeNull();
    expect(mediaType("x.constructor")).toBeNull();
    expect(kindOf("application/zip", "a.wav.zip")).toBe("binary");
  });
});

describe("pageBlob", () => {
  const as = (type: string, name: string) => pageBlob(new Blob(["<script>1</script>"], { type }), kindOf(type, name)).type;
  it("never opens a file as a page that runs script, whatever its node says", () => {
    expect(as("text/html", "report.pdf")).toBe("application/pdf");
    for (const t of ["text/html", "image/svg+xml", "application/xhtml+xml", "text/xsl", "application/mathml+xml", ""]) expect(as(t, "a.x")).toBe("text/plain");
    expect(as("image/png", "a.png")).toBe("image/png");
  });
  it("keeps the bytes", async () => {
    expect(await pageBlob(new Blob(["abc"], { type: "text/html" }), "pdf").text()).toBe("abc");
  });
});
