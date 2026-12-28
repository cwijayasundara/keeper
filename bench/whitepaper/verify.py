#!/usr/bin/env python3
"""Verify the white paper against its evidence files (no model involved).

Checks:
  * docs/whitepaper/index.html has no unreplaced {{placeholders}}
  * every value in docs/whitepaper/facts.json appears in the page
  * the embedded WP_DATA JSON parses and matches the benchmark results for key cells
  * derived ratios in facts.json equal recomputation from docs/perf JSON
  * docs/whitepaper/factcheck.json exists with a valid verdict per claim
  * macro-diagram scripts (index.html) has no <script> syntax error by a quick balance check
Exit code 1 on any failure.
"""
from __future__ import annotations

import json
import re
import sys
from html.parser import HTMLParser
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
HTML = REPO / "docs/whitepaper/index.html"
FACTS = REPO / "docs/whitepaper/facts.json"
FC = REPO / "docs/whitepaper/factcheck.json"
RESULTS = REPO / "docs/perf/2026-12-28-deepagents-comparison.json"
MICRO = REPO / "docs/perf/2026-12-28-micro.json"

ERRORS: list[str] = []


def check(cond: bool, msg: str) -> None:
    if not cond:
        ERRORS.append(msg)


class TagBalance(HTMLParser):
    VOID = {"meta", "link", "br", "hr", "img", "input", "source", "area", "base", "col", "embed", "param", "track", "wbr"}

    def __init__(self) -> None:
        super().__init__()
        self.stack: list[str] = []
        self.errors: list[str] = []

    def handle_starttag(self, tag, attrs):
        if tag not in self.VOID:
            self.stack.append(tag)

    def handle_endtag(self, tag):
        if tag in self.VOID:
            return
        if not self.stack:
            self.errors.append(f"stray </{tag}>")
        elif self.stack[-1] != tag:
            # tolerate auto-closed p/li by searching upwards once
            if tag in self.stack:
                while self.stack and self.stack[-1] != tag:
                    self.stack.pop()
                self.stack.pop()
            else:
                self.errors.append(f"unmatched </{tag}> (top {self.stack[-1]})")
        else:
            self.stack.pop()


def main() -> int:
    for p in (HTML, FACTS, FC, RESULTS, MICRO):
        check(p.exists(), f"missing {p}")
    if ERRORS:
        print("\n".join(ERRORS))
        return 1
    html = HTML.read_text()
    facts = json.loads(FACTS.read_text())
    fc = json.loads(FC.read_text())
    res = json.loads(RESULTS.read_text())
    micro = json.loads(MICRO.read_text())

    # 1. placeholders
    check("{{" not in html, "unreplaced placeholder in index.html")

    # 2. facts appear in page
    def appears(v) -> bool:
        if isinstance(v, (int, float)):
            return any(fmt in html for fmt in (str(v), f"{v:g}", f"{v:,.0f}", f"{v:.1f}", f"{v:.2f}"))
        return str(v) in html

    missing = [k for k, v in facts.items() if str(v) and not appears(v) and k not in ("generated",)]
    check(not missing, f"facts not found in page: {missing[:8]}")

    # 3. tag balance
    tb = TagBalance()
    tb.feed(html)
    check(not tb.errors, f"html tag errors: {tb.errors[:6]}")
    check(not tb.stack, f"unclosed tags: {tb.stack[:6]}")

    # 4. embedded data parses and matches results
    m = re.search(r'<script id="wp-data" type="application/json">(.*?)</script>', html, re.S)
    check(bool(m), "wp-data block missing")
    if m:
        data = json.loads(m.group(1))
        for impl, scen, workers in (("rust", "e2e", 4), ("python", "e2e", 4), ("rust", "http-post", 4), ("python", "sse", 8)):
            row = next((x for x in data["load"] if x["impl"] == impl and x["scenario"] == scen and x["workers"] == workers), None)
            src = next((x for x in res["load"] if x["impl"] == impl and x["scenario"] == scen and x["workers"] == workers), None)
            check(row is not None and src is not None, f"embedded load row missing: {impl}/{scen}/{workers}")
            if row and src:
                expect = src["e2e"]["runs_per_s"] if scen == "e2e" else src.get("throughput_rps") if scen != "sse" else src["sse"]["post_rps"]
                check(row["throughput"] == expect, f"embedded throughput drift {impl}/{scen}/{workers}: {row['throughput']} vs {expect}")

    # 5. derived ratios recomputed
    load = res["load"]
    def L(impl, scen, w):
        return next(x for x in load if x["impl"] == impl and x["scenario"] == scen and x["workers"] == w)
    e2e_r = L("rust", "e2e", 4)["e2e"]["runs_per_s"]
    e2e_p = L("python", "e2e", 4)["e2e"]["runs_per_s"]
    def num(x):
        return float(str(x).replace("×", "").replace(",", "").replace("%", ""))
    check(abs(num(facts["e2e_ratio_w4"]) - e2e_r / e2e_p) < 0.01, "e2e_ratio_w4 drift")
    check(abs(num(facts["idle_ratio"]) - L("python", "http-post", 4)["rss_idle_mb"] / L("rust", "http-post", 4)["rss_idle_mb"]) < 0.15, "idle_ratio drift")
    poll = res["updater"]
    ur = next(x for x in poll if x["impl"] == "rust" and x["provider"] == "mock")
    up = next(x for x in poll if x["impl"] == "python" and x["provider"] == "mock")
    check(abs(num(facts["poll_ratio"]) - up["poll"]["wall_s"] / ur["poll"]["wall_s"]) < 0.06, "poll_ratio drift")
    check(facts["poll_items_rust"] == facts["poll_items_py"] == 100, "items mismatch between implementations")
    check(facts["poll_dedupe_rust"] == 0 and facts["poll_dedupe_py"] == 0, "dedupe round 2 not zero")
    # micro
    check(abs(num(facts["micro_py_invoke_p50"]) - micro["python_deepagents_invoke_mock_ms"]["p50_ms"]) < 0.01, "micro invoke drift")
    check(abs(num(facts["micro_rust_inproc_p50"]) - micro["rust_in_process_runner_mock"]["p50_ms"]) < 0.01, "micro runner drift")

    # 6. fact check validity
    check(fc.get("model") == "gemini-4-neon", "fact check model is not gemini-4-neon")
    check(len(fc.get("claims", [])) == int(facts["fc_total"]), "factcheck claim count drift")
    for c in fc.get("claims", []):
        check(c["verdict"] in ("supported", "partially_supported", "unsupported", "unverifiable"), f"bad verdict {c.get('id')}")
    n_sup = sum(1 for c in fc["claims"] if c["verdict"] == "supported")
    check(str(n_sup) == str(facts["fc_supported"]), "supported count drift")

    # 7. scripts exist and are non-empty (no JS engine here; syntax checked in CI by browser test)
    check(len(re.findall(r"<script", html)) >= 2, "expected embedded data + script blocks")

    if ERRORS:
        print("VERIFY FAILED:")
        for e in ERRORS:
            print(" -", e)
        return 1
    print(f"verify OK — {len(facts)} facts, {len(fc['claims'])} fact-checked claims ({n_sup} supported), embedded data matches results")
    return 0


if __name__ == "__main__":
    sys.exit(main())
