import { createHash } from "node:crypto";
import { mkdir, mkdtemp, open, rename, rm, writeFile } from "node:fs/promises";
import { basename, dirname, join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

const partBytes = 4 * 1024 * 1024;
const diskLimit = 1024 * 1024 * 1024;
const sha256 = (data) => createHash("sha256").update(data).digest("hex");

async function splitDisk(input, size, parts, whole) {
  const hashes = [];
  for (let offset = 0; offset < size; offset += partBytes) {
    const expected = Math.min(partBytes, size - offset);
    const buffer = Buffer.alloc(expected);
    let copied = 0;
    while (copied < expected) {
      const result = await input.read(buffer, copied, expected - copied, offset + copied);
      if (result.bytesRead === 0) throw new Error("ARM64 disk changed during packaging");
      copied += result.bytesRead;
    }
    whole.update(buffer);
    const hash = sha256(buffer);
    await writeFile(join(parts, hash + ".part"), buffer);
    hashes.push(hash);
  }
  return hashes;
}

// Publish to a fresh staging directory. The expected digest must come from the
// selected release rather than from a download just made by this script.
export async function packArm64Disk(source, expectedSha256, outputDir) {
  if (!/^[a-f0-9]{64}$/.test(expectedSha256)) throw new TypeError("Expected the pinned disk SHA-256");
  const output = resolve(outputDir);
  const input = await open(source, "r");
  let work;
  try {
    const info = await input.stat();
    if (!info.isFile() || info.size < 1 || info.size > diskLimit) throw new Error("Invalid ARM64 disk size");
    work = await mkdtemp(join(dirname(output), "." + basename(output) + "-"));
    const assets = join(work, "keep-it-cold");
    const parts = join(assets, "arm64-parts");
    await mkdir(parts, { recursive: true });
    const whole = createHash("sha256");
    const hashes = await splitDisk(input, info.size, parts, whole);
    if ((await input.stat()).size !== info.size || whole.digest("hex") !== expectedSha256) {
      throw new Error("ARM64 disk does not match the pinned release SHA-256");
    }
    await writeFile(join(assets, "arm64-disk-manifest.json"), JSON.stringify({ byteLength: info.size, hashes }) + "\n");
    await rename(work, output);
    return { byteLength: info.size, partCount: hashes.length };
  } finally {
    await input.close();
    if (work) await rm(work, { recursive: true, force: true });
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  const [source, expected, destination] = process.argv.slice(2);
  if (process.argv.length !== 5) {
    throw new Error("Usage: node pack-arm64-disk.mjs SOURCE PINNED_SHA256 NEW_STAGE_DIR");
  }
  const result = await packArm64Disk(source, expected, destination);
  process.stdout.write(JSON.stringify(result) + "\n");
}
