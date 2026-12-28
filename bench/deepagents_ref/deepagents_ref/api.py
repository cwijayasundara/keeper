"""HTTP API: mirrors the Keeper contract used by the load-test harness + update checker."""
from __future__ import annotations

import asyncio
import json
import time
from contextlib import asynccontextmanager
from typing import Any, Optional

from fastapi import FastAPI, HTTPException, Query, Request
from fastapi.responses import HTMLResponse, JSONResponse, StreamingResponse

from . import updater
from .db import Store, now_ms
from .worker import Runtime

RUNTIME: Runtime
STORE: Store
MODEL: Any
MODEL_NAME: str
DATA_DIR: Optional[str] = None


def app_factory(store: Store, runtime: Runtime, model: Any, model_name: str, data_dir: Optional[str] = None) -> FastAPI:
    global RUNTIME, STORE, MODEL, MODEL_NAME, DATA_DIR
    RUNTIME, STORE, MODEL, MODEL_NAME, DATA_DIR = runtime, store, model, model_name, data_dir
    started_at = time.time()

    @asynccontextmanager
    async def lifespan(app: FastAPI):
        # bind the per-loop httpx client at startup (same warm cost as module import in
        # single-loop mode; keeps the first poll request off the client-construction path)
        updater._client()
        runtime.start()
        try:
            yield
        finally:
            await runtime.stop()

    app = FastAPI(lifespan=lifespan, docs_url=None, redoc_url=None, openapi_url=None)

    # ---- core platform -------------------------------------------------
    @app.get("/healthz")
    async def healthz() -> dict[str, Any]:
        return {"ok": True, "profile": "deepagents-ref", "uptime_s": round(time.time() - started_at, 1)}

    @app.post("/api/sessions")
    async def sessions_create(request: Request) -> dict[str, Any]:
        try:
            body = await request.json()
        except Exception:
            body = {}
        title = body.get("title") or "New thread"
        s = store.create_session(title, now_ms())
        runtime.hub.publish("session_created", {"session_id": s["id"]})
        return s

    @app.get("/api/sessions")
    async def sessions_list() -> list[dict[str, Any]]:
        return store.sessions_list()

    @app.get("/api/sessions/{sid}")
    async def session_get(sid: str) -> dict[str, Any]:
        s = store.get_session(sid)
        if not s:
            raise HTTPException(404, f"session not found: {sid}")
        return {
            "session": s,
            "messages": store.all_messages(sid),
            "pending_approval": None,
            "active_run": store.running_for_session(sid),
        }

    @app.post("/api/sessions/{sid}/messages")
    async def post_message(sid: str, request: Request) -> dict[str, Any]:
        try:
            body = await request.json()
        except Exception:
            raise HTTPException(400, "invalid JSON")
        text = body.get("text") or ""
        if not text.strip():
            raise HTTPException(400, "text must not be empty")
        if not store.get_session(sid):
            raise HTTPException(404, f"session not found: {sid}")
        ev = store.enqueue_event("human", "message", sid, 10, {"text": text}, None, now_ms())
        if ev is not None:
            runtime.hub.publish("event_enqueued", {"event_id": ev, "kind": "message", "session_id": sid})
        runtime.notify()
        return {"event_id": ev}

    @app.get("/api/runs")
    async def runs_list(limit: int = Query(50)) -> list[dict[str, Any]]:
        return store.runs_list(limit)

    @app.get("/api/runs/{rid}")
    async def run_get(rid: str) -> dict[str, Any]:
        r = store.run_get(rid)
        if not r:
            raise HTTPException(404, f"run not found: {rid}")
        return {"run": r, "steps": store.steps(rid)}

    @app.get("/api/outbox")
    async def outbox_list(limit: int = Query(50)) -> list[dict[str, Any]]:
        rows = store._q("SELECT * FROM outbox ORDER BY id DESC LIMIT ?", (limit,))
        return [dict(r) for r in rows]

    @app.get("/api/stream")
    async def stream() -> StreamingResponse:
        q = runtime.hub.subscribe()

        async def gen():
            try:
                yield "event: resync\nid: 0\ndata: null\n\n"
                while True:
                    try:
                        frame = await asyncio.wait_for(q.get(), timeout=15)
                        yield frame
                    except asyncio.TimeoutError:
                        yield ": keep-alive\n\n"
            except asyncio.CancelledError:
                raise
            finally:
                runtime.hub.unsubscribe(q)

        return StreamingResponse(
            gen(),
            media_type="text/event-stream",
            headers={"cache-control": "no-cache", "x-accel-buffering": "no"},
        )

    # ---- update checker app --------------------------------------------
    @app.get("/api/sources")
    async def sources_list() -> list[dict[str, Any]]:
        return store.sources_list()

    @app.post("/api/sources")
    async def source_create(request: Request) -> dict[str, Any]:
        try:
            body = await request.json()
        except Exception:
            raise HTTPException(400, "invalid JSON")
        if not body.get("url"):
            raise HTTPException(400, "url is required")
        src = store.source_create(
            body.get("name") or body["url"],
            body["url"],
            now_ms(),
            feed_url=body.get("feed_url"),
            kind=body.get("kind"),
            category=body.get("category"),
            fetch_interval_minutes=body.get("fetch_interval_minutes"),
            max_items=body.get("max_items"),
        )
        runtime.hub.publish("source.created", {"id": src["id"]})
        return src

    @app.get("/api/sources/{sid}")
    async def source_get(sid: str) -> dict[str, Any]:
        s = store.source_get(sid)
        if not s:
            raise HTTPException(404, f"source not found: {sid}")
        return s

    @app.post("/api/sources/{sid}/poll")
    async def source_poll(sid: str) -> dict[str, Any]:
        s = store.source_get(sid)
        if not s:
            raise HTTPException(404, f"source not found: {sid}")
        return await updater.poll_source(store, s, now_ms())

    @app.get("/api/news/items")
    async def news_items(limit: int = Query(100)) -> dict[str, Any]:
        rows = store.items_list(limit)
        return {"items": rows, "unread_total": len([r for r in rows if not r.get("read")])}

    @app.post("/api/news/digest/run")
    async def digest_run() -> dict[str, Any]:
        d = await updater.generate_digest(store, model, model_name, None, data_dir)
        return {k: d[k] for k in ("digest_date", "headline", "generated_by", "fallback_reason", "item_count")} | {
            "html_bytes": len(d["html"])
        }

    @app.get("/api/digests/latest")
    async def digest_latest() -> dict[str, Any]:
        d = store.digest_latest()
        if not d:
            raise HTTPException(404, "no digest yet")
        return {k: d[k] for k in ("digest_date", "headline", "generated_by", "fallback_reason", "item_count", "html")} | {
            "html_bytes": len(d["html"])
        }

    @app.get("/api/digests/{day}/html", response_class=HTMLResponse)
    async def digest_html(day: str) -> HTMLResponse:
        rows = store._q("SELECT html FROM digests WHERE digest_date=?", (day,))
        if not rows:
            raise HTTPException(404, "digest not found")
        return HTMLResponse(rows[0][0])

    return app
