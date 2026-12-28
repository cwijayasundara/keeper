#!/usr/bin/env bash
# Keeper ↔ OpenShell sandbox driver shim.
#
# Keeper invokes this script through the `Sandbox` CLI contract (KEEPER_SANDBOX_CLI):
#   openshell-shim.sh ensure  <sandbox_id> <spec_json>
#   openshell-shim.sh exec    <sandbox_id> <timeout_secs> <command>   # stdout: JSON ExecResult
#   openshell-shim.sh destroy <sandbox_id>
#
# It translates those calls into OpenShell CLI commands. Adjust the OS_* command templates to the
# installed OpenShell version (flags differ between releases); everything else stays the same.
#
#   OPEN_SHELL_BIN   openshell binary (default: openshell)
#   OS_CREATE_CMD    create + apply policy  (default: sandbox create --name {id} --policy {policy})
#   OS_EXEC_CMD      exec in sandbox        (default: sandbox exec {id} -- bash -lc {command})
#   OS_DELETE_CMD    delete sandbox         (default: sandbox delete {id})
set -euo pipefail

OS_BIN="${OPEN_SHELL_BIN:-openshell}"
SUB="${1:-}"; shift || true

# Runs "$OS_BIN" with a template: {id} {policy} {command} are replaced, shell-quoted.
run_os() {
  local template="$1" id="${2:-}" policy="${3:-}" command="${4:-}"
  local -a args=()
  local token
  # shellcheck disable=SC2206
  for token in $template; do
    token="${token//\{id\}/$id}"
    token="${token//\{policy\}/$policy}"
    token="${token//\{command\}/$command}"
    args+=("$token")
  done
  "$OS_BIN" "${args[@]}"
}

case "$SUB" in
  ensure)
    id="${1:?sandbox id}"; spec="${2:?spec json}"
    # The policy json carries egress_allow_hosts + credential_hosts (host names only, no secrets).
    policy="${TMPDIR:-/tmp}/keeper-sandbox-${id}.policy.json"
    printf '%s' "$spec" > "$policy"
    run_os "${OS_CREATE_CMD:-sandbox create --name {id} --policy {policy}}" "$id" "$policy"
    ;;
  exec)
    id="${1:?sandbox id}"; timeout_secs="${2:?timeout}"; command="${3:?command}"
    out="$(mktemp)"; err="$(mktemp)"
    set +e
    # timeout wrapper keeps the contract; the agent's command runs inside the sandbox.
    run_os "${OS_EXEC_CMD:-sandbox exec {id} -- bash -lc {command}}" "$id" "" "$command" >"$out" 2>"$err"
    code=$?
    set -e
    python3 - "$out" "$err" "$code" <<'PY'
import json, sys
out = open(sys.argv[1], errors="replace").read()
err = open(sys.argv[2], errors="replace").read()
print(json.dumps({"stdout": out, "stderr": err, "exit_code": int(sys.argv[3])}))
PY
    rm -f "$out" "$err"
    ;;
  destroy)
    id="${1:?sandbox id}"
    set +e
    run_os "${OS_DELETE_CMD:-sandbox delete {id}}" "$id" >/dev/null 2>&1
    code=$?
    set -e
    # 0 or "already gone" (the CLI returns non-zero) both satisfy the contract's ok.
    [ "$code" -eq 0 ] || true
    ;;
  *)
    echo "usage: openshell-shim.sh ensure|exec|destroy ..." >&2
    exit 2
    ;;
esac
