#!/usr/bin/env python3
"""Builds the site's /docs page from docs/README.md.

    python3 scripts/docs-page.py

Writes web/app/docs/content.ts (the page's HTML and table of contents) and one
SVG per Mermaid block in web/public/docs/, rendered with mermaid-cli in the
site's colours. Nothing renders Markdown or Mermaid in the browser. Needs
python3's markdown module, npx and Google Chrome (CHROME, default
/usr/bin/google-chrome). Run it again after editing docs/README.md.
"""
import html, json, os, pathlib, re, subprocess, sys, tempfile

import markdown

ROOT = pathlib.Path(__file__).resolve().parent.parent
SOURCE = ROOT / "docs/README.md"
SVG_DIR = ROOT / "web/public/docs"
CONTENT = ROOT / "web/app/docs/content.ts"
REPO = "https://github.com/Ansh-699/longtail-broker"
CHROME = os.environ.get("CHROME", "/usr/bin/google-chrome")

# The site's own palette and body font (web/app/globals.css).
MERMAID_CONFIG = {
    "theme": "base",
    "themeVariables": {
        "fontFamily": "-apple-system, BlinkMacSystemFont, Segoe UI, Arial, sans-serif",
        "fontSize": "14px",
        "background": "#ffffff",
        "primaryColor": "#ffffff", "primaryTextColor": "#1a1b1b", "primaryBorderColor": "#1a1b1b",
        "secondaryColor": "#f4f4f1", "tertiaryColor": "#f4f4f1",
        "lineColor": "#5f615f", "textColor": "#1a1b1b",
        "clusterBkg": "#f4f4f1", "clusterBorder": "#d9dad6",
        "edgeLabelBackground": "#ffffff",
        "actorBkg": "#ffffff", "actorBorder": "#1a1b1b", "actorTextColor": "#1a1b1b",
        "signalColor": "#1a1b1b", "signalTextColor": "#1a1b1b",
        "noteBkgColor": "#ffe3d5", "noteBorderColor": "#fa5513", "noteTextColor": "#1a1b1b",
        "activationBkgColor": "#ffe3d5", "labelBoxBkgColor": "#f4f4f1", "labelBoxBorderColor": "#d9dad6",
        "altBackground": "#f4f4f1",
    },
    "flowchart": {"nodeSpacing": 28, "rankSpacing": 44, "wrappingWidth": 170, "padding": 10},
    "sequence": {"wrap": True, "width": 118, "actorMargin": 26, "messageMargin": 26, "boxMargin": 6,
                 "messageFontSize": 14, "noteFontSize": 13, "actorFontSize": 14},
}

# CI and prepare.mjs refuse a built file that names a server secret or carries
# these strings (ci.yml, deploy/cloudflare/prepare.mjs). The page says what the
# secret is instead of its name; the names stay in docs/README.md.
FOR_THE_SITE = [
    ("`WORKER_SERVICE_TOKEN`", "the service token"),
    ("WORKER_SERVICE_TOKEN", "the service token"),
    ("`SERVICE_TOKEN`, `COINGECKO_API_KEY`", "two secrets: the service token and the CoinGecko key"),
    ("`COINGECKO_API_KEY`", "the CoinGecko key"),
]
REFUSED = re.compile(r"COINGECKO_API_KEY|PRIVY_APP_SECRET|PRIVY_AUTHORIZATION_KEY|ANTHROPIC_API_KEY|JUPITER_API_KEY"
                     r"|CLOUDFLARE_AI_TOKEN|SERVICE_TOKEN|KEYPAIR_JSON|pro-api\.coingecko\.com|rehearsal|Simulate a sale"
                     r"|FIXT|127\.0\.0\.1:|PRIVATE KEY")


def render(sources, work):
    """Each Mermaid source to an SVG; a source that does not render stops the build."""
    puppeteer = work / "puppeteer.json"
    puppeteer.write_text(json.dumps({"executablePath": CHROME, "args": ["--no-sandbox", "--headless=new"]}))
    config = work / "mermaid.json"
    config.write_text(json.dumps(MERMAID_CONFIG))
    SVG_DIR.mkdir(parents=True, exist_ok=True)
    for old in SVG_DIR.glob("diagram-*.svg"):
        old.unlink()
    names = []
    for i, src in enumerate(sources, 1):
        mmd, svg = work / f"diagram-{i}.mmd", SVG_DIR / f"diagram-{i}.svg"
        mmd.write_text(src)
        subprocess.run(["npx", "-y", "@mermaid-js/mermaid-cli@11", "-p", str(puppeteer), "-c", str(config),
                        "-b", "transparent", "-i", str(mmd), "-o", str(svg)],
                       check=True, env={**os.environ, "PUPPETEER_SKIP_DOWNLOAD": "1"}, stdout=subprocess.DEVNULL)
        text = svg.read_text()
        if "Syntax error" in text or "<svg" not in text:
            sys.exit(f"diagram {i} did not render")
        names.append(svg.name)
    return names


def size(svg):
    """Width and height from the SVG's viewBox, for the img element."""
    m = re.search(r'viewBox="[-\d.]+ [-\d.]+ ([\d.]+) ([\d.]+)"', svg.read_text())
    return round(float(m[1])), round(float(m[2]))


def link(href):
    """Relative links in docs/README.md point into the repository: on the site they go to GitHub."""
    if re.match(r"^(https?:|mailto:|#|/)", href):
        return href
    path, _, frag = href.partition("#")
    parts = []
    for part in ("docs/" + path).split("/"):
        if part == "..":
            parts.pop()
        elif part and part != ".":
            parts.append(part)
    target = "/".join(parts)
    kind = "tree" if href.endswith("/") or not re.search(r"\.\w+$", target) else "blob"
    return f"{REPO}/{kind}/main/{target}" + (f"#{frag}" if frag else "")


def main():
    text = SOURCE.read_text()
    sources = re.findall(r"^```mermaid\n(.*?)^```$", text, flags=re.S | re.M)
    with tempfile.TemporaryDirectory(prefix="broker-docs-") as tmp:
        svgs = render(sources, pathlib.Path(tmp))

    title = re.search(r"^# (.+)$", text, flags=re.M)[1]
    body = re.sub(r"^# .+\n", "", text, count=1, flags=re.M)
    counter = iter(range(1, len(sources) + 1))
    body = re.sub(r"^```mermaid\n.*?^```$", lambda _: f"\nDIAGRAM{next(counter)}\n", body, flags=re.S | re.M)
    for a, b in FOR_THE_SITE:
        body = body.replace(a, b)

    md = markdown.Markdown(extensions=["tables", "fenced_code", "toc"], extension_configs={"toc": {"toc_depth": "2-3"}})
    out = md.convert(body)
    toc = [{"id": t["id"], "text": html.unescape(t["name"]), "children": [{"id": c["id"], "text": html.unescape(c["name"])} for c in t["children"]]}
           for t in md.toc_tokens]

    def figure(m):
        i = int(m[1])
        name = svgs[i - 1]
        w, h = size(SVG_DIR / name)
        src = f"/docs/{name}"
        return (f'<figure class="diagram"><a href="{src}" aria-label="Open diagram {i} on its own">'
                f'<img src="{src}" width="{w}" height="{h}" loading="lazy" alt="Diagram {i}, drawn from the Mermaid source in docs/README.md" '
                f'style="--w:{w}px"></a><figcaption>Diagram {i} of {len(svgs)}. Open it on its own to zoom.</figcaption></figure>')

    out = re.sub(r"<p>DIAGRAM(\d+)</p>", figure, out)
    out = re.sub(r'href="([^"]+)"', lambda m: f'href="{html.escape(link(html.unescape(m[1])), quote=True)}"', out)
    out = re.sub(r"<table>", '<div class="table"><table>', out).replace("</table>", "</table></div>")
    out = re.sub(r'<a href="(https?://[^"]+)"', r'<a href="\1" rel="noreferrer"', out)

    bad = REFUSED.search(out)
    if bad:
        sys.exit(f"the page would carry {bad[0]!r}: add it to FOR_THE_SITE")
    for name in svgs:
        bad = REFUSED.search((SVG_DIR / name).read_text())
        if bad:
            sys.exit(f"{name} would carry {bad[0]!r}")

    CONTENT.parent.mkdir(parents=True, exist_ok=True)
    CONTENT.write_text(
        "// Generated by scripts/docs-page.py from docs/README.md. Do not edit: edit the Markdown and run the script.\n"
        f"export const TITLE = {json.dumps(title)};\n"
        f"export const TOC: {{ id: string; text: string; children: {{ id: string; text: string }}[] }}[] = {json.dumps(toc, indent=1)};\n"
        f"export const HTML = {json.dumps(out)};\n")
    print(f"{len(svgs)} diagrams rendered to {SVG_DIR.relative_to(ROOT)}, page content in {CONTENT.relative_to(ROOT)}")


if __name__ == "__main__":
    main()
