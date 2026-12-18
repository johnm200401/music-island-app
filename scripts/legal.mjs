// Writes the text the installer asks the user to accept (terms + privacy
// policy + license). Run with `npm run legal` after editing legal/*.md.
import { readFileSync, writeFileSync } from "node:fs";

const files = ["legal/TERMS.md", "legal/PRIVACY.md", "legal/TERMS.zh-TW.md", "legal/PRIVACY.zh-TW.md", "LICENSE"];
const text = files
  .map((f) => readFileSync(f, "utf8").replace(/\r\n/g, "\n").replace(/^#+ /gm, "").trim())
  .join(`\n\n${"-".repeat(60)}\n\n`);
// The byte order mark lets the installer show Chinese.
writeFileSync("src-tauri/installer-terms.txt", `\uFEFF${text}\n`.replace(/\n/g, "\r\n"));
console.log("src-tauri/installer-terms.txt written");
