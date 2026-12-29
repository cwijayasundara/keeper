#!/usr/bin/env bash
# Keeper to OpenShell sandbox driver. Tested with openshell 0.1.14 and a local Docker gateway.
#
# Keeper calls this script through the `Sandbox` CLI contract (KEEPER_SANDBOX_CLI):
#   openshell-shim.sh ensure  <sandbox_id> <spec_json>
#   openshell-shim.sh exec    <sandbox_id> <timeout_secs> <command>   # stdout: JSON ExecResult
#   openshell-shim.sh destroy <sandbox_id>
#
# `ensure` turns Keeper's egress_allow_hosts into an OpenShell policy: those hosts on ports 80 and
# 443 (or the port given), everything else denied. It creates the sandbox once, then only updates a changed policy.
# credential_hosts is not mapped: attach an OpenShell provider to the sandbox for credentials.
#
#   OPEN_SHELL_BIN   openshell binary (default: openshell)
set -euo pipefail

os() { "${OPEN_SHELL_BIN:-openshell}" "$@"; }
# OpenShell limits names to 19 characters, so longer Keeper ids become a stable hash.
name_for() {
  if [ "${#1}" -le 19 ]; then printf '%s' "$1"; else
    printf 'keeper-%s' "$(printf '%s' "$1" | shasum -a 256 | cut -c1-12)"
  fi
}
SUB="${1:-}"; shift || true

case "$SUB" in
  ensure)
    id="$(name_for "${1:?sandbox id}")"; spec="${2:?spec json}"
    applied="${TMPDIR:-/tmp}/keeper-sandbox-$id.policy.yaml"
    policy="$(mktemp "${TMPDIR:-/tmp}/keeper-policy.XXXXXX")"
    trap 'rm -f "$policy"' EXIT
    # JSON is valid YAML, so the policy is written as JSON.
    python3 - "$spec" >"$policy" <<'PY'
import json, sys
hosts = json.loads(sys.argv[1]).get("egress_allow_hosts", [])

def endpoint(entry):  # "host" or "host:port", as in Keeper's policy.toml
    host, sep, port = entry.rpartition(":")
    return {"host": host, "ports": [int(port)]} if sep else {"host": entry, "ports": [80, 443]}

policy = {
    "version": 1,
    "filesystem_policy": {
        "include_workdir": True,
        "read_only": ["/bin", "/usr", "/lib", "/proc", "/dev/urandom", "/etc", "/var/log"],
        "read_write": ["/tmp", "/dev/null"],
    },
}
if hosts:
    policy["network_policies"] = {
        "keeper_egress": {
            "endpoints": [endpoint(h) for h in hosts],
            "binaries": [{"path": "/**"}],
        }
    }
print(json.dumps(policy))
PY
    if os sandbox get "$id" >/dev/null 2>&1; then
      cmp -s "$policy" "$applied" || os policy set "$id" --policy "$policy" --wait >&2
    else
      os sandbox create --name "$id" --policy "$policy" --detach -- sleep infinity >&2 </dev/null
    fi
    cp "$policy" "$applied"
    ;;
  exec)
    id="$(name_for "${1:?sandbox id}")"; timeout_secs="${2:?timeout}"; command="${3:?command}"
    out="$(mktemp)"; err="$(mktemp)"
    trap 'rm -f "$out" "$err"' EXIT
    code=0
    os sandbox exec --name "$id" --timeout "$timeout_secs" --no-tty -- bash -lc "$command" \
      >"$out" 2>"$err" </dev/null || code=$?
    python3 - "$out" "$err" "$code" <<'PY'
import json, sys
out = open(sys.argv[1], errors="replace").read()
err = open(sys.argv[2], errors="replace").read()
print(json.dumps({"stdout": out, "stderr": err, "exit_code": int(sys.argv[3])}))
PY
    ;;
  destroy)
    id="$(name_for "${1:?sandbox id}")"
    if os sandbox get "$id" >/dev/null 2>&1; then
      os sandbox delete "$id" >&2
    fi
    rm -f "${TMPDIR:-/tmp}/keeper-sandbox-$id.policy.yaml"
    ;;
  *)
    echo "usage: openshell-shim.sh ensure|exec|destroy ..." >&2
    exit 2
    ;;
esac
