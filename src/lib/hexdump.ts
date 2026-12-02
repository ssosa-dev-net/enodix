/** Bytes the hex view keeps: the most recent this many (#108). */
export const HEX_CAPTURE_BYTES = 64 * 1024;

/** Bytes per line of the dump. */
export const HEX_LINE_BYTES = 16;

/**
 * A ring of the most recent bytes a session sent, for the hex view. It only
 * copies what it is given: it never holds back an acknowledgement and never
 * changes what the terminal shows or the session log records.
 */
export class HexCapture {
  private readonly ring: Uint8Array;
  private start = 0;
  private size = 0;
  /** Bytes seen, including those the ring has dropped. */
  private seen = 0;

  constructor(readonly limit: number = HEX_CAPTURE_BYTES) {
    this.ring = new Uint8Array(limit);
  }

  /** Keeps `bytes` (the last `limit` of them if there are more). */
  push(bytes: Uint8Array): void {
    if (bytes.length === 0) return;
    this.seen += bytes.length;
    const kept =
      bytes.length > this.limit
        ? bytes.subarray(bytes.length - this.limit)
        : bytes;
    const end = (this.start + this.size) % this.limit;
    const first = Math.min(kept.length, this.limit - end);
    this.ring.set(kept.subarray(0, first), end);
    if (first < kept.length) this.ring.set(kept.subarray(first), 0);
    const total = this.size + kept.length;
    if (total > this.limit) {
      this.start = (this.start + (total - this.limit)) % this.limit;
      this.size = this.limit;
    } else {
      this.size = total;
    }
  }

  /** Forgets everything kept; offsets start again from 0. */
  clear(): void {
    this.start = 0;
    this.size = 0;
    this.seen = 0;
  }

  /** How many bytes are kept. */
  get length(): number {
    return this.size;
  }

  /** The offset (in bytes received since the capture began) of the first kept byte. */
  get firstOffset(): number {
    return this.seen - this.size;
  }

  /** The kept bytes, oldest first. */
  bytes(): Uint8Array {
    const out = new Uint8Array(this.size);
    const first = Math.min(this.size, this.limit - this.start);
    out.set(this.ring.subarray(this.start, this.start + first), 0);
    out.set(this.ring.subarray(0, this.size - first), first);
    return out;
  }

  /**
   * The last `maxLines` lines of the dump, with the offsets the whole dump
   * would give them.
   */
  tail(maxLines: number): string {
    const all = this.bytes();
    const skip = Math.max(0, Math.ceil(all.length / HEX_LINE_BYTES) - maxLines);
    const from = skip * HEX_LINE_BYTES;
    return formatHexDump(all.subarray(from), this.firstOffset + from);
  }

  /** The kept bytes as a hex dump. */
  dump(): string {
    return formatHexDump(this.bytes(), this.firstOffset);
  }
}

/**
 * Formats bytes as a hex dump, 16 to a line: the offset (8 hex digits,
 * counted from `offset`), the bytes in hex with a gap after the eighth, and
 * the printable ASCII between bars (other bytes, and everything from 0x7F
 * up, as a dot). A last partial line is padded so the ASCII column lines up.
 */
export function formatHexDump(bytes: Uint8Array, offset = 0): string {
  const lines: string[] = [];
  for (let at = 0; at < bytes.length; at += HEX_LINE_BYTES) {
    const row = bytes.subarray(at, at + HEX_LINE_BYTES);
    let hex = "";
    let ascii = "";
    for (let i = 0; i < HEX_LINE_BYTES; i++) {
      if (i === 8) hex += " ";
      if (i < row.length) {
        const byte = row[i];
        hex += byte.toString(16).padStart(2, "0") + " ";
        ascii += byte >= 0x20 && byte < 0x7f ? String.fromCharCode(byte) : ".";
      } else {
        hex += "   ";
      }
    }
    const where = (offset + at).toString(16).padStart(8, "0");
    lines.push(`${where}  ${hex} |${ascii}|`);
  }
  return lines.join("\n");
}
