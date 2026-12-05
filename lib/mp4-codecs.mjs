// Derive the RFC 6381 codec strings ("avc1.640028", "hvc1.1.6.L120.90", "mp4a.40.2") from an
// fMP4 init segment, so the browser's MediaSource can be told exactly what it is about to receive.

const CONTAINERS = new Set(["moov", "trak", "mdia", "minf", "stbl"]);

/** Iterate the boxes in buf[start, end). */
function* boxes(buf, start, end) {
  let off = start;
  while (off + 8 <= end) {
    let size = buf.readUInt32BE(off);
    const type = buf.toString("latin1", off + 4, off + 8);
    let header = 8;
    if (size === 1) {
      size = Number(buf.readBigUInt64BE(off + 8));
      header = 16;
    } else if (size === 0) {
      size = end - off;
    }
    if (size < header || off + size > end) return;
    yield { type, start: off, body: off + header, end: off + size };
    off += size;
  }
}

/** Find the sample-entry boxes inside stsd (avc1/hvc1/hev1/mp4a…). */
function sampleEntries(buf) {
  const found = [];
  const walk = (start, end) => {
    for (const b of boxes(buf, start, end)) {
      if (CONTAINERS.has(b.type)) walk(b.body, b.end);
      else if (b.type === "stsd") {
        // full box: version/flags (4) + entry_count (4)
        for (const e of boxes(buf, b.body + 8, b.end)) found.push(e);
      }
    }
  };
  for (const top of boxes(buf, 0, buf.length)) if (top.type === "moov") walk(top.body, top.end);
  return found;
}

const hex2 = (n) => n.toString(16).padStart(2, "0").toUpperCase();

function reverseBits32(v) {
  let r = 0;
  for (let i = 0; i < 32; i++) {
    r = (r << 1) | (v & 1);
    v >>>= 1;
  }
  return r >>> 0;
}

function avcCodec(entryType, buf, entry) {
  // Visual sample entry: 8 header + 78 bytes of fields, then child boxes.
  for (const c of boxes(buf, entry.body + 78, entry.end)) {
    if (c.type === "avcC") {
      const p = c.body;
      return `${entryType}.${hex2(buf[p + 1])}${hex2(buf[p + 2])}${hex2(buf[p + 3])}`;
    }
  }
  return entryType;
}

function hevcCodec(entryType, buf, entry) {
  for (const c of boxes(buf, entry.body + 78, entry.end)) {
    if (c.type !== "hvcC") continue;
    const p = c.body;
    const b1 = buf[p + 1];
    const space = ["", "A", "B", "C"][b1 >> 6];
    const tier = (b1 >> 5) & 1 ? "H" : "L";
    const profile = b1 & 0x1f;
    const compat = reverseBits32(buf.readUInt32BE(p + 2)).toString(16).toUpperCase();
    const level = buf[p + 12];
    const constraints = [];
    for (let i = 0; i < 6; i++) constraints.push(buf[p + 6 + i]);
    while (constraints.length && constraints[constraints.length - 1] === 0) constraints.pop();
    const parts = [entryType, `${space}${profile}`, compat, `${tier}${level}`];
    for (const x of constraints) parts.push(x.toString(16).toUpperCase());
    return parts.join(".");
  }
  return entryType;
}

/** Read an MPEG-4 descriptor header (tag + variable-length size). */
function descriptor(buf, off) {
  const tag = buf[off++];
  let size = 0;
  for (let i = 0; i < 4; i++) {
    const b = buf[off++];
    size = (size << 7) | (b & 0x7f);
    if (!(b & 0x80)) break;
  }
  return { tag, body: off, end: off + size };
}

function aacCodec(buf, entry) {
  // Audio sample entry: 8 header + 20 bytes of fields, then child boxes.
  for (const c of boxes(buf, entry.body + 20, entry.end)) {
    if (c.type !== "esds") continue;
    try {
      const es = descriptor(buf, c.body + 4); // skip version/flags
      if (es.tag !== 0x03) break;
      let off = es.body + 2; // ES_ID
      const flags = buf[off++];
      if (flags & 0x80) off += 2; // streamDependenceFlag
      if (flags & 0x40) off += 1 + buf[off]; // URL_Flag
      if (flags & 0x20) off += 2; // OCRstreamFlag
      const dc = descriptor(buf, off);
      if (dc.tag !== 0x04) break;
      const oti = buf[dc.body];
      const dsi = descriptor(buf, dc.body + 13);
      if (dsi.tag !== 0x05) return `mp4a.${hex2(oti).toLowerCase()}`;
      let aot = buf[dsi.body] >> 3;
      if (aot === 31) aot = 32 + (((buf[dsi.body] & 7) << 3) | (buf[dsi.body + 1] >> 5));
      return `mp4a.${hex2(oti).toLowerCase()}.${aot}`;
    } catch {
      break;
    }
  }
  return "mp4a.40.2";
}

/**
 * eufy cameras change resolution mid-stream (e.g. 3840x2160 → 2304x1296 → 3840x2160), carrying the
 * new parameter sets in-band. The SDK's init segment uses the `hvc1`/`avc1` sample entry, which tells
 * the decoder parameter sets only live in the init segment — so browsers cope badly with the change.
 * Re-tag as `hev1`/`avc3` (parameter sets may be in-band) and raise the declared level to 5.1 so the
 * decoder is configured for the largest geometry the camera may switch to. Returns a patched copy.
 *
 * @param {Buffer} init
 * @returns {Buffer}
 */
export function allowInBandParameterSets(init) {
  const out = Buffer.from(init);
  for (const e of sampleEntries(out)) {
    if (e.type === "hvc1") {
      out.write("hev1", e.start + 4, "latin1");
      for (const c of boxes(out, e.body + 78, e.end)) {
        if (c.type === "hvcC" && out[c.body + 12] < 153) out[c.body + 12] = 153;
      }
    } else if (e.type === "avc1") {
      out.write("avc3", e.start + 4, "latin1");
      for (const c of boxes(out, e.body + 78, e.end)) {
        if (c.type === "avcC" && out[c.body + 3] < 51) out[c.body + 3] = 51;
      }
    }
  }
  return out;
}

/**
 * @param {Buffer} init fMP4 init segment (ftyp+moov)
 * @returns {{ video?: string, audio?: string }}
 */
export function codecsFromInit(init) {
  const out = {};
  for (const e of sampleEntries(init)) {
    if (e.type === "avc1" || e.type === "avc3") out.video = avcCodec(e.type, init, e);
    else if (e.type === "hvc1" || e.type === "hev1") out.video = hevcCodec(e.type, init, e);
    else if (e.type === "mp4a") out.audio = aacCodec(init, e);
  }
  return out;
}
