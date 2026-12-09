// Assembles resources/icons/icon.ico from the PNG frames in
// resources/icons/logo-<size>.png, one frame per size, and writes
// resources/icons/32x32.png from the 32 px frame. The frames are the icon's
// own pixel masters (the logo draws its sizes from them too), so nothing is
// rasterized here.
// Usage: node scripts/icons.mjs

import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const icons = join(dirname(fileURLToPath(import.meta.url)), "..", "resources", "icons");
// Every size the .ico carries. The taskbar asks for 24 px per 100 % of scaling
// (24, 30, 36, 42, 48 at 100–200 %), small icons for 16 px per 100 % (16, 20, 24, 32).
const ICO_SIZES = [16, 20, 24, 30, 32, 36, 40, 42, 48, 64, 256];
const PNG_OUTPUTS = { "32x32.png": 32 };
const PNG_SIGNATURE = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);

/** The PNG bytes of the frame for a size, checked to be a PNG of exactly that size. */
function frame(size) {
  const bytes = readFileSync(join(icons, `logo-${size}.png`));
  const declaredWidth = bytes.length >= 24 ? bytes.readUInt32BE(16) : 0;
  const declaredHeight = bytes.length >= 24 ? bytes.readUInt32BE(20) : 0;
  if (!bytes.subarray(0, 8).equals(PNG_SIGNATURE) || declaredWidth !== size || declaredHeight !== size) {
    throw new Error(`logo-${size}.png 는 ${size}×${size} PNG가 아닙니다.`);
  }
  return bytes;
}

/** An .ico whose frames are PNGs (Windows Vista and later read them at any size). */
function ico(frames) {
  const header = Buffer.alloc(6 + frames.length * 16);
  header.writeUInt16LE(0, 0);
  header.writeUInt16LE(1, 2);
  header.writeUInt16LE(frames.length, 4);
  let offset = header.length;
  frames.forEach(([size, png], i) => {
    const entry = 6 + i * 16;
    header.writeUInt8(size >= 256 ? 0 : size, entry);
    header.writeUInt8(size >= 256 ? 0 : size, entry + 1);
    header.writeUInt16LE(1, entry + 4);
    header.writeUInt16LE(32, entry + 6);
    header.writeUInt32LE(png.length, entry + 8);
    header.writeUInt32LE(offset, entry + 12);
    offset += png.length;
  });
  return Buffer.concat([header, ...frames.map(([, png]) => png)]);
}

for (const [name, size] of Object.entries(PNG_OUTPUTS)) {
  const png = frame(size);
  writeFileSync(join(icons, name), png);
  console.log(`${name.padEnd(16)} ${size}×${size}  ${png.length} B`);
}
const icon = ico(ICO_SIZES.map((size) => [size, frame(size)]));
writeFileSync(join(icons, "icon.ico"), icon);
console.log(`${"icon.ico".padEnd(16)} ${ICO_SIZES.join(", ")}  ${icon.length} B`);
