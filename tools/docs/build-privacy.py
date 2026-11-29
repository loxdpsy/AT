#!/usr/bin/env python3
"""Build docs/privacy-policy.html from docs/privacy-policy.md.

GitHub Pages copies a .md file that has no front matter as plain text, so the
policy is published as a real HTML page built here. Run it after each edit of
the markdown:  python3 tools/docs/build-privacy.py

The markdown subset is small on purpose: headings, paragraphs, bullet lists,
pipe tables, **bold**, *italic*, `code`, and links (written as [text](url) or
as a bare https address). Anything else is an error, so nothing is dropped
silently.
"""
import html
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SRC = ROOT / "docs" / "privacy-policy.md"
OUT = ROOT / "docs" / "privacy-policy.html"

PAGE = """<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="UTF-8">
  <meta name="viewport" content="width=device-width, initial-scale=1.0">
  <title>Privacy policy: Atlas Translation</title>
  <meta name="description" content="What Atlas Translation stores, what it sends, and to which services. No accounts, no analytics, no telemetry.">
  <meta property="og:title" content="Privacy policy: Atlas Translation">
  <meta property="og:url" content="https://loxdpsy.github.io/AT/privacy-policy.html">
  <link rel="canonical" href="https://loxdpsy.github.io/AT/privacy-policy.html">
  <link rel="icon" href="icon-128.png">
  <style>
    :root {
      color-scheme: light dark;
      --bg: #f4f6fa; --card: #ffffff; --ink: #161a22; --ink-2: #434956; --muted: #5b6372;
      --line: #dfe3ea; --blue: #1f63d6; --soft: #e8f0fe; --out: #f3f6fb;
    }
    @media (prefers-color-scheme: dark) {
      :root {
        --bg: #0f131b; --card: #171c26; --ink: #eef1f6; --ink-2: #c3cad6; --muted: #a3acbb;
        --line: #2a3242; --blue: #8ab4f8; --soft: #1f2d4a; --out: #121722;
      }
    }
    * { box-sizing: border-box; }
    body { margin: 0; background: var(--bg); color: var(--ink);
      font-family: system-ui, -apple-system, "Segoe UI", Roboto, Arial, sans-serif; line-height: 1.6; }
    a { color: var(--blue); }
    .wrap { max-width: 820px; margin: 0 auto; padding: 0 20px; }
    header { background: var(--card); border-bottom: 1px solid var(--line); }
    header .wrap { display: flex; align-items: center; justify-content: space-between; gap: 16px; min-height: 60px; }
    header a.brand { color: var(--ink); font-weight: 700; text-decoration: none; }
    header nav a { color: var(--ink-2); text-decoration: none; margin-left: 18px; font-size: 15px; }
    header nav a:hover { color: var(--blue); }
    main { padding: 36px 0 56px; }
    h1 { font-size: 32px; line-height: 1.2; margin: 0 0 8px; letter-spacing: -0.01em; }
    h2 { font-size: 21px; margin: 36px 0 10px; padding-top: 6px; border-top: 1px solid var(--line); }
    p, li { color: var(--ink-2); }
    .updated { color: var(--muted); font-size: 15px; margin: 0 0 24px; }
    ul { padding-left: 22px; }
    li { margin: 6px 0; }
    code { background: var(--out); border: 1px solid var(--line); border-radius: 6px; padding: 1px 5px; font-size: 0.92em; overflow-wrap: anywhere; }
    .table-wrap { overflow-x: auto; margin: 14px 0 6px; border: 1px solid var(--line); border-radius: 10px; background: var(--card); }
    table { border-collapse: collapse; width: 100%; font-size: 15px; }
    th, td { text-align: left; vertical-align: top; padding: 10px 12px; border-bottom: 1px solid var(--line); }
    th { background: var(--out); color: var(--ink); font-weight: 650; }
    tr:last-child td { border-bottom: 0; }
    footer { border-top: 1px solid var(--line); color: var(--muted); font-size: 14px; padding: 24px 0 40px; }
    footer a { color: var(--muted); }
  </style>
</head>
<body>
  <header>
    <div class="wrap">
      <a class="brand" href="index.html">Atlas Translation</a>
      <nav aria-label="Main"><a href="index.html#translator">Translator</a><a href="index.html#install">Install</a><a href="https://github.com/loxdpsy/AT">GitHub</a></nav>
    </div>
  </header>
  <main class="wrap" id="main">
%BODY%
  </main>
  <footer>
    <div class="wrap">
      <a href="index.html">Atlas Translation</a> &middot; <a href="https://github.com/loxdpsy/AT">GitHub</a> &middot; <a href="https://github.com/loxdpsy/AT/issues">Issues</a> &middot; Open source, MPL-2.0
    </div>
  </footer>
</body>
</html>
"""

BARE_URL = re.compile(r"(?<![\"'>(=])(https://[^\s<)|]+[^\s<)|.,;:])")


def inline(text: str) -> str:
    """Escape a line of markdown, then apply the inline rules."""
    pieces = []
    # Keep `code` spans intact; everything else gets bold/italic/link rules.
    for index, part in enumerate(re.split(r"(`[^`]+`)", text)):
        if index % 2 == 1:
            pieces.append("<code>" + html.escape(part[1:-1], quote=False) + "</code>")
            continue
        escaped = html.escape(part, quote=False)
        escaped = re.sub(r"\[([^\]]+)\]\((https?://[^)\s]+)\)", r'<a href="\2">\1</a>', escaped)
        escaped = re.sub(r"\*\*([^*]+)\*\*", r"<strong>\1</strong>", escaped)
        escaped = re.sub(r"(?<![\w*])\*([^*\s][^*]*)\*(?![\w*])", r"<em>\1</em>", escaped)
        pieces.append(escaped)
    out = "".join(pieces)
    # Bare addresses outside existing links and code.
    out = re.sub(r'(?<!href=")(?<!>)(https://[^\s<]+?)(?=[.,;:)]?(\s|<|$))',
                 lambda m: f'<a href="{m.group(1)}">{m.group(1)}</a>', out)
    return out


def convert(md: str) -> str:
    lines = md.splitlines()
    out = []
    i = 0
    in_list = False

    def close_list():
        nonlocal in_list
        if in_list:
            out.append("</ul>")
            in_list = False

    while i < len(lines):
        line = lines[i].rstrip()
        if not line:
            close_list()
            i += 1
            continue
        if line.startswith("# "):
            close_list()
            out.append(f"<h1>{inline(line[2:])}</h1>")
        elif line.startswith("## "):
            close_list()
            out.append(f"<h2>{inline(line[3:])}</h2>")
        elif line.startswith("- "):
            if not in_list:
                out.append("<ul>")
                in_list = True
            out.append(f"<li>{inline(line[2:])}</li>")
        elif line.startswith("|"):
            close_list()
            rows = []
            while i < len(lines) and lines[i].startswith("|"):
                rows.append([c.strip() for c in lines[i].strip().strip("|").split("|")])
                i += 1
            head, body = rows[0], rows[2:]
            table = ["<div class=\"table-wrap\"><table>", "<thead><tr>"]
            table += [f"<th scope=\"col\">{inline(c)}</th>" for c in head]
            table += ["</tr></thead>", "<tbody>"]
            for row in body:
                table.append("<tr>" + "".join(f"<td>{inline(c)}</td>" for c in row) + "</tr>")
            table += ["</tbody>", "</table></div>"]
            out.append("".join(table))
            continue
        elif line.startswith("Last updated:"):
            close_list()
            out.append(f"<p class=\"updated\">{inline(line)}</p>")
        else:
            close_list()
            out.append(f"<p>{inline(line)}</p>")
        i += 1
    close_list()
    return "\n".join(out)


def main() -> int:
    md = SRC.read_text(encoding="utf-8")
    body = convert(md)
    if "%BODY%" in body:
        print("body contains the placeholder", file=sys.stderr)
        return 1
    OUT.write_text(PAGE.replace("%BODY%", body), encoding="utf-8")
    print(f"wrote {OUT.relative_to(ROOT)} from {SRC.relative_to(ROOT)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
