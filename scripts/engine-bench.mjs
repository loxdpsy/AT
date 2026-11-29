// Times the built atlas-engine on the English to French language pack, for the benchmark page.
// It downloads the pack the same way scripts/engine-smoke.mjs does (every file's size and SHA-256 are checked), starts
// the engine, translates a fixed set of sentences once to warm up, then times each sentence on its own.
// The result is printed as JSON on stdout. Progress goes to stderr, so the output can be redirected to a file.
//
// Usage: node scripts/engine-bench.mjs <path to atlas-engine>
// Numbers depend on the machine. The JSON records the machine (CPU, cores, memory, OS, architecture) and the commit,
// so a result is only compared with results from the same kind of machine.
import { spawn } from "node:child_process";
import { once } from "node:events";
import { createHash } from "node:crypto";
import { mkdtemp, readFile, writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import readline from "node:readline";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const engine = process.argv[2];
if (!engine) {
  console.error("Usage: node scripts/engine-bench.mjs <path to atlas-engine>");
  process.exit(2);
}
const log = (...parts) => console.error(...parts);

// The same kind of sentences a reader meets: news, email, instructions, dialogue. Written for this test; none is copied
// from a text that is not free to use. Warm-up sentences are the first WARMUP entries and are not timed.
const WARMUP = 3;
const SENTENCES = [
  "Hello, how are you today?",
  "The weather is very nice in the park this afternoon.",
  "Please send me the final report before Friday.",
  "We will meet at the station at half past nine.",
  "Could you show me the way to the nearest pharmacy?",
  "The new bridge opened to traffic on Monday morning.",
  "I have not seen my brother since last summer.",
  "Thank you for your patience while we fix the problem.",
  "The museum is closed on public holidays.",
  "Turn left at the second traffic light and stop at the blue door.",
  "Our team reviewed the proposal and agreed on three changes.",
  "The children were playing football in the garden.",
  "Water boils at one hundred degrees Celsius at sea level.",
  "Would you like a cup of coffee or a glass of juice?",
  "The train to Lyon leaves from platform four.",
  "Please keep your receipt in case you need to return the item.",
  "She finished reading the novel in two days.",
  "The library will be open until eight o'clock tonight.",
  "Before you install the update, save your work and close all windows.",
  "The farmers market sells fresh vegetables every Saturday.",
  "It was raining heavily when we arrived at the hotel.",
  "Our flight was delayed by two hours because of fog.",
  "He explained the rules of the game very clearly.",
  "Remember to bring your passport and your travel insurance.",
  "The company plans to open three new offices next year.",
  "The soup needs a little more salt and some fresh pepper.",
  "Can you help me carry these boxes up the stairs?",
  "The results of the survey will be published in March.",
  "Every morning she walks her dog along the river.",
  "The screen is too bright, so I turned the brightness down.",
  "Our neighbours invited us to a barbecue on Sunday.",
  "The hospital opened a new wing for children last year.",
  "Please wait here until your name is called.",
  "The design was simple, but it worked very well.",
  "We need to buy milk, bread, eggs and fruit.",
  "The concert was cancelled because the singer was ill.",
  "A good night's sleep helps you learn new things.",
  "They built a small wooden cabin beside the lake.",
  "The bus stop is across the road from the bank.",
  "Please read the instructions carefully before you start.",
  "The sun rose slowly over the hills and the fields turned gold.",
  "Our software checks every file before it is installed.",
  "The meeting has been moved to the larger room on the second floor.",
  "I would like to book a table for two people at seven."
];

const catalogue = JSON.parse(await readFile(path.join(root, "tools", "atlas-updater", "src", "packs.json"), "utf8"));
const pack = catalogue.packs.find(p => p.pair === "enfr");
if (!pack) throw new Error("the catalogue has no English to French pack");

const dir = await mkdtemp(path.join(os.tmpdir(), "atlas-engine-bench-"));
for (const file of pack.files) {
  const response = await fetch(file.url, { redirect: "follow" });
  if (!response.ok) throw new Error(`${file.name}: HTTP ${response.status}`);
  const bytes = Buffer.from(await response.arrayBuffer());
  const sha = createHash("sha256").update(bytes).digest("hex");
  if (bytes.length !== file.size) throw new Error(`${file.name}: size ${bytes.length}, catalogue says ${file.size}`);
  if (sha !== file.sha256) throw new Error(`${file.name}: SHA-256 ${sha}, catalogue says ${file.sha256}`);
  await writeFile(path.join(dir, file.name), bytes);
  log(`  ok    ${file.name} (${bytes.length} bytes, SHA-256 checked)`);
}

const startedAt = performance.now();
const child = spawn(engine, [dir], { stdio: ["pipe", "pipe", "inherit"] });
const lines = readline.createInterface({ input: child.stdout })[Symbol.asyncIterator]();
const withTimeout = (promise, what) =>
  Promise.race([promise, new Promise((_, reject) => setTimeout(() => reject(new Error(`timed out: ${what}`)), 240000))]);
const ready = await withTimeout(lines.next(), "waiting for the engine to load the model");
if (ready.value !== "ready") throw new Error(`engine did not say ready: ${ready.value ?? "no reply"}`);
const modelLoadMs = performance.now() - startedAt;
log(`  ok    model loaded in ${Math.round(modelLoadMs)} ms`);

async function translate(sentence) {
  const began = performance.now();
  child.stdin.write(Buffer.from(sentence, "utf8").toString("base64") + "\n");
  const reply = await withTimeout(lines.next(), "waiting for a translation");
  if (reply.done) throw new Error("the engine stopped during the benchmark");
  const text = Buffer.from(reply.value, "base64").toString("utf8");
  return { ms: performance.now() - began, text };
}

for (const sentence of SENTENCES.slice(0, WARMUP)) await translate(sentence);
const timings = [];
let words = 0;
for (const sentence of SENTENCES.slice(WARMUP)) {
  const { ms, text } = await translate(sentence);
  if (!text.trim()) throw new Error(`empty translation for "${sentence}"`);
  timings.push(ms);
  words += sentence.split(/\s+/).length;
  log(`  ${Math.round(ms)} ms  ${sentence}`);
}
child.stdin.end();
child.kill();

const sorted = [...timings].sort((a, b) => a - b);
const pick = q => sorted[Math.min(sorted.length - 1, Math.floor(q * sorted.length))];
const totalMs = timings.reduce((sum, ms) => sum + ms, 0);
const cpus = os.cpus();
const result = {
  schema: 1,
  date: new Date().toISOString(),
  commit: process.env.GITHUB_SHA || "",
  pair: "en-fr",
  engine: path.basename(engine),
  machine: {
    os: `${os.type()} ${os.release()}`,
    platform: os.platform(),
    arch: os.arch(),
    cpu: cpus.length ? cpus[0].model.trim() : "unknown",
    cores: cpus.length,
    memoryGB: Math.round((os.totalmem() / 2 ** 30) * 10) / 10,
    node: process.version,
    runner: process.env.RUNNER_OS && process.env.RUNNER_ARCH ? `${process.env.RUNNER_OS} ${process.env.RUNNER_ARCH}` : ""
  },
  sentences: timings.length,
  words,
  modelLoadMs: Math.round(modelLoadMs),
  latencyMs: { median: Math.round(pick(0.5)), p90: Math.round(pick(0.9)), max: Math.round(sorted[sorted.length - 1]) },
  wordsPerSecond: Math.round((words / (totalMs / 1000)) * 10) / 10
};
await Promise.race([once(child, "exit"), new Promise(resolve => setTimeout(resolve, 2000))]);
process.stdout.write(JSON.stringify(result, null, 2) + "\n");
