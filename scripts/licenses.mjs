// Writes THIRD_PARTY_LICENSES.txt: every Rust crate in the Windows build plus
// the npm runtime dependency, with the license texts they ship.
import { execFileSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";

const meta = JSON.parse(
  execFileSync(
    "cargo",
    ["metadata", "--manifest-path", "src-tauri/Cargo.toml", "--format-version", "1", "--filter-platform", "x86_64-pc-windows-msvc"],
    { maxBuffer: 1 << 28, encoding: "utf8" },
  ),
);
const packages = meta.packages
  .filter((p) => p.source)
  .map((p) => ({ name: p.name, version: p.version, license: p.license ?? "see repository", url: p.repository ?? "", dir: dirname(p.manifest_path) }));
const api = JSON.parse(readFileSync("node_modules/@tauri-apps/api/package.json", "utf8"));
packages.push({ name: api.name, version: api.version, license: api.license, url: "https://github.com/tauri-apps/tauri", dir: "node_modules/@tauri-apps/api" });
packages.sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));

const texts = new Map(); // license text -> packages that ship it
for (const p of packages) {
  const files = existsSync(p.dir) ? readdirSync(p.dir).filter((f) => /^(licen[sc]e|copying|notice|unlicense)/i.test(f)) : [];
  for (const f of files) {
    let text;
    try {
      text = readFileSync(join(p.dir, f), "utf8").replace(/\r\n/g, "\n").trim();
    } catch {
      continue; // a directory
    }
    if (text) texts.set(text, [...(texts.get(text) ?? []), `${p.name} ${p.version}`]);
  }
}
const line = "=".repeat(78);
const out = [
  "Music Island includes the third-party software listed below.",
  "",
  ...packages.map((p) => `${p.name} ${p.version} - ${p.license}${p.url ? ` - ${p.url}` : ""}`),
  ...[...texts].map(([text, who]) => `\n${line}\n${[...new Set(who)].join(", ")}\n${line}\n\n${text}`),
  "",
].join("\n");
writeFileSync("THIRD_PARTY_LICENSES.txt", out);
console.log(`${packages.length} packages, ${texts.size} license texts, ${Math.round(out.length / 1024)} KB`);
