#!/usr/bin/env python3
"""Full fact check of the rendered white paper against its evidence, using Gemini 4 Neon.

Unlike `factcheck.py` (external claims judged against live web sources), this checks the
paper's *internal* claims, labels and framings against the measured data, probe results
and code facts:

  * extracts the rendered text of `docs/whitepaper/index.html` section by section
  * builds an evidence pack: facts.json, benchmark/probe summaries, external fact-check
    verdicts and a list of code facts (file + snippet)
  * asks `gemini-4-neon` to report every claim in a section that is contradicted,
    unsupported, misleading or inconsistent with the evidence (JSON response)

Writes docs/whitepaper/factcheck-full.json and prints the issues found.
Usage: python3 bench/factcheck/template_factcheck.py [--only hero,latency] [--thinking medium]
"""
from __future__ import annotations

import argparse
import datetime as dt
import html
import json
import os
import re
import sys
import urllib.error
import urllib.request
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
PAGE = REPO / "docs/whitepaper/index.html"
OUT = REPO / "docs/whitepaper/factcheck-full.json"
PERF = REPO / "docs/perf"
MODEL = "gemini-4-neon"
API_URL = "https://generativelanguage.googleapis.com/v1beta/models/gemini-4-neon:generateContent"


def api_key() -> str:
    k = os.environ.get("GEMINI_API_KEY", "")
    if k:
        return k
    for p in (REPO / ".env", REPO.parent / "agent_control_system_v1.0/.env", REPO.parent / "company_brain_v1.0/.env"):
        if p.exists():
            for line in p.read_text().splitlines():
                name, _, val = line.strip().partition("=")
                if name == "GEMINI_API_KEY" and val:
                    return val.strip().strip('"').strip("'")
    raise SystemExit("GEMINI_API_KEY not found")


def j(p: Path, default=None):
    try:
        return json.loads(p.read_text())
    except Exception:
        return default if default is not None else {}


# --------------------------------------------------------------------------- evidence
def code_facts() -> list[dict]:
    return [
        {"statement": "Keeper's SSE stream handler serializes each event payload per subscriber: `ev.payload.to_string()` is called inside the per-subscriber stream mapping.",
         "evidence": "crates/keeper-core/src/api/handlers.rs `stream()` (~L1139–1150): `Event::default().event(ev.kind).id(ev.seq.to_string()).data(ev.payload.to_string())`"},
        {"statement": "Keeper publishes a `message_delta` SSE event for every streamed provider text delta.",
         "evidence": "crates/keeper-core/src/agent/runner.rs on_delta closure: `deps.bus.publish(\"message_delta\", json!({\"run_id\", \"session_id\", \"delta\"}))`"},
        {"statement": "Keeper's system prompt places `Current time (unix ms): {now_ms}` before the memory block and app blocks.",
         "evidence": "crates/keeper-core/src/agent/context.rs system_prompt(): instructions → `Current time (unix ms)` → `# Memory` → extra blocks → summary"},
        {"statement": "Keeper compacts at 24,000 characters keeping 12 messages and loads the last 40 messages of history.",
         "evidence": "crates/keeper-core/src/agent/context.rs: HISTORY_LIMIT=40, COMPACT_CHARS=24_000, COMPACT_KEEP=12"},
        {"statement": "Keeper core has 6 builtin tools (list_memory, read_memory, write_memory, delete_memory, schedule_followup, schedule_recurring); keeper-web adds 3 (web_search, web_fetch, fetch_url); keeper-assistant adds 8 (list_notes, read_note, send_reminder, list_goals, record_goal_progress, revise_plan, escalate, sandbox_exec).",
         "evidence": "crates/keeper-core/src/tools/mod.rs core_tools(), crates/keeper-web/src/tools.rs, crates/keeper-assistant/src/tools.rs"},
        {"statement": "Keeper has policy allow/ask/deny, approvals that defer and resume, budgets (calls/hour, cost/day, steps), rate limits, kill switch, audit log, and an outbox.",
         "evidence": "crates/keeper-core/src/policy.rs, agent/runner.rs (policy evaluate, deferred path, budget checks), store/{approvals,outbox,audit}.rs"},
        {"statement": "Keeper's sandbox seam: `Sandbox` trait with ensure/exec/destroy; HttpSandbox gateway contract (PUT/POST/DELETE /v1/sandboxes/{id}); CliSandbox runs scripts/openshell-shim.sh which maps ensure→`openshell sandbox create --name <id> --policy <file>`, exec→`openshell sandbox exec <id> -- bash -lc <cmd>`, destroy→`openshell sandbox delete <id>`; sandbox_exec is advertised only when a driver is configured, clamps timeout 1–120 s, truncates output to 8 KB and redacts secrets; SandboxSpec carries egress host names and credential host names only (no secret values); one sandbox per session id keeper-<session>; POST /api/sandboxes/{session_id}/reset destroys it.",
         "evidence": "crates/keeper-assistant/src/sandbox.rs, crates/keeper-assistant/src/tools.rs SandboxExecTool, scripts/openshell-shim.sh, docs/production-readiness.md"},
        {"statement": "The Python reference builds one compiled graph with create_deep_agent(model, tools=[], system_prompt=..., checkpointer=InMemorySaver()) and invokes it per run; threads arm compiles one graph per worker thread.",
         "evidence": "bench/deepagents_ref/deepagents_ref/agent.py DeepAgentHarness; worker_mt.py _worker()"},
        {"statement": "Deep Agents 0.7.58 default middleware stack: FilesystemMiddleware, SubAgentMiddleware (default general-purpose subagent via `task`), _ParentNotifierMiddleware, create_summarization_middleware(model, backend), PatchToolCallsMiddleware. Skills/memory middleware only when skills=/memory= are passed.",
         "evidence": "deepagents 0.7.58 graph.py L1025–1058 (`deepagent_middleware` list)"},
        {"statement": "Deep Agents summarization middleware defaults are model-aware: for the Fireworks model profile trigger is fraction 0.85 of max_input_tokens (1,048,576) and keep is fraction 0.10; for the mock model trigger is 170,000 tokens and keep 6 messages.",
         "evidence": "deepagents.middleware.summarization.compute_summarization_defaults; measured in docs/perf/2026-12-28-tuning-probe.json"},
        {"statement": "Deep Agents advertised tools in the reference: 8 (ls, read_file, write_file, edit_file, delete, glob, grep, task). ToolNode also contains execute but it is not advertised with the default virtual-filesystem backend.",
         "evidence": "docs/perf/2026-12-28-real-model-request.json (n_tools=8); deepagents 0.7.58 ToolNode tools"},
        {"statement": "LLMToolSelectorMiddleware (langchain.agents.middleware.tool_selection) wraps each model call (wrap_model_call/awrap_model_call), calls a structured-output model to select tools (max_tools, always_include, on_parsing_failure, max_retries) and filters request.tools before invoking the main model.",
         "evidence": "langchain 1.7.1 langchain/agents/middleware/tool_selection.py"},
        {"statement": "The Python reference's SSE/event publications are run-level events only (session_created, event_enqueued, run_started, run_finished, outbox_delivered, outbox_batch, source.created); it publishes no token-delta events.",
         "evidence": "bench/deepagents_ref/deepagents_ref/{worker,worker_mt,api}.py hub.publish calls"},
        {"statement": "The Python reference has no timers, heartbeat, webhooks or approvals; its inbox handler only acts on kind='message'; a jobs thread polls due sources every 1 s and the digest is triggered via POST /api/news/digest/run.",
         "evidence": "bench/deepagents_ref/deepagents_ref/{db,worker_mt,api,updater}.py"},
        {"statement": "Rust Keeper's proxy harness (rig) sends no explicit temperature and streams with stream_options include_usage; the Python ChatFireworks client (after alignment) also sends no explicit temperature, streams, and additionally sends max_tokens=384,000 and a prompt_cache_key.",
         "evidence": "docs/perf/2026-12-28-real-model-request.json (captured request shapes); bench/deepagents_ref/deepagents_ref/models.py"},
        {"statement": "Rust's per-step loop performs separate DB reads before each model call (kill-switch file check, pending-human check, hourly call budget, optional daily cost budget, step count) and separate step insert/usage updates.",
         "evidence": "crates/keeper-core/src/agent/runner.rs main loop L130–235; policy.rs model_calls_last_hour/cost_last_24h"},
    ]


def evidence_pack() -> dict:
    facts = j(REPO / "docs/whitepaper/facts.json", {})
    cmp_ = j(PERF / "2026-12-28-deepagents-comparison.json", {})
    real = j(PERF / "2026-12-28-real-model-100.json", {"runs": []})
    fair = j(PERF / "2026-12-28-real-fair-probe.json", {})
    eq = j(PERF / "2026-12-28-equal-request-probe.json", {})
    ps = j(PERF / "2026-12-28-prompt-size-probe.json", {})
    sel = j(PERF / "2026-12-28-tool-selector-probe.json", {})
    tune = j(PERF / "2026-12-28-tuning-probe.json", {})
    fc = j(REPO / "docs/whitepaper/factcheck.json", {"claims": []})

    load_rows = []
    for r in cmp_.get("load", []):
        e = r.get("e2e") or {}
        s = r.get("sse") or {}
        thr = r.get("throughput_rps") or e.get("runs_per_s") or s.get("post_rps")
        load_rows.append({"impl": r["impl"], "scenario": r["scenario"], "workers": r["workers"], "throughput": thr,
                          "p50_ms": (r.get("latency") or e or {}).get("p50_ms"), "p95_ms": (r.get("latency") or e or {}).get("p95_ms"),
                          "rss_peak_mb": r.get("rss_peak_mb"), "cpu_s": r.get("cpu_s"), "repeats": r.get("repeats")})
    upd = []
    for r in cmp_.get("updater", []):
        upd.append({"impl": r["impl"], "provider": r["provider"], "poll_wall_ms": round(r["poll"]["wall_s"] * 1000),
                    "poll_cpu_s": r["poll"]["cpu_s"], "items": r["poll"]["items_stored"], "dedupe_new": r["poll"]["dedupe_round2_new_items"],
                    "digest_wall_ms": round(r["digest"]["wall_s"] * 1000), "digest_by": r["digest"]["generated_by"],
                    "rss_peak_mb": r["rss_peak_mb"]})
    seq = [{"impl": r["impl"], "provider": r["provider"], "messages": r["messages"], "p50_ms": r["p50_ms"], "p95_ms": r["p95_ms"]}
           for r in cmp_.get("sequential", [])]
    rm = []
    for r in real.get("runs", []):
        e = r.get("e2e", {})
        rg = r.get("ranges", {})
        rm.append({"impl": r["impl"], "count": r.get("count"), "workers": r.get("workers"), "repeats": r.get("repeats"),
                   "completed": e.get("completed"), "errors": e.get("errors"), "calls": e.get("total_model_calls"),
                   "avg_calls_per_run": e.get("avg_calls_per_run"), "wall_median_s": e.get("total_wall_s"), "wall_range_s": rg.get("wall_s"),
                   "runs_per_s": e.get("runs_per_s"), "p50_ms": e.get("p50_ms"), "p50_range": rg.get("p50_ms"), "p95_ms": e.get("p95_ms"),
                   "rss_peak_mb": r.get("rss_peak_mb"), "cpu_s": r.get("cpu_s")})
    return {
        "measured_facts_used_in_whitepaper": facts,
        "mock_harness_medians": load_rows,
        "update_checker": upd,
        "sequential_single_session_mock": seq,
        "resources": cmp_.get("resources", {}),
        "real_model_100_and_1000_concurrent": rm,
        "real_fair_probe_interleaved_per_call": fair.get("summary", {}),
        "equal_request_client_probe": eq.get("summary", {}),
        "prompt_size_probe": {k: v for k, v in (ps.get("sizes") or {}).items()},
        "prompt_size_probe_ttft_ms": {"first_delta": ps.get("ttft_first_delta_ms_median"), "total": ps.get("stream_total_ms_median")},
        "tool_selector_probe": {"mock": sel.get("mock"), "real_sessions": [
            {"selector": r["selector"], "walls_ms": [s["wall_ms"] for s in r["sessions"]], "model_calls": [s["model_calls"] for s in r["sessions"]],
             "calls": [[{"source": c.get("source"), "in": c.get("input_tokens"), "out": c.get("output_tokens")} for c in s["calls"]] for s in r["sessions"]]}
            for r in sel.get("real", [])]},
        "tuning_probe": {k: tune.get(k) for k in ("langchain_create_agent_no_tools", "langchain_create_agent_8_tools", "deepagents_default",
                                                   "deepagents_with_checkpointer", "history_messages_per_turn", "summarization_defaults_mock",
                                                   "summarization_defaults_fireworks", "fireworks_max_input_tokens")},
        "external_factcheck_verdicts": [{"id": c["id"], "claim": c["claim"], "verdict": c["verdict"]} for c in fc.get("claims", [])],
        "code_facts": code_facts(),
    }


# --------------------------------------------------------------------------- page text
def strip_html(fragment: str) -> str:
    s = re.sub(r"<script.*?</script>|<style.*?</style>", " ", fragment, flags=re.S)
    s = re.sub(r"<svg.*?</svg>", " [diagram omitted] ", s, flags=re.S)
    s = re.sub(r"<[^>]+>", " ", s)
    s = html.unescape(s)
    s = re.sub(r"[ \t]+", " ", s)
    s = re.sub(r"\n\s*\n+", "\n", s)
    return s.strip()


def page_sections() -> list[tuple[str, str]]:
    src = PAGE.read_text()
    out: list[tuple[str, str]] = []
    hero = re.search(r'<section class="hero">(.*?)</section>', src, re.S)
    if hero:
        h1 = re.search(r"<h1[^>]*>(.*?)</h1>", hero.group(1), re.S)
        card = re.search(r'<aside class="hero-card".*?</aside>', hero.group(1), re.S)
        out.append(("hero", strip_html((h1.group(0) if h1 else "") + " " + (card.group(0) if card else "")) + " || deck: " + strip_html(hero.group(1))[:900]))
    for m in re.finditer(r'<section class="sec" id="([^"]+)">(.*?)</section>', src, re.S):
        sid, body = m.group(1), m.group(2)
        text = strip_html(body)
        out.append((sid, text))
    return out


SYSTEM = """You are a rigorous fact-checker for a technical white paper. You receive (1) a SECTION of the rendered white paper and (2) an EVIDENCE PACK of measured data, probe results, external fact-check verdicts and code facts.

Your job: find statements in the SECTION that are CONTRADICTED by the evidence, UNSUPPORTED by it, MISLEADING, or INCONSISTENT with other evidence — especially about scope (mock vs real model), which implementation is faster/"better", labels, headlines and caveats.

Rules:
- Numbers must match the evidence after normal rounding (e.g. 3.58× may be shown as 3.6×); do not flag rounding differences.
- Flag "faster/better" claims that overstate: if results are provider-bound, ranges overlap, or differences track request tokens/variance rather than runtime, any claim implying a runtime advantage is misleading.
- Labels/headlines must not misstate scope. If a headline says "mock-model" while real-model results are also headline results, or if a headline omits the real-model outcome, flag it.
- Cross-check internal consistency between tables, callouts and prose in the section.
- Flag unsupported qualitative claims only if the evidence pack contradicts them or plainly lacks support for a strong claim.
- Do NOT flag typos, style, section numbering, or things you cannot check from the evidence. Do not invent evidence.

Reply with STRICT JSON only:
{"section": "<id>", "verdict": "clean|minor|needs_fix", "issues": [{"quote": "short exact quote from the section", "severity": "high|medium|low", "problem": "what is wrong", "evidence": "which evidence shows it", "suggested_fix": "concrete replacement text or change"}]}"""


def check_section(key: str, text: str, evidence_json: str, key_api: str, thinking: str) -> dict:
    prompt = f"SECTION [{key}]:\n{text[:9000]}\n\nEVIDENCE PACK:\n{evidence_json[:30000]}"
    body = {
        "systemInstruction": {"parts": [{"text": SYSTEM}]},
        "contents": [{"parts": [{"text": prompt}]}],
        "generationConfig": {"responseMimeType": "application/json", "thinkingConfig": {"thinkingLevel": thinking}},
    }
    req = urllib.request.Request(API_URL, data=json.dumps(body).encode(),
                                 headers={"x-goog-api-key": key_api, "Content-Type": "application/json"}, method="POST")
    with urllib.request.urlopen(req, timeout=240) as r:
        resp = json.loads(r.read().decode())
    txt = resp["candidates"][0]["content"]["parts"][0]["text"]
    txt = re.sub(r"^```(?:json)?\s*|\s*```$", "", txt.strip())
    out = json.loads(txt)
    out.setdefault("section", key)
    if out.get("verdict") not in ("clean", "minor", "needs_fix"):
        out["verdict"] = "minor" if out.get("issues") else "clean"
    return out


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--only", default="", help="comma-separated section ids (default: all)")
    ap.add_argument("--thinking", default="medium")
    args = ap.parse_args()
    key = api_key()
    only = {s.strip() for s in args.only.split(",") if s.strip()}
    evidence_json = json.dumps(evidence_pack(), separators=(",", ":"))
    sections = page_sections()
    results = []
    credit_error: str | None = None
    for sid, text in sections:
        if only and sid not in only:
            continue
        if credit_error is not None:
            results.append({"section": sid, "verdict": "not_checked", "issues": [], "error": credit_error})
            continue
        try:
            res = check_section(sid, text, evidence_json, key, args.thinking)
        except urllib.error.HTTPError as e:
            body = ""
            try:
                body = e.read().decode("utf-8", errors="replace")[:300]
            except Exception:
                pass
            msg = f"HTTP {e.code}: {body if body else e.reason}"
            if e.code in (402, 429):
                credit_error = msg  # stop calling the API for the rest of the pass
            res = {"section": sid, "verdict": "not_checked", "issues": [], "error": msg}
        except Exception as e:  # noqa: BLE001
            res = {"section": sid, "verdict": "not_checked", "issues": [], "error": f"call failed: {e}"}
        results.append(res)
        hi = [i for i in res.get("issues", []) if i.get("severity") == "high"]
        med = [i for i in res.get("issues", []) if i.get("severity") == "medium"]
        low = [i for i in res.get("issues", []) if i.get("severity") == "low"]
        tail = f" — NOT CHECKED: {res.get('error','')[:80]}" if res["verdict"] == "not_checked" else ""
        print(f"{sid}: {res['verdict']} — {len(hi)} high, {len(med)} medium, {len(low)} low{tail}", flush=True)
        for i in res.get("issues", []):
            if i.get("severity") in ("high", "medium"):
                print(f"   [{i['severity']}] {i.get('quote','')[:120]!r} — {i.get('problem','')[:220]}")
    checked = [r for r in results if r.get("verdict") != "not_checked"]
    summary = {
        "high": sum(1 for r in results for i in r.get("issues", []) if i.get("severity") == "high"),
        "medium": sum(1 for r in results for i in r.get("issues", []) if i.get("severity") == "medium"),
        "low": sum(1 for r in results for i in r.get("issues", []) if i.get("severity") == "low"),
        "sections_checked": len(checked),
        "sections_not_checked": len(results) - len(checked),
    }
    prev = j(OUT, {}) if OUT.exists() else {}
    passes = list(prev.get("passes", []))
    passes.append({
        "pass": len(passes) + 1,
        "checked_at": dt.datetime.now(dt.timezone.utc).isoformat(timespec="seconds"),
        "summary": summary,
        "errors": [{"section": r["section"], "error": r.get("error")} for r in results if r.get("verdict") == "not_checked"][:3],
    })
    out = {
        "model": MODEL,
        "method": "Gemini 4 Neon judging each rendered white-paper section against an evidence pack (facts.json, benchmark/probe JSON, external fact-check verdicts, code facts); JSON response mode",
        "checked_at": dt.datetime.now(dt.timezone.utc).isoformat(timespec="seconds"),
        "thinking": args.thinking,
        "summary": summary,
        "passes": passes,
        "sections": results,
    }
    OUT.write_text(json.dumps(out, indent=2) + "\n")
    print(f"wrote {OUT} — {summary}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
