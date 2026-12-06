import importlib.util
import re
from html.parser import HTMLParser
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[3]
spec = importlib.util.spec_from_file_location("changelog_page", ROOT / "packaging" / "changelog_page.py")
changelog_page = importlib.util.module_from_spec(spec)
spec.loader.exec_module(changelog_page)

VOID = {"img", "meta", "link", "br", "hr", "input", "source"}


class Balance(HTMLParser):
    def __init__(self):
        super().__init__()
        self.stack: list[str] = []

    def handle_starttag(self, tag, attrs):
        if tag not in VOID:
            self.stack.append(tag)

    def handle_endtag(self, tag):
        assert self.stack and self.stack[-1] == tag, f"</{tag}> closes <{self.stack[-1] if self.stack else None}>"
        self.stack.pop()


def balanced(markup: str) -> None:
    parser = Balance()
    parser.feed(markup)
    assert parser.stack == [], f"left open: {parser.stack}"


def render(changelog: str, preview: str | None = None) -> str:
    return "".join(changelog_page.entries(changelog, preview))


SAMPLE = """# Changelog

Intro paragraph that is not a release.

## [Unreleased]

### Added
- **Area**: something new.

## [1.2.0] - 2026-11-07

### Added
- **Command line**: `--format srt|vtt` writes subtitles, and
  continues on a second line.
- A line without an area label.

### Fixed
- **Timestamps**: no longer go backwards.

## [1.1.0] - 2026-10-03

[Read the post](https://example.com) about this release.

### Changed
- Plain change with <angle> & ampersand.

[1.2.0]: https://github.com/example/compare/v1.1.0...v1.2.0
"""


def test_the_real_changelog_renders_and_balances():
    changelog = (ROOT / "CHANGELOG.md").read_text()
    rendered = render(changelog, "9.9.9")
    balanced(rendered)
    for version, _, _ in changelog_page.releases(changelog, "9.9.9"):
        assert f'id="v{version}"' in rendered
        notes = changelog_page.notes(changelog, version, version == "9.9.9")
        assert "<!--" not in notes
        assert notes.rstrip().endswith(f"/changelog/#v{version})")


def test_unreleased_is_hidden_unless_previewed():
    assert "v1.2.0" in render(SAMPLE) and "Area" not in render(SAMPLE)
    assert 'id="v2.0.0"' in render(SAMPLE, "2.0.0")


def test_items_groups_and_continuation_lines():
    out = render(SAMPLE)
    balanced(out)
    assert "<h3>New</h3>" in out and "<h3>Fixes</h3>" in out and "<h3>Improvements</h3>" in out
    assert "<strong>Command line</strong>" in out
    assert "continues on a second line" in out
    assert "<code>--format srt|vtt</code>" in out
    assert "<li><span>A line without an area label.</span></li>" in out


def test_text_is_escaped_and_links_kept():
    out = render(SAMPLE)
    assert "&lt;angle&gt; &amp; ampersand" in out
    assert '<a class="link" href="https://example.com">Read the post</a>' in out


def test_reference_definitions_are_dropped_but_link_paragraphs_kept():
    out = render(SAMPLE)
    assert "compare/v1.1.0" not in out
    assert "Read the post" in out


def test_notes_are_github_markdown():
    notes = changelog_page.notes(SAMPLE, "1.2.0", False)
    assert notes.startswith("### New\n\n- **Command line**")
    assert "\n- A line without an area label.\n\n### Fixes" in notes
    assert notes.rstrip().endswith("(https://vscrybe.dalgoridim.com/changelog/#v1.2.0)")


def test_notes_for_a_missing_version_fail_loudly():
    with pytest.raises(AssertionError, match="no section for 3.0.0"):
        changelog_page.notes(SAMPLE, "3.0.0", False)


@pytest.mark.parametrize(
    "changelog, message",
    [
        ("## [1.0.0]\n\n### Added\n- x\n", "needs a date"),
        ("## [1.0.0] - 2026-01-01\n\n- loose item\n", "outside a ### group"),
        ("## [1.0.0] - 2026-01-01\n\n### Added\n\n### Fixed\n- x\n", "Added group in 1.0.0 has no items"),
        ("## [1.0.0] - 2026-01-01\n\n<!-- banner: Hello | hello -->\n\n### Added\n- x\n", "needs"),
        ("## [1.0.0] - 2026-01-01\n\n### Added\n- x\n\n## [1.0.0] - 2026-01-02\n\n### Added\n- y\n", "twice"),
    ],
)
def test_mistakes_fail_with_a_clear_message(changelog, message):
    with pytest.raises(AssertionError, match=message):
        render(changelog)


def test_banner_renders_with_both_themes_and_its_lead():
    changelog = "## [1.0.0] - 2026-01-01\n\n<!-- banner: Words to expect | words-to-expect -->\nLead text.\n\n### Added\n- x\n"
    out = render(changelog)
    balanced(out)
    assert out.count('class="shot ') == 2
    assert re.search(r'entry-hero-title">Words to expect</p>.*entry-lead">Lead text.</p>', out, re.S)


def test_windows_line_endings():
    assert render(SAMPLE.replace("\n", "\r\n")) == render(SAMPLE)


def test_full_commands_are_marked_as_commands():
    out = changelog_page.inline("run `vscrybe transcribe --format srt` or pass `--prompt`")
    assert 'data-command="vscrybe transcribe --format srt"' in out
    assert "<code>vscrybe transcribe --format srt</code><span class=\"cmd-copied\"" in out
    assert "<code>--prompt</code>" in out


def test_link_references_right_after_a_paragraph_are_dropped():
    changelog = "## [0.2.0] - 2026-10-01\n\nFirst release (Python).\n[0.2.0]: https://github.com/example/tree/abc\n"
    out = render(changelog)
    assert "First release (Python).</p>" in out
    assert "github.com" not in out


@pytest.mark.parametrize("code", ["vscrybe transcribe --format srt|vtt", "vscrybe transcribe --language <code>"])
def test_commands_that_would_not_run_when_copied_fail(code):
    with pytest.raises(AssertionError, match="must run as written"):
        changelog_page.inline(f"`{code}`")
