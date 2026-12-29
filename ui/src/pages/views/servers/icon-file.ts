import type { IconDraft } from "../../../api/servers";

/**
 * Client-side icon gate, mirroring the server's (`handlers/mcp_servers/icon.rs`):
 * an SVG, PNG or ICO that is square and at most 64 KB. The server runs the
 * same checks (it is the authority); this copy only exists so the picker can
 * say what is wrong before a round-trip, with the spec's one sentence.
 */
export const ICON_ERROR = "Use a square image up to 64 KB.";

const MAX_ICON_BYTES = 65_536;
const PNG_MAGIC = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];

function bytesOf(buffer: ArrayBuffer): Uint8Array {
  return new Uint8Array(buffer);
}

/** Squared dimensions from the file's own header; `null` when unreadable. */
function pngSize(bytes: Uint8Array): [number, number] | null {
  if (bytes.length < 24 || PNG_MAGIC.some((b, i) => bytes[i] !== b)) return null;
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const width = view.getUint32(16);
  const height = view.getUint32(20);
  return width === 0 || height === 0 ? null : [width, height];
}

function icoSize(bytes: Uint8Array): [number, number] | null {
  if (bytes.length < 22) return null;
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  if (view.getUint16(0, true) !== 0 || view.getUint16(2, true) !== 1) return null;
  // A stored 0 means 256 in the ICO directory entry.
  const width = bytes[6] === 0 ? 256 : bytes[6];
  const height = bytes[7] === 0 ? 256 : bytes[7];
  return [width, height];
}

function svgSize(text: string): [number, number] | null {
  const tag = /<svg\b[^>]*>/i.exec(text)?.[0];
  if (tag === undefined) return null;
  const attr = (name: string): number | null => {
    const raw = new RegExp(`${name}\\s*=\\s*["']([^"']+)["']`, "i").exec(tag)?.[1];
    if (raw === undefined) return null;
    const value = Number.parseFloat(raw);
    return Number.isFinite(value) && value > 0 ? value : null;
  };
  const width = attr("width");
  const height = attr("height");
  if (width !== null && height !== null) return [width, height];
  const box = /viewBox\s*=\s*["']([^"']+)["']/i.exec(tag)?.[1];
  if (box === undefined) return null;
  const parts = box.trim().split(/[\s,]+/).map(Number);
  if (parts.length !== 4 || parts.some((n) => !Number.isFinite(n))) return null;
  const [, , w, h] = parts;
  return w > 0 && h > 0 ? [w, h] : null;
}

function base64Of(bytes: Uint8Array): string {
  let binary = "";
  // Chunks stay under the argument limit of `String.fromCharCode`.
  for (let i = 0; i < bytes.length; i += 0x8000) {
    binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  }
  return btoa(binary);
}

/**
 * Read one picked file into the wire shape, or `null` when it fails the
 * rule (caller shows `ICON_ERROR`). Mime comes from the file name's
 * extension, not from `File.type`, because some browsers report an empty
 * type for `.ico`/`.svg`.
 */
export async function readIconFile(file: File): Promise<IconDraft | null> {
  if (file.size === 0 || file.size > MAX_ICON_BYTES) return null;
  const bytes = bytesOf(await file.arrayBuffer());
  const name = file.name.toLowerCase();
  let mime: string;
  let size: [number, number] | null;
  if (name.endsWith(".svg")) {
    mime = "image/svg+xml";
    size = svgSize(new TextDecoder().decode(bytes));
  } else if (name.endsWith(".png")) {
    mime = "image/png";
    size = pngSize(bytes);
  } else if (name.endsWith(".ico")) {
    mime = "image/x-icon";
    size = icoSize(bytes);
  } else {
    return null;
  }
  if (size === null || size[0] !== size[1]) return null;
  return { mime, data_base64: base64Of(bytes), name: file.name };
}
