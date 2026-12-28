// Rewrites the `name` table of a TrueType/OpenType font to a single standard
// family name, so text systems that group faces by family see every weight as
// one family. Only the name table is replaced; every other table keeps its
// exact bytes. The table directory offsets, checksums and
// `head.checkSumAdjustment` are recomputed.

const HEAD_CHECKSUM_MAGIC = 0xb1b0afba;

function u16(bytes, offset) {
  return (bytes[offset] << 8) | bytes[offset + 1];
}

function u32(bytes, offset) {
  return (
    ((bytes[offset] << 24) |
      (bytes[offset + 1] << 16) |
      (bytes[offset + 2] << 8) |
      bytes[offset + 3]) >>>
    0
  );
}

function writeU16(target, offset, value) {
  target[offset] = (value >>> 8) & 0xff;
  target[offset + 1] = value & 0xff;
}

function writeU32(target, offset, value) {
  target[offset] = (value >>> 24) & 0xff;
  target[offset + 1] = (value >>> 16) & 0xff;
  target[offset + 2] = (value >>> 8) & 0xff;
  target[offset + 3] = value & 0xff;
}

function checksum(bytes) {
  let sum = 0;
  for (let offset = 0; offset < bytes.length; offset += 4) {
    const a = bytes[offset] ?? 0;
    const b = bytes[offset + 1] ?? 0;
    const c = bytes[offset + 2] ?? 0;
    const d = bytes[offset + 3] ?? 0;
    sum = (sum + (((a << 24) | (b << 16) | (c << 8) | d) >>> 0)) >>> 0;
  }
  return sum;
}

/** Directory entries of a font: tag, checksum, offset and length. */
export function tableDirectory(bytes) {
  const count = u16(bytes, 4);
  const tables = [];
  for (let index = 0; index < count; index++) {
    const at = 12 + index * 16;
    const tag = String.fromCharCode(bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]);
    tables.push({
      tag,
      checksum: u32(bytes, at + 4),
      offset: u32(bytes, at + 8),
      length: u32(bytes, at + 12),
    });
  }
  return tables;
}

function decodeName(bytes, platform) {
  if (platform === 0 || platform === 3) {
    let text = "";
    for (let index = 0; index + 1 < bytes.length; index += 2) {
      text += String.fromCharCode((bytes[index] << 8) | bytes[index + 1]);
    }
    return text;
  }
  return String.fromCharCode(...bytes);
}

function encodeName(text, platform) {
  if (platform === 0 || platform === 3) {
    const out = new Uint8Array(text.length * 2);
    for (let index = 0; index < text.length; index++) {
      const unit = text.charCodeAt(index);
      out[index * 2] = (unit >>> 8) & 0xff;
      out[index * 2 + 1] = unit & 0xff;
    }
    return out;
  }
  const out = new Uint8Array(text.length);
  for (let index = 0; index < text.length; index++) out[index] = text.charCodeAt(index) & 0xff;
  return out;
}

/** Decoded name records of a font's `name` table. */
export function readNames(bytes) {
  const table = tableDirectory(bytes).find((entry) => entry.tag === "name");
  if (!table) throw Error("font has no name table");
  const data = bytes.subarray(table.offset, table.offset + table.length);
  const count = u16(data, 2);
  const storage = u16(data, 4);
  const records = [];
  for (let index = 0; index < count; index++) {
    const at = 6 + index * 12;
    const platform = u16(data, at);
    const length = u16(data, at + 8);
    const offset = storage + u16(data, at + 10);
    records.push({
      platform,
      encoding: u16(data, at + 2),
      language: u16(data, at + 4),
      nameId: u16(data, at + 6),
      text: decodeName(data.subarray(offset, offset + length), platform),
    });
  }
  return records;
}

function buildNameTable(records) {
  const sorted = [...records].sort(
    (a, b) =>
      a.platform - b.platform ||
      a.encoding - b.encoding ||
      a.language - b.language ||
      a.nameId - b.nameId,
  );
  const header = 6 + sorted.length * 12;
  let storageLength = 0;
  for (const record of sorted) storageLength += record.bytes.length;
  const data = new Uint8Array(header + storageLength);
  writeU16(data, 0, 0);
  writeU16(data, 2, sorted.length);
  writeU16(data, 4, header);
  let stringOffset = header;
  sorted.forEach((record, index) => {
    const at = 6 + index * 12;
    writeU16(data, at, record.platform);
    writeU16(data, at + 2, record.encoding);
    writeU16(data, at + 4, record.language);
    writeU16(data, at + 6, record.nameId);
    writeU16(data, at + 8, record.bytes.length);
    writeU16(data, at + 10, stringOffset - header);
    data.set(record.bytes, stringOffset);
    stringOffset += record.bytes.length;
  });
  return data;
}

/**
 * Returns a copy of `bytes` whose name table has the standard family and
 * subfamily names for every platform record group. `family` and `subfamily`
 * are e.g. "Freesentation" and "Regular". Records with other name IDs keep
 * their text; the trademark (ID 7) and everything else are untouched.
 */
export function normalizeNameTable(bytes, { family, subfamily }) {
  const values = new Map([
    [1, family],
    [2, subfamily],
    [4, `${family} ${subfamily}`],
    [6, `${family}-${subfamily}`],
    [16, family],
    [17, subfamily],
    [21, family],
    [22, subfamily],
  ]);
  const original = readNames(bytes);
  const records = original.map((record) => {
    const text = values.has(record.nameId) ? values.get(record.nameId) : record.text;
    return {
      platform: record.platform,
      encoding: record.encoding,
      language: record.language,
      nameId: record.nameId,
      bytes: encodeName(text, record.platform),
    };
  });
  // Each platform/encoding/language group claims a complete set of family and
  // PostScript names, so every locale sees the same family and weight.
  const groups = new Map();
  for (const record of records) {
    const key = `${record.platform}:${record.encoding}:${record.language}`;
    if (!groups.has(key)) groups.set(key, { template: record, seen: new Set() });
    groups.get(key).seen.add(record.nameId);
  }
  for (const { template, seen } of groups.values()) {
    if (!seen.has(1)) continue;
    const required = [2, 4, 6, 16, 17];
    if (seen.has(21) || seen.has(22)) required.push(21, 22);
    for (const nameId of required) {
      if (seen.has(nameId)) continue;
      records.push({
        platform: template.platform,
        encoding: template.encoding,
        language: template.language,
        nameId,
        bytes: encodeName(values.get(nameId), template.platform),
      });
      seen.add(nameId);
    }
  }
  const nameTable = buildNameTable(records);
  return rebuild(bytes, nameTable);
}

function rebuild(bytes, nameTable) {
  const source = tableDirectory(bytes);
  const entries = source.map((entry) => {
    if (entry.tag === "name") return { ...entry, data: nameTable };
    const data = bytes.subarray(entry.offset, entry.offset + entry.length);
    if (entry.tag === "head") {
      // The whole-font checksum is computed with this field zeroed.
      const zeroed = new Uint8Array(data);
      writeU32(zeroed, 8, 0);
      return { ...entry, data: zeroed };
    }
    return { ...entry, data };
  });
  const count = entries.length;
  let offset = 12 + count * 16;
  const placed = entries.map((entry) => {
    const start = offset;
    const padded = (entry.data.length + 3) & ~3;
    offset += padded;
    return { ...entry, offset: start };
  });
  const out = new Uint8Array(offset);
  out.set(bytes.subarray(0, 12), 0);
  placed.forEach((entry, index) => {
    const at = 12 + index * 16;
    const tag = entry.tag;
    for (let i = 0; i < 4; i++) out[at + i] = tag.charCodeAt(i);
    writeU32(out, at + 8, entry.offset);
    writeU32(out, at + 12, entry.data.length);
    out.set(entry.data, entry.offset);
    let sum;
    sum = checksum(entry.data);
    writeU32(out, at + 4, sum);
  });
  const head = placed.find((entry) => entry.tag === "head");
  if (!head) throw Error("font has no head table");
  const adjustment = (HEAD_CHECKSUM_MAGIC - checksum(out)) >>> 0;
  writeU32(out, head.offset + 8, adjustment);
  return out;
}
