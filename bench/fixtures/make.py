#!/usr/bin/env python3
"""Generate the deterministic update-checker fixture site served to both implementations.

Files (written to bench/fixtures/site/):
  rss.xml       — RSS 2.0, 50 items
  atom.xml      — Atom, 40 entries
  page.html     — HTML listing page with 60 article links + navigation noise
  large.xml     — RSS 2.0, ~6.6 MB full-content feed (METR-shaped)
"""
from __future__ import annotations

import os
from email.utils import format_datetime
from datetime import datetime, timezone, timedelta

OUT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "site")
os.makedirs(OUT, exist_ok=True)


def rss(title: str, items: list[tuple[str, str, str]], with_content: bool = False) -> str:
    from xml.sax.saxutils import escape as xesc
    parts = [
        '<?xml version="1.0" encoding="UTF-8"?>',
        f'<rss version="2.0"><channel><title>{title}</title><link>https://fixture.example/</link>'
        f"<description>{title} fixture feed</description>",
    ]
    base = datetime(2026, 12, 28, 6, 0, tzinfo=timezone.utc)
    for i, (t, link, summary) in enumerate(items):
        pub = format_datetime(base - timedelta(minutes=i * 7))
        parts.append(
            f"<item><title>{xesc(t)}</title><link>{xesc(link)}</link><guid>{xesc(link)}</guid>"
            f"<pubDate>{pub}</pubDate><author>Fixture Author {i % 5}</author>"
            f"<description><![CDATA[<p>{summary}</p>]]></description>"
        )
        if with_content:
            body = ("Full article body sentence about the release, benchmarks and migrations. " * 76).strip()
            parts.append(f"<content:encoded xmlns:content=\"http://purl.org/rss/1.0/modules/content/\"><![CDATA[<p>{body}</p>]]></content:encoded>")
        parts.append("</item>")
    parts.append("</channel></rss>")
    return "\n".join(parts)


items50 = [
    (
        f"Release note {i}: fixture post about agents, tooling and infrastructure",
        f"https://fixture.example/posts/{i}?utm_source=rss&utm_medium=feed",
        f"Summary for item {i}: what changed, why it matters, and a link to the details.",
    )
    for i in range(50)
]
open(os.path.join(OUT, "rss.xml"), "w", encoding="utf-8").write(rss("Fixture RSS", items50))

atom = ['<?xml version="1.0" encoding="UTF-8"?>', '<feed xmlns="http://www.w3.org/2005/Atom"><title>Fixture Atom</title><id>urn:fixture:atom</id>']
base = datetime(2026, 12, 28, 6, 0, tzinfo=timezone.utc)
for i in range(40):
    atom.append(
        f"<entry><id>urn:fixture:atom:{i}</id><title>Atom entry {i}: deterministic fixture story</title>"
        f"<link href=\"https://fixture.example/atom/{i}\"/><updated>{(base - timedelta(minutes=i * 11)).isoformat()}</updated>"
        f"<author><name>Author {i % 3}</name></author><summary>Atom summary {i} with a little text for extraction.</summary></entry>"
    )
atom.append("</feed>")
open(os.path.join(OUT, "atom.xml"), "w", encoding="utf-8").write("\n".join(atom))

page = ["<!doctype html><html><head><title>Fixture page</title></head><body>", "<nav><a href=\"/\">Home</a><a href=\"/about\">About</a><a href=\"#top\">Top</a></nav>", '<main>']
for i in range(60):
    page.append(
        f'<article><h2><a href="/articles/story-{i}?utm_source=page&amp;ref=nav">Story {i}: fixture headline for monitoring</a></h2>'
        f"<p>Excerpt {i}.</p></article>"
    )
page.append("</main></body></html>")
open(os.path.join(OUT, "page.html"), "w", encoding="utf-8").write("\n".join(page))

large_items = [
    (f"Large feed item {i}: long-form research update", f"https://fixture.example/large/{i}", f"Summary {i}: " + "detail " * 40)
    for i in range(1100)
]
open(os.path.join(OUT, "large.xml"), "w", encoding="utf-8").write(rss("Fixture Large", large_items, with_content=True))

for name in ("rss.xml", "atom.xml", "page.html", "large.xml"):
    p = os.path.join(OUT, name)
    print(f"{name:10s} {os.path.getsize(p):>10,d} bytes")
