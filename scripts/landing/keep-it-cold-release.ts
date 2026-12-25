import { createHash } from "node:crypto";
import {
  existsSync,
  lstatSync,
  mkdirSync,
  readFileSync,
  realpathSync,
  writeFileSync,
} from "node:fs";
import { join, resolve } from "node:path";

const partPattern = /^corresponding-sources\.part-\d{2}$/;
const digestPattern = /^[a-f0-9]{64}$/;
const archiveName = "corresponding-sources.tar.gz";
const maxParts = 16;
const maxPartBytes = 20 * 2 ** 20;

function regular(root: string, name: string, limit: number) {
  const file = join(root, name);
  const stat = lstatSync(file);
  if (realpathSync(file) !== file || !stat.isFile() || stat.size < 1 || stat.size > limit) {
    throw new Error(`Invalid Keep It Cold source distribution file: ${name}`);
  }
  return readFileSync(file);
}

function checksums(content: string) {
  return content
    .trim()
    .split("\n")
    .map((line) => {
      const [hash, name, ...extra] = line.trim().split(/\s+/);
      if (!hash || !digestPattern.test(hash) || !name || extra.length > 0)
        throw new Error("Invalid Keep It Cold source distribution checksum");
      return { hash, name };
    });
}

export function readPracticeSources(directory: string) {
  if (!existsSync(directory))
    throw new Error("Keep It Cold runtime requires its corresponding sources");
  const root = resolve(directory);
  if (realpathSync(root) !== root)
    throw new Error("Keep It Cold source distribution cannot use symlinks");
  const entries = regular(root, "SHA256SUMS.parts", 4096);
  const archive = regular(root, "SHA256SUMS.archive", 256);
  const parts = checksums(entries.toString("utf8"));
  const merged = checksums(archive.toString("utf8"));
  const archiveEntry = merged[0];
  if (parts.length > maxParts || merged.length !== 1 || archiveEntry?.name !== archiveName)
    throw new Error("Invalid Keep It Cold source distribution manifest");
  const aggregate = createHash("sha256");
  const staged = parts.map(({ hash, name }, index) => {
    if (
      !partPattern.test(name) ||
      name !== `corresponding-sources.part-${String(index).padStart(2, "0")}`
    )
      throw new Error("Keep It Cold source distribution parts must be consecutive and in order");
    const bytes = regular(root, name, maxPartBytes);
    if (createHash("sha256").update(bytes).digest("hex") !== hash)
      throw new Error(`Keep It Cold source distribution checksum mismatch: ${name}`);
    aggregate.update(bytes);
    return { name, bytes };
  });
  if (aggregate.digest("hex") !== archiveEntry.hash)
    throw new Error("Keep It Cold source distribution archive checksum mismatch");
  return { parts: staged, entries, archive, sha256: archiveEntry.hash };
}

export function writePracticeSources(
  destination: string,
  sources: ReturnType<typeof readPracticeSources>,
  workspace?: { id: string; sha256: string },
  { arm64 = false, licenses = "" }: { arm64?: boolean; licenses?: string } = {},
) {
  mkdirSync(destination, { recursive: true });
  const links = sources.parts.map(({ name, bytes }) => {
    writeFileSync(join(destination, name), bytes);
    return `<li><a href="${name}" download>${name}</a> (${bytes.length} bytes)</li>`;
  });
  writeFileSync(join(destination, "SHA256SUMS.parts"), sources.entries);
  writeFileSync(join(destination, "SHA256SUMS.archive"), sources.archive);
  const arm64Link = arm64
    ? '<p><a href="./arm64/">64 ビット版（ARM64）の対応ソース</a></p><h2>従来版の対応ソース</h2>'
    : "";
  const consoleSource =
    workspace && /^[a-f0-9]{20}$/.test(workspace.id) && digestPattern.test(workspace.sha256)
      ? `<h2>組み込みコンソールと演習用ログの追加ソース</h2><p><a href="../practice/${workspace.id}/console-integration-source.tar.gz" download>統合コード、ゲストツール、パッチ</a> (SHA-256: <code>${workspace.sha256}</code>)。元の Simulator ソースは上記の分割ファイルに含まれます。</p>`
      : "";
  writeFileSync(
    join(destination, "index.html"),
    `<!doctype html><html lang="ja"><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>Keep It Cold: 対応ソース</title><main><h1>冷蔵庫を守れ：対応ソース</h1>${arm64Link}<p>分割ファイルを同じフォルダに保存し、下の順番で結合してください。</p><p lang="en">Corresponding source code. Save the parts in one folder and join them in this order.</p><ol>${links.join("")}</ol><p><a href="SHA256SUMS.parts" download>分割ファイルの SHA-256</a> / <a href="SHA256SUMS.archive" download>結合後の SHA-256</a></p><pre>cat corresponding-sources.part-* &gt; corresponding-sources.tar.gz\nsha256sum -c SHA256SUMS.archive\ntar -xzf corresponding-sources.tar.gz</pre>${consoleSource}${licenses}</main></html>\n`,
  );
}
