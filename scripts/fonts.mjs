// Packs the two font families shipped in goodgood-document.
// `pack` reads the unmodified font files from a directory, checks each against
// the source SHA-256 recorded here, normalizes the Freesentation name table so
// its three weights form one family, and writes brotli-compressed copies into
// the crate. `--check` unpacks the copies in the crate and checks them against
// the bundled SHA-256 recorded here, so it needs no source files.
// Usage: node scripts/fonts.mjs pack <directory> | --check

import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { brotliCompressSync, brotliDecompressSync, constants } from "node:zlib";
import { normalizeNameTable } from "./lib/font-name.mjs";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const target = join(root, "crates", "goodgood-document", "fonts");

/** Source files and the bytes written to the crate; a changed font is a new entry. */
const fonts = [
  {
    file: "Pretendard-Regular.ttf",
    from: "npm pretendard@1.3.9, dist/public/static/alternative",
    sourceSha256: "6d0af5258997aec7354a6e340fc2325ba321c410ca48b3af858c8c3d6e92a324",
    sha256: "6d0af5258997aec7354a6e340fc2325ba321c410ca48b3af858c8c3d6e92a324",
  },
  {
    file: "Pretendard-Medium.ttf",
    from: "npm pretendard@1.3.9, dist/public/static/alternative",
    sourceSha256: "3bae579377eb8e9ac412cb4809ebc3de1d956ed75995c1e346f0c1311053f4e2",
    sha256: "3bae579377eb8e9ac412cb4809ebc3de1d956ed75995c1e346f0c1311053f4e2",
  },
  {
    file: "Pretendard-Bold.ttf",
    from: "npm pretendard@1.3.9, dist/public/static/alternative",
    sourceSha256: "c16b88c670d23e83fa1170c954cbc4822d3b8dad3c3cde15d798a94b43d97985",
    sha256: "c16b88c670d23e83fa1170c954cbc4822d3b8dad3c3cde15d798a94b43d97985",
  },
  {
    file: "Freesentation-4Regular.ttf",
    from: "github Freesentation/freesentation, Freesentation-2.001.zip",
    sourceSha256: "0d5e767d3c40e449462fa5e6cbe40c03e1031e4a955acb45087ad341ecad1dc1",
    sha256: "656d764a55114dac9f147cbfc022c7de72cc8695362f22faaf7eae2bbfc99f0d",
    normalize: { family: "Freesentation", subfamily: "Regular" },
  },
  {
    file: "Freesentation-5Medium.ttf",
    from: "github Freesentation/freesentation, Freesentation-2.001.zip",
    sourceSha256: "760568d7466b59c9aa21db4c44b7c1aab7a2369080220d4142c4a5b0de0bf4fc",
    sha256: "1192c0b9e72dafbc670689707a5b2d04a4ff1388bc063fde76013d8d18ae137c",
    normalize: { family: "Freesentation", subfamily: "Medium" },
  },
  {
    file: "Freesentation-7Bold.ttf",
    from: "github Freesentation/freesentation, Freesentation-2.001.zip",
    sourceSha256: "5761148fd2b30ffd516fb78fea58b5b6ef73b3ad7245efd00ae4e5ca23a33509",
    sha256: "f7785062271da803e59cff7f92b6080a6d0c8a4fe85868c0c7730580497a7140",
    normalize: { family: "Freesentation", subfamily: "Bold" },
  },
];

const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");

function fail(message) {
  console.error(`[오류] ${message}`);
  process.exit(1);
}

function pack(directory) {
  if (!directory) fail("pack needs the directory with the font files");
  for (const font of fonts) {
    const raw = readFileSync(join(directory, font.file));
    const sourceDigest = sha256(raw);
    if (sourceDigest !== font.sourceSha256)
      fail(`${font.file}: SHA-256 ${sourceDigest} is not the recorded source file`);
    const bytes = font.normalize ? normalizeNameTable(raw, font.normalize) : raw;
    const digest = sha256(bytes);
    if (digest !== font.sha256)
      fail(`${font.file}: bundled SHA-256 ${digest} is not the recorded file`);
    const packed = brotliCompressSync(bytes, {
      params: {
        [constants.BROTLI_PARAM_QUALITY]: 11,
        [constants.BROTLI_PARAM_MODE]: constants.BROTLI_MODE_GENERIC,
        [constants.BROTLI_PARAM_SIZE_HINT]: bytes.length,
      },
    });
    writeFileSync(join(target, `${font.file}.br`), packed);
    console.log(`${font.file}: ${bytes.length} → ${packed.length} 바이트`);
  }
}

function check() {
  for (const font of fonts) {
    if (!font.sha256) fail(`${font.file}: no bundled SHA-256 recorded`);
    const raw = brotliDecompressSync(readFileSync(join(target, `${font.file}.br`)));
    const digest = sha256(raw);
    if (digest !== font.sha256) fail(`${font.file}.br unpacks to SHA-256 ${digest}`);
  }
  console.log(`[통과] 글꼴 ${fonts.length}개가 기록된 번들과 같습니다`);
}

const [command, argument] = process.argv.slice(2);
if (command === "pack") pack(argument);
else if (command === "--check") check();
else fail("usage: node scripts/fonts.mjs pack <directory> | --check");
