"use strict";
/*
 * Pure helpers for the translator's developer options. They have no browser APIs, so the unit test
 * (tests/unit/devText.test.mjs) runs them in a small sandbox, the same way as history.js.
 *
 * Placeholders: {name}, {{name}}, ${name}, %s %d %i %f %j %o, %1$s, %(name)s and HTML tags are replaced by numbered
 * markers before the text is sent, and put back afterwards. If a marker does not come back exactly once, that piece of
 * text is kept in its source language and reported, so a placeholder is never lost or duplicated silently.
 *
 * Modes (makeBatch): "text" translates the whole text as one item; "lines" translates each non-blank line, so the
 * lines keep their order; "json" translates the string values of a JSON object or array and keeps every key.
 */
var TwpDevText = (function () {
  // Order matters: the double-brace form is tried before the single-brace form.
  const PLACEHOLDER = /\{\{[^{}\n]+\}\}|\$\{[^{}\n]+\}|\{[A-Za-z0-9_.,-]+\}|%\d+\$[sdif]|%\([A-Za-z_]\w*\)[sdif]|%[sdifjo]|<\/?[A-Za-z][^<>\n]*>|`[^`\n]+`/g;
  const MARK_OPEN = "\u27E6"; // ⟦
  const MARK_CLOSE = "\u27E7"; // ⟧

  // Replaces each placeholder with ⟦n⟧ and returns the masked text and the original pieces.
  function protect(text) {
    const tokens = [];
    const masked = String(text).replace(PLACEHOLDER, m => {
      tokens.push(m);
      return MARK_OPEN + (tokens.length - 1) + MARK_CLOSE;
    });
    return { masked, tokens };
  }

  // Puts the placeholders back. Ok only when every marker is present exactly once and no other marker is left.
  function restore(translated, tokens) {
    let out = String(translated);
    for (let i = 0; i < tokens.length; i++) {
      const marker = MARK_OPEN + i + MARK_CLOSE;
      if (out.split(marker).length !== 2) return { ok: false, text: "" };
      out = out.replace(marker, () => tokens[i]);
    }
    if (/\u27E6\d+\u27E7/.test(out)) return { ok: false, text: "" };
    return { ok: true, text: out };
  }

  // A JSON object or array with at least one string value. Anything else returns null.
  function parseJson(text) {
    const trimmed = String(text).trim();
    if (trimmed[0] !== "{" && trimmed[0] !== "[") return null;
    try {
      const data = JSON.parse(trimmed);
      return data && typeof data === "object" ? data : null;
    } catch (e) {
      return null;
    }
  }

  // Walks the value and returns the paths of its string leaves. Keys are never listed.
  function stringLeaves(value, path, out) {
    if (typeof value === "string") {
      if (value.trim() !== "") out.push(path);
    } else if (value && typeof value === "object") {
      for (const key of Object.keys(value)) stringLeaves(value[key], path.concat([key]), out);
    }
    return out;
  }

  function getAt(root, path) {
    return path.reduce((node, key) => node[key], root);
  }

  function setAt(root, path, value) {
    const parent = path.slice(0, -1).reduce((node, key) => node[key], root);
    parent[path[path.length - 1]] = value;
  }

  // Builds the items to send for a mode, and a rebuild(results) that returns the finished text.
  // results[i] answers items[i]. The rebuild reports how many items had to keep their source text.
  function makeBatch(text, mode, options) {
    const keep = !options || options.keepPlaceholders !== false;
    const prep = s => (keep ? protect(s) : { masked: s, tokens: [] });

    if (mode === "json") {
      const data = parseJson(text);
      if (!data) return null;
      const paths = stringLeaves(data, [], []);
      const sources = paths.map(p => String(getAt(data, p)));
      const prepared = sources.map(prep);
      return {
        items: prepared.map(p => p.masked),
        rebuild(results) {
          const copy = JSON.parse(JSON.stringify(data));
          let failed = 0;
          paths.forEach((path, i) => {
            const got = restoreItem(results, i, prepared[i].tokens);
            if (got === null) failed++;
            setAt(copy, path, got === null ? sources[i] : got);
          });
          return { text: JSON.stringify(copy, null, 2), failed };
        }
      };
    }

    if (mode === "lines") {
      const lines = String(text).split(/\r?\n/);
      const index = [];
      lines.forEach((line, i) => { if (line.trim() !== "") index.push(i); });
      const prepared = index.map(i => prep(lines[i]));
      return {
        items: prepared.map(p => p.masked),
        rebuild(results) {
          const out = lines.slice();
          let failed = 0;
          index.forEach((lineNo, k) => {
            const got = restoreItem(results, k, prepared[k].tokens);
            if (got === null) failed++;
            out[lineNo] = got === null ? lines[lineNo] : got;
          });
          return { text: out.join("\n"), failed };
        }
      };
    }

    // "text": the whole text as one item.
    const prepared = prep(String(text));
    return {
      items: [prepared.masked],
      rebuild(results) {
        const got = restoreItem(results, 0, prepared.tokens);
        return { text: got === null ? String(text) : got, failed: got === null ? 1 : 0 };
      }
    };
  }

  // The restored text for item i, or null when it is missing or its placeholders did not survive.
  function restoreItem(results, i, tokens) {
    if (!Array.isArray(results) || typeof results[i] !== "string") return null;
    const r = restore(results[i], tokens);
    return r.ok ? r.text : null;
  }

  // Which mode a text suits by itself: JSON when it parses as an object or array.
  function detectMode(text) {
    return parseJson(text) ? "json" : null;
  }

  // The text in the form that is pasted into code: a quoted string literal, or a fenced block.
  function copyAs(text, kind) {
    if (kind === "json") return JSON.stringify(String(text));
    if (kind === "markdown") return "```\n" + String(text) + "\n```";
    return String(text);
  }

  return { PLACEHOLDER, protect, restore, parseJson, makeBatch, detectMode, copyAs, stringLeaves };
})();
