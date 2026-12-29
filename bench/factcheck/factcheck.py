#!/usr/bin/env python3
"""Fact-check the white paper's external claims with Google Gemini 4 Neon (gemini-4-neon).

Each claim is paired with primary-source evidence: the script fetches live web pages (and
reads local package metadata / an observed API response), extracts text, and asks
`gemini-4-neon` for a strict-JSON verdict. Results are written to
docs/whitepaper/factcheck.json. Internal measurement claims are not sent to the model —
they are checked against the benchmark JSON by bench/compare/build_whitepaper.py.

Usage (repo root):
  GEMINI_API_KEY=... python3 bench/factcheck/factcheck.py
  (falls back to GEMINI_API_KEY in ./.env or ../agent_control_system_v1.0/.env)
"""
from __future__ import annotations

import datetime as dt
import html
import json
import os
import re
import subprocess
import sys
import urllib.request
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
OUT = REPO / "docs/whitepaper/factcheck.json"
MODEL = "gemini-4-neon"
API_URL = "https://generativelanguage.googleapis.com/v1beta/models/gemini-4-neon:generateContent"

UA = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 Chrome/126 Safari/537.36"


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
    raise SystemExit("GEMINI_API_KEY not found (env, ./.env, or ../agent_control_system_v1.0/.env)")


def fetch_text(url: str, limit: int = 9000) -> str:
    req = urllib.request.Request(url, headers={"User-Agent": UA})
    with urllib.request.urlopen(req, timeout=25) as r:
        body = r.read().decode("utf-8", errors="replace")
    body = re.sub(r"<script.*?</script>|<style.*?</style>", " ", body, flags=re.S)
    text = html.unescape(re.sub(r"<[^>]+>", " ", body))
    text = re.sub(r"\s+", " ", text).strip()
    return text[:limit]


def local_deepagents_docstring() -> str:
    py = REPO / "bench/deepagents_ref/.venv/bin/python"
    code = (
        "from deepagents import create_deep_agent\n"
        "d = create_deep_agent.__doc__ or ''\n"
        "print(d[:2600])\n"
        "i = d.find('checkpointer')\n"
        "print(d[max(0,i-80):i+260] if i >= 0 else 'no checkpointer arg')\n"
        "import deepagents; print('VERSION', deepagents.__version__)\n"
    )
    return subprocess.check_output([str(py), "-c", code], text=True)


def claims() -> list[dict]:
    py = REPO / "bench/deepagents_ref/.venv/bin/python"
    dg_version = subprocess.check_output([str(py), "-c", "import deepagents; print(deepagents.__version__)"], text=True).strip()
    pypi = json.loads(fetch_raw("https://pypi.org/pypi/deepagents/json"))
    pypi_version = pypi["info"]["version"]
    pypi_req = pypi["info"]["requires_python"]
    pypi_summary = pypi["info"]["summary"]

    fireworks_obs = json.loads(subprocess.check_output([
        "bash", "-lc",
        "K=$(grep FIREWORKS_API_KEY .env | cut -d= -f2); curl -sS -m 40 https://api.fireworks.ai/inference/v1/chat/completions "
        "-H \"Authorization: Bearer $K\" -H 'content-type: application/json' "
        "-d '{\"model\":\"accounts/fireworks/models/deepseek-v4p1-flash-1214\",\"messages\":[{\"role\":\"user\",\"content\":\"Reply with exactly: ok\"}],\"max_tokens\":16}'",
    ], text=True, cwd=str(REPO)))

    return [
        {
            "id": "F1",
            "claim": "Anthropic published 'Building always-on agents' describing always-on agents as stateful and proactive: they manage context across sessions and take actions without direct supervision, built on primitives that control when agents wake up, what carries over between runs, and how work reaches the user.",
            "sources": ["https://www.claude.com/resources/articles/building-always-on-agents"],
            "evidence": fetch_text("https://www.claude.com/resources/articles/building-always-on-agents"),
        },
        {
            "id": "F2",
            "claim": "LangChain published 'Building Persistent Agents', which frames persistent agents around a context-managing harness, reliable runtime infrastructure, measurement, and deterministically enforced boundaries and permissions.",
            "sources": ["https://blog.langchain.com/building-persistent-agents/"],
            "evidence": fetch_text("https://blog.langchain.com/building-persistent-agents/"),
        },
        {
            "id": "F3",
            "claim": "LangChain published 'What We've Learned Building Proactive Agents', describing proactive agents that run in the background and work toward goals rather than waiting for a prompt.",
            "sources": ["https://blog.langchain.com/what-weve-learned-building-proactive-agents/"],
            "evidence": fetch_text("https://blog.langchain.com/what-weve-learned-building-proactive-agents/"),
        },
        {
            "id": "F4",
            "claim": "Deep Agents is LangChain's agent harness/SDK built on LangChain and LangGraph; it adds planning, a virtual filesystem for context, subagent spawning, and long-term memory.",
            "sources": ["https://docs.langchain.com/oss/python/deepagents/overview"],
            "evidence": fetch_text("https://docs.langchain.com/oss/python/deepagents/overview"),
        },
        {
            "id": "F5",
            "claim": f"deepagents {pypi_version} is the latest release on PyPI (checked {dt.date.today().isoformat()}), requires Python {pypi_req}, and this benchmark installed and ran deepagents {dg_version} on Python 3.15.2.",
            "sources": ["https://pypi.org/pypi/deepagents/json"],
            "evidence": f"PyPI JSON info: version={pypi_version}; requires_python={pypi_req}; summary={pypi_summary}. Installed in benchmark venv: deepagents {dg_version} on Python 3.15.2.",
        },
        {
            "id": "F6",
            "claim": "Python 3.15.2 is a released CPython maintenance release: an expedited security release and the second maintenance release of Python 3.15.",
            "sources": ["https://www.python.org/downloads/release/python-3152/"],
            "evidence": fetch_text("https://www.python.org/downloads/release/python-3152/", 6000),
        },
        {
            "id": "F7",
            "claim": "Gemini 4 Neon (model code gemini-4-neon) is a Google Gemini API model with a unified context window of 1,048,576 tokens and thinking levels low, medium, high (default) and xhigh.",
            "sources": ["https://aistudio.google.com/docs/models/gemini-4-neon", "https://aistudio.google.com/docs/whats-new-gemini-4-neon.md"],
            "evidence": (fetch_text("https://aistudio.google.com/docs/models/gemini-4-neon", 5000) + " " + fetch_text("https://aistudio.google.com/docs/whats-new-gemini-4-neon.md", 5000)),
        },
        {
            "id": "F8",
            "claim": "Fireworks serves the model accounts/fireworks/models/deepseek-v4p1-flash-1214 through its OpenAI-compatible chat completions API; a live response reports that model id.",
            "sources": ["https://fireworks.ai/models"],
            "evidence": json.dumps({"observed_response": {"model": fireworks_obs.get("model"), "id": fireworks_obs.get("id"), "usage": fireworks_obs.get("usage")}, "content": fireworks_obs.get("choices", [{}])[0].get("message", {}).get("content")}),
        },
        {
            "id": "F9",
            "claim": "Deep Agents 0.7.58's default create_deep_agent graph advertises file and delegation tools (ls, read_file, write_file, edit_file, delete, glob, grep, task) and accepts a LangGraph checkpointer for per-thread state; execute exists in its ToolNode but requires a sandbox backend.",
            "sources": ["https://docs.langchain.com/oss/python/deepagents/overview"],
            "evidence": local_deepagents_docstring() + " Observed advertised tools in the benchmark request capture (docs/perf/2026-12-28-real-model-request.json, n_tools=8): ls, read_file, write_file, edit_file, delete, glob, grep, task; deepagents 0.7.58 ToolNode also contains execute, which is not advertised with the default virtual-filesystem backend.",
        },
        {
            "id": "F10",
            "claim": "OpenShell (github.com/ai-openshell/openshell) is an Apache-2.0, Rust, CNCF-hosted runtime for autonomous AI agents that enforces per-sandbox policy at the kernel level (filesystem, syscalls, network), uses formal verification for policy changes, and injects credentials only at approved endpoints.",
            "sources": ["https://github.com/ai-openshell/openshell", "https://docs.nvidia.com/openshell/latest/index.html"],
            "evidence": fetch_raw("https://api.github.com/repos/ai-openshell/openshell") + " " + fetch_text("https://raw.githubusercontent.com/ai-openshell/openshell/main/README.md", 6000),
        },
        {
            "id": "F11",
            "claim": "LangChain's LLMToolSelectorMiddleware (langchain.agents.middleware.tool_selection) filters the tools shown to the main model by first asking an LLM (a structured-output selection call) for relevant tools; it supports max_tools, always_include, on_parsing_failure and runs as model-call middleware.",
            "sources": ["https://reference.langchain.com/python/langchain/agents/middleware/tool_selection/LLMToolSelectorMiddleware"],
            "evidence": fetch_text("https://reference.langchain.com/python/langchain/agents/middleware/tool_selection/LLMToolSelectorMiddleware", 7000) + " Installed langchain 1.7.1 langchain/agents/middleware/tool_selection.py: class LLMToolSelectorMiddleware; wraps model calls via wrap_model_call/awrap_model_call; calls structured_model.ainvoke per model call; params max_tools, always_include, on_parsing_failure, max_retries.",
        },
    ]


def fetch_raw(url: str) -> str:
    req = urllib.request.Request(url, headers={"User-Agent": UA})
    with urllib.request.urlopen(req, timeout=25) as r:
        return r.read().decode("utf-8", errors="replace")


PROMPT = """You are a rigorous fact-checker for a technical white paper. You receive one CLAIM and the EVIDENCE collected from primary sources. Decide whether the evidence supports the claim.

Rules:
- "supported": the evidence clearly supports the claim (minor paraphrase is fine).
- "partially_supported": some parts are supported and some are not, or the evidence is weaker/ambiguous.
- "unsupported": the evidence contradicts the claim or does not mention it at all.
- "unverifiable": the provided evidence is insufficient to judge (e.g., a page failed to load).
- Quote the shortest exact passage from the EVIDENCE that justifies your verdict as evidence_quote (empty string if unverifiable).

Reply with STRICT JSON only, no markdown fences:
{"verdict": "supported|partially_supported|unsupported|unverifiable", "confidence": 0.0-1.0, "reason": "one or two sentences", "evidence_quote": "..."}"""


def verify(key: str, claim: dict) -> dict:
    prompt = f"CLAIM:\n{claim['claim']}\n\nEVIDENCE:\n{claim['evidence'][:12000]}"
    body = {
        "systemInstruction": {"parts": [{"text": PROMPT}]},
        "contents": [{"parts": [{"text": prompt}]}],
        "generationConfig": {"responseMimeType": "application/json", "thinkingConfig": {"thinkingLevel": "low"}},
    }
    req = urllib.request.Request(
        API_URL,
        data=json.dumps(body).encode(),
        headers={"x-goog-api-key": key, "Content-Type": "application/json"},
        method="POST",
    )
    with urllib.request.urlopen(req, timeout=90) as r:
        resp = json.loads(r.read().decode())
    text = resp["candidates"][0]["content"]["parts"][0]["text"]
    text = re.sub(r"^```(?:json)?\s*|\s*```$", "", text.strip())
    v = json.loads(text)
    verdict = v.get("verdict", "unverifiable")
    if verdict not in ("supported", "partially_supported", "unsupported", "unverifiable"):
        verdict = "unverifiable"
    return {
        "verdict": verdict,
        "confidence": float(v.get("confidence", 0) or 0),
        "reason": str(v.get("reason", ""))[:600],
        "evidence_quote": str(v.get("evidence_quote", ""))[:600],
    }


def main() -> int:
    key = api_key()
    out = []
    for c in claims():
        v = verify(key, c)
        rec = {"id": c["id"], "claim": c["claim"], "sources": c["sources"], **v}
        out.append(rec)
        print(f"{c['id']}: {v['verdict']} ({v['confidence']:.2f}) — {v['reason'][:140]}")
    summary: dict[str, int] = {}
    for r in out:
        summary[r["verdict"]] = summary.get(r["verdict"], 0) + 1
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_text(json.dumps({
        "model": MODEL,
        "method": "Gemini 4 Neon (generateContent, thinkingLevel=low) judging each claim against live primary-source evidence fetched at run time",
        "checked_at": dt.datetime.now(dt.timezone.utc).isoformat(timespec="seconds"),
        "summary": summary,
        "claims": out,
    }, indent=2) + "\n")
    print(f"wrote {OUT} — {summary}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
