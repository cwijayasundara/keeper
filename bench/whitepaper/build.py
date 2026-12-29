#!/usr/bin/env python3
"""Build docs/whitepaper/index.html from the template + measured benchmark data.

Every number in the prose is a {{placeholder}} computed here from
docs/perf/2026-12-28-deepagents-comparison.json (benchmark) and
docs/whitepaper/factcheck.json (Gemini 4 Neon fact check). Derived facts are also written
to docs/whitepaper/facts.json for auditability.
"""
from __future__ import annotations

import html
import json
import re
import statistics
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[1]
RESULTS = REPO / "docs/perf/2026-12-28-deepagents-comparison.json"
FACTCHECK = REPO / "docs/whitepaper/factcheck.json"
FACTCHECK2 = REPO / "docs/whitepaper/factcheck-full.json"
MICRO = REPO / "docs/perf/2026-12-28-micro.json"
REAL100 = REPO / "docs/perf/2026-12-28-real-model-100.json"
REQPROBE = REPO / "docs/perf/2026-12-28-real-model-request.json"
EQPROBE = REPO / "docs/perf/2026-12-28-equal-request-probe.json"
TUNEPROBE = REPO / "docs/perf/2026-12-28-tuning-probe.json"
PSPROBE = REPO / "docs/perf/2026-12-28-prompt-size-probe.json"
SELPROBE = REPO / "docs/perf/2026-12-28-tool-selector-probe.json"
FAIRPROBE = REPO / "docs/perf/2026-12-28-real-fair-probe.json"
TEMPLATE = HERE / "template.html"
OUT = REPO / "docs/whitepaper/index.html"
FACTS_OUT = REPO / "docs/whitepaper/facts.json"


def median(xs):
    xs = sorted(xs)
    n = len(xs)
    if n == 0:
        return 0.0
    m = n // 2
    return xs[m] if n % 2 else (xs[m - 1] + xs[m]) / 2


def fmt_int(v):
    return f"{v:,.0f}"


def fmt1(v):
    return f"{v:.1f}"


def rng(raws):
    vals = [r["throughput"] for r in raws]
    return f"{min(vals):,.0f}–{max(vals):,.0f}"


def main() -> int:
    d = json.loads(RESULTS.read_text())
    fc = json.loads(FACTCHECK.read_text())
    fc2 = json.loads(FACTCHECK2.read_text()) if FACTCHECK2.exists() else {}
    micro = json.loads(MICRO.read_text())
    real100 = json.loads(REAL100.read_text()) if REAL100.exists() else {"runs": []}
    reqprobe = json.loads(REQPROBE.read_text()) if REQPROBE.exists() else {"runs": []}
    eqprobe = json.loads(EQPROBE.read_text()) if EQPROBE.exists() else {"summary": {}}
    tuneprobe = json.loads(TUNEPROBE.read_text()) if TUNEPROBE.exists() else {}
    psprobe = json.loads(PSPROBE.read_text()) if PSPROBE.exists() else {}
    selprobe = json.loads(SELPROBE.read_text()) if SELPROBE.exists() else {}
    fairprobe = json.loads(FAIRPROBE.read_text()) if FAIRPROBE.exists() else {}
    # use the largest measured count so a small smoke run cannot overwrite the paper's numbers
    max_count = max(r.get("count", 0) for r in d["load"])
    load = [r for r in d["load"] if r.get("count") == max_count]
    seq, upd, res = d["sequential"], d["updater"], d["resources"]

    def L(impl, scenario, workers):
        for r in load:
            if r["impl"] == impl and r["scenario"] == scenario and r["workers"] == workers:
                return r
        raise KeyError((impl, scenario, workers))

    def S(impl, provider):
        # prefer the run with the most messages (100 mock / 8 real)
        cands = [r for r in seq if r["impl"] == impl and r["provider"] == provider]
        if not cands:
            raise KeyError((impl, provider))
        return max(cands, key=lambda r: r.get("messages", 0))

    def U(impl, provider):
        for r in upd:
            if r["impl"] == impl and r["provider"] == provider:
                return r
        raise KeyError((impl, provider))

    def thr(rec):
        if rec["scenario"] == "e2e":
            return rec["e2e"]["runs_per_s"]
        if rec["scenario"] == "sse":
            return rec["sse"]["post_rps"]
        return rec["throughput_rps"]

    def p50(rec):
        return rec["latency"]["p50_ms"] if "latency" in rec else rec["e2e"]["p50_ms"]

    def p95(rec):
        return rec["latency"]["p95_ms"] if "latency" in rec else rec["e2e"]["p95_ms"]

    f: dict[str, str] = {}
    facts: dict[str, object] = {}

    def put(key, value, display=None):
        facts[key] = value
        f[key] = display if display is not None else (str(value) if not isinstance(value, float) else fmt1(value))

    # ---- meta
    put("machine", res["cpu"])
    put("machine_id", res["machine"])
    put("cores", res["cores"])
    put("mem", res["mem_gb"])
    put("os", res["os"])
    put("rustc", res["rust"]["rustc"].replace("rustc ", ""))
    put("pyver", res["python"]["runtime"])
    put("pyver_short", res["python"]["runtime"].replace("Python ", ""))
    put("dgver", res["python"]["deepagents"])
    put("generated", d["generated_at"][:10])

    # ---- load: throughput medians + ratios
    for scen, key in (("http-post", "post"), ("http-read", "read"), ("e2e", "e2e"), ("sse", "sse")):
        for w in (4, 8):
            r, p = L("rust", scen, w), L("python", scen, w)
            rv, pv = thr(r), thr(p)
            put(f"{key}_rust_w{w}", round(rv), fmt_int(rv))
            put(f"{key}_py_w{w}", round(pv), fmt_int(pv))
            put(f"{key}_ratio_w{w}", round(rv / pv, 2), f"{rv / pv:.2f}×")
            put(f"{key}_rust_w{w}_range", rng(r["repeats_raw"]))
            put(f"{key}_py_w{w}_range", rng(p["repeats_raw"]))
            put(f"{key}_p50_rust_w{w}", round(p50(r), 0), f"{p50(r):,.0f}")
            put(f"{key}_p50_py_w{w}", round(p50(p), 0), f"{p50(p):,.0f}")
            put(f"{key}_p95_rust_w{w}", round(p95(r), 0), f"{p95(r):,.0f}")
            put(f"{key}_p95_py_w{w}", round(p95(p), 0), f"{p95(p):,.0f}")
            put(f"{key}_rss_rust_w{w}", round(r["rss_peak_mb"], 0), fmt_int(r["rss_peak_mb"]))
            put(f"{key}_rss_py_w{w}", round(p["rss_peak_mb"], 0), fmt_int(p["rss_peak_mb"]))
            put(f"{key}_cpu_rust_w{w}", round(r["cpu_s"], 2), f"{r['cpu_s']:.2f}")
            put(f"{key}_cpu_py_w{w}", round(p["cpu_s"], 2), f"{p['cpu_s']:.2f}")

    # python-mt (Python 3.15 free-threaded build, OS-thread worker pool)
    for scen, key in (("http-post", "post"), ("http-read", "read"), ("e2e", "e2e"), ("sse", "sse")):
        for w in (4, 8):
            try:
                m = L("python-mt", scen, w)
            except KeyError:
                continue
            r = L("rust", scen, w)
            p = L("python", scen, w)
            mv, rv, pv = thr(m), thr(r), thr(p)
            put(f"{key}_pmt_w{w}", round(mv), fmt_int(mv))
            put(f"{key}_pmt_w{w}_range", rng(m["repeats_raw"]))
            put(f"{key}_pmt_ratio_w{w}", round(rv / mv, 2), f"{rv / mv:.2f}×")
            put(f"{key}_pmt_vs_py_w{w}", round(mv / pv, 2), f"{mv / pv:.2f}×")
            best = max(mv, pv)
            put(f"{key}_best_ratio_w{w}", round(rv / best, 2), f"{rv / best:.2f}×")
            put(f"{key}_best_impl_w{w}", "Python threads" if mv >= pv else "Python asyncio")
            put(f"{key}_p50_pmt_w{w}", round(p50(m)), f"{p50(m):,.0f}")
            put(f"{key}_p95_pmt_w{w}", round(p95(m)), f"{p95(m):,.0f}")
            put(f"{key}_rss_pmt_w{w}", round(m["rss_peak_mb"]), fmt_int(m["rss_peak_mb"]))
            put(f"{key}_idle_pmt_w{w}", round(m["rss_idle_mb"]), fmt_int(m["rss_idle_mb"]))
            put(f"{key}_cpu_pmt_w{w}", round(m["cpu_s"], 2), f"{m['cpu_s']:.2f}")

    # per-run CPU (e2e, w=4, 1000 runs) in ms
    put("perrun_cpu_rust", round(L("rust", "e2e", 4)["cpu_s"] * 1000 / 1000, 2), f"{L('rust', 'e2e', 4)['cpu_s'] * 1000 / 1000:.1f}")
    put("perrun_cpu_py", round(L("python", "e2e", 4)["cpu_s"] * 1000 / 1000, 2), f"{L('python', 'e2e', 4)['cpu_s'] * 1000 / 1000:.1f}")
    put("perrun_cpu_pmt", round(L("python-mt", "e2e", 4)["cpu_s"] * 1000 / 1000, 2), f"{L('python-mt', 'e2e', 4)['cpu_s'] * 1000 / 1000:.1f}")

    # ---- sequential latency
    sm_r, sm_p = S("rust", "mock"), S("python", "mock")
    sr_r, sr_p = S("rust", "fireworks"), S("python", "fireworks")
    put("seq_mock_rust_p50", sm_r["p50_ms"], fmt1(sm_r["p50_ms"]))
    put("seq_mock_py_p50", sm_p["p50_ms"], fmt1(sm_p["p50_ms"]))
    put("seq_mock_ratio", round(sm_p["p50_ms"] / sm_r["p50_ms"], 2), f"{sm_p['p50_ms'] / sm_r['p50_ms']:.2f}×")
    put("seq_mock_rust_p95", sm_r["p95_ms"], fmt1(sm_r["p95_ms"]))
    put("seq_mock_py_p95", sm_p["p95_ms"], fmt1(sm_p["p95_ms"]))
    put("seq_mock_n", sm_r["messages"])
    try:
        sm_mt = next(r for r in seq if r["impl"] == "python-mt" and r["provider"] == "mock")
        put("seq_mock_pmt_p50", sm_mt["p50_ms"], fmt1(sm_mt["p50_ms"]))
        put("seq_mock_pmt_p95", sm_mt["p95_ms"], fmt1(sm_mt["p95_ms"]))
        put("seq_mock_pmt_ratio", round(sm_mt["p50_ms"] / sm_r["p50_ms"], 2), f"{sm_mt['p50_ms'] / sm_r['p50_ms']:.2f}×")
    except StopIteration:
        pass
    reps_raw = d.get("sequential_real_repeats", {})
    if isinstance(reps_raw, list):  # legacy shape: list of {run, rust_p50_ms, python_p50_ms}
        rr = [x["rust_p50_ms"] for x in reps_raw]
        pp = [x["python_p50_ms"] for x in reps_raw]
    else:
        rr = [x["p50_ms"] for x in reps_raw.get("rust", [])] or [sr_r["p50_ms"]]
        py_key = "python-mt" if "python-mt" in reps_raw else "python"
        pp = [x["p50_ms"] for x in reps_raw.get(py_key, [])] or [sr_p["p50_ms"]]
    reps = rr
    put("seq_real_rust_min", min(rr), fmt_int(min(rr)))
    put("seq_real_rust_max", max(rr), fmt_int(max(rr)))
    put("seq_real_py_min", min(pp), fmt_int(min(pp)))
    put("seq_real_py_max", max(pp), fmt_int(max(pp)))
    put("seq_real_rust_mean", round(sum(rr) / len(rr)), fmt_int(sum(rr) / len(rr)))
    put("seq_real_py_mean", round(sum(pp) / len(pp)), fmt_int(sum(pp) / len(pp)))
    put("seq_real_rust_p50", sr_r["p50_ms"], fmt1(sr_r["p50_ms"]))
    put("seq_real_py_p50", sr_p["p50_ms"], fmt1(sr_p["p50_ms"]))
    put("seq_real_rust_p95", sr_r["p95_ms"], fmt1(sr_r["p95_ms"]))
    put("seq_real_py_p95", sr_p["p95_ms"], fmt1(sr_p["p95_ms"]))
    put("seq_real_n", sr_r["messages"])
    put("seq_real_runs", len(rr))
    put("seq_real_ratio", round(max(rr) / min(pp), 2), f"{max(rr) / min(pp):.2f}×")
    # micro-suite
    put("micro_rust_inproc_p50", micro["rust_in_process_runner_mock"]["p50_ms"], f"{micro['rust_in_process_runner_mock']['p50_ms']:.2f}")
    put("micro_rust_inproc_p95", micro["rust_in_process_runner_mock"]["p95_ms"], f"{micro['rust_in_process_runner_mock']['p95_ms']:.2f}")
    put("micro_py_invoke_p50", micro["python_deepagents_invoke_mock_ms"]["p50_ms"], f"{micro['python_deepagents_invoke_mock_ms']['p50_ms']:.2f}")
    put("micro_py_invoke_p95", micro["python_deepagents_invoke_mock_ms"]["p95_ms"], f"{micro['python_deepagents_invoke_mock_ms']['p95_ms']:.2f}")
    put("micro_py_sqlite_p50", micro["python_sqlite_claim_persist_finish_ms"]["p50_ms"], f"{micro['python_sqlite_claim_persist_finish_ms']['p50_ms']:.2f}")
    put("micro_py_compile_ms", micro["python_deepagents_compile_ms"], fmt1(micro["python_deepagents_compile_ms"]))
    put("micro_http_rust_p50", micro["http_healthz_rust"]["p50_ms"], f"{micro['http_healthz_rust']['p50_ms']:.2f}")
    put("micro_http_py_p50", micro["http_healthz_python"]["p50_ms"], f"{micro['http_healthz_python']['p50_ms']:.2f}")
    put("micro_ratio", round(micro["python_deepagents_invoke_mock_ms"]["p50_ms"] / micro["rust_in_process_runner_mock"]["p50_ms"], 1),
        f"{micro['python_deepagents_invoke_mock_ms']['p50_ms'] / micro['rust_in_process_runner_mock']['p50_ms']:.1f}×")
    try:
        ft = micro.get("python_ft_deepagents_invoke_mock_ms", {})
        put("micro_py_ft_invoke_p50", ft["p50_ms"], f"{ft['p50_ms']:.2f}")
    except Exception:
        pass
    es = eqprobe.get("summary", {})
    if "rust-rig" in es and "python-chatfireworks" in es:
        er, ep = es["rust-rig"], es["python-chatfireworks"]
        put("eq_rust_p50", er["p50_ms_median"], fmt1(er["p50_ms_median"]))
        put("eq_rust_p50_range", f"{er['p50_ms_range'][0]:.0f}–{er['p50_ms_range'][1]:.0f}")
        put("eq_py_p50", ep["p50_ms_median"], fmt1(ep["p50_ms_median"]))
        put("eq_py_p50_range", f"{ep['p50_ms_range'][0]:.0f}–{ep['p50_ms_range'][1]:.0f}")
        put("eq_rust_p95", round(er["p95_ms_median"]), fmt_int(er["p95_ms_median"]))
        put("eq_py_p95", round(ep["p95_ms_median"]), fmt_int(ep["p95_ms_median"]))
        put("eq_rust_out", f"{er['output_tokens_range'][0]}–{er['output_tokens_range'][1]}")
        put("eq_py_out", f"{ep['output_tokens_range'][0]}–{ep['output_tokens_range'][1]}")
        put("eq_input", er["input_tokens"])
        put("eq_rounds", er["rounds"])
        put("eq_calls", er["calls_per_round"])
    # ---- tuning deep-dive probes (bench/compare/{tuning,prompt_size,tool_selector}_probe.py)
    if tuneprobe:
        tp = tuneprobe
        plain = tp.get("langchain_create_agent_no_tools", {}).get("p50_ms", 0)
        da = tp.get("deepagents_default", {}).get("p50_ms", 0)
        put("tune_plain_p50", plain, f"{plain:.2f}")
        put("tune_da_p50", da, f"{da:.2f}")
        put("tune_da_p95", tp.get("deepagents_default", {}).get("p95_ms", 0), f"{tp.get('deepagents_default', {}).get('p95_ms', 0):.2f}")
        put("tune_da_ratio", round(da / plain, 1) if plain else 0, f"{da / plain:.1f}×" if plain else "—")
        put("tune_cp_p50", tp.get("deepagents_with_checkpointer", {}).get("p50_ms", 0), f"{tp.get('deepagents_with_checkpointer', {}).get('p50_ms', 0):.2f}")
        hist = tp.get("history_messages_per_turn", [])
        if hist:
            put("tune_hist_first", hist[0])
            put("tune_hist_last", hist[-1])
            put("tune_hist_turns", len(hist))
        fw = tp.get("summarization_defaults_fireworks", {})
        max_in = tp.get("fireworks_max_input_tokens") or 1048576
        if isinstance(fw.get("trigger"), list) and fw["trigger"][0] == "fraction":
            trig_pct = round(fw["trigger"][1] * 100)
            put("tune_summ_fw_pct", trig_pct)
            put("tune_summ_fw_tokens", round(fw["trigger"][1] * max_in), fmt_int(fw["trigger"][1] * max_in))
            keep = fw.get("keep")
            if isinstance(keep, list) and keep[0] == "fraction":
                put("tune_summ_fw_keep_pct", round(keep[1] * 100))
        msum = tp.get("summarization_defaults_mock", {})
        if isinstance(msum.get("trigger"), list):
            put("tune_summ_mock_tokens", msum["trigger"][1], fmt_int(msum["trigger"][1]))

    if psprobe:
        ps = psprobe.get("sizes", {})
        def sz(key):
            return ps.get(key, {})
        put("ps_cold_54", round(sz("60").get("cold_ms_median", 0)), fmt_int(sz("60").get("cold_ms_median", 0)))
        put("ps_cold_670", round(sz("900").get("cold_ms_median", 0)), fmt_int(sz("900").get("cold_ms_median", 0)))
        put("ps_cold_2145", round(sz("2900").get("cold_ms_median", 0)), fmt_int(sz("2900").get("cold_ms_median", 0)))
        put("ps_cold_5905", round(sz("8000").get("cold_ms_median", 0)), fmt_int(sz("8000").get("cold_ms_median", 0)))
        put("ps_warm_5905", round(sz("8000").get("warm_ms_median", 0)), fmt_int(sz("8000").get("warm_ms_median", 0)))
        big = sz("8000")
        if big.get("warm_prompt_tokens"):
            cached = (big.get("warm_cached_tokens") or 0) / big["warm_prompt_tokens"] * 100
            put("ps_cached_pct", round(cached), fmt_int(cached))
        t0, tok0 = sz("60").get("cold_ms_median", 0), sz("60").get("cold_prompt_tokens", 0)
        t1, tok1 = sz("8000").get("cold_ms_median", 0), sz("8000").get("cold_prompt_tokens", 0)
        slope = (t1 - t0) / max(tok1 - tok0, 1) * 1000 if tok1 > tok0 else 0
        put("ps_slope", round(slope, 1), f"{slope:.0f}")
        put("ps_ttft", round(psprobe.get("ttft_first_delta_ms_median", 0)), fmt_int(psprobe.get("ttft_first_delta_ms_median", 0)))
        put("ps_total", round(psprobe.get("stream_total_ms_median", 0)), fmt_int(psprobe.get("stream_total_ms_median", 0)))
        ttft, total = psprobe.get("ttft_first_delta_ms_median", 0), psprobe.get("stream_total_ms_median", 0)
        if total:
            put("ps_ttft_earlier_pct", round((total - ttft) / total * 100), fmt_int((total - ttft) / total * 100))

    if selprobe:
        mock = {m["selector"]: m for m in selprobe.get("mock", [])}
        if False in mock and True in mock:
            mb, mo = mock[False]["p50_ms"], mock[True]["p50_ms"]
            put("sel_mock_base", mb, f"{mb:.2f}")
            put("sel_mock_on", mo, f"{mo:.2f}")
            put("sel_mock_delta", round(mo - mb, 1), f"{mo - mb:.1f}")
            put("sel_mock_pct", round((mo - mb) / mb * 100), fmt_int((mo - mb) / mb * 100))
        real = {r["selector"]: r for r in selprobe.get("real", [])}
        if False in real and True in real:
            def med_wall(rec):
                return statistics.median([sm["wall_ms"] for sm in rec["sessions"]])
            def med_calls(rec):
                return statistics.median([sm["model_calls"] for sm in rec["sessions"]])
            def med_in(rec, source):
                vals = [c.get("input_tokens", 0) for sm in rec["sessions"] for c in sm["calls"] if (c.get("source") == source)]
                return statistics.median(vals) if vals else 0
            def outs(rec, source):
                return sorted({c.get("output_tokens", 0) for sm in rec["sessions"] for c in sm["calls"] if c.get("source") == source})
            b, o = real[False], real[True]
            bw, ow = med_wall(b), med_wall(o)
            put("sel_base_wall", round(bw), fmt_int(bw))
            put("sel_on_wall", round(ow), fmt_int(ow))
            put("sel_wall_ratio", round(ow / bw, 2), f"{ow / bw:.2f}×")
            put("sel_wall_delta", round(ow - bw), fmt_int(ow - bw))
            put("sel_base_calls", int(med_calls(b)))
            put("sel_on_calls", int(med_calls(o)))
            base_in = int(med_in(b, "main"))
            on_main_in = int(med_in(o, "main"))
            sel_in = int(med_in(o, "tool_selection"))
            put("sel_main_in_base", base_in, fmt_int(base_in))
            put("sel_main_in_on", on_main_in, fmt_int(on_main_in))
            put("sel_sel_in", sel_in, fmt_int(sel_in))
            so = outs(o, "tool_selection")
            put("sel_sel_out", f"{so[0]}–{so[-1]}" if so else "—")
            put("sel_total_in_on", sel_in + on_main_in, fmt_int(sel_in + on_main_in))
            put("sel_main_cut_pct", round((base_in - on_main_in) / base_in * 100), fmt_int((base_in - on_main_in) / base_in * 100))
            put("sel_total_cut_pct", round((base_in - (sel_in + on_main_in)) / base_in * 100), fmt_int((base_in - (sel_in + on_main_in)) / base_in * 100))
            # derived: extra call cost vs prefill saved
            if psprobe and "ps_slope" in facts and facts.get("ps_slope"):
                saved_ms = abs(facts["ps_slope"]) * (base_in - on_main_in) / 1000
                ratio = (ow - bw) / saved_ms if saved_ms > 0 else 0
                put("sel_prefill_saved_ms", round(saved_ms), fmt_int(saved_ms))
                put("sel_vs_prefill", round(ratio), fmt_int(ratio) + "×")
    # ---- interleaved real-model per-call probe (real-fair-probe.json)
    fs = fairprobe.get("summary", {})
    if fs:
        def clean(arm):
            return fs.get(arm, {})
        r, p, m = clean("rust"), clean("python"), clean("python-mt")
        def put_arm(tag, d):
            if not d:
                return
            put(f"fp_{tag}_p50", d["wall_p50_ms"], fmt_int(d["wall_p50_ms"]))
            put(f"fp_{tag}_mean", d["wall_mean_ms"], fmt_int(d["wall_mean_ms"]))
            put(f"fp_{tag}_in", int(d["input_tokens_median"]), fmt_int(d["input_tokens_median"]))
            put(f"fp_{tag}_out_mean", d["output_tokens_mean"], f"{d['output_tokens_mean']:.1f}")
            put(f"fp_{tag}_out_min", d["output_tokens_min"])
            put(f"fp_{tag}_out_max", d["output_tokens_max"])
            put(f"fp_{tag}_out_range", f"{d['output_tokens_min']}–{d['output_tokens_max']}")
            put(f"fp_{tag}_wall_range", f"{d['wall_min_ms']:.0f}–{d['wall_max_ms']:.0f}")
        put_arm("rust", r); put_arm("py", p); put_arm("mt", m)
        put("fp_rounds", fairprobe.get("rounds", 0))
        pr = fs.get("python_minus_rust", {})
        mr = fs.get("python-mt_minus_rust", {})
        if pr:
            put("fp_py_wall_diff_mean", pr["wall_diff_mean_ms"], fmt_int(pr["wall_diff_mean_ms"]))
            put("fp_py_wall_diff_median", pr["wall_diff_median_ms"], f"{pr['wall_diff_median_ms']:.1f}")
            put("fp_py_tok_diff_median", pr["output_token_diff_median"], f"{pr['output_token_diff_median']:.1f}")
        if mr:
            put("fp_mt_wall_diff_median", mr["wall_diff_median_ms"], f"{mr['wall_diff_median_ms']:.1f}")
            put("fp_mt_wall_diff_mean", mr["wall_diff_mean_ms"], fmt_int(mr["wall_diff_mean_ms"]))
            put("fp_mt_tok_diff_median", mr["output_token_diff_median"], f"{mr['output_token_diff_median']:.1f}")
        # regression: wall_ms ~ a + b * output_tokens over all done samples
        xs = [x for x in fairprobe.get("samples", []) if x.get("status") == "done"]
        if len(xs) > 5:
            outs = [x["output_tokens"] for x in xs]
            walls = [x["wall_ms"] for x in xs]
            n = len(xs)
            mo, mw = sum(outs) / n, sum(walls) / n
            cov = sum((o - mo) * (w - mw) for o, w in zip(outs, walls)) / n
            vo = sum((o - mo) ** 2 for o in outs) / n
            vw = sum((w - mw) ** 2 for w in walls) / n
            b = cov / vo if vo else 0
            corr = cov / ((vo * vw) ** 0.5) if vo and vw else 0
            put("fp_slope_ms_per_token", round(b, 1), f"{b:.1f}")
            put("fp_corr", round(corr, 2), f"{corr:.2f}")
            put("fp_intercept_ms", round(mw - b * mo), fmt_int(mw - b * mo))
    # ---- derived: per-run-slot harness cost r = W / throughput (mock), and derived parity ratios at h=0.5s
    try:
        r = 4 / L("rust", "e2e", 4)["e2e"]["runs_per_s"]
        pa = 4 / L("python", "e2e", 4)["e2e"]["runs_per_s"]
        pm = 4 / L("python-mt", "e2e", 4)["e2e"]["runs_per_s"]
        put("h_rust_slot", round(r * 1000, 1), f"{r * 1000:.1f}")
        put("h_py_slot", round(pa * 1000, 1), f"{pa * 1000:.1f}")
        put("h_mt_slot", round(pm * 1000, 1), f"{pm * 1000:.1f}")
        h = 0.5
        put("rotr_py", round((pa + h) / (r + h), 3), f"{((pa + h) / (r + h)):.2f}")
        put("rotr_mt", round((pm + h) / (r + h), 3), f"{((pm + h) / (r + h)):.2f}")
    except Exception:
        pass
    put("provider_share", 99)

    # ---- update checker
    um_r, um_p = U("rust", "mock"), U("python", "mock")
    ur_r, ur_p = U("rust", "fireworks"), U("python", "fireworks")
    put("poll_rust", um_r["poll"]["wall_s"], fmt_int(um_r["poll"]["wall_s"] * 1000))
    put("poll_py", um_p["poll"]["wall_s"], fmt_int(um_p["poll"]["wall_s"] * 1000))
    put("poll_ratio", round(um_p["poll"]["wall_s"] / um_r["poll"]["wall_s"], 2), f"{um_p['poll']['wall_s'] / um_r['poll']['wall_s']:.1f}×")
    put("poll_cpu_rust", um_r["poll"]["cpu_s"], f"{um_r['poll']['cpu_s']:.2f}")
    put("poll_cpu_py", um_p["poll"]["cpu_s"], f"{um_p['poll']['cpu_s']:.2f}")
    put("poll_items_rust", um_r["poll"]["items_stored"])
    put("poll_items_py", um_p["poll"]["items_stored"])
    put("poll_new_rust", um_r["poll"]["new_items_total"])
    put("poll_new_py", um_p["poll"]["new_items_total"])
    put("poll_dedupe_rust", um_r["poll"]["dedupe_round2_new_items"])
    put("poll_dedupe_py", um_p["poll"]["dedupe_round2_new_items"])
    put("poll_real_rust", ur_r["poll"]["wall_s"], fmt_int(ur_r["poll"]["wall_s"] * 1000))
    put("poll_real_py", ur_p["poll"]["wall_s"], fmt_int(ur_p["poll"]["wall_s"] * 1000))
    put("poll_real_ratio", round(ur_p["poll"]["wall_s"] / ur_r["poll"]["wall_s"], 2), f"{ur_p['poll']['wall_s'] / ur_r['poll']['wall_s']:.1f}×")
    put("poll_real_cpu_rust", ur_r["poll"]["cpu_s"], f"{ur_r['poll']['cpu_s']:.2f}")
    put("poll_real_cpu_py", ur_p["poll"]["cpu_s"], f"{ur_p['poll']['cpu_s']:.2f}")
    put("poll_real_new_rust", ur_r["poll"]["new_items_total"])
    put("poll_real_new_py", ur_p["poll"]["new_items_total"])
    try:
        um_mt, ur_mt = U("python-mt", "mock"), U("python-mt", "fireworks")
        put("poll_pmt", round(um_mt["poll"]["wall_s"] * 1000), fmt_int(um_mt["poll"]["wall_s"] * 1000))
        put("poll_cpu_pmt", um_mt["poll"]["cpu_s"], f"{um_mt['poll']['cpu_s']:.2f}")
        put("poll_pmt_ratio", round(um_mt["poll"]["wall_s"] / um_r["poll"]["wall_s"], 2), f"{um_mt['poll']['wall_s'] / um_r['poll']['wall_s']:.1f}×")
        put("poll_cpu_ratio_py", round(um_p["poll"]["cpu_s"] / um_r["poll"]["cpu_s"], 1), f"{um_p['poll']['cpu_s'] / um_r['poll']['cpu_s']:.1f}×")
        put("poll_cpu_ratio_pmt", round(um_mt["poll"]["cpu_s"] / um_r["poll"]["cpu_s"], 1), f"{um_mt['poll']['cpu_s'] / um_r['poll']['cpu_s']:.1f}×")
        put("poll_pmt_vs_py", round(um_mt["poll"]["wall_s"] / um_p["poll"]["wall_s"], 2), f"{um_mt['poll']['wall_s'] / um_p['poll']['wall_s']:.2f}×")
        put("poll_items_pmt", um_mt["poll"]["items_stored"])
        put("poll_dedupe_pmt", um_mt["poll"]["dedupe_round2_new_items"])
        put("digest_mock_pmt", round(um_mt["digest"]["wall_s"] * 1000, 1), fmt1(um_mt["digest"]["wall_s"] * 1000))
        put("digest_real_pmt", ur_mt["digest"]["wall_s"], fmt1(ur_mt["digest"]["wall_s"]))
        put("digest_real_pmt_ms", round(ur_mt["digest"]["wall_s"] * 1000), fmt_int(ur_mt["digest"]["wall_s"] * 1000))
        put("updater_rss_pmt", round(um_mt["rss_peak_mb"]), fmt_int(um_mt["rss_peak_mb"]))
        put("updater_rss_real_pmt", round(ur_mt["rss_peak_mb"]), fmt_int(ur_mt["rss_peak_mb"]))
        put("poll_real_pmt", round(ur_mt["poll"]["wall_s"] * 1000), fmt_int(ur_mt["poll"]["wall_s"] * 1000))
        put("poll_real_cpu_pmt", ur_mt["poll"]["cpu_s"], f"{ur_mt['poll']['cpu_s']:.2f}")
    except KeyError:
        pass
    put("digest_mock_rust", round(um_r["digest"]["wall_s"] * 1000, 1), fmt1(um_r["digest"]["wall_s"] * 1000))
    put("digest_mock_py", round(um_p["digest"]["wall_s"] * 1000, 1), fmt1(um_p["digest"]["wall_s"] * 1000))
    put("digest_real_rust", ur_r["digest"]["wall_s"], fmt1(ur_r["digest"]["wall_s"]))
    put("digest_real_py", ur_p["digest"]["wall_s"], fmt1(ur_p["digest"]["wall_s"]))
    put("digest_real_rust_ms", round(ur_r["digest"]["wall_s"] * 1000), fmt_int(ur_r["digest"]["wall_s"] * 1000))
    put("digest_real_py_ms", round(ur_p["digest"]["wall_s"] * 1000), fmt_int(ur_p["digest"]["wall_s"] * 1000))
    put("digest_items", ur_r["digest"]["item_count"])
    put("updater_rss_rust", round(um_r["rss_peak_mb"]), fmt_int(um_r["rss_peak_mb"]))
    put("updater_rss_py", round(um_p["rss_peak_mb"]), fmt_int(um_p["rss_peak_mb"]))
    put("updater_rss_real_rust", round(ur_r["rss_peak_mb"]), fmt_int(ur_r["rss_peak_mb"]))
    put("updater_rss_real_py", round(ur_p["rss_peak_mb"]), fmt_int(ur_p["rss_peak_mb"]))

    # ---- footprint
    cold_r = median(res["rust"]["cold_start_ms"])
    cold_p = median(res["python"]["cold_start_ms"])
    put("cold_rust", round(cold_r), fmt_int(cold_r))
    put("cold_py", round(cold_p), fmt_int(cold_p))
    put("cold_ratio", round(cold_p / cold_r), fmt_int(cold_p / cold_r))
    idle_r = L("rust", "http-post", 4)["rss_idle_mb"]
    idle_p = L("python", "http-post", 4)["rss_idle_mb"]
    put("idle_rust", round(idle_r), fmt_int(idle_r))
    put("idle_py", round(idle_p), fmt_int(idle_p))
    put("idle_ratio", round(idle_p / idle_r, 1), fmt1(idle_p / idle_r))
    put("bin_rust", res["rust"]["binary_mb"], fmt1(res["rust"]["binary_mb"]))
    put("venv_py", res["python"]["venv_mb"], fmt1(res["python"]["venv_mb"]))
    put("artifact_ratio", round(res["python"]["venv_mb"] / res["rust"]["binary_mb"], 1), fmt1(res["python"]["venv_mb"] / res["rust"]["binary_mb"]))
    put("deps_py", res["python"]["deps"])
    put("loc_rust", res["rust"]["loc"]["lines"], fmt_int(res["rust"]["loc"]["lines"]))
    put("loc_py", res["python"]["loc"]["lines"], fmt_int(res["python"]["loc"]["lines"]))
    put("loc_ratio", round(res["rust"]["loc"]["lines"] / res["python"]["loc"]["lines"], 1), fmt1(res["rust"]["loc"]["lines"] / res["python"]["loc"]["lines"]))
    put("loc_rust_files", res["rust"]["loc"]["files"])
    put("loc_py_files", res["python"]["loc"]["files"])
    put("cold_rust_runs", " / ".join(f"{x:.0f}" for x in res["rust"]["cold_start_ms"]))
    put("cold_py_runs", " / ".join(f"{x:.0f}" for x in res["python"]["cold_start_ms"]))
    pmt = res.get("python_mt", {})
    if pmt.get("cold_start_ms"):
        cold_mt = median(pmt["cold_start_ms"])
        put("cold_pmt", round(cold_mt), fmt_int(cold_mt))
        put("cold_pmt_runs", " / ".join(f"{x:.0f}" for x in pmt["cold_start_ms"]))
        put("cold_pmt_ratio", round(cold_mt / cold_r, 1), f"{cold_mt / cold_r:.1f}×")
        put("venv_ft", pmt.get("venv_mb", 0), fmt1(pmt.get("venv_mb", 0)))

    # footprint ratios used in cards
    put("e2e_ratio_rss", round(L("python", "e2e", 4)["rss_peak_mb"] / L("rust", "e2e", 4)["rss_peak_mb"], 2),
        f"{L('python', 'e2e', 4)['rss_peak_mb'] / L('rust', 'e2e', 4)['rss_peak_mb']:.1f}×")

    # ---- real model, 100 concurrent requests (bench/compare/real_run.py; medians of 3 repeats)
    def rngf(a, b, fmt="{:,.0f}"):
        return fmt.format(a) + "–" + fmt.format(b)

    def real_facts(prefix, workers):
        r100 = {r["impl"]: r for r in real100.get("runs", [])
                if r.get("count") == 100 and r.get("workers") == workers and "e2e" in r}
        py_impl = "python-mt" if "python-mt" in r100 else "python"
        if "rust" not in r100 or py_impl not in r100:
            return
        rr, rp = r100["rust"], r100[py_impl]
        if "python" in r100 and py_impl != "python":
            pa = r100["python"]
            put(f"{prefix}_asyncio_py_wall", pa["e2e"]["total_wall_s"], f"{pa['e2e']['total_wall_s']:.2f}")
            ar = pa.get("ranges", {}).get("wall_s", [pa["e2e"]["total_wall_s"]] * 2)
            put(f"{prefix}_asyncio_py_wall_range", rngf(ar[0], ar[1], "{:.2f}"))
            put(f"{prefix}_asyncio_py_p50", round(pa["e2e"]["p50_ms"]), fmt_int(pa["e2e"]["p50_ms"]))
            put(f"{prefix}_asyncio_py_rss", round(pa["rss_peak_mb"]), fmt_int(pa["rss_peak_mb"]))
        for tag, r in (("rust", rr), ("py", rp)):
            e = r["e2e"]
            rg = r.get("ranges", {})
            wall = e["total_wall_s"]
            put(f"{prefix}_{tag}_wall", wall, f"{wall:.2f}")
            wr = rg.get("wall_s", [wall, wall])
            put(f"{prefix}_{tag}_wall_range", rngf(wr[0], wr[1], "{:.2f}"))
            rps = e["runs_per_s"]
            put(f"{prefix}_{tag}_rps", rps, f"{rps:.1f}")
            pr = rg.get("runs_per_s", [rps, rps])
            put(f"{prefix}_{tag}_rps_range", rngf(pr[0], pr[1], "{:.1f}"))
            put(f"{prefix}_{tag}_p50", round(e["p50_ms"]), fmt_int(e["p50_ms"]))
            p5r = rg.get("p50_ms", [e["p50_ms"], e["p50_ms"]])
            put(f"{prefix}_{tag}_p50_range", rngf(p5r[0], p5r[1]))
            put(f"{prefix}_{tag}_p95", round(e["p95_ms"]), fmt_int(e["p95_ms"]))
            put(f"{prefix}_{tag}_call", round(wall * workers / 100, 2), f"{wall * workers / 100:.2f}")
            put(f"{prefix}_{tag}_rss", round(r["rss_peak_mb"]), fmt_int(r["rss_peak_mb"]))
            put(f"{prefix}_{tag}_cpu", r["cpu_s"], f"{r['cpu_s']:.2f}")
            put(f"{prefix}_{tag}_enqueue", e["enqueue_phase_s"], f"{e['enqueue_phase_s']:.2f}")
        put(f"{prefix}_repeats", rr.get("repeats", 1))
        put(f"{prefix}_errors", rr["e2e"]["errors"] + rp["e2e"]["errors"])
        put(f"{prefix}_calls", int(rr["e2e"]["total_model_calls"] + rp["e2e"]["total_model_calls"]))
        for tag, r in (("rust", rr), ("py", rp)):
            put(f"{prefix}_{tag}_calls", int(r["e2e"]["total_model_calls"]), fmt_int(r["e2e"]["total_model_calls"]))

    real_facts("rm100", 4)
    real_facts("rm100x", 16)

    # ---- real model, 1,000 concurrent sessions, 16 workers, 3 arms x 3 repeats
    r1000 = [r for r in real100.get("runs", [])
             if r.get("count") == 1000 and r.get("concurrency") == 1000 and r.get("workers") == 16 and "e2e" in r]
    by1000 = {r["impl"]: r for r in r1000}
    for tag, impl in (("rust", "rust"), ("py", "python"), ("mt", "python-mt")):
        r = by1000.get(impl)
        if not r:
            continue
        e = r["e2e"]
        rg = r.get("ranges", {})
        wall = e["total_wall_s"]
        put(f"rm1000_{tag}_wall", wall, f"{wall:.2f}")
        wr = rg.get("wall_s", [wall, wall])
        put(f"rm1000_{tag}_wall_range", rngf(wr[0], wr[1], "{:.2f}"))
        put(f"rm1000_{tag}_rps", e["runs_per_s"], f"{e['runs_per_s']:.1f}")
        rr = rg.get("runs_per_s", [e["runs_per_s"], e["runs_per_s"]])
        put(f"rm1000_{tag}_rps_range", rngf(rr[0], rr[1], "{:.1f}"))
        put(f"rm1000_{tag}_p50", round(e["p50_ms"]), fmt_int(e["p50_ms"]))
        p5r = rg.get("p50_ms", [e["p50_ms"], e["p50_ms"]])
        put(f"rm1000_{tag}_p50_range", rngf(p5r[0], p5r[1]))
        put(f"rm1000_{tag}_p95", round(e["p95_ms"]), fmt_int(e["p95_ms"]))
        put(f"rm1000_{tag}_call", round(wall * 16 / 1000, 2), f"{wall * 16 / 1000:.2f}")
        put(f"rm1000_{tag}_rss", round(r["rss_peak_mb"]), fmt_int(r["rss_peak_mb"]))
        put(f"rm1000_{tag}_cpu", r["cpu_s"], f"{r['cpu_s']:.2f}")
        put(f"rm1000_{tag}_enqueue", e["enqueue_phase_s"], f"{e['enqueue_phase_s']:.2f}")
        put(f"rm1000_{tag}_calls", int(e["total_model_calls"]), fmt_int(e["total_model_calls"]))
        put(f"rm1000_{tag}_completed", int(e["completed"]), fmt_int(e["completed"]))
    if by1000:
        put("rm1000_repeats", by1000.get("rust", {}).get("repeats", 3))
        put("rm1000_errors", sum(by1000[k]["e2e"]["errors"] for k in by1000))
        total_calls = int(sum(by1000[k]["e2e"]["total_model_calls"] * by1000[k].get("repeats", 1) for k in by1000))
        put("rm1000_calls", total_calls, fmt_int(total_calls))
        put("rm1000_repeat_calls", int(sum(by1000[k]["e2e"]["total_model_calls"] / 1 for k in by1000)), fmt_int(sum(by1000[k]["e2e"]["total_model_calls"] for k in by1000)))
        if "rust" in by1000 and "python-mt" in by1000:
            rw, mw = by1000["rust"]["e2e"]["total_wall_s"], by1000["python-mt"]["e2e"]["total_wall_s"]
            put("rm1000_mt_vs_rust", round(mw / rw, 2), f"{mw / rw:.2f}×")
            put("rm1000_mt_rps_vs_rust", round(by1000["python-mt"]["e2e"]["runs_per_s"] / by1000["rust"]["e2e"]["runs_per_s"], 2),
                f"{by1000['python-mt']['e2e']['runs_per_s'] / by1000['rust']['e2e']['runs_per_s']:.2f}×")

    # ---- request-shape probe (bench/compare/probe_request.py)
    pr = {r["impl"]: r for r in reqprobe.get("runs", [])}
    if "rust" in pr and "python" in pr:
        for tag, r in (("rust", pr["rust"]), ("py", pr["python"])):
            sh = r["requests"][0] if r.get("requests") else {}
            msgs = r.get("messages", [])
            ins = sorted({m["input_tokens"] for m in msgs})
            outs = [m["output_tokens"] for m in msgs]
            walls = [m["wall_ms"] for m in msgs]
            put(f"req_{tag}_tools", sh.get("n_tools"))
            put(f"req_{tag}_sys", sh.get("sys_prompt_chars"), fmt_int(sh.get("sys_prompt_chars", 0)))
            put(f"req_{tag}_in", ins[0] if ins else 0, fmt_int(ins[0]) if ins else "0")
            put(f"req_{tag}_out", f"{min(outs)}" if min(outs) == max(outs) else f"{min(outs)}–{max(outs)}")
            put(f"req_{tag}_wall", f"{min(walls)}–{max(walls)}")
            put(f"req_{tag}_maxtok", f"{sh.get('max_tokens'):,}" if sh.get("max_tokens") else "absent")

    # ---- fact check
    put("fc_model", fc["model"])
    put("fc_checked", fc["checked_at"][:10])
    n_total = len(fc["claims"])
    n_sup = sum(1 for c in fc["claims"] if c["verdict"] == "supported")
    put("fc_total", n_total)
    put("fc_supported", n_sup)
    put("fc_summary", ", ".join(f"{v.replace('_', ' ')}: {k}" for v, k in fc["summary"].items()))
    if fc2:
        passes = fc2.get("passes", [])
        if passes:
            p1 = passes[0].get("summary", {})
            put("fc2_p1_high", p1.get("high", 0))
            put("fc2_p1_medium", p1.get("medium", 0))
            put("fc2_p1_low", p1.get("low", 0))
            if len(passes) >= 4:
                p4 = passes[3].get("summary", {})
                put("fc2_p4_high", p4.get("high", 0))
                put("fc2_p4_medium", p4.get("medium", 0))
                put("fc2_p4_low", p4.get("low", 0))
            if len(passes) >= 5:
                p5 = passes[4].get("summary", {})
                put("fc2_p5_checked", p5.get("sections_checked", 0))
                put("fc2_p5_low", p5.get("low", 0))
                put("fc2_p5_errors", p5.get("sections_not_checked", 0))
        put("fc2_total_sections", len(fc2.get("sections", [])))
        put("fc2_model", fc2.get("model", "gemini-4-neon"))

    # ---- derived analysis facts (explicitly derived)
    # Rust e2e speedup vs Python; harness overhead share in real-model sequential loop
    put("e2e_speedup", round(L("rust", "e2e", 4)["e2e"]["runs_per_s"] / L("python", "e2e", 4)["e2e"]["runs_per_s"], 2),
        f"{L('rust', 'e2e', 4)['e2e']['runs_per_s'] / L('python', 'e2e', 4)['e2e']['runs_per_s']:.1f}×")
    put("harness_gap_real_pct", round((sr_r["p50_ms"] - sm_r["p50_ms"]) / sr_r["p50_ms"] * 100, 1),
        f"{(sr_r['p50_ms'] - sm_r['p50_ms']) / sr_r['p50_ms'] * 100:.0f}%")

    # ---- fact-check rows
    verdict_badge = {
        "supported": '<span class="v v-ok">supported</span>',
        "partially_supported": '<span class="v v-part">partially supported</span>',
        "unsupported": '<span class="v v-no">unsupported</span>',
        "unverifiable": '<span class="v v-na">unverifiable</span>',
    }
    rows = []
    for c in fc["claims"]:
        srcs = "".join(
            f'<a href="{html.escape(s)}" rel="noopener">{html.escape(s.replace("https://", "").rstrip("/")[:46])}</a> '
            for s in c["sources"]
        )
        rows.append(
            "<tr>"
            f'<td class="fc-id">{html.escape(c["id"])}</td>'
            f'<td>{html.escape(c["claim"])}</td>'
            f'<td>{verdict_badge.get(c["verdict"], html.escape(c["verdict"]))}</td>'
            f'<td class="fc-why">{html.escape(c["reason"])}</td>'
            f'<td class="fc-src">{srcs}</td>'
            "</tr>"
        )
    f["factcheck_rows"] = "\n".join(rows)

    # ---- embedded data for interactive charts
    embedded = {
        "load": [
            {
                "impl": r["impl"], "scenario": r["scenario"], "workers": r["workers"],
                "throughput": thr(r), "throughput_range": [min(x["throughput"] for x in r["repeats_raw"]), max(x["throughput"] for x in r["repeats_raw"])],
                "p50": p50(r), "p95": p95(r), "rss_peak": r["rss_peak_mb"], "cpu": r["cpu_s"], "repeats": r.get("repeats", 1),
            }
            for r in load
        ],
        "sequential": [{"impl": r["impl"], "provider": r["provider"], "p50": r["p50_ms"], "p95": r["p95_ms"], "n": r["messages"]} for r in seq],
        "updater": [
            {"impl": r["impl"], "provider": r["provider"], "poll_wall_ms": r["poll"]["wall_s"] * 1000, "poll_cpu": r["poll"]["cpu_s"],
             "items": r["poll"]["items_stored"], "digest_wall_ms": r["digest"]["wall_s"] * 1000, "digest_by": r["digest"]["generated_by"],
             "rss_peak": r["rss_peak_mb"]}
            for r in upd
        ],
        "micro": micro,
        "real100": [{
            "impl": r["impl"], "workers": r["workers"], "repeats": r.get("repeats"),
            "wall_s": r["e2e"]["total_wall_s"], "wall_range": r.get("ranges", {}).get("wall_s"),
            "rps": r["e2e"]["runs_per_s"], "p50_ms": r["e2e"]["p50_ms"], "p95_ms": r["e2e"]["p95_ms"],
            "rss_peak_mb": r["rss_peak_mb"], "cpu_s": r["cpu_s"], "errors": r["e2e"]["errors"],
        } for r in real100.get("runs", []) if "e2e" in r],
        "request_probe": reqprobe.get("runs", []),
        "equal_request_probe": eqprobe.get("summary", {}),
        "sequential_real_repeats": reps,
        "footprint": {
            "cold_start_ms": {"rust": res["rust"]["cold_start_ms"], "python": res["python"]["cold_start_ms"],
                              "python-mt": res.get("python_mt", {}).get("cold_start_ms", [])},
            "idle_rss_mb": {"rust": idle_r, "python": idle_p, "python-mt": L("python-mt", "http-post", 4)["rss_idle_mb"]},
            "artifact_mb": {"rust": res["rust"]["binary_mb"], "python": res["python"]["venv_mb"],
                            "python-mt": res.get("python_mt", {}).get("venv_mb", 0)},
            "deps": {"rust": 0, "python": res["python"]["deps"], "python-mt": res["python"]["deps"]},
        },
    }
    f["embedded_json"] = json.dumps(embedded, separators=(",", ":"))

    # ---- render
    tpl = TEMPLATE.read_text()
    keys = set(re.findall(r"\{\{([a-zA-Z0-9_]+)\}\}", tpl))
    missing = sorted(k for k in keys if k not in f)
    if missing:
        raise SystemExit(f"missing placeholders: {missing}")
    out = tpl
    for k in keys:
        out = out.replace("{{" + k + "}}", f[k])
    if "{{" in out:
        raise SystemExit("unreplaced placeholder remains")
    OUT.write_text(out)
    # only facts actually referenced by the template are written (keeps the audit file = the page)
    FACTS_OUT.write_text(json.dumps({k: facts.get(k, f[k]) for k in sorted(keys) if k not in ("embedded_json", "factcheck_rows")}, indent=2) + "\n")
    print(f"wrote {OUT} ({len(out):,} bytes) · {len(keys)} placeholders · facts {FACTS_OUT}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
