// The bundled pdf.js in lib/pdfjs must not evaluate strings as code. AMO's linter reports DANGEROUS_EVAL for a
// `Function` constructor call or an `eval` call, and the store refuses the add-on while one is present. The check
// looks for the call forms in the two minified files the extension loads. It runs in npm test, so CI fails before a
// package is built if one comes back. Class constructors (`constructor(`) are not evaluation and are not matched.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import assert from "node:assert/strict";
import test from "node:test";

const root = new URL("../..", import.meta.url).pathname;
const files = ["lib/pdfjs/pdf.min.mjs", "lib/pdfjs/pdf.worker.min.mjs"];

// Each pattern is an evaluation form. The lookbehind keeps names such as isPDFFunction( or handleTransferFunction( out.
const forms = [
  ["the Function constructor", /(?<![\w$.])new\s+Function\s*\(/g],
  ["a Function call without new", /(?<![\w$.])Function\s*\(/g],
  ["eval", /(?<![\w$.])eval\s*\(/g],
  ["a string passed to setTimeout", /(?<![\w$.])setTimeout\s*\(\s*["'`]/g],
  ["a string passed to setInterval", /(?<![\w$.])setInterval\s*\(\s*["'`]/g],
];

for (const file of files) {
  test(`${file} has no code evaluated from a string`, () => {
    const source = readFileSync(join(root, file), "utf8");
    for (const [label, pattern] of forms) {
      const found = source.match(pattern) || [];
      assert.equal(found.length, 0, `${file} contains ${label} (${found.length} time(s))`);
    }
  });
}

test("each pattern finds its own form and not the names or class constructors that only look like it", () => {
  const positive = {
    "the Function constructor": "x = new Function('a', 'return a');",
    "a Function call without new": "x = Function('return this')();",
    "eval": "eval(code);",
    "a string passed to setTimeout": "setTimeout('go()', 1);",
    "a string passed to setInterval": "setInterval(\"tick()\", 1);",
  };
  const negative = "const a = isPDFFunction(b); const c = handleTransferFunction(d); class A { constructor(e) {} } obj.eval(x);";
  for (const [label, pattern] of forms) {
    assert.ok((positive[label].match(pattern) || []).length >= 1, `pattern does not match: ${label}`);
    assert.equal((negative.match(pattern) || []).length, 0, `pattern matches a harmless name: ${label}`);
  }
});
