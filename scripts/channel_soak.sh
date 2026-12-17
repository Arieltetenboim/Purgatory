#!/usr/bin/env bash
# Channel-change soak with an item ledger (MMO overhaul Phase 3 gate,
# ADR-0081..0083). Reproduces the gate runs in docs/MMO_OVERHAUL_PROGRESS.md.
#
#   scripts/channel_soak.sh --scratch-database [--duration 180s] [--bots 18]
#       [--channels 3] [--hold-min 5s] [--hold-max 9s] [--prefix soak]
#       [--kill-channel N --kill-at SECONDS] [--run-dir DIR] [--no-build]
#       [--debug]
#
# Steps: build release binaries; start the World Director and N channel
# servers on loopback (channel N on 127.0.0.1:(5001 + 10*(N-1))); add the
# development logins <prefix>.0000.. to dev_users; create their characters
# with a short warm-up run; give every soak character without items three
# live items; record the item ledger; run purgatory-channel-soak; stop the
# world; wait until no character lease is live; record the ledger again.
# With --kill-channel, channel N gets kill -9 at --kill-at seconds into the
# soak and is restarted 67 s later (a killed channel generation stays live
# for 60 s, and a restart before that is refused by design).
#
# Exit 0 only when the soak exited 0, soak.json shows a real run (at least
# one channel change, at least one accepted equip), the ledger is non-empty
# and identical before and after, and no lease is left. Without --kill-channel,
# login failures, errors, and TransferFailed must be zero. With --kill-channel,
# Occupied / quic login failures and transfer failures are allowed only inside
# the allowance window [kill_at, observed_restart + grace]; outside that
# window error_events and transfer_fail_events must be empty, and
# transfer_failed_disconnects must be zero outside the window. Auto-settled
# character_ids from the restarted channel log must equal the holder_channel
# set dumped at kill. Anything else exits 1.
#
# Database: an initialized SCRATCH database at the current migrations, named
# by the same settings as a server: PURGATORY_DATABASE_URL,
# PURGATORY_DATABASE_SCHEMA (default purgatory_game), PURGATORY_DEPLOYMENT_ID.
# The ledger and seeding run through psql with PURGATORY_SOAK_SQL_URL
# (default PURGATORY_DATABASE_URL); that role must be able to insert into
# dev_users and item_instances and update durable_meta. The script writes
# development logins, characters and items, so it refuses to run without
# --scratch-database and refuses the local development database
# (Purgatory_dev): it asks the server for current_database() on both
# connections and refuses that name in any case. Connection strings are never printed; psql receives its
# URL on the command line, so run this on a machine you control.
#
# The run directory (default target/channel-soak/<UTC time>) keeps the
# Director key and service token (mode 600), every process log, the soak
# JSON (soak.json) and the ledger files (ledger_{before,after}.txt,
# counts_{before,after}.txt).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

DURATION=180s
BOTS=18
CHANNELS=3
HOLD_MIN=5s
HOLD_MAX=9s
PREFIX=soak
KILL_CHANNEL=0
KILL_AT=30
RUN_DIR=""
BUILD=1
SCRATCH=0
PROFILE=release
while [[ $# -gt 0 ]]; do
  case "$1" in
    --duration) DURATION="$2"; shift 2 ;;
    --bots) BOTS="$2"; shift 2 ;;
    --channels) CHANNELS="$2"; shift 2 ;;
    --hold-min) HOLD_MIN="$2"; shift 2 ;;
    --hold-max) HOLD_MAX="$2"; shift 2 ;;
    --prefix) PREFIX="$2"; shift 2 ;;
    --kill-channel) KILL_CHANNEL="$2"; shift 2 ;;
    --kill-at) KILL_AT="$2"; shift 2 ;;
    --run-dir) RUN_DIR="$2"; shift 2 ;;
    --no-build) BUILD=0; shift ;;
    --debug) PROFILE=debug; shift ;;
    --scratch-database) SCRATCH=1; shift ;;
    -h|--help) sed -n '2,38p' "$0"; exit 0 ;;
    *) echo "unknown argument $1" >&2; exit 2 ;;
  esac
done

die() { echo "channel_soak: $*" >&2; exit 2; }
(( SCRATCH )) || die "this writes logins, characters and items into the database; pass --scratch-database for a scratch database"
[[ "$CHANNELS" =~ ^[0-9]+$ ]] && (( CHANNELS >= 2 && CHANNELS <= 9 )) || die "--channels must be 2..9"
[[ "$BOTS" =~ ^[0-9]+$ ]] && (( BOTS >= 1 && BOTS <= 1000 )) || die "--bots must be 1..1000"
[[ "$PREFIX" =~ ^[a-z0-9_]{1,24}$ ]] || die "--prefix must be 1..24 of a-z, 0-9, _"
[[ "$KILL_CHANNEL" =~ ^[0-9]+$ ]] && (( KILL_CHANNEL <= CHANNELS )) || die "--kill-channel must be 0..--channels"
[[ "$KILL_AT" =~ ^[0-9]+$ ]] || die "--kill-at must be whole seconds"
[[ -n "${PURGATORY_DATABASE_URL:-}" ]] || die "PURGATORY_DATABASE_URL is required"
[[ -n "${PURGATORY_DEPLOYMENT_ID:-}" ]] || die "PURGATORY_DEPLOYMENT_ID is required"
SCHEMA="${PURGATORY_DATABASE_SCHEMA:-purgatory_game}"
[[ "$SCHEMA" =~ ^[a-z_][a-z0-9_]*$ ]] || die "PURGATORY_DATABASE_SCHEMA must be a lowercase identifier"
export PURGATORY_DATABASE_URL PURGATORY_DEPLOYMENT_ID
export PURGATORY_DATABASE_SCHEMA="$SCHEMA"
SQL_URL="${PURGATORY_SOAK_SQL_URL:-$PURGATORY_DATABASE_URL}"
PSQL="${PSQL:-$(command -v psql || true)}"
[[ -x "$PSQL" ]] || die "psql not found (set PSQL)"
# Ask the server which database each URL reaches (a URL's last path segment
# is not reliable: libpq also takes the name from ?dbname= and the
# environment). Both the server URL and the psql URL must be scratch.
for url in "$PURGATORY_DATABASE_URL" "$SQL_URL"; do
  db="$("$PSQL" "$url" -v ON_ERROR_STOP=1 -qAt -c 'SELECT current_database()')" \
    || die "could not connect to the database to check its name"
  db_lower="$(printf '%s' "$db" | tr '[:upper:]' '[:lower:]')"
  [[ -n "$db_lower" && "$db_lower" != "purgatory_dev" ]] || die "refusing the local development database; use a scratch database"
done
command -v curl >/dev/null || die "curl not found"
command -v python3 >/dev/null || die "python3 not found"

if [[ -z "$RUN_DIR" ]]; then
  RUN_DIR="$ROOT/target/channel-soak/$(date -u +%Y%m%dT%H%M%SZ)"
fi
if [[ ! -d "$RUN_DIR" ]]; then
  mkdir -p "$RUN_DIR"
  chmod 700 "$RUN_DIR"
fi

if (( BUILD )); then
  echo ">> cargo build --$PROFILE (server, director, channel soak)"
  # Two commands: a `--bin` filter applies to every `-p` package, so one
  # command would build only the soak bot and leave stale server binaries.
  if [[ "$PROFILE" == release ]]; then
    cargo build --release -p purgatory-server -p purgatory-world-director
    cargo build --release -p purgatory-bot-client --bin purgatory-channel-soak
  else
    cargo build -p purgatory-server -p purgatory-world-director
    cargo build -p purgatory-bot-client --bin purgatory-channel-soak
  fi
fi
BIN="$ROOT/target/$PROFILE"

KEY="$RUN_DIR/director-ticket-key.pem"
TOKEN_FILE="$RUN_DIR/director-service-token"
[[ -f "$KEY" ]] || "$BIN/purgatory-world-director" --generate-key "$KEY" >/dev/null
if [[ ! -f "$TOKEN_FILE" ]]; then
  (umask 077; od -An -N32 -tx1 /dev/urandom | tr -d ' \n' >"$TOKEN_FILE")
fi
export PURGATORY_DIRECTOR_SIGNING_KEY_FILE="$KEY"
PURGATORY_DIRECTOR_SERVICE_TOKEN="$(cat "$TOKEN_FILE")"
export PURGATORY_DIRECTOR_SERVICE_TOKEN
export PURGATORY_DIRECTOR_URL="http://127.0.0.1:7790"
PUBLIC_LINE="$("$BIN/purgatory-world-director" --public-key)"
export PURGATORY_DIRECTOR_PUBLIC_KEYS="${PUBLIC_LINE#PURGATORY_DIRECTOR_PUBLIC_KEYS=}"

sql() { "$PSQL" "$SQL_URL" -v ON_ERROR_STOP=1 -qAt -F' ' "$@"; }

# Ledger queries. The item list ignores location (equip toggles move items).
LEDGER_SQL="SET search_path TO $SCHEMA;
SELECT encode(item_instance_id,'hex')||' '||coalesce(encode(owner_character_id,'hex'),'-')||' '||definition_content_id||' '||quantity
FROM item_instances WHERE state='live' ORDER BY 1;"
COUNTS_SQL="SET search_path TO $SCHEMA;
SELECT 'live_total', count(*) FROM item_instances WHERE state='live'
UNION ALL SELECT 'live_owned_by_soak', count(*) FROM item_instances i JOIN characters c ON c.character_id=i.owner_character_id WHERE i.state='live' AND starts_with(c.owner_login, '$PREFIX.')
UNION ALL SELECT 'live_ground', count(*) FROM item_instances WHERE state='live' AND location_kind='ground'
UNION ALL SELECT 'retired', count(*) FROM item_instances WHERE state='retired'
UNION ALL SELECT 'quantity_sum_owned', coalesce(sum(quantity),0) FROM item_instances WHERE state='live' AND owner_character_id IS NOT NULL
UNION ALL SELECT 'soak_characters', count(*) FROM characters WHERE starts_with(owner_login, '$PREFIX.');"
# Unexpired rows (live hold or transfer reservation) OR unresolved continuity
# (expired live/recovering). Zero unexpired alone can coexist with blocked
# characters under ADR-0075 (#158 crash fence).
LEASES_SQL="SET search_path TO $SCHEMA; SELECT count(*) FROM character_leases WHERE expires_at > now() OR continuity IN ('live', 'recovering');"
SOAK_CHARS_SQL="SET search_path TO $SCHEMA; SELECT count(*) FROM characters WHERE starts_with(owner_login, '$PREFIX.');"
LAST_BOT=$((BOTS - 1))
PROVISION_SQL="SET search_path TO $SCHEMA;
INSERT INTO dev_users (login)
SELECT '$PREFIX.' || lpad(n::text, 4, '0') FROM generate_series(0, $LAST_BOT) AS n
ON CONFLICT DO NOTHING;"
# Three live inventory items (5 iron scrap, 3 small potions, 1 red bandana,
# the item the soak equips) for every soak character that has none. Ids come
# from durable_meta.next_item_instance_id, which is advanced past them.
SEED_SQL="BEGIN;
SET search_path TO $SCHEMA;
WITH meta AS (
  SELECT value::bigint AS next FROM durable_meta WHERE key = 'next_item_instance_id' FOR UPDATE
), chars AS (
  SELECT character_id, row_number() OVER (ORDER BY character_id) - 1 AS n
  FROM characters
  WHERE starts_with(owner_login, '$PREFIX.')
    AND NOT EXISTS (SELECT 1 FROM item_instances i WHERE i.owner_character_id = characters.character_id)
), rows AS (
  SELECT c.character_id, (SELECT next FROM meta) + c.n * 3 + k AS id, k
  FROM chars c CROSS JOIN generate_series(0, 2) AS k
), ins AS (
  INSERT INTO item_instances (item_instance_id, definition_content_id, quantity, state, owner_character_id, location_kind, inventory_slot)
  SELECT int8send(id), CASE k WHEN 0 THEN 30009 WHEN 1 THEN 30011 ELSE 30000 END,
         CASE k WHEN 0 THEN 5 WHEN 1 THEN 3 ELSE 1 END, 'live', character_id, 'inventory', k
  FROM rows
  RETURNING item_instance_id
)
UPDATE durable_meta SET value = ((SELECT next FROM meta) + (SELECT count(*) FROM ins))::text
WHERE key = 'next_item_instance_id';
COMMIT;"

wait_no_leases() { # seconds
  local left
  for _ in $(seq 1 "$1"); do
    left="$(sql -c "$LEASES_SQL" | tail -n 1)"
    [[ "$left" == "0" ]] && return 0
    sleep 1
  done
  return 1
}

PIDS=()
CHANNEL_PIDS=()
start_channel() { # id
  local n=$1 port=$((5001 + 10 * ($1 - 1)))
  PURGATORY_CHANNEL_ID="$n" \
  PURGATORY_BIND_ADDR="127.0.0.1:$port" \
  PURGATORY_METRICS_PORT="$((port + 1))" \
    "$BIN/purgatory-server" >>"$RUN_DIR/channel-$n.log" 2>&1 &
  CHANNEL_PIDS[$n]=$!
  PIDS+=($!)
}
stop_world() {
  for pid in "${CHANNEL_PIDS[@]+"${CHANNEL_PIDS[@]}"}"; do
    kill -INT "$pid" 2>/dev/null || true
  done
  for pid in "${CHANNEL_PIDS[@]+"${CHANNEL_PIDS[@]}"}"; do
    wait "$pid" 2>/dev/null || true
  done
  for pid in "${PIDS[@]+"${PIDS[@]}"}"; do
    kill -INT "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
  done
  PIDS=()
  CHANNEL_PIDS=()
}
SOAK_PID=""
cleanup() {
  # The soak bot first: it must not outlive the world it talks to.
  if [[ -n "$SOAK_PID" ]]; then
    kill "$SOAK_PID" 2>/dev/null || true
    wait "$SOAK_PID" 2>/dev/null || true
  fi
  stop_world
}
trap 'cleanup' EXIT
trap 'exit 130' INT TERM

wait_channels_up() { # count
  for _ in $(seq 1 300); do
    local up
    up="$(curl -fsS "$PURGATORY_DIRECTOR_URL/v1/channels" 2>/dev/null \
      | python3 -c 'import json,sys; print(sum(c["status"] == "up" for c in json.load(sys.stdin)["channels"]))' 2>/dev/null || echo 0)"
    (( up >= $1 )) && return 0
    sleep 0.1
  done
  return 1
}

CHANNEL_LIST=""
for n in $(seq 1 "$CHANNELS"); do
  CHANNEL_LIST+="${CHANNEL_LIST:+,}$n=127.0.0.1:$((5001 + 10 * (n - 1)))"
done
SOAK=("$BIN/purgatory-channel-soak" --channels "$CHANNEL_LIST" --bots "$BOTS"
      --login-prefix "$PREFIX" --hold-min "$HOLD_MIN" --hold-max "$HOLD_MAX")

echo ">> run directory $RUN_DIR"
wait_no_leases 75 || die "character leases are still live in this database; is another world running on it?"
sql -c "$PROVISION_SQL"

"$BIN/purgatory-world-director" >"$RUN_DIR/director.log" 2>&1 &
PIDS+=($!)
for n in $(seq 1 "$CHANNELS"); do
  start_channel "$n"
done
wait_channels_up "$CHANNELS" || die "the channels did not come up; see $RUN_DIR/channel-*.log"
echo ">> world up: director 127.0.0.1:7790, $CHANNELS channels"

if (( $(sql -c "$SOAK_CHARS_SQL" | tail -n 1) < BOTS )); then
  echo ">> warm-up: creating soak characters"
  "${SOAK[@]}" --duration 12s --no-items --out "$RUN_DIR/warmup.json" >"$RUN_DIR/warmup.stdout" 2>&1 || true
  wait_no_leases 30 || die "warm-up characters did not log out"
fi
sql -c "$SEED_SQL"
sql -c "$COUNTS_SQL" >"$RUN_DIR/counts_before.txt"
sql -c "$LEDGER_SQL" >"$RUN_DIR/ledger_before.txt"
echo ">> ledger before: $(wc -l <"$RUN_DIR/ledger_before.txt" | tr -d ' ') live items"

echo ">> soak: $BOTS bots, $DURATION, channels $CHANNEL_LIST"
# A soak.json left by an earlier run in this directory must not pass for this one.
rm -f "$RUN_DIR/soak.json"
"${SOAK[@]}" --duration "$DURATION" --out "$RUN_DIR/soak.json" >"$RUN_DIR/soak.stdout" 2>&1 &
SOAK_PID=$!
HOLDERS_AT_KILL=""
RESTART_AT_S=""
if (( KILL_CHANNEL > 0 )); then
  sleep "$KILL_AT"
  # Exact holder set for the victim channel at kill (ADR-0087 evidence).
  HOLDERS_AT_KILL="$RUN_DIR/holders_at_kill.txt"
  sql -c "SET search_path TO $SCHEMA;
SELECT ('x'||encode(character_id,'hex'))::bit(64)::bigint AS character_id
FROM character_leases
WHERE holder_channel = $KILL_CHANNEL
  AND continuity IN ('live', 'recovering')
ORDER BY 1;" >"$HOLDERS_AT_KILL"
  echo ">> chaos: holders on channel $KILL_CHANNEL at kill:" | tee -a "$RUN_DIR/chaos.txt"
  tee -a "$RUN_DIR/chaos.txt" <"$HOLDERS_AT_KILL"
  victim="${CHANNEL_PIDS[$KILL_CHANNEL]}"
  kill -9 "$victim" 2>/dev/null || true
  wait "$victim" 2>/dev/null || true
  echo ">> chaos: kill -9 channel $KILL_CHANNEL at +${KILL_AT}s" | tee -a "$RUN_DIR/chaos.txt"
  # Channel generation expiry is 60 s; wait past it before reclaiming.
  sleep 67
  start_channel "$KILL_CHANNEL"
  RESTART_AT_S=$((KILL_AT + 67))
  echo ">> chaos: restarted channel $KILL_CHANNEL at +${RESTART_AT_S}s" | tee -a "$RUN_DIR/chaos.txt"
fi
SOAK_EXIT=0
wait "$SOAK_PID" || SOAK_EXIT=$?
SOAK_PID=""
sleep 3
{
  echo "revision=$(git -C "$ROOT" rev-parse HEAD)"
  echo "channels=$CHANNELS"
  echo "bots=$BOTS"
  echo "duration=$DURATION"
  echo "prefix=$PREFIX"
  echo "schema=$SCHEMA"
  for n in $(seq 1 "$CHANNELS"); do
    echo "channel_${n}_pid=${CHANNEL_PIDS[$n]:-}"
  done
} >"$RUN_DIR/h1_evidence.txt"
stop_world
echo ">> world stopped; waiting for leases to clear"
LEASES_CLEAR=1
wait_no_leases 90 || LEASES_CLEAR=0
sql -c "$COUNTS_SQL" >"$RUN_DIR/counts_after.txt"
sql -c "$LEDGER_SQL" >"$RUN_DIR/ledger_after.txt"
sql -c "SET search_path TO $SCHEMA;
SELECT 'lease', owner_login, generation::text, continuity,
       coalesce(holder_channel::text, '-'), coalesce(holder_process_id, '-'),
       coalesce(pending_transfer_id, '-')
FROM character_leases WHERE starts_with(owner_login, '$PREFIX.')
ORDER BY owner_login;
SELECT 'occupancy', owner_login, generation::text, phase, holder_process_id
FROM account_occupancy WHERE starts_with(owner_login, '$PREFIX.')
ORDER BY owner_login;
SELECT 'channel', channel_id::text, generation::text, capacity::text
FROM channel_generations ORDER BY channel_id;
SELECT 'reserved', coalesce(holder_channel::text, '-'), count(*)::text
FROM character_leases
WHERE expires_at > now() AND continuity IN ('live', 'settled')
GROUP BY holder_channel
ORDER BY 1;" >>"$RUN_DIR/h1_evidence.txt"

FAIL=0
# The soak binary exits 0 even with login failures, errors or no transfers at
# all, so soak.json decides. The summary exits 1 on any failure; a missing or
# unreadable soak.json fails the run too.
LEDGER_ITEMS_BEFORE="$(wc -l <"$RUN_DIR/ledger_before.txt" | tr -d ' ')"
python3 - "$RUN_DIR/soak.json" "$KILL_CHANNEL" "$LEDGER_ITEMS_BEFORE" "$KILL_AT" \
  "${HOLDERS_AT_KILL}" "$RUN_DIR/channel-${KILL_CHANNEL}.log" "$RUN_DIR/chaos.txt" \
  "${RESTART_AT_S}" <<'PY' || { echo "SOAK RESULT CHECK FAILED"; FAIL=1; }
import json, re, sys

path, kill_channel, ledger_items = sys.argv[1], int(sys.argv[2]), int(sys.argv[3])
kill_at = int(sys.argv[4])
holders_path = sys.argv[5]
channel_log = sys.argv[6]
chaos_path = sys.argv[7]
restart_arg = sys.argv[8]
try:
    s = json.load(open(path))
    t = s["transfer_ms"]
    errors = sum(s["errors"].values())
    print(f"soak: {s['transfers']} transfers of {s['change_requests']} requests; "
          f"transfer p50 {t['p50']} ms p95 {t['p95']} ms p99 {t['p99']} ms max {t['max']} ms; "
          f"equips accepted {s['equip_accepted']}; refused {s['refused']}; "
          f"TransferFailed {s['transfer_failed_disconnects']}; recoveries {s['recoveries']}; "
          f"login failures {s['login_failures']}; errors {errors}")
except (OSError, ValueError, KeyError, TypeError, AttributeError) as err:
    print(f"soak: no usable summary in {path}: {err!r} (see soak.stdout)")
    sys.exit(1)

problems = []
if s["transfers"] == 0:
    problems.append("no channel change completed")
if s["equip_accepted"] == 0:
    problems.append("no equip was accepted (the item ledger saw no item traffic)")
if ledger_items == 0:
    problems.append("the ledger before the soak is empty (no live items)")

ALLOWED_LOGIN = {"enter_Occupied", "quic_timeout", "quic_failed"}
events = s.get("error_events") or []
xfer_events = s.get("transfer_fail_events") or []
failed_transfers = int(s["change_requests"]) - int(s["transfers"])
GRACE_S = 15

if kill_channel == 0:
    if s["login_failures"] != 0:
        problems.append(f"{s['login_failures']} login failures")
    if errors != 0:
        problems.append(f"errors {s['errors']}")
    if s["transfer_failed_disconnects"] != 0:
        problems.append(f"{s['transfer_failed_disconnects']} TransferFailed disconnects")
    if failed_transfers != 0:
        problems.append(f"{failed_transfers} failed transfers")
    if xfer_events:
        problems.append(f"transfer_fail_events without kill: {xfer_events[:8]!r}")
else:
    # Prefer observed restart from chaos.txt; fall back to script-reported arg.
    restart_s = None
    try:
        chaos = open(chaos_path, encoding="utf-8", errors="replace").read()
    except OSError:
        chaos = ""
    m_restart = re.search(
        rf"restarted channel {kill_channel} at \+(\d+)s", chaos
    )
    if m_restart:
        restart_s = int(m_restart.group(1))
    elif restart_arg.isdigit():
        restart_s = int(restart_arg)
    else:
        problems.append("could not derive observed restart time from chaos.txt")
        restart_s = kill_at + 67

    window_start_ms = kill_at * 1000
    window_end_ms = (restart_s + GRACE_S) * 1000
    print(
        f"chaos window: [{window_start_ms}, {window_end_ms}] ms "
        f"(kill_at={kill_at}s, restart_at={restart_s}s, grace={GRACE_S}s)"
    )

    def outside(ev):
        t_ms = int(ev.get("t_ms", 0))
        return t_ms < window_start_ms or t_ms > window_end_ms

    outside_login = [e for e in events if outside(e)]
    if outside_login:
        problems.append(
            f"{len(outside_login)} error_events outside kill→restart+grace "
            f"window: {outside_login[:8]!r}"
        )
    bad_in = [
        e for e in events
        if not outside(e) and e.get("kind") not in ALLOWED_LOGIN
    ]
    if bad_in:
        problems.append(f"non-allowed errors inside kill window: {bad_in[:8]!r}")

    outside_xfer = [e for e in xfer_events if outside(e)]
    if outside_xfer:
        problems.append(
            f"{len(outside_xfer)} transfer_fail_events outside window: "
            f"{outside_xfer[:8]!r}"
        )
    outside_tfd = [
        e for e in xfer_events
        if outside(e) and e.get("kind") == "transfer_failed_disconnect"
    ]
    if outside_tfd:
        problems.append(
            f"transfer_failed_disconnects outside window: {outside_tfd!r}"
        )
    timed_tfd = sum(
        1 for e in xfer_events if e.get("kind") == "transfer_failed_disconnect"
    )
    if timed_tfd != int(s.get("transfer_failed_disconnects") or 0):
        problems.append(
            f"timed TransferFailed {timed_tfd} != "
            f"transfer_failed_disconnects {s.get('transfer_failed_disconnects')}"
        )

    from collections import Counter
    xfer_kinds = Counter(e.get("kind") for e in xfer_events)
    refused_n = sum(int(v) for v in (s.get("refused") or {}).values())
    # Aggregate identity for the historical 78-vs-79 verbal sum:
    # refused + ticket_failures + connection_lost + no_reply + TransferFailed.
    # The earlier "78" omitted no_reply (was 1), so 67+6+5=78 vs failed=79.
    aggregate = (
        refused_n
        + int(s.get("ticket_failures") or 0)
        + int(s.get("connection_lost") or 0)
        + int(s.get("no_reply") or 0)
        + int(s.get("transfer_failed_disconnects") or 0)
    )
    print(
        f"chaos explain: quic_timeout={s['errors'].get('quic_timeout', 0)} "
        f"quic_failed={s['errors'].get('quic_failed', 0)} "
        f"(dead-channel connects in window); "
        f"enter_Occupied={s['errors'].get('enter_Occupied', 0)} "
        f"(unresolved until claim); "
        f"failed_transfers={failed_transfers}; "
        f"transfer_fail_events={dict(xfer_kinds)}; "
        f"aggregate_parts={aggregate} "
        f"(refused={refused_n}+ticket={s.get('ticket_failures')}"
        f"+connection_lost={s.get('connection_lost')}"
        f"+no_reply={s.get('no_reply')}"
        f"+TransferFailed={s.get('transfer_failed_disconnects')}). "
        f"78-vs-79 gap: no_reply was omitted from the verbal sum."
    )
    if len(xfer_events) != failed_transfers:
        problems.append(
            f"transfer_fail_events {len(xfer_events)} != failed_transfers "
            f"{failed_transfers}"
        )
    # Aggregate may exceed failed_transfers when connection_lost happens
    # outside a ChangeChannel wait; the timed transfer_fail_events are
    # authoritative. When they match, print whether aggregate also matches.
    if aggregate != failed_transfers:
        print(
            f"chaos note: aggregate_parts {aggregate} != failed_transfers "
            f"{failed_transfers} (hold-time connection_lost not a failed transfer)"
        )

    # Auto-settled set must equal holders on the killed channel at kill.
    try:
        at_kill = {
            int(line.strip())
            for line in open(holders_path)
            if line.strip().lstrip("-").isdigit()
        }
    except OSError as err:
        problems.append(f"holders_at_kill missing: {err!r}")
        at_kill = set()
    settled = set()
    try:
        log = open(channel_log, encoding="utf-8", errors="replace").read()
    except OSError as err:
        problems.append(f"channel log missing: {err!r}")
        log = ""
    m = re.search(
        r"auto-settled orphans=(\d+) channel=(\d+) character_ids=\[([^\]]*)\]",
        log,
    )
    if not m:
        problems.append(
            "no ADR-0087 auto-settled character_ids=[...] line in restarted channel log"
        )
    else:
        if int(m.group(2)) != kill_channel:
            problems.append(f"auto-settle channel {m.group(2)} != kill {kill_channel}")
        ids = [x for x in m.group(3).split(",") if x.strip()]
        settled = {int(x) for x in ids}
        if settled != at_kill:
            problems.append(
                f"auto-settled {sorted(settled)} != holders_at_kill {sorted(at_kill)}"
            )
        else:
            print(
                f"chaos auto-settle OK: {len(settled)} ids {sorted(settled)} "
                f"match holders_at_kill on channel {kill_channel}"
            )

for problem in problems:
    print(f"SOAK CHECK: {problem}")
sys.exit(1 if problems else 0)
PY
if ! diff -u "$RUN_DIR/ledger_before.txt" "$RUN_DIR/ledger_after.txt" >"$RUN_DIR/ledger.diff"; then
  echo "LEDGER CHANGED: see $RUN_DIR/ledger.diff"
  FAIL=1
fi
if ! diff -u "$RUN_DIR/counts_before.txt" "$RUN_DIR/counts_after.txt" >"$RUN_DIR/counts.diff"; then
  echo "ITEM COUNTS CHANGED: see $RUN_DIR/counts.diff"
  FAIL=1
fi
(( LEASES_CLEAR )) || { echo "LEASES LEFT after 90 s"; FAIL=1; }
(( SOAK_EXIT == 0 )) || { echo "SOAK EXIT $SOAK_EXIT"; FAIL=1; }
echo "ledger: $(wc -l <"$RUN_DIR/ledger_after.txt" | tr -d ' ') live items after; $(sed 's/ /=/' "$RUN_DIR/counts_after.txt" | tr '\n' ' ')"
if (( FAIL )); then
  echo "PURGATORY channel soak FAILED ($RUN_DIR)"
  exit 1
fi
echo "PURGATORY channel soak OK: 0 items duplicated or lost, 0 leases left ($RUN_DIR)"
