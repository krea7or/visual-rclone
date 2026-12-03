#!/usr/bin/env node
// Places the rclone binary that the installer ships with in src-tauri/binaries/,
// named the way Tauri expects for a sidecar: rclone-<target-triple>[.exe].
//
//   node scripts/fetch-rclone.mjs                         # host target, official release
//   node scripts/fetch-rclone.mjs x86_64-pc-windows-msvc  # another target
//   node scripts/fetch-rclone.mjs --local                 # copy the rclone already installed (dev builds)
//
// Downloads come from downloads.rclone.org and are checked against its SHA256SUMS.

import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const pkg = JSON.parse(readFileSync(join(root, "package.json"), "utf8"));
const version = process.env.RCLONE_VERSION ?? pkg.config.rcloneVersion;

const TARGETS = {
  "aarch64-apple-darwin": ["osx", "arm64"],
  "x86_64-apple-darwin": ["osx", "amd64"],
  "x86_64-pc-windows-msvc": ["windows", "amd64"],
  "aarch64-pc-windows-msvc": ["windows", "arm64"],
  "x86_64-unknown-linux-gnu": ["linux", "amd64"],
  "aarch64-unknown-linux-gnu": ["linux", "arm64"],
};

function hostTriple() {
  const out = execFileSync("rustc", ["-vV"], { encoding: "utf8" });
  return out.match(/^host: (.+)$/m)[1].trim();
}

const args = process.argv.slice(2);
const local = args.includes("--local");
const triple = args.find((a) => !a.startsWith("--")) ?? hostTriple();
if (!TARGETS[triple]) {
  console.error(`Destino no soportado: ${triple}. Opciones: ${Object.keys(TARGETS).join(", ")}`);
  process.exit(1);
}
const [os, arch] = TARGETS[triple];
const exe = os === "windows" ? ".exe" : "";
const outDir = join(root, "src-tauri", "binaries");
const out = join(outDir, `rclone-${triple}${exe}`);
mkdirSync(outDir, { recursive: true });

if (local) {
  const which = process.platform === "win32" ? "where" : "which";
  const src = execFileSync(which, ["rclone"], { encoding: "utf8" }).split(/\r?\n/)[0].trim();
  copyFileSync(src, out);
  chmodSync(out, 0o755);
  console.log(`Copiado ${src} -> ${out}`);
  process.exit(0);
}

async function get(url) {
  const res = await fetch(url);
  if (!res.ok) throw new Error(`${url}: HTTP ${res.status}`);
  return Buffer.from(await res.arrayBuffer());
}

const base = `https://downloads.rclone.org/v${version}`;
const zipName = `rclone-v${version}-${os}-${arch}.zip`;
console.log(`Descargando ${zipName}…`);
const [zip, sums] = await Promise.all([get(`${base}/${zipName}`), get(`${base}/SHA256SUMS`)]);

const expected = sums
  .toString("utf8")
  .split("\n")
  .map((l) => l.trim().split(/\s+/))
  .find(([, name]) => name === zipName)?.[0];
const actual = createHash("sha256").update(zip).digest("hex");
if (!expected || expected !== actual) {
  console.error(`La suma SHA-256 no coincide para ${zipName} (esperada ${expected}, obtenida ${actual}).`);
  process.exit(1);
}

const work = mkdtempSync(join(tmpdir(), "rclone-"));
try {
  const zipPath = join(work, zipName);
  writeFileSync(zipPath, zip);
  // bsdtar reads zip files on macOS and Windows 10+; Linux runners have unzip.
  if (process.platform === "linux") execFileSync("unzip", ["-q", zipPath, "-d", work]);
  else execFileSync("tar", ["-xf", zipPath, "-C", work]);
  const folder = readdirSync(work).find((n) => n.startsWith("rclone-") && !n.endsWith(".zip"));
  const bin = join(work, folder, `rclone${exe}`);
  if (!existsSync(bin)) throw new Error(`No se encontró rclone${exe} dentro de ${zipName}`);
  copyFileSync(bin, out);
  chmodSync(out, 0o755);
  console.log(`rclone ${version} (${triple}) verificado -> ${out}`);
} finally {
  rmSync(work, { recursive: true, force: true });
}
