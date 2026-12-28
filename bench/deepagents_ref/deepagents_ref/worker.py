"""Runtime: durable inbox workers, outbox dispatcher, job loop (same semantics as Keeper)."""
from __future__ import annotations

import asyncio
import json
import threading
import time
from typing import Any, Optional

from .agent import DeepAgentHarness
from .db import TERMINAL, Store, now_ms


def _offer(q: asyncio.Queue[str], frame: str) -> None:
    try:
        q.put_nowait(frame)
    except asyncio.QueueFull:
        pass


def _offer_many(qs: list[asyncio.Queue[str]], frame: str) -> None:
    for q in qs:
        _offer(q, frame)


class Hub:
    """In-process SSE broadcast (bounded per-subscriber queues), same idea as Keeper's bus.

    Safe to publish from OS worker threads: each subscriber's queue is fed on its own
    event loop via `call_soon_threadsafe`.
    """

    def __init__(self) -> None:
        self.seq = 0
        self.subs: dict[int, tuple[asyncio.AbstractEventLoop, asyncio.Queue[str]]] = {}
        self._lock = threading.Lock()

    def subscribe(self) -> asyncio.Queue[str]:
        q: asyncio.Queue[str] = asyncio.Queue(maxsize=1024)
        loop = asyncio.get_running_loop()
        with self._lock:
            self.subs[id(q)] = (loop, q)
        return q

    def unsubscribe(self, q: asyncio.Queue[str]) -> None:
        with self._lock:
            self.subs.pop(id(q), None)

    def publish(self, kind: str, payload: dict[str, Any]) -> None:
        with self._lock:
            self.seq += 1
            seq = self.seq
            subs = list(self.subs.values())
        if not subs:
            return
        frame = f"event: {kind}\nid: {seq}\ndata: {json.dumps(payload, separators=(',', ':'))}\n\n"
        # group subscribers by event loop: one cross-thread wake-up per loop per event
        by_loop: dict[asyncio.AbstractEventLoop, list[asyncio.Queue[str]]] = {}
        for loop, q in subs:
            by_loop.setdefault(loop, []).append(q)
        try:
            current = asyncio.get_running_loop()
        except RuntimeError:
            current = None
        for loop, qs in by_loop.items():
            if loop is current:
                _offer_many(qs, frame)
                continue
            try:
                loop.call_soon_threadsafe(_offer_many, qs, frame)
            except RuntimeError:
                pass


class Runtime:
    def __init__(self, store: Store, harness: DeepAgentHarness, workers: int = 4, tick_ms: int = 100):
        self.store = store
        self.harness = harness
        self.hub = Hub()
        self.workers = max(1, workers)
        self.tick_ms = tick_ms
        self._wake = asyncio.Event()
        self._tasks: list[asyncio.Task[Any]] = []
        self._stopping = False
        self.stats = {"runs_started": 0, "runs_finished": 0, "events_published": 0}

    def notify(self) -> None:
        self._wake.set()

    def start(self) -> None:
        self._tasks = [asyncio.create_task(self._worker(i), name=f"worker-{i}") for i in range(self.workers)]
        self._tasks.append(asyncio.create_task(self._dispatcher(), name="dispatcher"))
        self._tasks.append(asyncio.create_task(self._jobs(), name="jobs"))

    async def stop(self) -> None:
        self._stopping = True
        self._wake.set()
        for t in self._tasks:
            t.cancel()
        await asyncio.gather(*self._tasks, return_exceptions=True)

    async def _worker(self, n: int) -> None:
        while not self._stopping:
            batch = self.store.claim_batch(now_ms())
            if batch is None:
                self._wake.clear()
                batch = self.store.claim_batch(now_ms())
                if batch is None:
                    try:
                        await asyncio.wait_for(self._wake.wait(), timeout=0.1)
                    except (TimeoutError, asyncio.TimeoutError):
                        pass
                    continue
            await self._handle(batch)

    async def _handle(self, batch: Any) -> None:
        store = self.store
        sid = batch.session_id
        run_id = batch.run_id
        self.stats["runs_started"] += 1
        texts = []
        for ev in batch.events:
            if ev["kind"] == "message":
                try:
                    payload = json.loads(ev["payload"])
                    if payload.get("text"):
                        texts.append(payload["text"])
                except Exception:
                    pass
        text = "\n\n".join(texts) if texts else "(empty event)"
        started = now_ms()
        store.add_message(sid, run_id, "user", text, started)
        self.hub.publish("run_started", {"run_id": run_id, "session_id": sid, "status": "running"})
        result = await self.harness.run(sid, text)
        ended = now_ms()
        u = result.usage
        # persist the model step the way Keeper records one step per model call
        store.append_step(
            run_id,
            "model",
            self.harness.model.__class__.__name__,
            json.dumps({"text": text[:200]}),
            json.dumps({"content": result.text[:2000], "error": result.error}),
            "ok" if result.status == "done" else "error",
            u.llm_ms,
            ended,
        )
        ids = [e["id"] for e in batch.events]
        if result.status == "done":
            store.add_message(sid, run_id, "assistant", result.text, ended)
            outcome = "messaged" if result.text.strip() else "quiet"
            if result.text.strip():
                store.outbox_add(run_id, sid, result.text, ended)
            store.finish_run(
                run_id, "done", outcome, None,
                u.model_calls, 1, u.input_tokens, u.output_tokens, ended, ids,
            )
        else:
            store.finish_run(
                run_id, "failed", "failed", (result.error or "error")[:500],
                u.model_calls, 1, u.input_tokens, u.output_tokens, ended, ids,
            )
            store.outbox_add(run_id, sid, f"[run failed] {result.error}", ended)
        self.stats["runs_finished"] += 1
        self.hub.publish(
            "run_finished",
            {"run_id": run_id, "session_id": sid, "status": "done" if result.status == "done" else "failed",
             "outcome": outcome if result.status == "done" else "failed"},
        )

    async def _dispatcher(self) -> None:
        while not self._stopping:
            rows = self.store.outbox_pending(200)
            if rows:
                ids = [r["id"] for r in rows]
                self.store.outbox_mark_delivered(ids, now_ms())
                for r in rows[:1]:
                    self.hub.publish("outbox_delivered", {"id": r["id"], "session_id": r["session_id"]})
                self.hub.publish("outbox_batch", {"count": len(ids)})
                continue
            await asyncio.sleep(0.05)

    async def _jobs(self) -> None:
        """Background job loop (update checker polling) — mirrors Keeper's NewsJob tick."""
        from . import updater

        while not self._stopping:
            try:
                await updater.poll_due(self.store, now_ms(), limit=20)
            except Exception:
                pass
            await asyncio.sleep(1.0)
