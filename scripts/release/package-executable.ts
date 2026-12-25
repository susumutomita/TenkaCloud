import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { gunzipSync } from "node:zlib";
import { needsLoader } from "./executable-format";
import { bundled, type Component, crates, licenseTexts, notices } from "./executable-notices";

const ROOT = fileURLToPath(new URL("../../", import.meta.url));
const SYSTEMS: Partial<Record<NodeJS.Platform, string>> = { linux: "linux", darwin: "macos" };
const MUSL = "Copyright © 2005-2020 Rich Felker, et al.";

function run(command: string, args: string[], cwd = ROOT): string {
  return execFileSync(command, args, { cwd, encoding: "utf8", maxBuffer: 1 << 28 }).trim();
}

/** The release that the executable says it is. Refuses one that would not start elsewhere. */
function release(executable: string): string {
  const said = run(executable, ["--version"]);
  const named = /^tenkacloud (v\d+\.\d+\.\d+|unreleased),/u.exec(said)?.[1];
  if (!named) throw new Error(`The executable says "${said}", which names no release.`);
  // Linked to a C library, it would only start where that library is at least as new as here.
  if (process.platform === "linux" && needsLoader(readFileSync(executable)))
    throw new Error("The executable needs shared libraries. Run make tenkacloud.");
  return named;
}

function components(sysroot: string): Component[] {
  const host = /^host: (.+)$/mu.exec(run("rustc", ["-vV"], join(ROOT, "rust")))?.[1];
  if (!host) throw new Error("rustc names no host.");
  // What make tenkacloud builds for.
  const target = host.replace(/-linux-gnu$/u, "-linux-musl");
  const filters = [target, "wasm32-unknown-unknown"].flatMap((each) => ["--filter-platform", each]);
  const metadata = run(
    "cargo",
    ["metadata", "--format-version", "1", "--locked", ...filters],
    join(ROOT, "rust"),
  );
  const interfaces = ["application-admin-console", "participant-portal"].flatMap((app) =>
    bundled(
      JSON.parse(
        readFileSync(
          join(ROOT, ".tenkacloud/host-build", app, "third-party-licenses.json"),
          "utf8",
        ),
      ),
    ),
  );
  const swagger = join(ROOT, "node_modules/swagger-ui-dist");
  const { version, license } = JSON.parse(readFileSync(join(swagger, "package.json"), "utf8"));
  const reference = { name: `swagger-ui-dist ${version}`, license, origin: "" };
  // Cloudscape's styles carry the font, but its package does not say so.
  const font = {
    name: "Open Sans",
    license: "OFL-1.1",
    origin: "https://github.com/googlefonts/opensans",
    texts: [
      readFileSync(
        join(ROOT, "scripts/release/console-font-notices/Open-Sans-OFL-1.1.txt"),
        "utf8",
      ),
    ],
  };
  const permission = readFileSync(join(sysroot, "share/doc/rust/licenses/MIT.txt"), "utf8");
  const musl = { name: "musl", license: "MIT", origin: "https://musl.libc.org" };
  return [
    ...crates(JSON.parse(metadata), ["tenkacloud", "tenkacloud-portal", "tenkacloud-worker"]),
    ...interfaces,
    font,
    { ...reference, texts: licenseTexts(swagger) },
    ...(process.platform === "linux" ? [{ ...musl, texts: [`${MUSL}\n\n${permission}`] }] : []),
  ];
}

/** Packs the executable with the licenses of what it contains, and writes the checksum. */
function pack(executable: string, output: string): string {
  const system = SYSTEMS[process.platform];
  if (!system) throw new Error(`TenkaCloud does not run on ${process.platform}.`);
  const sysroot = run("rustc", ["--print", "sysroot"], join(ROOT, "rust"));
  const name = `tenkacloud-${release(executable)}-${system}-${process.arch}`;
  const work = mkdtempSync(join(tmpdir(), "tenkacloud-package-"));
  try {
    const directory = join(work, name);
    mkdirSync(directory);
    copyFileSync(executable, join(directory, "tenkacloud"));
    copyFileSync(join(ROOT, "LICENSE"), join(directory, "LICENSE"));
    writeFileSync(join(directory, "THIRD-PARTY-NOTICES.txt"), notices(components(sysroot)));
    const python = readFileSync(join(ROOT, "rust/crates/python/assets/notices.txt.gz"));
    writeFileSync(join(directory, "PYTHON-NOTICES.txt"), gunzipSync(python));
    copyFileSync(
      join(sysroot, "share/doc/rust/COPYRIGHT-library.html"),
      join(directory, "RUST-STANDARD-LIBRARY-NOTICES.html"),
    );
    mkdirSync(output, { recursive: true });
    const archive = join(output, `${name}.tar.gz`);
    run("tar", ["-czf", archive, "-C", work, name]);
    const digest = createHash("sha256").update(readFileSync(archive)).digest("hex");
    writeFileSync(`${archive}.sha256`, `${digest}  ${basename(archive)}\n`);
    return archive;
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
}

const [executable, output, ...rest] = process.argv.slice(2);
if (!executable || !output || rest.length > 0) {
  console.error("Usage: package-executable.ts <executable> <output directory>");
  process.exitCode = 2;
} else {
  console.log(pack(resolve(executable), resolve(output)));
}
