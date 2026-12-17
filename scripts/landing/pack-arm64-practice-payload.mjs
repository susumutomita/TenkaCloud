import { createHash } from "node:crypto";
import { constants } from "node:fs";
import { lstat, mkdir, mkdtemp, open, rename, rm, writeFile } from "node:fs/promises";
import { basename, dirname, join, resolve } from "node:path";
// Place in scripts/landing when the corresponding production pack is wired.
import { arm64PayloadFileLimits, arm64PayloadFormat, arm64PayloadPartBytes } from "../../examples/keep-it-cold/practice/arm64-practice-payload.mjs";

const digest = (value) => createHash("sha256").update(value).digest("hex");
const validDigest = (value) => typeof value === "string" && /^[a-f0-9]{64}$/.test(value);

async function copyAsset(path, pin, limit, parts) {
  const input = await open(path, constants.O_RDONLY | constants.O_NOFOLLOW);
  try {
    const info = await input.stat();
    if (!info.isFile() || info.size < 1 || info.size > limit) throw new Error("Invalid ARM64 asset size");
    const whole = createHash("sha256");
    const hashes = [];
    for (let start = 0; start < info.size; start += arm64PayloadPartBytes) {
      const data = Buffer.alloc(Math.min(arm64PayloadPartBytes, info.size - start));
      let read = 0;
      while (read < data.length) {
        const { bytesRead } = await input.read(data, read, data.length - read, start + read);
        if (!bytesRead) throw new Error("ARM64 asset changed during packaging");
        read += bytesRead;
      }
      whole.update(data);
      const hash = digest(data);
      await writeFile(join(parts, hash + ".bin"), data);
      hashes.push(hash);
    }
    if ((await input.stat()).size !== info.size || whole.digest("hex") !== pin) {
      throw new Error("ARM64 asset did not match the independently pinned digest");
    }
    return { bytes: info.size, sha256: pin, parts: hashes };
  } finally {
    await input.close();
  }
}

export async function packArm64PracticePayload(inputs, destination) {
  if (!inputs || Object.keys(inputs).length !== Object.keys(arm64PayloadFileLimits).length ||
      !Object.keys(arm64PayloadFileLimits).every(name => validDigest(inputs[name]?.sha256) && inputs[name]?.path)) {
    throw new Error("All required ARM64 payload files need trusted release digests");
  }
  const output = resolve(destination);
  const present = await lstat(output).catch((error) => {
    if (error.code === "ENOENT") return null;
    throw error;
  });
  if (present) throw new Error("ARM64 payload staging directory must be new");
  const scratch = await mkdtemp(join(dirname(output), "." + basename(output) + "-"));
  try {
    const parts = join(scratch, "parts");
    await mkdir(parts);
    const files = {};
    for (const [name, limit] of Object.entries(arm64PayloadFileLimits)) {
      files[name] = await copyAsset(inputs[name].path, inputs[name].sha256, limit, parts);
    }
    const manifest = Buffer.from(JSON.stringify({ format: arm64PayloadFormat, files }) + "\n");
    await writeFile(join(scratch, "arm64-assets.json"), manifest);
    await rename(scratch, output);
    return { bytes: manifest.length, sha256: digest(manifest) };
  } finally {
    await rm(scratch, { recursive: true, force: true });
  }
}
