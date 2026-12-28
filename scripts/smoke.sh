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
  --clock-scale 60 \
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

BASE="http://127.0.0.1:$PORT" python3 - <<'PY'
import json, os, time, urllib.error, urllib.request

BASE = os.environ["BASE"]
STEP = [0]

def req(method, path, body=None):
    data = json.dumps(body).encode() if body is not None else None
    r = urllib.request.Request(BASE + path, data=data, method=method,
                               headers={"content-type": "application/json"})
    try:
        with urllib.request.urlopen(r, timeout=10) as resp:
            raw = resp.read().decode()
            return resp.status, (json.loads(raw) if raw else None)
    except urllib.error.HTTPError as e:
        raw = e.read().decode()
        try:
            return e.code, json.loads(raw) if raw else None
        except Exception:
            return e.code, raw

def get(path):
    st, d = req("GET", path)
    assert st == 200, f"GET {path} -> {st} {d}"
    return d

def post(path, body):
    st, d = req("POST", path, body)
    assert st < 400, f"POST {path} -> {st} {d}"
    return d

def put(path, body):
    return req("PUT", path, body)

def step(msg):
    STEP[0] += 1
    print(f"step {STEP[0]}: {msg}", flush=True)

def wait(pred, desc, timeout=20):
    deadline = time.time() + timeout
    while time.time() < deadline:
        v = pred()
        if v:
            return v
        time.sleep(0.15)
    raise AssertionError(f"timed out waiting for: {desc}")

def last_assistant(session):
    msgs = [m for m in session["messages"] if m["role"] == "assistant" and m["content"].strip()]
    return msgs[-1]["content"] if msgs else ""

# 1. control + seed
step("control shows mock provider, kill off, seeded session main")
ctl = get("/api/control")
assert ctl["kill_switch"] is False, ctl
assert ctl["provider"] == "mock-heuristic", ctl
sessions = get("/api/sessions")
assert any(s["id"] == "main" for s in sessions), sessions

# 2. seeded initial event produces a run
step("seeded note_changed event produces a run")
wait(lambda: len(get("/api/runs")) >= 1, "at least one run")

# 3. remind flow: approval -> approve -> reminder + outbox
step("remind message defers for approval, approval resumes and sends reminder")
post("/api/sessions/main/messages", {"text": "Please remind me about the pricing draft"})
s = wait(lambda: (lambda d: d if d["pending_approval"] else None)(get("/api/sessions/main")),
         "pending approval")
assert s["pending_approval"]["tool"] == "send_reminder", s["pending_approval"]
ap = s["pending_approval"]["id"]
post(f"/api/approvals/{ap}", {"decision": "approved"})
wait(lambda: len(get("/api/reminders")) >= 1, "sent reminder")
s = wait(lambda: (lambda d: d if d["pending_approval"] is None and last_assistant(d) else None)(get("/api/sessions/main")),
         "resumed run final message")
outbox = wait(lambda: get("/api/outbox") or None, "delivered outbox message")
assert any(o["status"] == "delivered" for o in outbox), outbox

# 4. plain message -> heuristic reply
step("plain message produces a 'Noted:' reply")
post("/api/sessions/main/messages", {"text": "hello keeper"})
wait(lambda: "Noted:" in last_assistant(get("/api/sessions/main")), "'Noted:' reply")

# 5. runs and traces
step("runs + steps include at least one deferred tool step")
runs = get("/api/runs")
assert len(runs) >= 3, [r["id"] for r in runs]
saw_deferred = False
for r in runs:
    detail = get(f"/api/runs/{r['id']}")
    assert detail["steps"], f"run {r['id']} has no steps"
    if any(st.get("outcome") == "deferred" for st in detail["steps"]):
        saw_deferred = True
assert saw_deferred, "no deferred step found in any run"

# 6. memory endpoints + traversal guard
step("memory PUT/GET/versions and path traversal rejection")
st, f = put("/api/memory/file", {"path": "tasks/pricing.md", "content": "# Pricing draft\n\nSend to Sam by Friday."})
assert st == 200 and f["version"] == 1, (st, f)
vs = get("/api/memory/versions?path=tasks/pricing.md")
assert len(vs) == 1, vs
got = get("/api/memory/file?path=tasks/pricing.md")
assert got["content"] == "# Pricing draft\n\nSend to Sam by Friday.", got
st, _ = put("/api/memory/file", {"path": "../x.md", "content": "nope"})
assert st == 400, st

# 7. notes PUT emits an event
step("notes PUT emits note_changed only when changed")
st, r = put("/api/notes/call-with-sam.md", {"content": "updated by smoke"})
assert st == 200 and r["changed"] is True, (st, r)
evs = get("/api/events?limit=200")
assert any(e["kind"] == "note_changed" and isinstance(e["payload"], dict) and e["payload"].get("name") == "call-with-sam.md" for e in evs), evs[:5]

# 8. clock + kill toggle
step("clock advance and kill switch toggle")
before = get("/api/control")["clock"]["now_ms"]
after = post("/api/control/clock", {"advance_ms": 1800000})
assert after["now_ms"] > before, (before, after)
assert post("/api/control/kill", {"enabled": True})["kill_switch"] is True
assert get("/api/control")["kill_switch"] is True
assert post("/api/control/kill", {"enabled": False})["kill_switch"] is False

print("SMOKE PASS")
PY
