import argparse
import datetime
import html
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SHELL = ROOT / "site" / "download" / "index.html"
OUT = ROOT / "site" / "changelog" / "index.html"
SHOTS = ROOT / "site" / "assets" / "img" / "changelog"
SITE = "https://vscrybe.dalgoridim.com/"
URL = f"{SITE}changelog/"
TITLE = "VScrybe changelog"
DESCRIPTION = "What's new in each version of VScrybe, the offline voice note transcriber."
GROUPS = {"Added": "New", "Changed": "Improvements", "Fixed": "Fixes"}

RELEASE = re.compile(r"^## \[?(?P<version>Unreleased|\d+\.\d+\.\d+(?:-[0-9A-Za-z.]+)?)\]?(?: - (?P<date>\d{4}-\d{2}-\d{2}))?\s*$")
REFERENCE = re.compile(r"^\[[^\]]+\]:\s")
BANNER = re.compile(r"^<!-- banner: (?P<headline>.+?) \| (?P<image>[a-z0-9-]+) -->$")
AREA = re.compile(r"^\*\*(?P<area>[^*]+)\*\*: (?P<text>.+)$")


def inline(text: str) -> str:
    out = []
    for part in re.split(r"(`[^`]+`)", text):
        if part.startswith("`") and part.endswith("`") and len(part) > 1:
            code = part[1:-1]
            out.append(command(code) if code.startswith("vscrybe ") else f"<code>{html.escape(code)}</code>")
            continue
        part = html.escape(part, quote=False)
        part = re.sub(r"\*\*(.+?)\*\*", r"<strong>\1</strong>", part)
        part = re.sub(r"\[([^\]]+)\]\(([^)]+)\)", r'<a class="link" href="\2">\1</a>', part)
        out.append(part)
    return "".join(out)


def command(code: str) -> str:
    assert not re.search(r"[|<>]", code), f"`{code}` must run as written when copied: no | or <placeholders>"
    escaped = html.escape(code)
    return (
        f'<button type="button" class="cmd" x-data="command" @click="copy($event)" '
        f'data-command="{escaped}" title="Copy command"><code>{escaped}</code>'
        '<span class="cmd-copied" aria-hidden="true"><svg class="icon"><use href="/assets/icons.svg#check"/></svg><span x-text="label">Copied</span></span></button>'
    )


def blocks(lines: list[str]) -> list[tuple[str, str]]:
    found: list[tuple[str, str]] = []
    previous = ""
    for line in lines:
        if REFERENCE.match(line):
            previous = ""
            continue
        if line.startswith("  ") and found:
            kind, text = found[-1]
            found[-1] = (kind, f"{text} {line.strip()}")
        elif line.startswith("- "):
            found.append(("item", line[2:]))
        elif line.startswith("### "):
            found.append(("group", line[4:]))
        elif BANNER.match(line):
            found.append(("banner", line))
        elif line.strip() and found and found[-1][0] == "text" and previous.strip():
            found[-1] = ("text", f"{found[-1][1]} {line}")
        elif line.strip():
            found.append(("text", line))
        previous = line
    return found


def item(text: str) -> str:
    labelled = AREA.match(text)
    if not labelled:
        return f"<li><span>{inline(text)}</span></li>"
    rest = labelled["text"]
    return f"<li><strong>{inline(labelled['area'])}</strong><span>{inline(rest[:1].upper() + rest[1:])}</span></li>"


def hero(version: str, headline: str, image: str) -> str:
    shots = {theme: SHOTS / f"{image}-{theme}.webp" for theme in ("light", "dark")}
    missing = [str(path.relative_to(ROOT)) for path in shots.values() if not path.exists()]
    assert not missing, f"the {version} banner needs {', '.join(missing)}"
    images = "".join(
        f'<img class="shot {theme}-only" src="/assets/img/changelog/{path.name}" alt="" loading="lazy">'
        for theme, path in shots.items()
    )
    return (
        f'<figure class="entry-hero">{images}'
        f'<figcaption><span class="entry-hero-version">v{version}</span>'
        f'<p class="entry-hero-title">{inline(headline)}</p></figcaption></figure>'
    )


def long_date(iso: str) -> str:
    day = datetime.date.fromisoformat(iso)
    return f"{day.day} {day:%B %Y}"


def entry(version: str, date: str, lines: list[str]) -> str:
    assert date, f"## [{version}] needs a date: ## [{version}] - YYYY-MM-DD"
    body: list[str] = []
    group: tuple[str, list[str]] | None = None
    banner = None

    def close_group():
        nonlocal group
        if group:
            title, items = group
            assert items, f"the {title} group in {version} has no items"
            body.append(f'<section class="entry-group"><h3>{html.escape(GROUPS.get(title, title))}</h3><ul>{"".join(items)}</ul></section>')
            group = None

    for kind, text in blocks(lines):
        if kind == "banner":
            assert banner is None, f"{version} has two banners"
            banner = BANNER.match(text)
        elif kind == "text":
            close_group()
            if banner:
                body.append(hero(version, banner["headline"], banner["image"]))
                banner = None
            body.append(f'<p class="entry-lead">{inline(text)}</p>')
        elif kind == "group":
            close_group()
            group = (text, [])
        else:
            assert group, f"{version} has a change outside a ### group: {text[:60]}"
            group[1].append(item(text))
    close_group()
    assert banner is None, f"the {version} banner needs a lead paragraph under it"
    return (
        f'      <article class="entry" id="v{version}">\n'
        f'        <div class="entry-meta"><h2 class="entry-version">v{version}</h2>'
        f'<time datetime="{date}">{long_date(date)}</time></div>\n'
        f'        <div class="entry-body">\n'
        + "".join(f"          {part}\n" for part in body)
        + "        </div>\n      </article>\n"
    )


def releases(changelog: str, preview: str | None) -> list[tuple[str, str, list[str]]]:
    found = []
    for section in re.split(r"^(?=## )", changelog, flags=re.M):
        lines = section.rstrip().splitlines()
        heading = RELEASE.match(lines[0]) if lines else None
        if not heading:
            continue
        version, date = heading["version"], heading["date"]
        if version == "Unreleased":
            if not preview:
                continue
            version, date = preview, datetime.date.today().isoformat()
        found.append((version, date, lines[1:]))
    versions = [version for version, _, _ in found]
    assert len(versions) == len(set(versions)), f"CHANGELOG.md lists a version twice: {versions}"
    return found


def entries(changelog: str, preview: str | None) -> list[str]:
    return [entry(version, date, lines) for version, date, lines in releases(changelog, preview)]


def notes(changelog: str, version: str, preview: bool) -> str:
    match = [lines for found, _, lines in releases(changelog, version if preview else None) if found == version]
    assert match, f"CHANGELOG.md has no section for {version}"
    out: list[str] = []
    for kind, text in blocks(match[0]):
        if kind == "banner":
            banner = BANNER.match(text)
            out.append(f"![{banner['headline']}]({SITE}assets/img/changelog/{banner['image']}-light.webp)")
            out.append(f"### {banner['headline']}")
        elif kind == "group":
            out.append(f"### {GROUPS.get(text, text)}")
        elif kind == "item" and out and out[-1].startswith("- "):
            out[-1] += f"\n- {text}"
        elif kind == "item":
            out.append(f"- {text}")
        else:
            out.append(text)
    out.append(f"[Full changelog]({URL}#v{version})")
    return "\n\n".join(out) + "\n"


DOWNLOADS = [
    ("windows", "Windows", "/download/?get=windows"),
    ("apple", "macOS", [("Apple silicon", "/download/?get=macArm"), ("Intel Mac", "/download/?get=macIntel")]),
    ("linux", "Linux", [("Ubuntu .deb", "/download/?get=deb"), ("AppImage", "/download/?get=appimage")]),
]
ELSEWHERE = [
    ("github", "GitHub releases", "https://github.com/Invalid8/vscrybe/releases"),
    ("arrow-right", "Report an issue", "https://github.com/Invalid8/vscrybe/issues"),
]
CHEVRON = '<svg class="rail-chevron" viewBox="0 0 16 16" aria-hidden="true"><path d="M4 6l4 4 4-4" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/></svg>'


def icon(name: str) -> str:
    return f'<svg class="icon"><use href="/assets/icons.svg#{name}"/></svg>'


def rail_link(glyph: str, label: str, target) -> str:
    if isinstance(target, str):
        return f'<a class="rail-link" href="{target}">{icon(glyph)}{html.escape(label)}</a>'
    builds = "".join(f'<a class="rail-sublink" href="{href}">{html.escape(name)}</a>' for name, href in target)
    return (
        f'<details class="rail-menu"><summary class="rail-link">{icon(glyph)}{html.escape(label)}{CHEVRON}</summary>'
        f'<div class="rail-builds">{builds}</div></details>'
    )


def rail(latest: str) -> str:
    minor = ".".join(latest.split(".")[:2])
    group = lambda title, links: (
        f'<nav class="rail-group" aria-label="{title}"><p class="rail-title">{title}</p>'
        + "".join(rail_link(*link) for link in links)
        + "</nav>"
    )
    return f'    <aside class="changes-rail">{group(f"Download {minor}", DOWNLOADS)}{group("Elsewhere", ELSEWHERE)}</aside>\n'


def page(preview: str | None) -> str:
    head, rest = SHELL.read_text().split("<main>", 1)
    footer = rest.split("</main>", 1)[1]
    for pattern, value in [
        (r"<title>[^<]*</title>", f"<title>{TITLE}</title>"),
        (r'(<meta name="description" content=")[^"]*', rf"\g<1>{DESCRIPTION}"),
        (r'(<link rel="canonical" href=")[^"]*', rf"\g<1>{URL}"),
        (r'(<meta property="og:url" content=")[^"]*', rf"\g<1>{URL}"),
        (r'(<meta property="og:title" content=")[^"]*', rf"\g<1>{TITLE}"),
        (r'(<meta property="og:description" content=")[^"]*', rf"\g<1>{DESCRIPTION}"),
    ]:
        head, count = re.subn(pattern, value, head, count=1)
        assert count == 1, f"the download page lost {pattern}"
    changelog = (ROOT / "CHANGELOG.md").read_text()
    main = (
        "<main>\n"
        '    <section class="page-head">\n'
        "      <h1>Changelog</h1>\n"
        "      <p class=\"muted\">What's new in each version of VScrybe.</p>\n"
        "    </section>\n\n"
        '    <div class="changelog">\n'
        '    <section class="changes">\n'
        f"{''.join(entries(changelog, preview))}"
        "    </section>\n"
        f"{rail(releases(changelog, preview)[0][0])}"
        "    </div>\n"
        "  </main>"
    )
    return f"{head}{main}{footer}"


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--preview", metavar="VERSION", help="show the Unreleased section as this version, dated today")
    parser.add_argument("--notes", metavar="VERSION", help="print the GitHub release notes for this version and stop")
    args = parser.parse_args()
    if args.notes:
        print(notes((ROOT / "CHANGELOG.md").read_text(), args.notes, args.preview == args.notes), end="")
        raise SystemExit
    OUT.parent.mkdir(exist_ok=True)
    OUT.write_text(page(args.preview))
    print(f"Wrote {OUT.relative_to(ROOT)}")
