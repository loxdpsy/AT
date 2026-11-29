// Shows one engine benchmark result (scripts/engine-bench.mjs) in the job log and in the job summary, so the numbers
// can be read on the run page without downloading the artifact. Usage: node scripts/engine-bench-notice.mjs <result.json>
// It never fails the build: a missing or unreadable file prints a note and exits 0.
import { readFile, appendFile } from "node:fs/promises";

export function describe(result) {
  const m = result.machine || {};
  const where = m.runner || `${m.platform || "unknown"} ${m.arch || ""}`.trim();
  const commit = (result.commit || "").slice(0, 7) || "unknown";
  const line = `${result.pair || "en-fr"}: ${result.sentences} sentences, median ${result.latencyMs.median} ms, ` +
    `p90 ${result.latencyMs.p90} ms, max ${result.latencyMs.max} ms, ${result.wordsPerSecond} words/s, ` +
    `model load ${result.modelLoadMs} ms.`;
  const machine = `${m.cpu || "unknown CPU"}, ${m.cores || "?"} cores, ${m.memoryGB || "?"} GB, ${m.os || ""}. ` +
    `Commit ${commit}, ${result.date || "no date"}.`;
  return { where, line, machine, table: [
    "| Measure | Value |", "| --- | --- |",
    `| Sentences (after warm-up) | ${result.sentences} |`,
    `| Median per sentence | ${result.latencyMs.median} ms |`,
    `| 90th percentile | ${result.latencyMs.p90} ms |`,
    `| Slowest | ${result.latencyMs.max} ms |`,
    `| Words per second | ${result.wordsPerSecond} |`,
    `| Model load | ${result.modelLoadMs} ms |`,
    `| Machine | ${machine.replace(/\|/g, "/")} |`
  ].join("\n") };
}

async function main() {
  const file = process.argv[2];
  let result;
  try {
    result = JSON.parse(await readFile(file, "utf8"));
  } catch (error) {
    console.log(`::notice title=Engine benchmark::No result to show (${error.code || error.message}).`);
    return;
  }
  const d = describe(result);
  console.log(`::notice title=Engine benchmark on ${d.where}::${d.line} ${d.machine}`);
  if (process.env.GITHUB_STEP_SUMMARY) {
    await appendFile(process.env.GITHUB_STEP_SUMMARY, `### Engine benchmark on ${d.where}\n\n${d.table}\n\n` +
      `The numbers are measured on this runner for this commit. They are not comparable with other kinds of machine.\n\n`);
  }
}

if (process.argv[1] && process.argv[1].endsWith("engine-bench-notice.mjs")) await main();
