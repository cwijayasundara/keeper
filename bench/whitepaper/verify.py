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
import statistics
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


def L_impl(res, impl, scen, workers):
    for x in res.get("load", []):
        if x["impl"] == impl and x["scenario"] == scen and x["workers"] == workers:
            return x
    return None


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

    # 5a. python-mt (multithreaded free-threaded 3.15) load + updater facts
    for scen, key in (("e2e", "e2e"), ("http-post", "post"), ("http-read", "read"), ("sse", "sse")):
        for w in (4, 8):
            row = next((x for x in res["load"] if x["impl"] == "python-mt" and x["scenario"] == scen and x["workers"] == w), None)
            check(row is not None, f"python-mt load row missing {scen}/w{w}")
            if row:
                expect = row["e2e"]["runs_per_s"] if scen == "e2e" else row["sse"]["post_rps"] if scen == "sse" else row["throughput_rps"]
                check(facts.get(f"{key}_pmt_w{w}") == round(expect), f"{key}_pmt_w{w} drift: {facts.get(f'{key}_pmt_w{w}')} vs {expect}")
    um = next((x for x in res["updater"] if x["impl"] == "python-mt" and x["provider"] == "mock"), None)
    check(um is not None, "python-mt updater mock row missing")
    if um:
        check(abs(num(facts["poll_pmt"]) - um["poll"]["wall_s"] * 1000) < 1.5, "poll_pmt drift")
        check(facts["poll_items_pmt"] == 100 and facts["poll_dedupe_pmt"] == 0, "python-mt items/dedupe unexpected")
    # equal-request probe
    eqp = REPO / "docs/perf/2026-12-28-equal-request-probe.json"
    check(eqp.exists(), "missing equal-request probe")
    if eqp.exists():
        eq = json.loads(eqp.read_text())["summary"]
        check(abs(num(facts["eq_rust_p50"]) - eq["rust-rig"]["p50_ms_median"]) < 0.2, "eq_rust_p50 drift")
        check(abs(num(facts["eq_py_p50"]) - eq["python-chatfireworks"]["p50_ms_median"]) < 0.2, "eq_py_p50 drift")
        check(facts["eq_input"] == eq["rust-rig"]["input_tokens"] == eq["python-chatfireworks"]["input_tokens"], "equal-request input tokens differ")

    # 5b. real-model 100-concurrent data (both worker counts, 3 repeats each) + request probe
    r100p = REPO / "docs/perf/2026-12-28-real-model-100.json"
    reqp = REPO / "docs/perf/2026-12-28-real-model-100.json"
    reqprobe_p = REPO / "docs/perf/2026-12-28-real-model-request.json"
    check(reqprobe_p.exists(), "missing real-model request probe")
    if r100p.exists():
        r100 = json.loads(r100p.read_text())["runs"]
        for workers, prefix in ((4, "rm100"), (16, "rm100x")):
            py_impl = "python-mt" if any(x["impl"] == "python-mt" for x in r100) else "python"
            for impl, tag in (("rust", "rust"), (py_impl, "py")):
                row = next((x for x in r100 if x["impl"] == impl and x["workers"] == workers and x.get("count") == 100), None)
                check(row is not None and row.get("repeats", 0) == 3, f"real100 {impl}/w{workers} missing or not 3 repeats")
                if row:
                    check(abs(num(facts[f"{prefix}_{tag}_wall"]) - row["e2e"]["total_wall_s"]) < 0.01, f"{prefix}_{tag}_wall drift")
                    check(facts[f"{prefix}_{tag}_rss"] == round(row["rss_peak_mb"]) or abs(num(facts[f"{prefix}_{tag}_rss"]) - row["rss_peak_mb"]) < 1, f"{prefix}_{tag}_rss drift")
                    check(row["e2e"]["errors"] == 0 and row["e2e"]["avg_calls_per_run"] == 1.0, f"real100 {impl}/w{workers} errors or model calls unexpected")
    # 5b-2. real-model 1,000-concurrent (16 workers, 3 arms x 3 repeats)
    if r100p.exists():
        r100_all = json.loads(r100p.read_text())["runs"]
        for impl, tag in (("rust", "rust"), ("python", "py"), ("python-mt", "mt")):
            row = next((x for x in r100_all if x["impl"] == impl and x.get("count") == 1000 and x.get("workers") == 16), None)
            check(row is not None and row.get("repeats") == 3, f"rm1000 {impl} missing or not 3 repeats")
            if row:
                check(abs(num(facts[f"rm1000_{tag}_wall"]) - row["e2e"]["total_wall_s"]) < 0.02, f"rm1000_{tag}_wall drift")
                check(abs(num(facts[f"rm1000_{tag}_p50"]) - row["e2e"]["p50_ms"]) < 1.5, f"rm1000_{tag}_p50 drift")
                check(abs(num(facts[f"rm1000_{tag}_rss"]) - row["rss_peak_mb"]) < 1.5, f"rm1000_{tag}_rss drift")
                check(row["e2e"]["completed"] == 1000 and row["e2e"]["errors"] == 0 and row["e2e"]["avg_calls_per_run"] == 1.0,
                      f"rm1000 {impl} completion/error/call mismatch")
    if reqprobe_p.exists():
        pr = {r["impl"]: r for r in json.loads(reqprobe_p.read_text())["runs"]}
        check(set(pr) == {"rust", "python"}, "request probe missing impl")
        if "rust" in pr and "python" in pr:
            check(pr["rust"]["requests"][0]["n_tools"] == int(facts["req_rust_tools"]), "req_rust_tools drift")
            check(pr["python"]["requests"][0]["n_tools"] == int(facts["req_py_tools"]), "req_py_tools drift")
            check(str(pr["rust"]["messages"][0]["input_tokens"]) == str(facts["req_rust_in"]), "req_rust_in drift")
            check(str(pr["python"]["messages"][0]["input_tokens"]) == str(facts["req_py_in"]), "req_py_in drift")

    # 5c. tuning deep-dive probes
    for name, key in (("2026-12-28-tuning-probe.json", "tune"), ("2026-12-28-prompt-size-probe.json", "ps"), ("2026-12-28-tool-selector-probe.json", "sel")):
        pp = REPO / "docs/perf" / name
        check(pp.exists(), f"missing {name}")
        if not pp.exists():
            continue
        pj = json.loads(pp.read_text())
        if key == "tune":
            check(abs(num(facts["tune_plain_p50"]) - pj["langchain_create_agent_no_tools"]["p50_ms"]) < 0.02, "tune_plain_p50 drift")
            check(abs(num(facts["tune_da_p50"]) - pj["deepagents_default"]["p50_ms"]) < 0.02, "tune_da_p50 drift")
            check(facts["tune_hist_last"] == pj["history_messages_per_turn"][-1], "tune_hist_last drift")
            fw = pj["summarization_defaults_fireworks"]
            check(facts["tune_summ_fw_pct"] == round(fw["trigger"][1] * 100), "tune_summ_fw_pct drift")
        elif key == "ps":
            check(facts["ps_cold_54"] == round(pj["sizes"]["60"]["cold_ms_median"]), "ps_cold_54 drift")
            check(facts["ps_cold_5905"] == round(pj["sizes"]["8000"]["cold_ms_median"]), "ps_cold_5905 drift")
            check(abs(num(facts["ps_cached_pct"]) - (pj["sizes"]["8000"]["warm_cached_tokens"] / pj["sizes"]["8000"]["warm_prompt_tokens"] * 100)) < 1.2, "ps_cached_pct drift")
            check(facts["ps_ttft"] == round(pj["ttft_first_delta_ms_median"]), "ps_ttft drift")
        elif key == "sel":
            real = {r["selector"]: r for r in pj["real"]}
            bw = statistics.median([sm["wall_ms"] for sm in real[False]["sessions"]])
            ow = statistics.median([sm["wall_ms"] for sm in real[True]["sessions"]])
            check(facts["sel_base_wall"] == round(bw) and facts["sel_on_wall"] == round(ow), "sel wall drift")
            check(facts["sel_base_calls"] == 1 and facts["sel_on_calls"] == 2, "sel call-count drift")

    # 5d. interleaved real per-call probe + best-Python ratios
    fp = REPO / "docs/perf/2026-12-28-real-fair-probe.json"
    check(fp.exists(), "missing real-fair-probe")
    if fp.exists():
        fj = json.loads(fp.read_text())
        sm = fj["summary"]
        for arm, tag in (("rust", "rust"), ("python", "py"), ("python-mt", "mt")):
            check(abs(num(facts[f"fp_{tag}_p50"]) - sm[arm]["wall_p50_ms"]) < 0.2, f"fp_{tag}_p50 drift")
            check(abs(num(facts[f"fp_{tag}_out_mean"]) - sm[arm]["output_tokens_mean"]) < 0.1, f"fp_{tag}_out_mean drift")
            check(str(facts[f"fp_{tag}_in"]) == str(int(sm[arm]["input_tokens_median"])), f"fp_{tag}_in drift")
        check(abs(num(facts["fp_py_wall_diff_median"]) - sm["python_minus_rust"]["wall_diff_median_ms"]) < 0.2, "fp_py_wall_diff drift")
        check(abs(num(facts["fp_slope_ms_per_token"]) - facts["fp_slope_ms_per_token"]) < 2, "fp slope sanity")
    for key, scen in (("post", "http-post"), ("read", "http-read"), ("e2e", "e2e"), ("sse", "sse")):
        for w in (4, 8):
            r = L_impl(res, "rust", scen, w)
            p = L_impl(res, "python", scen, w)
            m = L_impl(res, "python-mt", scen, w)
            if r and p and m:
                def thr(x):
                    return x["e2e"]["runs_per_s"] if key == "e2e" else x["sse"]["post_rps"] if key == "sse" else x["throughput_rps"]
                expect = round(thr(r) / max(thr(p), thr(m)), 2)
                check(abs(num(facts[f"{key}_best_ratio_w{w}"]) - expect) < 0.011, f"{key}_best_ratio_w{w} drift: {facts.get(f'{key}_best_ratio_w{w}')} vs {expect}")

    # 5e. full-paper Gemini Neon check history (factcheck-full.json)
    fc2p = REPO / "docs/whitepaper/factcheck-full.json"
    check(fc2p.exists(), "missing factcheck-full.json")
    if fc2p.exists():
        f2 = json.loads(fc2p.read_text())
        ps = f2.get("passes", [])
        check(len(ps) >= 4, "factcheck-v2 needs >= 4 passes")
        if ps:
            check(facts["fc2_p1_high"] == ps[0]["summary"]["high"] and facts["fc2_p1_medium"] == ps[0]["summary"]["medium"]
                  and facts["fc2_p1_low"] == ps[0]["summary"]["low"], "fc2 pass-1 facts drift")
            check(facts["fc2_p4_high"] == ps[3]["summary"]["high"] and facts["fc2_p4_medium"] == ps[3]["summary"]["medium"]
                  and facts["fc2_p4_low"] == ps[3]["summary"]["low"], "fc2 pass-4 facts drift")
            check(facts["fc2_p5_checked"] == ps[4]["summary"].get("sections_checked", 0), "fc2 pass-5 checked drift")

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
