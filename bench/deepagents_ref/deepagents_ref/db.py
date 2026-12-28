"""SQLite durable store for the Python + Deep Agents reference implementation.

Same shared tables as Keeper's `keeper-core` schema (sessions, messages, events, runs,
steps, outbox) so the same HTTP contract and the same load-test harness apply. One
process-wide write lock in front of every write (the Python analogue of Keeper's
`write_guard`), WAL, NORMAL synchronous, 2 s busy timeout, 16 MB page cache.
"""
from __future__ import annotations

import json
import sqlite3
import threading
import time
import uuid
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Optional

SCHEMA = """
CREATE TABLE IF NOT EXISTS events(id INTEGER PRIMARY KEY AUTOINCREMENT, source TEXT NOT NULL, kind TEXT NOT NULL, session_id TEXT, priority INTEGER NOT NULL, payload TEXT NOT NULL, dedupe_key TEXT UNIQUE, status TEXT NOT NULL DEFAULT 'pending', attempts INTEGER NOT NULL DEFAULT 0, run_id TEXT, created_at INTEGER NOT NULL, claimed_at INTEGER);
CREATE TABLE IF NOT EXISTS sessions(id TEXT PRIMARY KEY, title TEXT NOT NULL, created_at INTEGER NOT NULL, last_active_at INTEGER NOT NULL, summary TEXT, pending_tool TEXT);
CREATE TABLE IF NOT EXISTS messages(id INTEGER PRIMARY KEY AUTOINCREMENT, session_id TEXT NOT NULL, run_id TEXT, role TEXT NOT NULL, content TEXT NOT NULL, created_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS runs(id TEXT PRIMARY KEY, session_id TEXT NOT NULL, trigger TEXT NOT NULL, status TEXT NOT NULL, outcome TEXT, started_at INTEGER NOT NULL, ended_at INTEGER, model_calls INTEGER NOT NULL DEFAULT 0, steps_count INTEGER NOT NULL DEFAULT 0, error TEXT, input_tokens INTEGER NOT NULL DEFAULT 0, output_tokens INTEGER NOT NULL DEFAULT 0, cost_usd REAL NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS steps(id INTEGER PRIMARY KEY AUTOINCREMENT, run_id TEXT NOT NULL, seq INTEGER NOT NULL, kind TEXT NOT NULL, name TEXT NOT NULL, input TEXT, output TEXT, outcome TEXT, duration_ms INTEGER NOT NULL DEFAULT 0, created_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS outbox(id INTEGER PRIMARY KEY AUTOINCREMENT, run_id TEXT, session_id TEXT NOT NULL, body TEXT NOT NULL, status TEXT NOT NULL DEFAULT 'pending', created_at INTEGER NOT NULL, delivered_at INTEGER, attempts INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS sources(id TEXT PRIMARY KEY, name TEXT NOT NULL, url TEXT NOT NULL, feed_url TEXT, kind TEXT NOT NULL DEFAULT 'web', category TEXT, enabled INTEGER NOT NULL DEFAULT 1, fetch_interval_minutes INTEGER NOT NULL DEFAULT 60, max_items INTEGER NOT NULL DEFAULT 40, last_polled_at INTEGER, last_status TEXT NOT NULL DEFAULT 'idle', last_error TEXT, last_new_count INTEGER NOT NULL DEFAULT 0, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS news_items(id INTEGER PRIMARY KEY AUTOINCREMENT, source_id TEXT NOT NULL, url TEXT NOT NULL UNIQUE, title TEXT NOT NULL, summary TEXT, author TEXT, published_at INTEGER, fetched_at INTEGER NOT NULL, read INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS digests(id INTEGER PRIMARY KEY AUTOINCREMENT, digest_date TEXT NOT NULL UNIQUE, headline TEXT NOT NULL, markdown TEXT NOT NULL, html TEXT NOT NULL, generated_by TEXT NOT NULL, fallback_reason TEXT, model TEXT, item_count INTEGER NOT NULL DEFAULT 0, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS idx_events_status_session ON events(status, session_id, priority);
CREATE INDEX IF NOT EXISTS idx_messages_session ON messages(session_id, id);
CREATE INDEX IF NOT EXISTS idx_runs_session_status ON runs(session_id, status);
CREATE INDEX IF NOT EXISTS idx_steps_run_seq ON steps(run_id, seq);
CREATE INDEX IF NOT EXISTS idx_outbox_status ON outbox(status, id);
CREATE INDEX IF NOT EXISTS idx_runs_started ON runs(started_at DESC);
CREATE INDEX IF NOT EXISTS idx_sessions_last_active ON sessions(last_active_at DESC);
CREATE INDEX IF NOT EXISTS idx_news_items_fetched ON news_items(fetched_at DESC);
"""

PRIORITY_HUMAN = 10
PRIORITY_TIMER = 30
PRIORITY_HEARTBEAT = 40

TERMINAL = ("done", "failed", "aborted", "deferred", "interrupted")


def now_ms() -> int:
    return int(time.time() * 1000)


@dataclass
class Batch:
    session_id: str
    run_id: str
    events: list[dict[str, Any]]


class Store:
    """SQLite store safe for asyncio workers *and* OS threads.

    Each thread gets its own connection (WAL readers run in parallel); writers still
    serialize on one process-wide lock + BEGIN IMMEDIATE, exactly like Keeper's write
    guard. `threads` (multithreaded executor) and `asyncio` share this store.
    """

    def __init__(self, path: str | Path):
        path = Path(path)
        path.parent.mkdir(parents=True, exist_ok=True)
        self.path = str(path)
        self._lock = threading.Lock()
        self._conns: list[sqlite3.Connection] = []
        self._local = threading.local()
        self._conn().executescript(SCHEMA)

    def _conn(self) -> sqlite3.Connection:
        c = getattr(self._local, "conn", None)
        if c is None:
            c = sqlite3.connect(self.path, check_same_thread=False, isolation_level=None)
            c.row_factory = sqlite3.Row
            c.execute("PRAGMA journal_mode=WAL")
            c.execute("PRAGMA synchronous=NORMAL")
            c.execute("PRAGMA busy_timeout=2000")
            c.execute("PRAGMA foreign_keys=ON")
            c.execute("PRAGMA cache_size=-16384")
            self._local.conn = c
            with self._lock:
                self._conns.append(c)
        return c

    # -- helpers ---------------------------------------------------------
    def _w(self):
        return _Write(self._conn(), self._lock)

    def _q(self, sql: str, args: tuple = ()) -> list[sqlite3.Row]:
        return self._conn().execute(sql, args).fetchall()

    # -- sessions & messages --------------------------------------------
    def create_session(self, title: str, now: Optional[int] = None) -> dict[str, Any]:
        now = now or now_ms()
        sid = str(uuid.uuid4())
        with self._w() as c:
            c.execute(
                "INSERT INTO sessions(id, title, created_at, last_active_at) VALUES(?,?,?,?)",
                (sid, title, now, now),
            )
        return {
            "id": sid,
            "title": title,
            "created_at": now,
            "last_active_at": now,
            "summary": None,
            "pending_tool": None,
        }

    def get_session(self, sid: str) -> Optional[dict[str, Any]]:
        rows = self._q("SELECT * FROM sessions WHERE id=?", (sid,))
        return dict(rows[0]) if rows else None

    def sessions_list(self) -> list[dict[str, Any]]:
        rows = self._q("SELECT * FROM sessions ORDER BY last_active_at DESC, id ASC")
        return [dict(r) for r in rows]

    def all_messages(self, sid: str) -> list[dict[str, Any]]:
        rows = self._q(
            "SELECT id, session_id, run_id, role, content, created_at FROM messages WHERE session_id=? ORDER BY id ASC",
            (sid,),
        )
        return [dict(r) for r in rows]

    def add_message(self, sid: str, run_id: Optional[str], role: str, content: str, now: int) -> None:
        with self._w() as c:
            c.execute(
                "INSERT INTO messages(session_id, run_id, role, content, created_at) VALUES(?,?,?,?,?)",
                (sid, run_id, role, content, now),
            )
            c.execute("UPDATE sessions SET last_active_at=? WHERE id=?", (now, sid))

    # -- event inbox -----------------------------------------------------
    def enqueue_event(
        self,
        source: str,
        kind: str,
        session_id: Optional[str],
        priority: int,
        payload: dict[str, Any],
        dedupe_key: Optional[str] = None,
        now: Optional[int] = None,
    ) -> Optional[int]:
        now = now or now_ms()
        with self._w() as c:
            cur = c.execute(
                "INSERT INTO events(source, kind, session_id, priority, payload, dedupe_key, created_at) "
                "VALUES(?,?,?,?,?,?,?) ON CONFLICT(dedupe_key) DO NOTHING",
                (source, kind, session_id, priority, json.dumps(payload), dedupe_key, now),
            )
            if cur.rowcount == 0:
                return None
            return cur.lastrowid

    def claim_batch(self, now: int) -> Optional[Batch]:
        """Claim all pending events for the best free session and create its run row,
        in one BEGIN IMMEDIATE transaction — one active run per session, N workers safe."""
        with self._w() as c:
            row = c.execute(
                "SELECT session_id, MIN(priority) AS p, MIN(id) AS i FROM events "
                "WHERE status='pending' AND (session_id IS NULL OR session_id NOT IN "
                "(SELECT session_id FROM runs WHERE status='running')) "
                "GROUP BY session_id ORDER BY p, i LIMIT 1"
            ).fetchone()
            if row is None:
                return None
            sid = row["session_id"]
            if sid is None:
                rows = c.execute(
                    "SELECT * FROM events WHERE status='pending' AND session_id IS NULL ORDER BY priority, id LIMIT 50"
                ).fetchall()
            else:
                rows = c.execute(
                    "SELECT * FROM events WHERE status='pending' AND session_id=? ORDER BY priority, id LIMIT 50",
                    (sid,),
                ).fetchall()
            if not rows:
                return None
            run_id = str(uuid.uuid4())
            trigger = rows[0]["kind"]
            c.execute(
                "INSERT INTO runs(id, session_id, trigger, status, started_at) VALUES(?,?,?,'running',?)",
                (run_id, sid or "main", trigger, now),
            )
            ids = [r["id"] for r in rows]
            c.executemany(
                "UPDATE events SET status='claimed', attempts=attempts+1, run_id=?, claimed_at=? WHERE id=?",
                [(run_id, now, i) for i in ids],
            )
            return Batch(session_id=sid or "main", run_id=run_id, events=[dict(r) for r in rows])

    def finish_run(
        self,
        run_id: str,
        status: str,
        outcome: Optional[str],
        error: Optional[str],
        model_calls: int,
        steps_count: int,
        input_tokens: int,
        output_tokens: int,
        now: int,
        event_ids: Optional[list[int]] = None,
    ) -> None:
        with self._w() as c:
            c.execute(
                "UPDATE runs SET status=?, outcome=?, error=?, ended_at=?, model_calls=?, steps_count=?, "
                "input_tokens=?, output_tokens=? WHERE id=?",
                (status, outcome, error, now, model_calls, steps_count, input_tokens, output_tokens, run_id),
            )
            if event_ids:
                c.executemany("UPDATE events SET status='done' WHERE id=?", [(i,) for i in event_ids])

    def append_step(
        self,
        run_id: str,
        kind: str,
        name: str,
        input_text: str,
        output_text: str,
        outcome: Optional[str],
        duration_ms: int,
        now: int,
    ) -> None:
        with self._w() as c:
            seq = c.execute("SELECT COALESCE(MAX(seq)+1, 0) FROM steps WHERE run_id=?", (run_id,)).fetchone()[0]
            c.execute(
                "INSERT INTO steps(run_id, seq, kind, name, input, output, outcome, duration_ms, created_at) "
                "VALUES(?,?,?,?,?,?,?,?,?)",
                (run_id, seq, kind, name, input_text, output_text, outcome, duration_ms, now),
            )

    # -- runs ------------------------------------------------------------
    def runs_list(self, limit: int = 50) -> list[dict[str, Any]]:
        rows = self._q(
            "SELECT id, session_id, trigger, status, outcome, started_at, ended_at, model_calls, steps_count, "
            "error, input_tokens, output_tokens, cost_usd FROM runs ORDER BY rowid DESC LIMIT ?",
            (limit,),
        )
        return [dict(r) for r in rows]

    def run_get(self, run_id: str) -> Optional[dict[str, Any]]:
        rows = self._q(
            "SELECT id, session_id, trigger, status, outcome, started_at, ended_at, model_calls, steps_count, "
            "error, input_tokens, output_tokens, cost_usd FROM runs WHERE id=?",
            (run_id,),
        )
        return dict(rows[0]) if rows else None

    def running_for_session(self, sid: str) -> Optional[dict[str, Any]]:
        rows = self._q(
            "SELECT id, session_id, trigger, status, outcome, started_at FROM runs WHERE session_id=? AND status='running' LIMIT 1",
            (sid,),
        )
        return dict(rows[0]) if rows else None

    def steps(self, run_id: str) -> list[dict[str, Any]]:
        rows = self._q(
            "SELECT id, run_id, seq, kind, name, input, output, outcome, duration_ms, created_at "
            "FROM steps WHERE run_id=? ORDER BY seq ASC",
            (run_id,),
        )
        return [dict(r) for r in rows]

    # -- outbox ----------------------------------------------------------
    def outbox_add(self, run_id: str, sid: str, body: str, now: int) -> None:
        with self._w() as c:
            c.execute(
                "INSERT INTO outbox(run_id, session_id, body, status, created_at) VALUES(?,?,?,'pending',?)",
                (run_id, sid, body, now),
            )

    def outbox_pending(self, limit: int = 100) -> list[dict[str, Any]]:
        rows = self._q("SELECT * FROM outbox WHERE status='pending' ORDER BY id ASC LIMIT ?", (limit,))
        return [dict(r) for r in rows]

    def outbox_mark_delivered(self, ids: list[int], now: int) -> None:
        if not ids:
            return
        with self._w() as c:
            c.executemany(
                "UPDATE outbox SET status='delivered', delivered_at=? WHERE id=?", [(now, i) for i in ids]
            )

    # -- news / update checker ------------------------------------------
    def source_create(self, name: str, url: str, now: int, **kw: Any) -> dict[str, Any]:
        sid = str(uuid.uuid4())
        src = {
            "id": sid,
            "name": name,
            "url": url,
            "feed_url": kw.get("feed_url"),
            "kind": kw.get("kind") or "web",
            "category": kw.get("category"),
            "enabled": 1 if kw.get("enabled", True) else 0,
            "fetch_interval_minutes": int(kw.get("fetch_interval_minutes") or 60),
            "max_items": int(kw.get("max_items") or 25),
            "last_polled_at": None,
            "last_status": "idle",
            "last_error": None,
            "last_new_count": 0,
            "created_at": now,
            "updated_at": now,
        }
        with self._w() as c:
            c.execute(
                "INSERT INTO sources(id, name, url, feed_url, kind, category, enabled, fetch_interval_minutes, "
                "max_items, created_at, updated_at) VALUES(?,?,?,?,?,?,?,?,?,?,?)",
                (
                    sid,
                    name,
                    url,
                    src["feed_url"],
                    src["kind"],
                    src["category"],
                    src["enabled"],
                    src["fetch_interval_minutes"],
                    src["max_items"],
                    now,
                    now,
                ),
            )
        return src

    def sources_list(self) -> list[dict[str, Any]]:
        return [dict(r) for r in self._q("SELECT * FROM sources ORDER BY created_at ASC, id ASC")]

    def source_get(self, sid: str) -> Optional[dict[str, Any]]:
        rows = self._q("SELECT * FROM sources WHERE id=?", (sid,))
        return dict(rows[0]) if rows else None

    def sources_due(self, now: int, limit: int = 20) -> list[dict[str, Any]]:
        rows = self._q(
            "SELECT * FROM sources WHERE enabled=1 AND (last_polled_at IS NULL OR last_polled_at + "
            "fetch_interval_minutes*60000 <= ?) ORDER BY COALESCE(last_polled_at, 0) ASC LIMIT ?",
            (now, limit),
        )
        return [dict(r) for r in rows]

    def store_items(self, source_id: str, items: list[dict[str, Any]], now: int) -> int:
        added = 0
        with self._w() as c:
            for it in items:
                cur = c.execute(
                    "INSERT INTO news_items(source_id, url, title, summary, author, published_at, fetched_at) "
                    "VALUES(?,?,?,?,?,?,?) ON CONFLICT(url) DO NOTHING",
                    (
                        source_id,
                        it["url"],
                        it["title"],
                        it.get("summary"),
                        it.get("author"),
                        it.get("published_at"),
                        now,
                    ),
                )
                added += cur.rowcount
        return added

    def finish_poll(self, source_id: str, status: str, error: Optional[str], new_items: int, now: int) -> None:
        with self._w() as c:
            c.execute(
                "UPDATE sources SET last_polled_at=?, last_status=?, last_error=?, last_new_count=?, updated_at=? WHERE id=?",
                (now, status, error, new_items, now, source_id),
            )

    def items_between(self, start: int, end: int, limit: int = 200) -> list[dict[str, Any]]:
        rows = self._q(
            "SELECT * FROM news_items WHERE fetched_at >= ? AND fetched_at <= ? ORDER BY fetched_at DESC, id DESC LIMIT ?",
            (start, end, limit),
        )
        return [dict(r) for r in rows]

    def items_list(self, limit: int = 100) -> list[dict[str, Any]]:
        return [dict(r) for r in self._q("SELECT * FROM news_items ORDER BY id DESC LIMIT ?", (limit,))]

    def digest_upsert(self, day: str, headline: str, markdown: str, html: str, generated_by: str,
                      fallback_reason: Optional[str], model: Optional[str], item_count: int, now: int) -> dict[str, Any]:
        with self._w() as c:
            c.execute(
                "INSERT INTO digests(digest_date, headline, markdown, html, generated_by, fallback_reason, model, "
                "item_count, created_at, updated_at) VALUES(?,?,?,?,?,?,?,?,?,?) "
                "ON CONFLICT(digest_date) DO UPDATE SET headline=excluded.headline, markdown=excluded.markdown, "
                "html=excluded.html, generated_by=excluded.generated_by, fallback_reason=excluded.fallback_reason, "
                "model=excluded.model, item_count=excluded.item_count, updated_at=excluded.updated_at",
                (day, headline, markdown, html, generated_by, fallback_reason, model, item_count, now, now),
            )
        rows = self._q("SELECT * FROM digests WHERE digest_date=?", (day,))
        return dict(rows[0])

    def digest_latest(self) -> Optional[dict[str, Any]]:
        rows = self._q("SELECT * FROM digests ORDER BY digest_date DESC LIMIT 1")
        return dict(rows[0]) if rows else None


class _Write:
    """Context manager: process-wide write lock + BEGIN IMMEDIATE ... COMMIT/ROLLBACK."""

    def __init__(self, db: sqlite3.Connection, lock: threading.Lock):
        self.db = db
        self.lock = lock

    def __enter__(self) -> sqlite3.Connection:
        self.lock.acquire()
        self.db.execute("BEGIN IMMEDIATE")
        return self.db

    def __exit__(self, exc_type, exc, tb) -> None:
        try:
            if exc_type is None:
                self.db.execute("COMMIT")
            else:
                self.db.execute("ROLLBACK")
        finally:
            self.lock.release()
