#!/usr/bin/env bash
set -euo pipefail

ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)

if [ "${1:-}" != "--inside" ]; then
  cargo build --manifest-path "$ROOT/Cargo.toml" --quiet
  exec dbus-run-session -- "$0" --inside
fi

export DBUS_SYSTEM_BUS_ADDRESS="${DBUS_SESSION_BUS_ADDRESS:-}"
TMP=$(mktemp -d "${TMPDIR:-/tmp}/polkit-agentd-e2e.XXXXXX")
export XDG_RUNTIME_DIR="$TMP/runtime"
mkdir -p "$XDG_RUNTIME_DIR"
chmod 700 "$XDG_RUNTIME_DIR"

cleanup() {
  if [ -n "${daemon_pid:-}" ]; then
    kill "$daemon_pid" 2>/dev/null || true
    wait "$daemon_pid" 2>/dev/null || true
  fi
  if [ -n "${helper_pid:-}" ]; then
    kill "$helper_pid" 2>/dev/null || true
    wait "$helper_pid" 2>/dev/null || true
  fi
  rm -rf "$TMP"
}
trap cleanup EXIT

run_case() {
  local name=$1 passwords=$2 expect=$3 mode=$4
  local helper="$TMP/$name-helper.sock"
  local daemon_log="$TMP/$name-daemon.log"
  local call_log="$TMP/$name-call.log"

  python3 "$ROOT/tests/fake_helper.py" "$helper" >"$TMP/$name-helper.log" 2>&1 &
  helper_pid=$!
  sleep 0.2

  FAKE_UI_MODE="$mode" \
    FAKE_UI_PASSWORDS="$passwords" \
    FAKE_UI_EXPECT="$expect" \
    "$ROOT/target/debug/polkit-agentd" \
    --no-register \
    --session-id 3 \
    --helper-socket "$helper" \
    --ui-command python3 \
    --ui-arg "$ROOT/tests/fake_ui.py" \
    --log-level debug >"$daemon_log" 2>&1 &
  daemon_pid=$!
  sleep 0.5

  local destination
  destination=$(busctl --address="$DBUS_SESSION_BUS_ADDRESS" list --no-pager \
    | grep polkit-agentd | head -1 | cut -d' ' -f1)
  if [ -z "$destination" ]; then
    echo "FAIL $name: daemon did not register on the private bus" >&2
    cat "$daemon_log" >&2
    return 1
  fi

  set +e
  python3 "$ROOT/tests/call_begin.py" "$DBUS_SESSION_BUS_ADDRESS" "$destination" >"$call_log" 2>&1
  local call_rc=$?
  set -e
  sleep 0.4

  if [ "$mode" = "cancel" ]; then
    if [ "$call_rc" -eq 0 ] || ! grep -q "Cancelled" "$call_log"; then
      echo "FAIL $name: expected a Cancelled D-Bus error" >&2
      cat "$call_log" >&2
      return 1
    fi
  else
    if [ "$call_rc" -ne 0 ]; then
      echo "FAIL $name: BeginAuthentication failed" >&2
      cat "$call_log" >&2
      return 1
    fi
    if ! grep -q "result': '$expect'" "$daemon_log"; then
      echo "FAIL $name: expected UI result $expect" >&2
      cat "$daemon_log" >&2
      return 1
    fi
  fi

  kill "$daemon_pid" "$helper_pid" 2>/dev/null || true
  wait "$daemon_pid" 2>/dev/null || true
  wait "$helper_pid" 2>/dev/null || true
  daemon_pid=
  helper_pid=
  echo "ok $name"
}

run_case success "hunter2" success auth
run_case retry "bad1,bad2,hunter2" success auth
run_case failure "bad1,bad2,bad3" failure auth
run_case cancel "" cancelled cancel

echo "all e2e cases passed"
