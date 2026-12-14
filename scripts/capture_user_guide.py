#!/usr/bin/env python3
"""Capture canonical Cloak documentation as reviewable inputs for the offline guide.

The documentation pages come from a pinned local Regents checkout. Its
published interactive guides are captured separately, with URL/time/hash
provenance: they are not claimed to have been rendered from that checkout.

Network access is opt-in via --refresh. Subsequent runs reuse the captures in
the output JSON, so --offline produces identical inputs from unchanged sources.
App builds consume the checked-in guide artifact and do not run this script.
"""

from __future__ import annotations

import argparse
from concurrent.futures import ThreadPoolExecutor
from datetime import date, datetime, timezone
import hashlib
import html
from html.parser import HTMLParser
import json
from pathlib import Path
import re
import subprocess
import sys
from urllib.parse import unquote, urlsplit
from urllib.request import HTTPRedirectHandler, Request, build_opener


ORIGIN = "https://regents.sh"
REPOSITORY = "https://github.com/regents-ai/regents"
DOCS_ROOT = "platform/priv/public/docs/cloak"
CATALOG = "platform/lib/regents_web/docs/pages.ex"
PUBLIC_DOCUMENTS = "platform/lib/regents_web/public_documents.ex"
CLOAK_METADATA = "platform/lib/regents_web/cloak.ex"
GUIDE_CATALOG = "platform/lib/regents/cloak/guide.ex"
GUIDE_SOURCES = (
    "platform/lib/regents_web/cloak/guide_content.ex",
    "platform/lib/regents_web/cloak/guides.ex",
    "platform/lib/regents_web/cloak/guides_live.ex",
    "platform/lib/regents/cloak/guide_options.ex",
)
PRIVACY_POOLS = "privacy-pools-v2-per-tx-tor"
# These eight alternatives plus the default cover every substantive branch of
# the existing Markdown generator, including its eight valid network/assets.
# They preserve published instructions; they are not a live offline configurator.
PP_VARIANTS = (
    (
        "DMG, wallet-only Tor, imported seed, Base ETH, quorum on, prewarm off",
        "asset=eth&install=dmg&prewarm=false&quorum=true&tor=wallet_only&wallet=import_seed",
    ),
    ("Ethereum USDC, hardware wallet, quorum on", "network=ethereum&quorum=true&wallet=hardware_usb"),
    ("Ethereum ETH", "asset=eth&network=ethereum"),
    ("Ethereum USDT", "asset=usdt&network=ethereum"),
    ("Sepolia USDC, quorum on", "network=sepolia&quorum=true"),
    ("Sepolia ETH", "asset=eth&network=sepolia"),
    ("Sepolia USDT", "asset=usdt&network=sepolia"),
    ("Viewing-key wallet", "wallet=viewing_key"),
)


def sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


class CaptureError(ValueError):
    pass


class Literal:
    """A deliberately small parser for the static Elixir data used here.

    It never evaluates repository code. Unsupported syntax fails capture rather
    than silently dropping catalog pages or guessing release values.
    """

    def __init__(self, text: str, position: int = 0):
        self.text = text
        self.position = position

    def whitespace(self) -> None:
        while self.position < len(self.text):
            if self.text[self.position].isspace():
                self.position += 1
            elif self.text[self.position] == "#":
                end = self.text.find("\n", self.position)
                self.position = len(self.text) if end < 0 else end + 1
            else:
                break

    def take(self, token: str) -> bool:
        self.whitespace()
        if self.text.startswith(token, self.position):
            self.position += len(token)
            return True
        return False

    def expect(self, token: str) -> None:
        if not self.take(token):
            raise CaptureError(f"Expected {token!r} at static-data offset {self.position}")

    def parse(self):
        self.whitespace()
        if self.take("%{"):
            result = {}
            while not self.take("}"):
                self.whitespace()
                key = re.match(r"[a-zA-Z_][a-zA-Z0-9_?!]*", self.text[self.position:])
                if not key:
                    raise CaptureError(f"Unsupported static map key at offset {self.position}")
                self.position += len(key[0])
                self.expect(":")
                if key[0] in result:
                    raise CaptureError(f"Duplicate static map key {key[0]}")
                result[key[0]] = self.parse()
                if not self.take(","):
                    self.expect("}")
                    break
            return result
        for opening, closing, convert in (("[", "]", list), ("{", "}", tuple)):
            if self.take(opening):
                result = []
                while not self.take(closing):
                    result.append(self.parse())
                    if not self.take(","):
                        self.expect(closing)
                        break
                return convert(result)
        if self.take('"'):
            start = self.position - 1
            escaped = False
            while self.position < len(self.text):
                character = self.text[self.position]
                self.position += 1
                if character == '"' and not escaped:
                    raw = self.text[start:self.position]
                    if "#{" in raw:
                        raise CaptureError("Interpolated strings are not static capture metadata")
                    return json.loads(raw)
                escaped = character == "\\" and not escaped
            raise CaptureError("Unterminated static string")
        atom = re.match(r":[a-zA-Z_][a-zA-Z0-9_?!]*", self.text[self.position:])
        if atom:
            self.position += len(atom[0])
            return atom[0]
        stamp = re.match(r"~D\[(\d{4}-\d{2}-\d{2})\]", self.text[self.position:])
        if stamp:
            self.position += len(stamp[0])
            return stamp[1]
        for keyword, value in (("true", True), ("false", False), ("nil", None)):
            if re.match(keyword + r"\b", self.text[self.position:]):
                self.position += len(keyword)
                return value
        number = re.match(r"-?\d+(?:\.\d+)?", self.text[self.position:])
        if number:
            self.position += len(number[0])
            return json.loads(number[0])
        raise CaptureError(f"Unsupported static value at offset {self.position}")


def attribute(text: str, name: str):
    found = list(re.finditer(r"^\s*@" + re.escape(name) + r"\s+", text, re.MULTILINE))
    if len(found) != 1:
        raise CaptureError(f"Expected exactly one @{name} initializer")
    return Literal(text, found[0].end()).parse()


class Sources:
    def __init__(self, root: Path):
        self.root = root.resolve(strict=True)
        self.hashes: dict[str, str] = {}

    def path(self, relative: str) -> Path:
        candidate = self.root / relative
        if Path(relative).is_absolute() or ".." in Path(relative).parts:
            raise CaptureError(f"Invalid public source path: {relative}")
        for part in (candidate, *candidate.parents):
            if part == self.root:
                break
            if part.is_symlink():
                raise CaptureError(f"Linked source is not captured: {relative}")
        if not candidate.is_file():
            raise CaptureError(f"Missing public source: {relative}")
        return candidate

    def read(self, relative: str) -> str:
        data = self.path(relative).read_bytes()
        self.hashes[relative] = sha256(data)
        return data.decode("utf-8")

    def asset(self, web_path: str) -> dict:
        relative = "platform/priv/static" + web_path
        data = self.path(relative).read_bytes()
        digest = sha256(data)
        self.hashes[relative] = digest
        return {
            "source_path": relative,
            "path": "assets" + web_path,
            "source_sha256": digest,
            "size": len(data),
        }


def catalog_pages(sources: Sources) -> list[dict]:
    text = sources.read(CATALOG)
    matches = list(re.finditer(r'%\{\s*id:\s*"cloak"\s*,', text))
    if len(matches) != 1:
        raise CaptureError("Expected exactly one static Cloak product catalog")
    product = Literal(text, matches[0].start()).parse()
    if product["home_path"] != "/docs/cloak":
        raise CaptureError("Cloak documentation home changed; review the exporter")
    pages = []
    for group, entries in product["groups"]:
        for entry in entries:
            descriptor = entry["source"]
            if not isinstance(descriptor, tuple) or len(descriptor) != 2 or descriptor[0] != ":cloak_file":
                raise CaptureError("Cloak source is no longer a static Markdown file")
            key, name = entry["key"], descriptor[1]
            if not re.fullmatch(r"cloak(?:/[a-z0-9-]+)*", key):
                raise CaptureError(f"Unsupported canonical documentation key: {key}")
            pages.append({
                "id": "/docs/" + key,
                "title": entry["name"],
                "description": entry["description"],
                "group": group,
                "source_path": f"{DOCS_ROOT}/{name}.md",
            })
    registered = [page["source_path"] for page in pages]
    available = {str(path.relative_to(sources.root)) for path in (sources.root / DOCS_ROOT).rglob("*.md")}
    if len(set(registered)) != len(registered) or len({p["id"] for p in pages}) != len(pages):
        raise CaptureError("Duplicate Cloak documentation file or canonical route")
    if set(registered) != available:
        raise CaptureError(f"Catalog/files mismatch: missing={set(registered) - available}, unregistered={available - set(registered)}")
    if not any(page["id"] == "/docs/cloak/inference" for page in pages):
        raise CaptureError("The inference guide must exist before exporting")
    return sorted(pages, key=lambda page: page["id"] != "/docs/cloak/inference")


def fill_placeholders(markdown: str, docs_release: str, release: dict) -> str:
    replacements = {
        "cloak_docs_release": docs_release,
        "cloak_version": f"v{release['release']} {release['channel']}",
        "cloak_release": release["release"],
        "cloak_tag": release["tag"],
        "cloak_dmg_filename": release["dmg_filename"],
        "cloak_dmg_url": release["dmg_url"],
        "cloak_sums_url": release["sums_url"],
        "cloak_release_url": release["release_url"],
        "cloak_dmg_sha256": release["dmg_sha256"],
        "origin": ORIGIN,
    }
    for name, value in replacements.items():
        markdown = markdown.replace("{{" + name + "}}", value)
    unresolved = re.findall(r"\{\{[^{}]+\}\}", markdown)
    if unresolved:
        raise CaptureError(f"Unresolved documentation placeholders: {unresolved}")
    return markdown


def strip_h1(markdown: str) -> str:
    """Match the canonical Docs body behavior without removing fenced comments."""
    output = []
    fence = None
    for line in markdown.splitlines():
        marker = re.match(r"^\s*(`{3,}|~{3,})", line)
        if marker:
            token = marker[1]
            if fence is None:
                fence = token
            elif token[0] == fence[0] and len(token) >= len(fence):
                fence = None
        if fence is not None or not line.startswith("# "):
            output.append(line)
    return "\n".join(output).strip()


def split_frontmatter(markdown: str) -> tuple[dict[str, str], str]:
    if not markdown.startswith("---\n") or "\n---\n" not in markdown[4:]:
        raise CaptureError("Published guide is missing its Markdown frontmatter")
    front, body = markdown[4:].split("\n---\n", 1)
    metadata = {}
    for line in front.splitlines():
        match = re.match(r"^([a-z_]+):\s*(.*)$", line)
        if match:
            value = match[2]
            metadata[match[1]] = json.loads(value) if value.startswith('"') else value
    return metadata, body.strip()


def h2_sections(markdown: str) -> dict[str, str]:
    result = {}
    current_key = None
    current: list[str] = []
    fence = None
    for line in markdown.splitlines():
        marker = re.match(r"^\s*(`{3,}|~{3,})", line)
        if marker:
            token = marker[1]
            if fence is None:
                fence = token
            elif token[0] == fence[0] and len(token) >= len(fence):
                fence = None
        if fence is None and line.startswith("## "):
            if current_key is not None:
                result[current_key] = "\n".join(current).strip()
            step = re.match(r"## (\d+)\.", line)
            current_key = step[1] if step else line
            if current_key in result:
                raise CaptureError(f"Duplicate guide section key: {current_key}")
            current = []
        if current_key is not None:
            current.append(line)
    if current_key is not None:
        result[current_key] = "\n".join(current).strip()
    return result


def configuration_appendix(default: str, variants: list[tuple[str, str]]) -> str:
    baseline = h2_sections(default)
    if not all(str(step) in baseline for step in range(1, 7)):
        raise CaptureError("Privacy Pools guide structure changed; review variant coverage")
    seen = set(baseline.items())
    additions = []
    for label, markdown in variants:
        _, body = split_frontmatter(markdown)
        sections = h2_sections(body)
        if sections.keys() != baseline.keys():
            raise CaptureError("Privacy Pools variant section set differs from the default")
        changed = []
        for key, section in sections.items():
            if section != baseline[key] and (key, section) not in seen:
                changed.append(section)
                seen.add((key, section))
        if changed:
            additions.append(
                "<details>\n<summary>" + html.escape(label) + "</summary>\n\n"
                + "\n\n".join(changed) + "\n\n</details>"
            )
    return (
        "\n\n## Captured configuration alternatives\n\n"
        "These are read-only snapshots of the website's alternative instructions. "
        "Each expandable section contains changed steps; unchanged steps remain above. "
        "They do not run a configurator or change Cloak's settings.\n\n"
        + "\n\n".join(additions)
    )


def canonical_asset(url: str, sources: Sources) -> str | None:
    parsed = urlsplit(url)
    if parsed.netloc and (parsed.scheme != "https" or parsed.netloc != "regents.sh"):
        return None
    path = unquote(parsed.path)
    if not path.startswith("/images/cloak/"):
        return None
    if ".." in Path(path).parts:
        raise CaptureError("Invalid published asset path")
    relative = "platform/priv/static" + path
    if not (sources.root / relative).is_file():
        path = re.sub(r"-[a-f0-9]{32}(?=\.[^./]+$)", "", path)
    sources.path("platform/priv/static" + path)
    return path


class GuideImages(HTMLParser):
    def __init__(self):
        super().__init__()
        self.images: list[dict[str, str]] = []

    def handle_starttag(self, tag: str, attrs) -> None:
        item = dict(attrs)
        if tag == "img" and "/images/cloak/" in item.get("src", ""):
            self.images.append({"src": item["src"], "alt": item.get("alt", "Cloak guide screenshot")})


class SameOriginRedirect(HTTPRedirectHandler):
    def redirect_request(self, request, response, code, message, headers, new_url):
        parsed = urlsplit(new_url)
        if (parsed.scheme, parsed.netloc) != ("https", "regents.sh"):
            raise CaptureError("Published guide redirected outside regents.sh")
        return super().redirect_request(request, response, code, message, headers, new_url)


def capture(url_and_kind: tuple[str, str]) -> tuple[str, dict]:
    url, kind = url_and_kind
    wanted = "text/markdown" if kind == "markdown" else "text/html"
    # The explicit .md controller serves Markdown with */*. Its current generic
    # Accept: text/markdown middleware treats the .md suffix as part of the slug
    # and returns 406, so request the explicit resource and verify its MIME type.
    accept = "*/*" if kind == "markdown" else wanted
    request = Request(url, headers={"Accept": accept, "User-Agent": "Cloak-Offline-Docs-Capture/1"})
    try:
        response = build_opener(SameOriginRedirect()).open(request, timeout=30)
    except OSError as error:
        raise CaptureError(f"Cannot capture {url}: {error}") from error
    with response:
        content_type = response.headers.get_content_type()
        if content_type != wanted:
            raise CaptureError(f"Unexpected content type for {url}: {content_type}")
        data = response.read(2_000_001)
        if len(data) > 2_000_000:
            raise CaptureError(f"Published guide response is too large: {url}")
        text = data.decode("utf-8")
        result = {
            "url": url,
            "captured_at": datetime.now(timezone.utc).isoformat(timespec="seconds"),
            "sha256": sha256(data),
            "content_type": content_type,
        }
        if kind == "markdown":
            split_frontmatter(text)
            result["markdown"] = text
        else:
            parser = GuideImages()
            parser.feed(text)
            result["images"] = parser.images
    return url, result


def capture_metadata(item: dict, kind: str) -> dict:
    return {key: item[key] for key in ("url", "captured_at", "sha256")} | {"kind": kind}


def git_value(root: Path, *arguments: str) -> str:
    return subprocess.check_output(["git", "-C", str(root), *arguments], text=True).strip()


def generate(arguments) -> dict:
    sources = Sources(arguments.regents_dir)
    pages = catalog_pages(sources)
    docs_release = attribute(sources.read(PUBLIC_DOCUMENTS), "cloak_docs_release")
    release = attribute(sources.read(CLOAK_METADATA), "release_checksums")
    guides = attribute(sources.read(GUIDE_CATALOG), "guides")
    for path in GUIDE_SOURCES:
        sources.read(path)
    slugs = [guide["slug"] for guide in guides]
    if len(set(slugs)) != len(slugs) or PRIVACY_POOLS not in slugs:
        raise CaptureError("Interactive guide registry is incomplete or duplicated")
    if any(not re.fullmatch(r"[a-z0-9-]+", slug) for slug in slugs):
        raise CaptureError("Unexpected interactive guide slug")

    cache = json.loads(arguments.output.read_text()) if arguments.output.is_file() else {}
    published = dict(cache.get("published_inputs", {}))
    media = dict(cache.get("media_inputs", {}))
    markdown_urls = [f"{ORIGIN}/cloak/guides/{slug}.md" for slug in slugs]
    markdown_urls += [f"{ORIGIN}/cloak/guides/{PRIVACY_POOLS}.md?{query}" for _, query in PP_VARIANTS]
    html_urls = [f"{ORIGIN}/cloak/guides/{slug}" for slug in slugs]
    html_urls += [f"{ORIGIN}/cloak/guides/{PRIVACY_POOLS}?install=dmg"]
    if arguments.refresh:
        tasks = [(url, "markdown") for url in markdown_urls] + [(url, "html") for url in html_urls]
        with ThreadPoolExecutor(max_workers=4) as pool:
            for url, result in pool.map(capture, tasks):
                (published if "markdown" in result else media)[url] = result
    for url in markdown_urls:
        item = published.get(url)
        if not item or sha256(item["markdown"].encode()) != item["sha256"]:
            raise CaptureError(f"Missing or changed cached capture for {url}; run --refresh explicitly")
    for url in html_urls:
        if url not in media:
            raise CaptureError(f"Missing cached HTML media inventory for {url}; run --refresh explicitly")

    for page in pages:
        raw = sources.read(page["source_path"])
        body = strip_h1(fill_placeholders(raw, docs_release, release))
        page["markdown"] = f"# {page['title']}\n\n{page['description']}\n\n{body}\n"
        page.update({
            "source_url": ORIGIN + page["id"],
            "source_sha256": sources.hashes[page["source_path"]],
            "source_kind": "repository",
        })

    for slug in slugs:
        url = f"{ORIGIN}/cloak/guides/{slug}.md"
        item = published[url]
        metadata, body = split_frontmatter(item["markdown"])
        source_captures = [capture_metadata(item, "published_markdown")]
        image_urls = [f"{ORIGIN}/cloak/guides/{slug}"]
        if slug == PRIVACY_POOLS:
            image_urls.append(f"{ORIGIN}/cloak/guides/{slug}?install=dmg")
        images = {}
        for image_url in image_urls:
            image_capture = media[image_url]
            source_captures.append(capture_metadata(image_capture, "published_html_media"))
            for image in image_capture["images"]:
                asset = canonical_asset(image["src"], sources)
                if asset:
                    images.setdefault(asset, image["alt"])
        if images:
            body += "\n\n## Screenshots\n\n" + "\n\n".join(
                f"![{alt.replace('[', r'\[').replace(']', r'\]')}]({ORIGIN}{path})"
                for path, alt in images.items()
            )
        if slug == PRIVACY_POOLS:
            variants = []
            for label, query in PP_VARIANTS:
                variant = published[f"{url}?{query}"]
                variants.append((label, variant["markdown"]))
                source_captures.append(capture_metadata(variant, "published_markdown_variant"))
            # Compare variants with the captured default, before screenshot augmentation.
            _, default = split_frontmatter(item["markdown"])
            body += configuration_appendix(default, variants)
        pages.append({
            "id": "/cloak/guides/" + slug,
            "title": metadata.get("title", slug),
            "group": "Walkthroughs",
            "markdown": body + "\n",
            "source_url": url,
            "source_sha256": item["sha256"],
            "source_kind": "published_snapshot",
            "source_captures": source_captures,
        })

    assets = {}
    for page in pages:
        def rewrite_asset(match):
            target = match[1]
            path = canonical_asset(target, sources)
            if path:
                assets[path] = sources.asset(path)
                return "](" + ORIGIN + path + ")"
            return match[0]
        page["markdown"] = re.sub(r"\]\(([^)\s]+)\)", rewrite_asset, page["markdown"])
        if re.search(r"\{\{[^{}]+\}\}", page["markdown"]):
            raise CaptureError(f"Unresolved placeholder in {page['id']}")

    for relative, expected in sources.hashes.items():
        if sha256(sources.path(relative).read_bytes()) != expected:
            raise CaptureError(f"Source changed during capture: {relative}; rerun from a stable checkout")
    revision = git_value(sources.root, "rev-parse", "HEAD")
    if arguments.expected_revision and revision != arguments.expected_revision:
        raise CaptureError(f"Wrong Regents revision: {revision}")
    dirty = bool(git_value(sources.root, "status", "--porcelain", "--untracked-files=all", "--", *sorted(sources.hashes)))
    snapshot_date = arguments.snapshot_date or cache.get("snapshot_date") or datetime.now(timezone.utc).date().isoformat()
    date.fromisoformat(snapshot_date)
    return {
        "schema_version": 1,
        "docs_release": docs_release,
        "snapshot_date": snapshot_date,
        "source": {
            "repository": REPOSITORY,
            "revision": revision,
            "dirty": dirty,
            "input_hashes": dict(sorted(sources.hashes.items())),
            "release_metadata": release,
            "published_guides_note": "Interactive guides are separately captured published snapshots; the repository revision does not identify their deployed source.",
        },
        "pages": pages,
        "assets": [assets[path] for path in sorted(assets)],
        "published_inputs": {url: published[url] for url in markdown_urls},
        "media_inputs": {url: media[url] for url in html_urls},
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--regents-dir", type=Path, required=True)
    parser.add_argument("--output", type=Path, default=Path(__file__).resolve().parents[1] / "reference/user-guide-source.json")
    parser.add_argument("--expected-revision", help="Fail if the local Regents HEAD differs")
    parser.add_argument("--snapshot-date", help="Snapshot label as YYYY-MM-DD; cached label is reused offline")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--refresh", action="store_true", help="Explicitly refresh published guide and image inventories over HTTPS")
    mode.add_argument("--offline", action="store_true", help="Use cached published inputs only (the default)")
    arguments = parser.parse_args()
    try:
        result = generate(arguments)
        encoded = json.dumps(result, ensure_ascii=False, indent=2) + "\n"
        arguments.output.parent.mkdir(parents=True, exist_ok=True)
        temporary = arguments.output.with_suffix(arguments.output.suffix + ".tmp")
        temporary.write_text(encoded, encoding="utf-8")
        temporary.replace(arguments.output)
        print(f"Captured {len(result['pages'])} pages and {len(result['assets'])} assets; docs {result['docs_release']}, Regents {result['source']['revision']}, dirty={result['source']['dirty']}")
        print(arguments.output)
        return 0
    except (CaptureError, OSError, ValueError, KeyError, subprocess.CalledProcessError) as error:
        print(f"Capture failed: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
