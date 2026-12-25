import { describe, expect, it } from "vitest";
import { kindOf, mediaType } from "./fileBody";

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
