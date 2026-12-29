#!/usr/bin/env python3
"""How much does prompt size cost, cold vs cached? (real Fireworks model)

Sends the same chat completion with a filler system prompt padded to target input-token
sizes, in two conditions:
  * cold   — a random nonce at the start of the system prompt breaks the provider prefix
             cache, measuring prefill cost of N tokens
  * warm   — a fixed prefix (one warm-up call first), measuring the cached-prefix path
Also measures time-to-first-token (streaming) for the smallest request.

Writes docs/perf/2026-12-28-prompt-size-probe.json.
Usage: bench/deepagents_ref/.venv/bin/python bench/compare/prompt_size_probe.py
"""
from __future__ import annotations

import json
import os
import statistics
import sys
import time
import urllib.request
import uuid
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
OUT = REPO / "docs/perf/2026-12-28-prompt-size-probe.json"
URL = "https://api.fireworks.ai/inference/v1/chat/completions"
MODEL = "accounts/fireworks/models/deepseek-v4p1-flash-1214"
USER = "Reply with exactly: ok 7. Do not call any tools."
FILLER = ("Keeper reference context sentence about agent runtimes, tools, memory and provider latency. " * 600)


def api_key() -> str:
    k = os.environ.get("FIREWORKS_API_KEY", "")
    if k:
        return k
    for line in (REPO / ".env").read_text().splitlines():
        n, _, v = line.strip().partition("=")
        if n == "FIREWORKS_API_KEY" and v:
            return v.strip().strip('"').strip("'")
    raise SystemExit("FIREWORKS_API_KEY not found")


KEY = api_key()


def call(body: dict, stream: bool = False) -> dict:
    req = urllib.request.Request(
        URL, data=json.dumps(body).encode(), method="POST",
        headers={"Authorization": f"Bearer {KEY}", "content-type": "application/json"},
    )
    t0 = time.perf_counter()
    ttft = None
    with urllib.request.urlopen(req, timeout=120) as r:
        if stream:
            tokens = 0
            usage = None
            for raw in r:
                line = raw.decode("utf-8", errors="replace").strip()
                if not line.startswith("data: "):
                    continue
                payload = line[6:]
                if payload == "[DONE]":
                    break
                d = json.loads(payload)
                choices = d.get("choices") or []
                delta = (choices[0].get("delta") or {}) if choices else {}
                if delta.get("content") or delta.get("reasoning_content") or delta.get("reasoning"):
                    if ttft is None:
                        ttft = (time.perf_counter() - t0) * 1000
                if delta.get("content"):
                    tokens += 1
                if d.get("usage"):
                    usage = d["usage"]
            total = (time.perf_counter() - t0) * 1000
            return {"ms": total, "ttft_ms": ttft, "chunks": tokens,
                    "prompt_tokens": (usage or {}).get("prompt_tokens"),
                    "cached_tokens": ((usage or {}).get("prompt_tokens_details") or {}).get("cached_tokens")}
        raw = r.read().decode()
    total = (time.perf_counter() - t0) * 1000
    d = json.loads(raw)
    u = d.get("usage", {})
    return {
        "ms": total,
        "prompt_tokens": u.get("prompt_tokens"),
        "cached_tokens": (u.get("prompt_tokens_details") or {}).get("cached_tokens"),
        "completion_tokens": u.get("completion_tokens"),
    }


def body_for(target_tokens: int, nonce: str | None = None) -> dict:
    # ~4 chars per token; FILLER is ~96 chars per sentence → ~24 tokens per repetition
    reps = max(0, int((target_tokens - 60) / 24))
    sysmsg = (f"[{nonce}] " if nonce else "") + (FILLER[: reps * 96] if reps else "You are helpful.")
    return {
        "model": MODEL,
        "messages": [{"role": "system", "content": sysmsg}, {"role": "user", "content": USER}],
        "stream": False,
    }


def main() -> int:
    sizes = [60, 900, 2900, 8000]
    rounds = 6
    out: dict = {"model": MODEL, "sizes": {}, "rounds": rounds,
                 "note": "cold = unique nonce at the start of the system prompt forces a provider prefix-cache miss; warm = fixed prefix after one warm-up call. Interleaved rounds; medians reported."}

    bodies_warm = {t: body_for(t) for t in sizes}
    for t in sizes:
        call(bodies_warm[t])  # warm the prefix cache for this size

    cold_samples: dict[int, list[float]] = {t: [] for t in sizes}
    warm_samples: dict[int, list[float]] = {t: [] for t in sizes}
    for _ in range(rounds):
        for t in sizes:
            c = call(body_for(t, nonce=uuid.uuid4().hex[:8]))
            cold_samples[t].append(c["ms"])
            w = call(bodies_warm[t])
            warm_samples[t].append(w["ms"])
            if "prompt_tokens" not in out.setdefault("_meta", {}):
                pass
            out.setdefault("_tokens", {})[str(t)] = {"cold_prompt_tokens": c["prompt_tokens"], "warm_cached_tokens": w["cached_tokens"], "warm_prompt_tokens": w["prompt_tokens"]}

    for t in sizes:
        out["sizes"][str(t)] = {
            "cold_prompt_tokens": out["_tokens"][str(t)]["cold_prompt_tokens"],
            "cold_ms_median": round(statistics.median(cold_samples[t]), 1),
            "cold_ms_all": [round(x) for x in cold_samples[t]],
            "warm_prompt_tokens": out["_tokens"][str(t)]["warm_prompt_tokens"],
            "warm_cached_tokens": out["_tokens"][str(t)]["warm_cached_tokens"],
            "warm_ms_median": round(statistics.median(warm_samples[t]), 1),
            "warm_ms_all": [round(x) for x in warm_samples[t]],
        }
        print(t, out["sizes"][str(t)]["cold_ms_median"], out["sizes"][str(t)]["warm_ms_median"], flush=True)
    out.pop("_meta", None)
    out.pop("_tokens", None)

    # time-to-first-delta and first content for the smallest streaming request
    stream_body = {**body_for(60), "stream": True, "stream_options": {"include_usage": True}}
    call(stream_body, stream=True)  # warm connection
    streams = [call(stream_body, stream=True) for _ in range(4)]
    out["ttft_first_delta_ms_median"] = round(statistics.median([x["ttft_ms"] for x in streams if x["ttft_ms"]]), 1)
    out["stream_total_ms_median"] = round(statistics.median([x["ms"] for x in streams]), 1)
    out["stream_samples"] = streams

    OUT.write_text(json.dumps(out, indent=2) + "\n")
    print(json.dumps({k: v for k, v in out.items() if k not in ("sizes", "stream_samples")}, indent=1))
    print("wrote", OUT)
    return 0


if __name__ == "__main__":
    sys.exit(main())
