#!/usr/bin/env python3
"""Builds the website in site/ from the templates and strings in site-src/.

    python3 site-src/build.py

- English is the default at the root, German lives under de/.
- Every language must define exactly the same keys; the build fails otherwise.
- Values are HTML-escaped unless their key ends in `_html`.
- The /open/ redirect page is bilingual (picked by the browser language).
- Every page gets a Content-Security-Policy that allows only its own inline
  script, by hash. That script registers the service worker (sw.js), which keeps
  the site, above all /open/, working offline.
- The logo (favicon.svg) and the link preview (social.svg) are derived from
  brand/. The preview PNG that social networks need is rendered from social.svg
  with `rsvg-convert` if it is installed (the deploy workflow installs it).
"""

import base64
import hashlib
import html
import json
import re
import shutil
import subprocess
import sys
from pathlib import Path

SRC = Path(__file__).resolve().parent
OUT = SRC.parent / "site"
BRAND = SRC.parent / "brand"
BASE = "https://kaboome-org.github.io/kaboome"
# (code, path prefix, name in its own language). The first one is the default.
LANGS = [("en", "", "English"), ("de", "de/", "Deutsch")]


def strings() -> dict[str, dict[str, str]]:
    table = {code: json.loads((SRC / f"{code}.json").read_text("utf-8")) for code, _, _ in LANGS}
    ref = set(table[LANGS[0][0]])
    for code, keys in table.items():
        missing, extra = ref - set(keys), set(keys) - ref
        if missing or extra:
            sys.exit(f"{code}.json: missing {sorted(missing)}, extra {sorted(extra)}")
    return table


def render(template: str, values: dict[str, str]) -> str:
    def sub(m: re.Match) -> str:
        key = m.group(1)
        if key not in values:
            sys.exit(f"placeholder {{{{{key}}}}} has no text")
        v = values[key]
        return v if key.endswith("_html") else html.escape(v, quote=True)

    return re.sub(r"\{\{(\w+)\}\}", sub, template)


def register(root: str) -> str:
    """Inline script registering the service worker, and its CSP hash source."""
    js = f'if ("serviceWorker" in navigator) navigator.serviceWorker.register("{root}sw.js");'
    return js, csp_hash(js)


def csp_hash(js: str) -> str:
    return "'sha256-" + base64.b64encode(hashlib.sha256(js.encode()).digest()).decode() + "'"


def landing(table: dict[str, dict[str, str]]) -> None:
    template = (SRC / "index.html").read_text("utf-8")
    alternates = "\n".join(
        [f'<link rel="alternate" hreflang="{c}" href="{BASE}/{p}">' for c, p, _ in LANGS]
        + [f'<link rel="alternate" hreflang="x-default" href="{BASE}/">']
    )
    for i, (code, prefix, _) in enumerate(LANGS):
        other_code, other_prefix, other_name = LANGS[(i + 1) % len(LANGS)]
        root = "../" * prefix.count("/")
        js, js_hash = register(root)
        values = {
            "register_html": js,
            "script_src_html": js_hash,
            **table[code],
            "lang": code,
            "root": root,
            "base": BASE,
            "canonical": f"{BASE}/{prefix}",
            "alternates_html": alternates,
            "other_lang": other_code,
            "other_label": other_name,
            "other_href": root + other_prefix or "./",
        }
        target = OUT / prefix / "index.html"
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(render(template, values), "utf-8")


OPEN_SCRIPT = """(function () {
  if ("serviceWorker" in navigator) navigator.serviceWorker.register("../sw.js");
  var de = (navigator.languages || [navigator.language || ""]).some(function (l) { return /^de\\b/i.test(l); });
  var lang = de ? "de" : "en";
  document.documentElement.lang = lang;
  var ref = location.hash.slice(1);
  var ok = /^[0-9a-v]{32}$/.test(ref);
  document.getElementById((ok ? "ok-" : "bad-") + lang).hidden = false;
  document.title = document.getElementById("title-" + lang).textContent;
  if (!ok) return;
  var url = "kaboome://open/" + ref;
  // Android hands intent: links to apps more reliably than custom schemes
  // (Chrome, the Google Calendar app's in-app browser).
  if (/Android/i.test(navigator.userAgent)) {
    url = "intent://open/" + ref + "#Intent;scheme=kaboome;package=dev.kaboome.desktop;end";
  }
  document.getElementById("open-" + lang).href = url;
  window.location.href = url;
})();"""


def open_page(table: dict[str, dict[str, str]]) -> None:
    prefix_of = {c: p for c, p, _ in LANGS}
    blocks = []
    for code, _, _ in LANGS:
        s = {k: html.escape(v) for k, v in table[code].items()}
        blocks.append(
            f"""  <span id="title-{code}" hidden>{s['open_title']}</span>
  <div id="ok-{code}" lang="{code}" hidden>
    <h1>{s['open_h']}</h1>
    <p>{s['open_p']}</p>
    <a class="btn primary" id="open-{code}" href="#">{s['open_button']}</a>
    <small>{s['open_small']} <a href="../{prefix_of[code]}">{s['open_what']}</a></small>
  </div>
  <div id="bad-{code}" lang="{code}" hidden>
    <h1>{s['invalid_h']}</h1>
    <p>{s['invalid_p']}</p>
    <small><a href="../{prefix_of[code]}">{s['open_what']}</a></small>
  </div>"""
        )
    page = f"""<!doctype html>
<html lang="{LANGS[0][0]}">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="robots" content="noindex">
<meta name="referrer" content="no-referrer">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'self'; img-src 'self'; script-src {csp_hash(OPEN_SCRIPT)}; worker-src 'self'; base-uri 'none'; form-action 'none'">
<title>{html.escape(table[LANGS[0][0]]['open_title'])}</title>
<link rel="icon" href="../favicon.svg" type="image/svg+xml">
<link rel="stylesheet" href="../style.css">
</head>
<body class="open">
<main>
  <img src="../favicon.svg" width="64" height="64" alt="">
{chr(10).join(blocks)}
</main>
<script>{OPEN_SCRIPT}</script>
</body>
</html>
"""
    (OUT / "open").mkdir(parents=True, exist_ok=True)
    (OUT / "open" / "index.html").write_text(page, "utf-8")


def social() -> None:
    """The link preview: brand/social-template.svg with brand/logo.svg inserted."""
    logo = (BRAND / "logo.svg").read_text("utf-8").strip()
    logo = re.sub(r"^<svg[^>]*>", "", logo).rsplit("</svg>", 1)[0]
    card = (BRAND / "social-template.svg").read_text("utf-8").replace("<!--LOGO-->", logo)
    (OUT / "social.svg").write_text(card, "utf-8")
    if shutil.which("rsvg-convert"):
        subprocess.run(["rsvg-convert", OUT / "social.svg", "-o", OUT / "social.png"], check=True)
    else:
        print("note: rsvg-convert not found, site/social.png not rendered (needed only for link previews)")


def main() -> None:
    table = strings()
    if OUT.exists():
        shutil.rmtree(OUT)
    OUT.mkdir()
    landing(table)
    open_page(table)
    shutil.copy(SRC / "style.css", OUT / "style.css")
    shutil.copy(SRC / "sw.js", OUT / "sw.js")
    shutil.copy(BRAND / "logo.svg", OUT / "favicon.svg")
    social()
    (OUT / ".nojekyll").touch()
    print("site/ built:", ", ".join(f"/{p}" for _, p, _ in LANGS), "+ /open/")


if __name__ == "__main__":
    main()
