// Tests the translator's developer helpers (translator/devtext.js): placeholders, line mode, JSON values and copy formats.
// The file has no browser APIs, so it is run as a plain script and TwpDevText is read from its scope.
import fs from "fs";
import vm from "vm";
import assert from "assert";

const ROOT = new URL("../../", import.meta.url).pathname;
const context = {};
vm.createContext(context);
vm.runInContext(fs.readFileSync(ROOT + "translator/devtext.js", "utf8") + "\n;this.TwpDevText = TwpDevText;", context);
const D = context.TwpDevText;

// Arrays made inside vm come from another realm, so comparisons use deepEqual and plain copies.
const plain = v => JSON.parse(JSON.stringify(v));

// A fake service: answers each item with "[item]" so the test can see what was sent.
const echo = items => items.map(s => "[" + s + "]");

console.log("placeholders");
{
  const { masked, tokens } = D.protect("Hi {name}, you have {{count}} new ${items} and %s, %1$s, %(who)s, %d.");
  assert.deepStrictEqual(plain(tokens), ["{name}", "{{count}}", "${items}", "%s", "%1$s", "%(who)s", "%d"]);
  assert.strictEqual(masked, "Hi ⟦0⟧, you have ⟦1⟧ new ⟦2⟧ and ⟦3⟧, ⟦4⟧, ⟦5⟧, ⟦6⟧.");
}
{
  const { tokens } = D.protect("Open <b>the</b> `npm test` file");
  assert.deepStrictEqual(plain(tokens), ["<b>", "</b>", "`npm test`"]);
}
{
  // A marker that comes back intact is put back, with its original text.
  const { tokens } = D.protect("Hello {name}");
  const r = D.restore("Bonjour ⟦0⟧ !", tokens);
  assert.strictEqual(r.ok, true);
  assert.strictEqual(r.text, "Bonjour {name} !");
}
{
  // A dropped marker is a failure: the text must not be guessed.
  const { tokens } = D.protect("Hello {name} and {id}");
  assert.strictEqual(D.restore("Bonjour ⟦0⟧", tokens).ok, false);
  // A duplicated marker is a failure too.
  assert.strictEqual(D.restore("⟦0⟧ et ⟦0⟧ ⟦1⟧", tokens).ok, false);
}
{
  // Text without placeholders is unchanged.
  const { masked, tokens } = D.protect("plain words");
  assert.strictEqual(masked, "plain words");
  assert.strictEqual(tokens.length, 0);
  assert.deepStrictEqual(plain(D.restore("mots simples", tokens)), { ok: true, text: "mots simples" });
}

console.log("text mode");
{
  const batch = D.makeBatch("Hello {name}", "text", { keepPlaceholders: true });
  assert.deepStrictEqual(plain(batch.items), ["Hello ⟦0⟧"]);
  const out = batch.rebuild(["Bonjour ⟦0⟧"]);
  assert.deepStrictEqual(plain(out), { text: "Bonjour {name}", failed: 0 });
}
{
  // With placeholders off the text goes as it is.
  const batch = D.makeBatch("Hello {name}", "text", { keepPlaceholders: false });
  assert.deepStrictEqual(plain(batch.items), ["Hello {name}"]);
}
{
  // A missing answer keeps the source text and is counted as failed.
  const batch = D.makeBatch("Hello {name}", "text", {});
  assert.deepStrictEqual(plain(batch.rebuild([])), { text: "Hello {name}", failed: 1 });
}

console.log("line mode");
{
  const text = "First line\n\n  \nSecond {x}\r\nThird";
  const batch = D.makeBatch(text, "lines", {});
  assert.deepStrictEqual(plain(batch.items), ["First line", "Second ⟦0⟧", "Third"]);
  const out = batch.rebuild(echo(batch.items));
  assert.strictEqual(out.failed, 0);
  // Blank lines stay blank. The echo wraps each item in brackets, and the placeholder comes back in its place.
  assert.strictEqual(out.text, "[First line]\n\n  \n[Second {x}]\n[Third]");
}
{
  // One bad line keeps its own source, the others are translated.
  const batch = D.makeBatch("a {x}\nb", "lines", {});
  const out = batch.rebuild(["A oops", "B"]);
  assert.deepStrictEqual(plain(out), { text: "a {x}\nB", failed: 1 });
}

console.log("json mode");
{
  const source = '{"greeting": "Hello {{name}}", "count": 3, "nested": {"ok": true, "label": "Save"}, "list": ["One", ""]}';
  assert.strictEqual(D.detectMode(source), "json");
  assert.strictEqual(D.detectMode("not json"), null);
  assert.strictEqual(D.detectMode("[1, 2"), null);
  const batch = D.makeBatch(source, "json", {});
  // Only the non-empty string values are sent. Keys, numbers and booleans are not.
  assert.deepStrictEqual(plain(batch.items), ["Hello ⟦0⟧", "Save", "One"]);
  const out = batch.rebuild(["Bonjour ⟦0⟧", "Enregistrer", "Un"]);
  assert.strictEqual(out.failed, 0);
  const data = JSON.parse(out.text);
  assert.deepStrictEqual(plain(data), {
    greeting: "Bonjour {{name}}",
    count: 3,
    nested: { ok: true, label: "Enregistrer" },
    list: ["Un", ""]
  });
  assert.strictEqual(out.text, JSON.stringify(data, null, 2));
}
{
  // A value that loses its placeholder keeps its source text, and the others are still translated.
  const batch = D.makeBatch('{"a": "Hi {name}", "b": "Save"}', "json", {});
  const out = batch.rebuild(["Salut", "Enregistrer"]);
  assert.strictEqual(out.failed, 1);
  assert.deepStrictEqual(plain(JSON.parse(out.text)), { a: "Hi {name}", b: "Enregistrer" });
}
{
  // Arrays and nested keys with the same text are walked in order.
  assert.deepStrictEqual(plain(D.stringLeaves(["x", { y: "z" }], [], [])), [["0"], ["1", "y"]]);
  assert.strictEqual(D.makeBatch("42", "json", {}), null);
}

console.log("copy formats");
{
  assert.strictEqual(D.copyAs('Say "hi"\nnow', "json"), '"Say \\"hi\\"\\nnow"');
  assert.strictEqual(D.copyAs("a", "markdown"), "```\na\n```");
  assert.strictEqual(D.copyAs("plain", "text"), "plain");
}

console.log("All devText checks passed.");
