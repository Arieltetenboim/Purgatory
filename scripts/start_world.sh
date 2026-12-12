#!/usr/bin/env bash
# Start a local PURGATORY world (MMO overhaul Phase 3, ADR-0081/0082):
# the World Director, N channel servers and, when configured, the account
# service. Ctrl-C stops everything (SIGINT, so channels save and release).
#
#   scripts/start_world.sh [--channels N] [--release] [--run-dir DIR] [--no-auth]
#
# Needs the same database settings as a single server: PURGATORY_DATABASE_URL
# (and optionally PURGATORY_DATABASE_SCHEMA, PURGATORY_DEPLOYMENT_ID), or the
# local configuration file. The account service starts only when
# PURGATORY_AUTH_SIGNING_KEY_FILE is set (and --no-auth is not given).
#
# Channel N listens on 127.0.0.1:(5001 + 10*(N-1)), metrics on the next port.
# The Director listens on 127.0.0.1:7790. The run directory (default
# target/world) keeps the Director signing key, the service token (mode 600,
# never printed) and one log per process.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

CHANNELS=3
PROFILE=debug
CARGO_PROFILE=()
RUN_DIR="$ROOT/target/world"
WITH_AUTH=1
while [[ $# -gt 0 ]]; do
  case "$1" in
    --channels) CHANNELS="$2"; shift 2 ;;
    --release) PROFILE=release; CARGO_PROFILE=(--release); shift ;;
    --run-dir) RUN_DIR="$2"; shift 2 ;;
    --no-auth) WITH_AUTH=0; shift ;;
    -h|--help) sed -n '2,17p' "$0"; exit 0 ;;
    *) echo "unknown argument $1" >&2; exit 2 ;;
  esac
done
if ! [[ "$CHANNELS" =~ ^[0-9]+$ ]] || (( CHANNELS < 1 || CHANNELS > 9 )); then
  echo "--channels must be 1..9" >&2
  exit 2
fi
if [[ -z "${PURGATORY_AUTH_SIGNING_KEY_FILE:-}" ]]; then
  WITH_AUTH=0
fi

PACKAGES=(-p purgatory-server -p purgatory-world-director)
(( WITH_AUTH )) && PACKAGES+=(-p purgatory-auth)
echo ">> cargo build ${CARGO_PROFILE[*]:-} ${PACKAGES[*]}"
# "${a[@]+...}" keeps an empty array legal under set -u in bash 3.2 (macOS).
cargo build ${CARGO_PROFILE[@]+"${CARGO_PROFILE[@]}"} "${PACKAGES[@]}"
BIN="$ROOT/target/$PROFILE"

# Lock down a run directory this script creates; leave an existing one's
# mode alone (it may be shared). The secrets inside are mode 600 either way.
if [[ ! -d "$RUN_DIR" ]]; then
  mkdir -p "$RUN_DIR"
  chmod 700 "$RUN_DIR"
fi
KEY="$RUN_DIR/director-ticket-key.pem"
TOKEN_FILE="$RUN_DIR/director-service-token"
if [[ ! -f "$KEY" ]]; then
  "$BIN/purgatory-world-director" --generate-key "$KEY" >/dev/null
fi
if [[ ! -f "$TOKEN_FILE" ]]; then
  (umask 077; od -An -N32 -tx1 /dev/urandom | tr -d ' \n' >"$TOKEN_FILE")
fi
export PURGATORY_DIRECTOR_SIGNING_KEY_FILE="$KEY"
export PURGATORY_DIRECTOR_SERVICE_TOKEN="$(cat "$TOKEN_FILE")"
export PURGATORY_DIRECTOR_URL="http://127.0.0.1:7790"
PUBLIC_LINE="$("$BIN/purgatory-world-director" --public-key)"
export PURGATORY_DIRECTOR_PUBLIC_KEYS="${PUBLIC_LINE#PURGATORY_DIRECTOR_PUBLIC_KEYS=}"

PIDS=()
stop_all() {
  trap - INT TERM EXIT
  echo ">> stopping world"
  for pid in "${PIDS[@]}"; do
    kill -INT "$pid" 2>/dev/null || true
  done
  for pid in "${PIDS[@]}"; do
    wait "$pid" 2>/dev/null || true
  done
}
trap stop_all INT TERM EXIT

"$BIN/purgatory-world-director" >"$RUN_DIR/director.log" 2>&1 &
PIDS+=($!)
for _ in $(seq 1 50); do
  if curl -fsS "$PURGATORY_DIRECTOR_URL/v1/channels" >/dev/null 2>&1; then
    break
  fi
  sleep 0.1
done
echo "director  $PURGATORY_DIRECTOR_URL  log $RUN_DIR/director.log"

for n in $(seq 1 "$CHANNELS"); do
  port=$((5001 + 10 * (n - 1)))
  PURGATORY_CHANNEL_ID="$n" \
  PURGATORY_BIND_ADDR="127.0.0.1:$port" \
  PURGATORY_METRICS_PORT="$((port + 1))" \
    "$BIN/purgatory-server" >"$RUN_DIR/channel-$n.log" 2>&1 &
  PIDS+=($!)
  echo "channel $n 127.0.0.1:$port  log $RUN_DIR/channel-$n.log"
done

if (( WITH_AUTH )); then
  PURGATORY_AUTH_DIRECTOR_URL="$PURGATORY_DIRECTOR_URL" \
    "$BIN/purgatory-auth" >"$RUN_DIR/auth.log" 2>&1 &
  PIDS+=($!)
  echo "auth      127.0.0.1:7780  log $RUN_DIR/auth.log"
fi

echo ">> world running; Ctrl-C to stop"
# No `wait -n` in bash 3.2: poll until any process exits.
while true; do
  for pid in "${PIDS[@]}"; do
    if ! kill -0 "$pid" 2>/dev/null; then
      echo ">> process $pid exited; see the logs in $RUN_DIR"
      stop_all
      exit 1
    fi
  done
  sleep 1
done
