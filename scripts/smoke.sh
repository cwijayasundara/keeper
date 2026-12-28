#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

PORT="${SMOKE_PORT:-8899}"
TMP="$(mktemp -d)"
LOG="$TMP/server.log"
cargo build --quiet
./target/debug/keeper serve \
  --data-dir "$TMP/data" \
  --addr "127.0.0.1:$PORT" \
  --provider mock \
  --clock-scale 0 \
  --profile news \
  --news-seed-default-sources false \
  --ui-origin http://localhost:3000 >"$LOG" 2>&1 &
SERVER_PID=$!
cleanup() {
  kill "$SERVER_PID" 2>/dev/null || true
  wait "$SERVER_PID" 2>/dev/null || true
  rm -rf "$TMP"
}
trap cleanup EXIT

for _ in $(seq 1 100); do
  if curl -sf "http://127.0.0.1:$PORT/api/health" >/dev/null 2>&1; then break; fi
  sleep 0.2
done

if ! curl -sf "http://127.0.0.1:$PORT/api/health" >/dev/null; then
  echo "server did not start; log:"; cat "$LOG"; exit 1
fi

BASE="http://127.0.0.1:$PORT" DATA_DIR="$TMP/data" python3 - <<'PY'
import json, os, urllib.error, urllib.request

BASE = os.environ["BASE"]
STEP = [0]

def req(method, path, body=None, raw=False):
    data = json.dumps(body).encode() if body is not None else None
    r = urllib.request.Request(BASE + path, data=data, method=method,
                               headers={"content-type": "application/json"})
    try:
        with urllib.request.urlopen(r, timeout=10) as resp:
            body_bytes = resp.read()
            if raw:
                headers = {k.lower(): v for k, v in resp.headers.items()}
                return resp.status, headers, body_bytes.decode()
            parsed = json.loads(body_bytes.decode()) if body_bytes else None
            return resp.status, parsed
    except urllib.error.HTTPError as e:
        raw_body = e.read().decode()
        try:
            return e.code, json.loads(raw_body) if raw_body else None
        except Exception:
            return e.code, raw_body

def step(name):
    STEP[0] += 1
    print(f"step {STEP[0]}: {name}")

def ok(cond, msg):
    if not cond:
        raise SystemExit(f"FAILED: {msg}")

# 1. health + readyz schema
step("health and readyz report a healthy news-profile server (schema v6)")
st, health = req("GET", "/api/health")
ok(st == 200 and health.get("ok") is True, f"health: {st} {health}")
st, ready = req("GET", "/readyz")
ok(st == 200 and ready.get("ok") is True and ready.get("schema_version") == 6, f"readyz: {st} {ready}")

# 2. settings defaults
step("news settings default to 08:00 GMT, offset 0, top 8")
st, settings = req("GET", "/api/news/settings")
ok(st == 200 and settings == {"digest_time": "08:00", "tz_offset_minutes": 0, "top_n": 8, "interests": ""}, f"settings: {st} {settings}")

# 3. source validation
step("source validation rejects bad url/kind and accepts a source")
st, _ = req("POST", "/api/sources", {"name": "Bad", "url": "not a url"})
ok(st == 400, f"bad url should be 400, got {st}")
st, _ = req("POST", "/api/sources", {"name": "Bad", "url": "https://x.example/", "kind": "xml"})
ok(st == 400, f"bad kind should be 400, got {st}")
st, src = req("POST", "/api/sources", {"name": "Smoke Source", "url": "http://127.0.0.1:9/feed.xml", "category": "Smoke"})
ok(st == 200 and src.get("id"), f"create source: {st} {src}")
sid = src["id"]
st, _ = req("POST", "/api/sources", {"name": "Dup", "url": "http://127.0.0.1:9/feed.xml"})
ok(st == 409, f"duplicate url should be 409, got {st}")

# 4. poll now refuses private destination (no network) and records the error on the source
step("poll now refuses a private/non-80-443 destination and records the error")
st, out = req("POST", f"/api/sources/{sid}/poll", {})
ok(st == 200 and out.get("status") == "error" and out.get("new_items") == 0, f"poll outcome: {st} {out}")
ok(("public address" in (out.get("error") or "")) or ("ports" in (out.get("error") or "")), f"poll error: {out}")
st, listed = req("GET", "/api/sources")
s = [x for x in listed["sources"] if x["id"] == sid][0]
ok(s["last_status"] == "error" and s["last_error"], f"source row after error: {s}")

# 5. items API shape
step("items API returns shape {items, unread_total}")
st, items = req("GET", "/api/news/items?limit=5")
ok(st == 200 and isinstance(items.get("items"), list) and isinstance(items.get("unread_total"), int), f"items: {st} {items}")

# 6. digest generation + standalone HTML + file on disk
step("run digest now writes a standalone HTML brief and updates latest")
st, run = req("POST", "/api/news/digest/run", {})
ok(st == 200, f"digest run: {st} {run}")
date = run.get("digest_date")
ok(date and run.get("regenerated") is True, f"digest run reply: {run}")
ok(run.get("generated_by") in ("model", "fallback"), f"generated_by: {run}")
st, latest = req("GET", "/api/digests/latest")
ok(st == 200 and latest["digest"]["digest_date"] == date, f"latest digest: {latest}")
st, headers, html = req("GET", f"/api/digests/{date}/html", raw=True)
ctype = headers.get("content-type", "")
ok(st == 200 and ctype.startswith("text/html"), f"html content-type: {st} {ctype}")
ok(html.startswith("<!doctype html>") and "Keeper Daily" in html, f"html head: {html[:80]!r}")
digest_file = os.path.join(os.environ["DATA_DIR"], "digests", f"{date}.html")
ok(os.path.exists(digest_file), f"digest file missing at {digest_file}")
# mark-all-read is a no-op with zero unread items but stays healthy
st, ra = req("POST", "/api/news/read-all", {})
ok(st == 200 and "updated" in ra, f"read-all: {st} {ra}")

# 7. settings round-trip
step("settings update and restore")
changed = {"digest_time": "07:45", "tz_offset_minutes": 330, "top_n": 5, "interests": "smoke test"}
st, saved = req("PUT", "/api/news/settings", changed)
ok(st == 200 and saved == changed, f"save settings: {st} {saved}")
st, got = req("GET", "/api/news/settings")
ok(got == changed, f"settings round-trip: {got}")
st, saved = req("PUT", "/api/news/settings", {"digest_time": "08:00", "tz_offset_minutes": 0, "top_n": 8, "interests": ""})
ok(st == 200, f"restore settings: {st}")

print("SMOKE PASS")
PY
