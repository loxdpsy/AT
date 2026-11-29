// The language-pack and voice catalogues the helper and the engine read. A wrong size, checksum or pair here makes a
// download fail for users, so these checks run on every npm test. They read the files; no network is used.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const read = name => JSON.parse(readFileSync(path.join(root, "tools", "atlas-updater", "src", name), "utf8"));
const isSha256 = value => typeof value === "string" && /^[0-9a-f]{64}$/.test(value);
const isHttps = value => typeof value === "string" && value.startsWith("https://");
const isSafeName = value => typeof value === "string" && value.length > 0 && !/[\/\\]/.test(value) && value !== "." && value !== "..";

// Language packs
{
  const catalogue = read("packs.json");
  assert.ok(Array.isArray(catalogue.packs) && catalogue.packs.length > 0, "packs.json has no packs");
  const pairs = new Set();
  for (const pack of catalogue.packs) {
    const label = `pack ${pack.pair}`;
    assert.equal(pack.pair, pack.from + pack.to, `${label}: pair must be from + to`);
    assert.ok(!pairs.has(pack.pair), `${label}: the pair is listed twice`);
    pairs.add(pack.pair);
    assert.ok(Array.isArray(pack.files) && pack.files.length > 0, `${label}: no files`);
    let total = 0;
    const names = new Set();
    for (const file of pack.files) {
      assert.ok(isSafeName(file.name), `${label}: file name is not a plain name: ${file.name}`);
      assert.ok(!names.has(file.name), `${label}: file ${file.name} is listed twice`);
      names.add(file.name);
      assert.ok(Number.isInteger(file.size) && file.size > 0, `${label}: ${file.name} has no positive size`);
      assert.ok(isSha256(file.sha256), `${label}: ${file.name} has no SHA-256 checksum`);
      assert.ok(isHttps(file.url), `${label}: ${file.name} does not use https`);
      total += file.size;
    }
    assert.equal(pack.bytes, total, `${label}: bytes is not the sum of the file sizes`);
  }
  // The offline check (engine-smoke.mjs) translates English to French, so that pack must exist.
  assert.ok(pairs.has("enfr"), "the catalogue has no English to French pack");
}

// Voices
{
  const catalogue = read("voices.json");
  assert.ok(Array.isArray(catalogue.voices) && catalogue.voices.length > 0, "voices.json has no voices");
  const ids = new Set();
  for (const voice of catalogue.voices) {
    const label = `voice ${voice.id}`;
    assert.ok(isSafeName(voice.id) && !ids.has(voice.id), `${label}: id is missing or listed twice`);
    ids.add(voice.id);
    assert.ok(isSafeName(voice.file), `${label}: file name is not a plain name`);
    assert.ok(isHttps(voice.url), `${label}: url does not use https`);
    assert.ok(isSha256(voice.sha256), `${label}: no SHA-256 checksum`);
    assert.ok(/^\d+$/.test(String(voice.bytes)) && Number(voice.bytes) > 0, `${label}: bytes is not a positive number`);
    assert.ok(Array.isArray(voice.languages) ? voice.languages.length > 0 : typeof voice.languages === "string" && voice.languages.length > 0, `${label}: no languages`);
  }
}

console.log("pack and voice catalogues: ok");
