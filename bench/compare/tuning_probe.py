#!/usr/bin/env python3
"""Tuning deep-dive micro measurements (in-process, mock model, no network).

Measures the layers of the Python reference agent loop so the tuning report can attribute
cost precisely:
  * Deep Agents default graph invoke p50 (mock)
  * plain LangChain create_agent invoke p50 with 0 and with 8 tools (same mock model)
  * how many messages reach the model per turn on one session (history growth)
  * Deep Agents' summarization thresholds for the mock model and for ChatFireworks

Writes docs/perf/2026-12-28-tuning-probe.json.
Usage: bench/deepagents_ref/.venv/bin/python bench/compare/tuning_probe.py
"""
from __future__ import annotations

import asyncio
import json
import os
import statistics
import sys
import time
from pathlib import Path
from typing import ClassVar

REPO = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO / "bench/deepagents_ref"))
OUT = REPO / "docs/perf/2026-12-28-tuning-probe.json"


def pct(xs: list[float], q: float) -> float:
    xs = sorted(xs)
    return xs[min(len(xs) - 1, int(round((len(xs) - 1) * q)))]


async def main() -> int:
    from deepagents import create_deep_agent
    from deepagents.middleware.summarization import compute_summarization_defaults
    from langchain.agents import create_agent
    from langchain_core.tools import tool
    from langgraph.checkpoint.memory import InMemorySaver

    from deepagents_ref.models import MockChatModel

    out: dict = {"model": "mock (in-process, zero network)"}

    class Spy(MockChatModel):
        last_count: ClassVar[int | None] = None

        def _generate(self, messages, stop=None, run_manager=None, **kwargs):
            Spy.last_count = len(messages)
            return super()._generate(messages, stop, run_manager, **kwargs)

    def dummy_tools(n: int):
        tools = []
        for i in range(n):
            @tool(f"tool_{i}")
            def _t(query: str = "") -> str:
                """Search the internal knowledge index for a record. Use when the user asks about stored records."""
                return f"result {i}"
            tools.append(_t)
        return tools

    async def bench(agent, n: int = 40, thread: bool = False) -> dict:
        lat = []
        for i in range(n):
            cfg = {"configurable": {"thread_id": f"b-{i}"}} if thread else {}
            t0 = time.perf_counter()
            await agent.ainvoke({"messages": [{"role": "user", "content": f"hello {i}"}]}, config=cfg)
            lat.append((time.perf_counter() - t0) * 1000)
        return {"n": n, "p50_ms": round(statistics.median(lat), 2), "p95_ms": round(pct(lat, 0.95), 2)}

    out["langchain_create_agent_no_tools"] = await bench(create_agent(model=MockChatModel(), tools=[]))
    out["langchain_create_agent_8_tools"] = await bench(create_agent(model=MockChatModel(), tools=dummy_tools(8)))
    out["deepagents_default"] = await bench(create_deep_agent(model=MockChatModel(), tools=[], system_prompt="You are Keeper."))
    out["deepagents_with_checkpointer"] = await bench(
        create_deep_agent(model=MockChatModel(), tools=[], system_prompt="You are Keeper.", checkpointer=InMemorySaver()),
        thread=True,
    )

    # history growth: number of messages sent to the model each turn on a single session
    da = create_deep_agent(model=Spy(), tools=[], system_prompt="You are Keeper.", checkpointer=InMemorySaver())
    counts = []
    for i in range(12):
        await da.ainvoke({"messages": [{"role": "user", "content": f"turn {i}"}]}, config={"configurable": {"thread_id": "grow"}})
        counts.append(Spy.last_count)
    out["history_messages_per_turn"] = counts

    # summarization defaults (Deep Agents creates this middleware by default)
    out["summarization_defaults_mock"] = compute_summarization_defaults(MockChatModel())
    try:
        key = os.environ.get("FIREWORKS_API_KEY", "")
        if not key:
            for line in (REPO / ".env").read_text().splitlines():
                k, _, v = line.strip().partition("=")
                if k == "FIREWORKS_API_KEY" and v:
                    key = v.strip().strip('"').strip("'")
        from langchain_fireworks import ChatFireworks

        fw = ChatFireworks(model="accounts/fireworks/models/deepseek-v4p1-flash-1214", fireworks_api_key=key, streaming=True)
        d = compute_summarization_defaults(fw)
        out["summarization_defaults_fireworks"] = {k: (list(v) if isinstance(v, tuple) else v) for k, v in d.items()}
        prof = getattr(fw, "profile", None) or {}
        out["fireworks_max_input_tokens"] = prof.get("max_input_tokens") if isinstance(prof, dict) else None
    except Exception as e:  # noqa: BLE001
        out["summarization_defaults_fireworks"] = {"error": str(e)}

    OUT.write_text(json.dumps(out, indent=2) + "\n")
    print(json.dumps(out, indent=1))
    print("wrote", OUT)
    return 0


if __name__ == "__main__":
    raise SystemExit(asyncio.run(main()))
