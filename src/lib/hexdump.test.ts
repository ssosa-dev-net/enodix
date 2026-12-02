import { describe, expect, it } from "vitest";
import { HexCapture, formatHexDump } from "./hexdump";

const text = (s: string) => new TextEncoder().encode(s);

describe("formatHexDump", () => {
  it("shows the offset, the hex and the printable ASCII", () => {
    expect(formatHexDump(text("0123456789abcdef"))).toBe(
      "00000000  30 31 32 33 34 35 36 37  38 39 61 62 63 64 65 66  |0123456789abcdef|",
    );
  });

  it("counts offsets by 16 and starts from the given one", () => {
    const lines = formatHexDump(new Uint8Array(33), 0x1000).split("\n");
    expect(lines.map((l) => l.slice(0, 8))).toEqual([
      "00001000",
      "00001010",
      "00001020",
    ]);
  });

  it("pads a partial last line so the ASCII column lines up", () => {
    const [full, partial] = formatHexDump(text("abcdefghijklmnopqr")).split(
      "\n",
    );
    expect(partial.startsWith("00000010  71 72    ")).toBe(true);
    expect(partial.endsWith("|qr|")).toBe(true);
    expect(partial.indexOf("|")).toBe(full.indexOf("|"));
  });

  it("shows control and non-ASCII bytes as dots", () => {
    const dump = formatHexDump(
      Uint8Array.of(0x1b, 0x5b, 0x41, 0x7f, 0xc3, 0xa9),
    );
    expect(dump).toContain("1b 5b 41 7f c3 a9");
    expect(dump.endsWith("|.[A...|")).toBe(true);
  });

  it("is empty for no bytes", () => {
    expect(formatHexDump(new Uint8Array())).toBe("");
  });
});

describe("HexCapture", () => {
  it("keeps what arrives, oldest first", () => {
    const capture = new HexCapture(64);
    capture.push(text("ab"));
    capture.push(text("cd"));
    expect(new TextDecoder().decode(capture.bytes())).toBe("abcd");
    expect(capture.firstOffset).toBe(0);
  });

  it("keeps only the last bytes within its bound, and their offsets", () => {
    const capture = new HexCapture(8);
    capture.push(text("0123456"));
    capture.push(text("789ab"));
    expect(new TextDecoder().decode(capture.bytes())).toBe("456789ab");
    expect(capture.length).toBe(8);
    expect(capture.firstOffset).toBe(4);
    expect(capture.dump().startsWith("00000004  34 35")).toBe(true);
  });

  it("keeps the tail of one chunk larger than the bound", () => {
    const capture = new HexCapture(4);
    capture.push(text("abcdefgh"));
    expect(new TextDecoder().decode(capture.bytes())).toBe("efgh");
    expect(capture.firstOffset).toBe(4);
  });

  it("wraps around the ring many times", () => {
    const capture = new HexCapture(5);
    let all = "";
    for (let i = 0; i < 40; i++) {
      const chunk = String.fromCharCode(97 + (i % 26)).repeat((i % 3) + 1);
      all += chunk;
      capture.push(text(chunk));
    }
    expect(new TextDecoder().decode(capture.bytes())).toBe(all.slice(-5));
    expect(capture.firstOffset).toBe(all.length - 5);
  });

  it("tail gives the last lines with the offsets of the whole dump", () => {
    const capture = new HexCapture(1024);
    capture.push(text("a".repeat(40)));
    expect(capture.tail(1)).toBe(capture.dump().split("\n").slice(-1)[0]);
    expect(capture.tail(10)).toBe(capture.dump());
    expect(capture.tail(1).startsWith("00000020  ")).toBe(true);
  });

  it("clears and starts its offsets again", () => {
    const capture = new HexCapture(16);
    capture.push(text("abc"));
    capture.clear();
    expect(capture.length).toBe(0);
    capture.push(text("d"));
    expect(capture.firstOffset).toBe(0);
    expect(capture.dump()).toContain("64");
  });
});
