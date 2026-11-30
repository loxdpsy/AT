// The helper downloads the offline engine by file name. Each name it asks for must be a file that engine.yml builds
// and publishes for that platform. A renamed engine would otherwise ship, and the helper would fail to find it.
// Also: no two engine builds may publish the same file name, because the release would keep only one of them.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const engineWorkflow = readFileSync(path.join(root, ".github", "workflows", "engine.yml"), "utf8");
const helperEngine = readFileSync(path.join(root, "tools", "atlas-updater", "src", "engine.rs"), "utf8");

// Names the engine workflow publishes: "asset:" and "library_asset:" in its build matrix.
const built = [];
for (const match of engineWorkflow.matchAll(/^\s*(?:library_)?asset:\s*(\S+)\s*$/gm)) built.push(match[1]);
assert.ok(built.length >= 8, `engine.yml lists only ${built.length} engine files; expected at least 8`);
assert.equal(new Set(built).size, built.length, "two engine builds publish the same file name: " + built.join(", "));

// Names the helper asks for: the quoted atlas-engine release names in engine.rs.
const requested = [...new Set([...helperEngine.matchAll(/"(atlas-engine(?:-lib)?-(?:linux|macos|windows)(?:-arm64)?\.(?:exe|so|dylib|dll)|atlas-engine-(?:linux|macos|windows)(?:-arm64)?(?:\.exe)?)"/g)].map(m => m[1]))];
assert.ok(requested.length >= 8, `engine.rs asks for only ${requested.length} engine files; expected at least 8`);
for (const name of requested) {
  assert.ok(built.includes(name), `the helper asks for ${name}, but engine.yml does not build it`);
}

// The helper and the engine have to agree on the Windows ARM64 names too (the one fixed in the last release).
assert.ok(built.includes("atlas-engine-windows-arm64.exe") && built.includes("atlas-engine-lib-windows-arm64.dll"), "Windows ARM64 engine names are missing from engine.yml");

console.log(`engine and helper names: ${requested.length} requested by the helper, all built by engine.yml`);
