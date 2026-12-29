#!/usr/bin/env python3
"""Render docs/perf/2026-12-28-deepagents-comparison.md from the raw JSON results."""
from __future__ import annotations

import json
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
J = REPO / "docs/perf/2026-12-28-deepagents-comparison.json"
OUT = REPO / "docs/perf/2026-12-28-deepagents-comparison.md"


def find(rows, **kw):
    for r in rows:
        if all(r.get(k) == v for k, v in kw.items()):
            return r
    return None


def main() -> None:
    d = json.loads(J.read_text())
    max_count = max(r.get("count", 0) for r in d["load"])
    load = [r for r in d["load"] if r.get("count") == max_count]
    seq, upd, res = d["sequential"], d["updater"], d["resources"]
    L = []
    a = L.append
    a("# Rust Keeper vs Python 3.15 + Deep Agents — measured head-to-head")
    a("")
    a(f"Generated: {d['generated_at']} · raw data: `docs/perf/2026-12-28-deepagents-comparison.json`")
    a("")
    a(f"Machine: {res['cpu']} ({res['machine']}), {res['cores']} cores, {res['mem_gb']} GB RAM, macOS {res['os']}.")
    a(f"Rust: `{res['rust']['rustc']}`, Keeper release binary {res['rust']['binary_mb']} MB, {res['rust']['loc']['lines']} LOC.")
    a(f"Python: {res['python']['runtime']}, deepagents {res['python']['deepagents']}, venv {res['python']['venv_mb']} MB, "
      f"{res['python']['deps']} packages, {res['python']['loc']['lines']} LOC (reference implementation).")
    a("")
    a("Both servers: single process, SQLite WAL, same shared table schema, mock chat model for harness overhead,")
    a("same Fireworks `deepseek-v4p1-flash-1214` for the provider-dominated checks. The same")
    a("`examples/loadtest.rs` binary drives both (`--base`).")
    a("")
    a("## 1. Harness scenarios (mock model, 1000 concurrent / 1000 sessions)")
    a("")
    a("| Scenario | Workers | Rust | Python asyncio | Python threads (3.15t) | Rust / best Python |")
    a("|---|---:|---:|---:|---:|---:|")
    for scenario, unit in (("http-post", "req/s"), ("http-read", "req/s"), ("e2e", "runs/s"), ("sse", "req/s (post)")):
        for w in (4, 8):
            r = find(load, impl="rust", scenario=scenario, workers=w)
            p = find(load, impl="python", scenario=scenario, workers=w)
            m = find(load, impl="python-mt", scenario=scenario, workers=w)
            if not r or not p:
                continue

            def val(x):
                if scenario in ("http-post", "http-read"):
                    return x.get("throughput_rps")
                if scenario == "e2e":
                    return x["e2e"]["runs_per_s"]
                return x["sse"]["post_rps"]

            rv, pv = val(r), val(p)
            mv = val(m) if m else None
            mtxt = f"{mv:,.0f} {unit}" if mv is not None else "—"
            best = max(v for v in (pv, mv) if v is not None)
            a(f"| {scenario} | {w} | {rv:,.0f} {unit} | {pv:,.0f} {unit} | {mtxt} | {rv / best:.2f}× |")
    a("")
    a("### Latency and resources")
    a("")
    a("| Scenario (w=4) | Metric | Rust | Python |")
    a("|---|---|---:|---:|")
    for scenario in ("http-post", "http-read", "e2e", "sse"):
        r = find(load, impl="rust", scenario=scenario, workers=4)
        p = find(load, impl="python", scenario=scenario, workers=4)
        if scenario == "e2e":
            a(f"| e2e | p50 message→run done | {r['e2e']['p50_ms']:.0f} ms | {p['e2e']['p50_ms']:.0f} ms |")
            a(f"| e2e | p95 | {r['e2e']['p95_ms']:.0f} ms | {p['e2e']['p95_ms']:.0f} ms |")
        else:
            k = "sse-driver http-post" if scenario == "sse" else scenario
            a(f"| {scenario} | p50 request | {r['latency']['p50_ms']:.1f} ms | {p['latency']['p50_ms']:.1f} ms |")
            a(f"| {scenario} | p95 request | {r['latency']['p95_ms']:.1f} ms | {p['latency']['p95_ms']:.1f} ms |")
        a(f"| {scenario} | peak RSS | {r['rss_peak_mb']:.0f} MB | {p['rss_peak_mb']:.0f} MB |")
        a(f"| {scenario} | CPU seconds | {r['cpu_s']:.2f} s | {p['cpu_s']:.2f} s |")
    a("")
    a("## 2. Single-session sequential latency (post → terminal run, no concurrency)")
    a("")
    a("| Provider | Messages | Rust p50 / p95 | Python asyncio p50 / p95 | Python threads p50 / p95 |")
    a("|---|---:|---|---|---|")
    for prov in ("mock",):
        r = find(seq, impl="rust", provider=prov)
        p = find(seq, impl="python", provider=prov)
        m = find(seq, impl="python-mt", provider=prov)
        if r and p:
            mtxt = f"{m['p50_ms']:.1f} / {m['p95_ms']:.1f} ms" if m else "—"
            a(f"| {prov} | {r['messages']} | {r['p50_ms']:.1f} / {r['p95_ms']:.1f} ms | {p['p50_ms']:.1f} / {p['p95_ms']:.1f} ms | {mtxt} |")
    reps = d.get("sequential_real_repeats")
    if isinstance(reps, dict) and "rust" in reps:
        def rng(xs):
            return f"{min(xs):.0f}–{max(xs):.0f}" if xs else "—"
        py_key = "python-mt" if "python-mt" in reps else "python"
        a(f"| fireworks (3 × 8 calls) | 8 | {rng([x['p50_ms'] for x in reps['rust']])} ms p50 range | {rng([x['p50_ms'] for x in reps.get('python', [])])} ms | {rng([x['p50_ms'] for x in reps.get(py_key, [])])} ms |")
    a("")
    a("## 3. Update checker workload (identical local fixtures: RSS 50, Atom 40, HTML 60 links, 6.9 MB RSS)")
    a("")
    a("| Provider | Phase | Rust | Python | Rust / Python |")
    a("|---|---|---:|---:|---:|")
    for prov in ("mock", "fireworks"):
        r = find(upd, impl="rust", provider=prov)
        p = find(upd, impl="python", provider=prov)
        if not r or not p:
            continue
        a(f"| {prov} | poll 4 sources (wall) | {r['poll']['wall_s'] * 1000:.0f} ms | {p['poll']['wall_s'] * 1000:.0f} ms | {p['poll']['wall_s'] / r['poll']['wall_s']:.1f}× |")
        a(f"| {prov} | poll CPU | {r['poll']['cpu_s']:.2f} s | {p['poll']['cpu_s']:.2f} s | {p['poll']['cpu_s'] / max(r['poll']['cpu_s'], 0.001):.1f}× |")
        a(f"| {prov} | items stored / new | {r['poll']['items_stored']} / {r['poll']['new_items_total']} | {p['poll']['items_stored']} / {p['poll']['new_items_total']} | — |")
        a(f"| {prov} | dedupe round 2 new items | {r['poll']['dedupe_round2_new_items']} | {p['poll']['dedupe_round2_new_items']} | — |")
        a(f"| {prov} | digest wall (1 model call) | {r['digest']['wall_s'] * 1000:.0f} ms | {p['digest']['wall_s'] * 1000:.0f} ms | "
          f"{p['digest']['wall_s'] / max(r['digest']['wall_s'], 0.001):.2f}× |")
        a(f"| {prov} | digest generated by | {r['digest']['generated_by']} | {p['digest']['generated_by']} | — |")
        a(f"| {prov} | peak RSS (poll + digest) | {r['rss_peak_mb']:.0f} MB | {p['rss_peak_mb']:.0f} MB | — |")
    a("")
    # real-model 1,000-concurrent rows (from real-model-100.json)
    rm = REPO / "docs/perf/2026-12-28-real-model-100.json"
    if rm.exists():
        runs = json.loads(rm.read_text()).get("runs", [])
        rows = [r for r in runs if r.get("count") == 1000 and r.get("workers") == 16]
        if rows:
            a("### Real model · 1,000 concurrent sessions · 16 workers · median (range) of 3 repeats")
            a("")
            a("| Arm | Completed / errors | Wall s | runs/s | p50 / p95 ms | Peak RSS |")
            a("|---|---:|---:|---:|---|---:|")
            labels = {"rust": "Rust Keeper", "python": "Python asyncio", "python-mt": "Python threads (3.15t)"}
            for r in rows:
                e, rg = r["e2e"], r.get("ranges", {})
                w = e["total_wall_s"]
                a(f"| {labels.get(r['impl'], r['impl'])} | {int(e['completed'])} / {e['errors']} | {w:.2f} ({rg.get('wall_s', [w, w])[0]:.2f}–{rg.get('wall_s', [w, w])[1]:.2f}) | "
                  f"{e['runs_per_s']:.1f} | {e['p50_ms']:.0f} / {e['p95_ms']:.0f} | {r['rss_peak_mb']:.0f} MB |")
            a("")
    a("### Python threads arm (free-threaded 3.15) — update checker & real model")
    a("")
    a("| Provider | Phase | Rust | Python asyncio | Python threads |")
    a("|---|---|---:|---:|---:|")
    for prov in ("mock", "fireworks"):
        r = find(upd, impl="rust", provider=prov)
        p = find(upd, impl="python", provider=prov)
        m = find(upd, impl="python-mt", provider=prov)
        if not (r and p and m):
            continue
        a(f"| {prov} | poll 4 sources (wall) | {r['poll']['wall_s'] * 1000:.0f} ms | {p['poll']['wall_s'] * 1000:.0f} ms | {m['poll']['wall_s'] * 1000:.0f} ms |")
        a(f"| {prov} | digest wall (1 model call) | {r['digest']['wall_s'] * 1000:.0f} ms | {p['digest']['wall_s'] * 1000:.0f} ms | {m['digest']['wall_s'] * 1000:.0f} ms |")
        a(f"| {prov} | peak RSS | {r['rss_peak_mb']:.0f} MB | {p['rss_peak_mb']:.0f} MB | {m['rss_peak_mb']:.0f} MB |")
    a("")
    a("Real-model 100-concurrent and equal-request probe results live in `docs/perf/2026-12-28-real-model-100.json`")
    a("and `docs/perf/2026-12-28-equal-request-probe.json`; the white paper renders them.")
    a("")
    a("## 4. Footprint")
    a("")
    a("| Metric | Rust Keeper | Python + Deep Agents |")
    a("|---|---:|---:|")
    a(f"| Cold start to first 200 (ms, median of 3) | {sorted(res['rust']['cold_start_ms'])[1]:.0f} | {sorted(res['python']['cold_start_ms'])[1]:.0f} |")
    a(f"| Idle RSS (MB) | {find(load, impl='rust', scenario='http-post', workers=4)['rss_idle_mb']:.0f} | {find(load, impl='python', scenario='http-post', workers=4)['rss_idle_mb']:.0f} |")
    a(f"| Artifact size | {res['rust']['binary_mb']} MB single binary | {res['python']['venv_mb']} MB venv |")
    a(f"| Third-party packages | 0 at runtime beyond the binary | {res['python']['deps']} |")
    a(f"| Source LOC (whole repo / reference) | {res['rust']['loc']['lines']} | {res['python']['loc']['lines']} (subset of features) |")
    a("")
    a("## Notes")
    a("")
    a("- The Python server is a compatible implementation of the same platform contract (inbox, one run")
    a("  per session, workers, outbox, SSE, update checker); it does not port approvals, auth roles, memory")
    a("  files, dream, sandbox or the X/Bluesky/HN pollers. Differences in RSS are dominated by the Python")
    a("  runtime + deepagents/langchain import footprint; both sides used the same SQLite pragmas.")
    a("- Rust `--clock-scale 0` freezes the simulated clock (used by the repository's load-test script);")
    a("  the Python reference uses wall-clock timestamps. Neither affects the measured paths.")
    a("- SSE event counts differ by design (Keeper publishes more event kinds per message); compare the driver")
    a("  POST latency / throughput, not raw event counts.")
    a("- With the real model, one high-variance single call per digest was measured; repeated model calls")
    a("  vary by provider load, so the sequential p50 (8 calls each) is the stabler provider-dominated number.")
    OUT.write_text("\n".join(L) + "\n")
    print(f"wrote {OUT}")


if __name__ == "__main__":
    main()
