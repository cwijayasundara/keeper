"""Multithreaded runtime for the Python reference (Python 3.15 threads, free-threaded aware).

Same durable pipeline and persistence semantics as `worker.Runtime`, but the worker pool is
N OS threads instead of N asyncio tasks:

  * each worker thread owns an event loop and its own compiled Deep Agents graph + model
    client (LangChain/Deep Agents clients are not shared across loops),
  * the store uses per-thread SQLite connections (WAL readers in parallel, one serialized
    writer), and
  * the HTTP API keeps running on uvicorn's event loop while runs execute concurrently in
    the worker threads — on the free-threaded CPython 3.15 build (`python3.15t`, GIL off)
    the Python parts of the Deep Agents graph also execute in parallel.

Enable with `serve --executor threads` (default); `--executor asyncio` keeps the single
event-loop worker model for comparison.
"""
from __future__ import annotations

import asyncio
import json
import threading
from typing import Any, Callable

from .agent import DeepAgentHarness
from .db import Store, now_ms
from .worker import Hub


class ThreadedRuntime:
    def __init__(
        self,
        store: Store,
        model_factory: Callable[[], Any],
        model_name: str,
        workers: int = 4,
        tick_ms: int = 100,
        data_dir: str | None = None,
    ):
        self.store = store
        self.model_factory = model_factory
        self.model_name = model_name
        self.hub = Hub()
        self.workers = max(1, workers)
        self.tick_ms = tick_ms
        self.data_dir = data_dir
        self._wake = threading.Event()
        self._stop = threading.Event()
        self._threads: list[threading.Thread] = []
        self._stats_lock = threading.Lock()
        self.stats = {"runs_started": 0, "runs_finished": 0, "events_published": 0}

    # -- lifecycle -------------------------------------------------------
    def notify(self) -> None:
        self._wake.set()

    def start(self) -> None:
        ready = [threading.Event() for _ in range(self.workers)]
        for i in range(self.workers):
            t = threading.Thread(target=self._worker, args=(i, ready[i]), name=f"worker-{i}", daemon=True)
            t.start()
            self._threads.append(t)
        # Keeper builds its runner before it starts serving; wait for every worker to have
        # compiled its Deep Agents graph + model so readiness means "ready to run a batch".
        for ev in ready:
            ev.wait(timeout=60.0)
        for target, name in ((self._dispatcher, "dispatcher"), (self._jobs, "jobs")):
            t = threading.Thread(target=target, name=name, daemon=True)
            t.start()
            self._threads.append(t)

    async def stop(self) -> None:
        self._stop.set()
        self._wake.set()
        await asyncio.to_thread(self._join_threads)

    def _join_threads(self) -> None:
        for t in self._threads:
            t.join(timeout=3.0)

    # -- workers ---------------------------------------------------------
    def _worker(self, idx: int, ready: threading.Event | None = None) -> None:
        loop = asyncio.new_event_loop()
        asyncio.set_event_loop(loop)
        try:
            model = self.model_factory()
            harness = DeepAgentHarness(model)
            if ready is not None:
                ready.set()
            while not self._stop.is_set():
                batch = self.store.claim_batch(now_ms())
                if batch is None:
                    self._wake.clear()
                    batch = self.store.claim_batch(now_ms())
                    if batch is None:
                        self._wake.wait(self.tick_ms / 1000.0)
                        continue
                self._handle(loop, harness, batch)
        finally:
            loop.close()

    def _handle(self, loop: asyncio.AbstractEventLoop, harness: DeepAgentHarness, batch: Any) -> None:
        store = self.store
        sid = batch.session_id
        run_id = batch.run_id
        with self._stats_lock:
            self.stats["runs_started"] += 1
        texts: list[str] = []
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
        result = loop.run_until_complete(harness.run(sid, text))
        ended = now_ms()
        u = result.usage
        store.append_step(
            run_id, "model", harness.model.__class__.__name__,
            json.dumps({"text": text[:200]}),
            json.dumps({"content": result.text[:2000], "error": result.error}),
            "ok" if result.status == "done" else "error", u.llm_ms, ended,
        )
        ids = [e["id"] for e in batch.events]
        if result.status == "done":
            store.add_message(sid, run_id, "assistant", result.text, ended)
            outcome = "messaged" if result.text.strip() else "quiet"
            if result.text.strip():
                store.outbox_add(run_id, sid, result.text, ended)
            store.finish_run(run_id, "done", outcome, None, u.model_calls, 1,
                             u.input_tokens, u.output_tokens, ended, ids)
        else:
            store.finish_run(run_id, "failed", "failed", (result.error or "error")[:500],
                             u.model_calls, 1, u.input_tokens, u.output_tokens, ended, ids)
            store.outbox_add(run_id, sid, f"[run failed] {result.error}", ended)
        with self._stats_lock:
            self.stats["runs_finished"] += 1
        self.hub.publish(
            "run_finished",
            {"run_id": run_id, "session_id": sid, "status": "done" if result.status == "done" else "failed",
             "outcome": outcome if result.status == "done" else "failed"},
        )

    # -- background loops ------------------------------------------------
    def _dispatcher(self) -> None:
        while not self._stop.is_set():
            rows = self.store.outbox_pending(200)
            if rows:
                ids = [r["id"] for r in rows]
                self.store.outbox_mark_delivered(ids, now_ms())
                for r in rows[:1]:
                    self.hub.publish("outbox_delivered", {"id": r["id"], "session_id": r["session_id"]})
                self.hub.publish("outbox_batch", {"count": len(ids)})
                continue
            self._stop.wait(0.05)

    def _jobs(self) -> None:
        from . import updater

        loop = asyncio.new_event_loop()
        asyncio.set_event_loop(loop)
        try:
            while not self._stop.is_set():
                try:
                    loop.run_until_complete(updater.poll_due(self.store, now_ms(), limit=20))
                except Exception:
                    pass
                self._stop.wait(1.0)
        finally:
            loop.close()
