import { execFileSync } from "node:child_process";
import { copyFileSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const desktop = fileURLToPath(new URL("../", import.meta.url));
const icons = path.join(desktop, "src-tauri/icons");
const build = path.resolve(desktop, "../../target/icon-build");
const cli = fileURLToPath(import.meta.resolve("@tauri-apps/cli/tauri.js"));
const smallSizes = [16, 24, 32, 48, 64];

function generate(source, folder, sizes = []) {
  const output = path.join(build, folder);
  mkdirSync(output, { recursive: true });
  const flags = sizes.flatMap((size) => ["--png", String(size)]);
  execFileSync(process.execPath, [cli, "icon", path.join(icons, source), "--output", output, ...flags], { stdio: "inherit" });
  return output;
}

const standard = generate("icon.svg", "default");
const linux = generate("icon.svg", "linux", [128, 256, 512]);
const small = generate("icon-small.svg", "small", smallSizes);

for (const name of ["128x128.png", "128x128@2x.png", "icon.icns"]) {
  copyFileSync(path.join(standard, name), path.join(icons, name));
}
for (const size of [32, 128, 256, 512]) {
  const name = `${size}x${size}.png`;
  copyFileSync(path.join(size === 32 ? small : linux, name), path.join(icons, `linux-${name}`));
}
copyFileSync(path.join(small, "32x32.png"), path.join(icons, "32x32.png"));

// An ICO has a six-byte header, a 16-byte directory entry per size, then the images.
// Preserve Tauri's larger images and substitute the small artwork at taskbar sizes.
const original = readFileSync(path.join(standard, "icon.ico"));
const count = original.readUInt16LE(4);
const directory = Buffer.from(original.subarray(0, 6 + 16 * count));
const images = [];
let offset = directory.length;
for (let index = 0; index < count; index++) {
  const entry = 6 + index * 16;
  const size = original[entry] || 256;
  const start = original.readUInt32LE(entry + 12);
  const length = original.readUInt32LE(entry + 8);
  const image = smallSizes.includes(size)
    ? readFileSync(path.join(small, `${size}x${size}.png`))
    : original.subarray(start, start + length);
  directory.writeUInt32LE(image.length, entry + 8);
  directory.writeUInt32LE(offset, entry + 12);
  images.push(image);
  offset += image.length;
}
writeFileSync(path.join(icons, "icon.ico"), Buffer.concat([directory, ...images]));
