#!/usr/bin/env bash
# Channel-change soak with an item ledger (MMO overhaul Phase 3 gate,
# ADR-0081..0083). Reproduces the gate runs in docs/MMO_OVERHAUL_PROGRESS.md.
#
#   scripts/channel_soak.sh --scratch-database [--duration 180s] [--bots 18]
#       [--channels 3] [--hold-min 5s] [--hold-max 9s] [--prefix soak]
#       [--kill-channel N --kill-at SECONDS] [--run-dir DIR] [--no-build]
#       [--debug] [--scenario gate|valid|spam|full|director]
#       [--capacity N] [--restart-director SECONDS]
#
# Steps: build release binaries; start the World Director and N channel
# servers on loopback (channel N on 127.0.0.1:(5001 + 10*(N-1))); add the
# development logins <prefix>.0000.. to dev_users; create their characters
# with a short warm-up run; give every soak character without items three
# live items; record the item ledger; run purgatory-channel-soak; stop the
# world; wait until no character lease is live; record the ledger again.
# With --kill-channel, channel N is force-killed at --kill-at seconds into
# the soak and restarted 67 s later (a killed channel generation stays live
# for 60 s, and a restart before that is refused by design). A normal stop
# creates each process's PURGATORY_SHUTDOWN_FILE and waits for it to exit.
# Force-kill is only the crash path, and only the containment step when that
# file does not stop the process. Containment fails the run.
#
# --scenario valid requires holds of at least 6s (outside the 5s cooldown),
# at least 10 completed transfers, and zero refusals. --scenario spam requires
# holds of at most 4s and at least one cooldown refusal; those refusals are
# the subject of the scenario and are not product failures. Other failures
# still fail it. The default gate is unchanged: one completed transfer and
# zero refusals, including cooldown.
# --scenario cooldown seeds ability 40001 and passes --probe-strike so each
# login asks for the basic strike. Other scenarios leave that probe off:
# soak characters share a spawn, and a strike there changes the health
# snapshot that must stay 12.5.
#
# Each transfer appends one `PURGATORY transfer evidence` line to the channel
# log when the lease row is read (armed, then the outcome). h1_evidence.txt
# keeps those lines plus the final rows. A clean final row is not enough.
#
# Exit 0 only when the soak exited 0, soak.json shows a real run (at least
# one channel change, at least one accepted equip, except --scenario spam),
# the ledger is non-empty and identical before and after, no lease is left,
# and the world stopped because its shutdown files appeared. Without
# --kill-channel, login failures, errors, and TransferFailed must be zero.
# With --kill-channel,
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

win_path() {
  if command -v cygpath >/dev/null 2>&1; then
    cygpath -w "$1"
  else
    printf '%s' "$1"
  fi
}

DURATION=180s
BOTS=18
CHANNELS=3
HOLD_MIN=5s
HOLD_MAX=9s
PREFIX=soak
SCENARIO=gate
CAPACITY=""
RESTART_DIRECTOR=0
DIRECTOR_DOWN=12
DROP_REPLIES=0
AUTH=0
RUNTIME_ROLE_FILE=""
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
    --scenario) SCENARIO="$2"; shift 2 ;;
    --capacity) CAPACITY="$2"; shift 2 ;;
    --restart-director) RESTART_DIRECTOR="$2"; shift 2 ;;
    --director-down) DIRECTOR_DOWN="$2"; shift 2 ;;
    --drop-transfer-replies) DROP_REPLIES="$2"; shift 2 ;;
    --auth) AUTH=1; shift ;;
    --runtime-role-file) RUNTIME_ROLE_FILE="$2"; shift 2 ;;
    --scratch-database) SCRATCH=1; shift ;;
    -h|--help) sed -n '2,52p' "$0"; exit 0 ;;
    *) echo "unknown argument $1" >&2; exit 2 ;;
  esac
done

die() { echo "channel_soak: $*" >&2; exit 2; }
(( SCRATCH )) || die "this writes logins, characters and items into the database; pass --scratch-database for a scratch database"
[[ "$CHANNELS" =~ ^[0-9]+$ ]] && (( CHANNELS >= 2 && CHANNELS <= 9 )) || die "--channels must be 2..9"
[[ "$BOTS" =~ ^[0-9]+$ ]] && (( BOTS >= 1 && BOTS <= 1000 )) || die "--bots must be 1..1000"
[[ "$PREFIX" =~ ^[a-z0-9_]{1,24}$ ]] || die "--prefix must be 1..24 of a-z, 0-9, _"
[[ "$SCENARIO" == gate || "$SCENARIO" == valid || "$SCENARIO" == spam || "$SCENARIO" == full || "$SCENARIO" == director || "$SCENARIO" == orphan || "$SCENARIO" == ambiguous || "$SCENARIO" == cooldown || "$SCENARIO" == slot || "$SCENARIO" == bands || "$SCENARIO" == password ]] || die "--scenario must be gate, valid, spam, full, director, orphan, ambiguous, cooldown, slot, bands, or password"
[[ "$RESTART_DIRECTOR" =~ ^[0-9]+$ ]] || die "--restart-director must be whole seconds"
[[ "$DIRECTOR_DOWN" =~ ^[0-9]+$ ]] || die "--director-down must be whole seconds"
[[ "$DROP_REPLIES" =~ ^[0-9]+$ ]] || die "--drop-transfer-replies must be a count"
if [[ -n "$CAPACITY" ]]; then
  [[ "$CAPACITY" =~ ^[0-9]+$ ]] && (( CAPACITY >= 1 )) || die "--capacity must be a positive number"
fi
if (( KILL_CHANNEL > 0 && RESTART_DIRECTOR > 0 )); then
  die "use only one of --kill-channel and --restart-director"
fi
hold_seconds() {
  local v=$1
  if [[ "$v" =~ ^([0-9]+)s$ ]]; then
    printf '%s' "${BASH_REMATCH[1]}"
  elif [[ "$v" =~ ^([0-9]+)ms$ ]]; then
    printf '0'
  else
    printf ''
  fi
}
if [[ "$SCENARIO" == ambiguous && "$DROP_REPLIES" -lt 1 ]]; then
  die "ambiguous scenario requires --drop-transfer-replies"
fi
if [[ "$SCENARIO" == bands ]]; then
  (( RESTART_DIRECTOR > 0 && DIRECTOR_DOWN >= 125 )) || die "bands scenario requires --restart-director and --director-down of at least 125s"
fi
if [[ "$SCENARIO" == password ]]; then
  (( AUTH == 1 )) || die "password scenario requires --auth"
  [[ -n "$CAPACITY" ]] || die "password scenario requires --capacity"
fi
if (( AUTH && BOTS != 1 )); then
  die "password login in this harness is one account"
fi
if [[ "$SCENARIO" == slot && -z "$CAPACITY" ]]; then
  die "slot scenario requires --capacity"
fi
if [[ "$SCENARIO" == valid || "$SCENARIO" == full || "$SCENARIO" == director || "$SCENARIO" == ambiguous || "$SCENARIO" == cooldown || "$SCENARIO" == bands || "$SCENARIO" == password ]]; then
  hold_min_s="$(hold_seconds "$HOLD_MIN")"
  [[ -n "$hold_min_s" && "$hold_min_s" -ge 6 ]] || die "$SCENARIO scenario requires --hold-min of at least 6s (cooldown is 5s)"
fi
if [[ "$SCENARIO" == full && -z "$CAPACITY" ]]; then
  die "full scenario requires --capacity"
fi
if [[ "$SCENARIO" == spam ]]; then
  hold_max_s="$(hold_seconds "$HOLD_MAX")"
  [[ -n "$hold_max_s" && "$hold_max_s" -le 4 ]] || die "spam scenario requires --hold-max of at most 4s (cooldown is 5s)"
fi
[[ "$KILL_CHANNEL" =~ ^[0-9]+$ ]] && (( KILL_CHANNEL <= CHANNELS )) || die "--kill-channel must be 0..--channels"
[[ "$KILL_AT" =~ ^[0-9]+$ ]] || die "--kill-at must be whole seconds"
[[ -n "${PURGATORY_DATABASE_URL:-}" ]] || die "PURGATORY_DATABASE_URL is required"
[[ -n "${PURGATORY_DEPLOYMENT_ID:-}" ]] || die "PURGATORY_DEPLOYMENT_ID is required"
SCHEMA="${PURGATORY_DATABASE_SCHEMA:-purgatory_game}"
[[ "$SCHEMA" =~ ^[a-z_][a-z0-9_]*$ ]] || die "PURGATORY_DATABASE_SCHEMA must be a lowercase identifier"
export PURGATORY_DATABASE_URL PURGATORY_DEPLOYMENT_ID
export PURGATORY_DATABASE_SCHEMA="$SCHEMA"
SQL_URL="${PURGATORY_SOAK_SQL_URL:-$PURGATORY_DATABASE_URL}"
if [[ -n "$RUNTIME_ROLE_FILE" ]]; then
  if command -v cygpath >/dev/null 2>&1; then
    RUNTIME_ROLE_FILE="$(cygpath -u "$RUNTIME_ROLE_FILE")"
  fi
  [[ -f "$RUNTIME_ROLE_FILE" ]] || die "runtime role file is missing"
  RUNTIME_URL="$(tr -d '[:space:]' <"$RUNTIME_ROLE_FILE")"
  [[ -n "$RUNTIME_URL" ]] || die "runtime role file is empty"
  export PURGATORY_DATABASE_URL="$RUNTIME_URL"
fi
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
    cargo build --release -p purgatory-server -p purgatory-world-director -p purgatory-lobby
    cargo build --release -p purgatory-bot-client --bin purgatory-channel-soak
    if (( AUTH )); then
      cargo build --release -p purgatory-auth
    fi
  else
    cargo build -p purgatory-server -p purgatory-world-director -p purgatory-lobby
    cargo build -p purgatory-bot-client --bin purgatory-channel-soak
    if (( AUTH )); then
      cargo build -p purgatory-auth
    fi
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
LOBBY_KEY="$RUN_DIR/lobby-admission-key.pem"
if [[ ! -f "$LOBBY_KEY" ]]; then
  "$BIN/purgatory-world-director" --generate-key "$(win_path "$LOBBY_KEY")" --key-id l1 >/dev/null
fi
lobby_line="$(PURGATORY_DIRECTOR_SIGNING_KEY_FILE="$(win_path "$LOBBY_KEY")" PURGATORY_DIRECTOR_KEY_ID=l1 "$BIN/purgatory-world-director" --public-key)"
export PURGATORY_LOBBY_PUBLIC_KEYS="${lobby_line#PURGATORY_DIRECTOR_PUBLIC_KEYS=}"
PURGATORY_LOBBY_PUBLIC_KEYS="${PURGATORY_LOBBY_PUBLIC_KEYS//$'\r'/}"
PURGATORY_LOBBY_PUBLIC_KEYS="${PURGATORY_LOBBY_PUBLIC_KEYS//$'\n'/}"
export PURGATORY_LOBBY_PUBLIC_KEYS
[[ -n "$PURGATORY_LOBBY_PUBLIC_KEYS" && "$PURGATORY_LOBBY_PUBLIC_KEYS" != "$lobby_line" ]] || die "lobby admission public key was empty"

sql() { "$PSQL" "$SQL_URL" -v ON_ERROR_STOP=1 -qAt -F' ' "$@"; }

# Ledger queries. The item list ignores location (equip toggles move items).
LEDGER_SQL="SET search_path TO $SCHEMA;
SELECT encode(item_instance_id,'hex')||' '||coalesce(encode(owner_character_id,'hex'),'-')||' '||definition_content_id||' '||quantity
FROM item_instances WHERE state='live' ORDER BY 1;"
HEALTH_SQL="SET search_path TO $SCHEMA;
SELECT owner_login||' '||encode(character_id,'hex')||' '||coalesce(current_health::text,'-')||' '||health_revision::text
FROM characters WHERE starts_with(owner_login, '$PREFIX.') ORDER BY 1;"
COOLDOWN_SQL="SET search_path TO $SCHEMA;
SELECT encode(c.character_id,'hex')||' '||coalesce(k.ability_content_id::text,'-')||' '||coalesce(k.ready_at_unix_ms::text,'-')
FROM characters c
LEFT JOIN character_ability_cooldowns k ON k.character_id = c.character_id
WHERE starts_with(c.owner_login, '$PREFIX.')
ORDER BY c.character_id, k.ability_content_id;"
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
# A dropped warmup connection keeps account occupancy for the disconnect
# recovery window. The measured run must not start while that row is live,
# or its first hello is refused as already connected.
wait_no_occupancy() { # seconds
  local left
  local query="SET search_path TO $SCHEMA; SELECT count(*) FROM account_occupancy WHERE starts_with(owner_login, '$PREFIX.') AND expires_at > clock_timestamp();"
  for _ in $(seq 1 "$1"); do
    left="$(sql -c "$query" | tail -n 1)"
    [[ "$left" == "0" ]] && return 0
    sleep 1
  done
  return 1
}

PIDS=()
CHANNEL_PIDS=()
CHANNEL_STOP=()
DIRECTOR_PID=""
DIRECTOR_STOP=""
GRACEFUL_STOP_OK=1
logged_pid() { # file prefix
  local line
  line="$(grep -E "^$2=[0-9]+$" "$1" 2>/dev/null | tail -n 1 || true)"
  printf '%s' "${line#"$2"=}"
}
force_stop() { # bash pid, windows pid
  local bash_pid=$1 win_pid=$2
  if [[ -n "$win_pid" ]] && command -v taskkill >/dev/null 2>&1; then
    taskkill //F //PID "$win_pid" >/dev/null 2>&1 || true
  fi
  if [[ -n "$bash_pid" ]]; then
    kill -9 "$bash_pid" 2>/dev/null || true
    wait "$bash_pid" 2>/dev/null || true
  fi
}
graceful_wait() { # bash pid, shutdown file
  local pid=$1 file=$2
  : >"$file"
  local _
  for _ in $(seq 1 100); do
    if ! kill -0 "$pid" 2>/dev/null; then
      wait "$pid" 2>/dev/null || true
      return 0
    fi
    sleep 0.2
  done
  return 1
}
start_channel() { # id
  local n=$1 port=$((5001 + 10 * ($1 - 1)))
  local file="$RUN_DIR/shutdown-channel-$n"
  rm -f "$file"
  CHANNEL_STOP[$n]="$file"
  # env(1) parses NAME=value even when the word came from a quoted array.
  # A quoted assignment in front of the binary is a command, not an environment prefix.
  local -a launch=(
    env
    "PURGATORY_CHANNEL_ID=$n"
    "PURGATORY_BIND_ADDR=127.0.0.1:$port"
    "PURGATORY_METRICS_PORT=$((port + 1))"
    "PURGATORY_SHUTDOWN_FILE=$(win_path "$file")"
  )
  if [[ -n "$CAPACITY" ]]; then
    launch+=("PURGATORY_CHANNEL_CAPACITY=$CAPACITY")
  fi
  launch+=("$BIN/purgatory-server")
  "${launch[@]}" >>"$RUN_DIR/channel-$n.log" 2>&1 &
  CHANNEL_PIDS[$n]=$!
  PIDS+=($!)
}
stop_world() {
  local n pid file win failed=0
  for n in $(seq 1 "$CHANNELS"); do
    pid="${CHANNEL_PIDS[$n]:-}"
    file="${CHANNEL_STOP[$n]:-}"
    [[ -n "$pid" && -n "$file" ]] || continue
    if ! graceful_wait "$pid" "$file"; then
      win="$(logged_pid "$RUN_DIR/channel-$n.log" "PURGATORY server pid")"
      echo ">> graceful stop failed for channel $n; containing pid ${win:-$pid}" | tee -a "$RUN_DIR/shutdown.txt"
      force_stop "$pid" "$win"
      failed=1
    fi
  done
  if [[ -n "$DIRECTOR_PID" && -n "$DIRECTOR_STOP" ]]; then
    if ! graceful_wait "$DIRECTOR_PID" "$DIRECTOR_STOP"; then
      win="$(logged_pid "$RUN_DIR/director.log" "PURGATORY director pid")"
      echo ">> graceful stop failed for the director; containing pid ${win:-$DIRECTOR_PID}" | tee -a "$RUN_DIR/shutdown.txt"
      force_stop "$DIRECTOR_PID" "$win"
      failed=1
    fi
  fi
  if [[ -n "${AUTH_PID:-}" && -n "${AUTH_STOP:-}" ]]; then
    if ! graceful_wait "$AUTH_PID" "$AUTH_STOP"; then
      win="$(logged_pid "$RUN_DIR/auth.log" "PURGATORY auth pid")"
      force_stop "$AUTH_PID" "$win"
      failed=1
    fi
  fi
  if [[ -n "${LOBBY_PID:-}" && -n "${LOBBY_STOP:-}" ]]; then
    if ! graceful_wait "$LOBBY_PID" "$LOBBY_STOP"; then
      win="$(logged_pid "$RUN_DIR/lobby.log" "PURGATORY lobby pid")"
      force_stop "$LOBBY_PID" "$win"
      failed=1
    fi
  fi
  if [[ -n "${PROXY_PID:-}" ]]; then
    kill "$PROXY_PID" 2>/dev/null || true
    wait "$PROXY_PID" 2>/dev/null || true
  fi
  if (( failed )); then
    GRACEFUL_STOP_OK=0
  fi
  PIDS=()
  CHANNEL_PIDS=()
  DIRECTOR_PID=""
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
if [[ "$SCENARIO" == cooldown ]]; then
  SOAK+=(--probe-strike)
fi

echo ">> run directory $RUN_DIR"
wait_no_leases 75 || die "character leases are still live in this database; is another world running on it?"
if (( AUTH )); then
  echo ">> password accounts; development users are not inserted"
else
  sql -c "$PROVISION_SQL"
fi

DIRECTOR_STOP="$RUN_DIR/shutdown-director"
rm -f "$DIRECTOR_STOP"
PURGATORY_SHUTDOWN_FILE="$(win_path "$DIRECTOR_STOP")" \
  "$BIN/purgatory-world-director" >"$RUN_DIR/director.log" 2>&1 &
DIRECTOR_PID=$!
PIDS+=($!)
AUTH_PID=""
LOBBY_PID=""
PROXY_PID=""
SESSION_FILE=""
AUTH_URL="http://127.0.0.1:7788"
if (( AUTH )); then
  "$BIN/purgatory-auth" --generate-key "$RUN_DIR/auth-key.pem" >"$RUN_DIR/auth-public.txt"
  public_line="$(grep '^PURGATORY_AUTH_PUBLIC_KEYS=' "$RUN_DIR/auth-public.txt" || true)"
  [[ -n "$public_line" ]] || die "auth did not print a public key"
  export "${public_line?}"
  # The auth process is a Windows binary. An environment path is not rewritten
  # by the shell, so the signing key must be a Windows path.
  export PURGATORY_AUTH_SIGNING_KEY_FILE="$(win_path "$RUN_DIR/auth-key.pem")"
  export PURGATORY_AUTH_BIND="127.0.0.1:7788"
  export PURGATORY_AUTH_DIRECTOR_URL="http://127.0.0.1:7790"
  AUTH_STOP="$RUN_DIR/shutdown-auth"
  rm -f "$AUTH_STOP"
  PURGATORY_SHUTDOWN_FILE="$(win_path "$AUTH_STOP")" \
    "$BIN/purgatory-auth" >"$RUN_DIR/auth.log" 2>&1 &
  AUTH_PID=$!
  PIDS+=($!)
  auth_up=0
  for _ in $(seq 1 50); do
    if curl -fsS "$AUTH_URL/healthz" >/dev/null 2>&1; then
      auth_up=1
      break
    fi
    sleep 0.2
  done
  (( auth_up )) || die "auth did not come up; see $RUN_DIR/auth.log"
  login_password() {
    local name=$1 dest=$2 body code
    body=$(printf '{"username":"%s","password":"soak-pass-10"}' "$name")
    code=$(curl -sS -o "$RUN_DIR/auth-body.json" -w '%{http_code}' -X POST "$AUTH_URL/v1/login" -H 'content-type: application/json' --data "$body" || true)
    [[ "$code" == 200 ]] || die "login $name status ${code:-none}"
    python3 -c 'import json,sys; body=json.load(open(sys.argv[1],encoding="utf-8")); open(sys.argv[2],"w",encoding="utf-8").write(body["session_token"])' \
      "$RUN_DIR/auth-body.json" "$dest"
    rm -f "$RUN_DIR/auth-body.json"
  }
  register_password() {
    local name=$1 dest=$2 body code
    body=$(printf '{"username":"%s","password":"soak-pass-10"}' "$name")
    code=$(curl -sS -o "$RUN_DIR/auth-body.json" -w '%{http_code}' -X POST "$AUTH_URL/v1/register" -H 'content-type: application/json' --data "$body" || true)
    [[ "$code" == 200 || "$code" == 201 || "$code" == 409 ]] || die "register $name status ${code:-none}"
    rm -f "$RUN_DIR/auth-body.json"
    login_password "$name" "$dest"
  }
  for n in $(seq 0 $((BOTS - 1))); do
    register_password "$(printf '%s.%04d' "$PREFIX" "$n")" "$RUN_DIR/session-$n.token"
  done
  SESSION_FILE="$RUN_DIR/session-0.token"
  SOAK+=(--session-token-file "$SESSION_FILE")
  # An environment value is not rewritten by Git Bash. A http:// argument would be.
  export PURGATORY_SOAK_AUTH_URL="$AUTH_URL"
  export PURGATORY_SOAK_PASSWORD="soak-pass-10"
  if [[ "$SCENARIO" == password ]]; then
    register_password "lobby.browser" "$RUN_DIR/lobby.token"
  fi
fi
export PURGATORY_SOAK_LOBBY_URL="http://127.0.0.1:7770"
LOBBY_STOP="$RUN_DIR/shutdown-lobby"
rm -f "$LOBBY_STOP"
PURGATORY_LOBBY_BIND="127.0.0.1:7770" \
PURGATORY_LOBBY_SIGNING_KEY_FILE="$(win_path "$LOBBY_KEY")" \
PURGATORY_LOBBY_KEY_ID="l1" \
PURGATORY_DIRECTOR_URL="http://127.0.0.1:7790" \
PURGATORY_SHUTDOWN_FILE="$(win_path "$LOBBY_STOP")" \
  env -u PURGATORY_DIRECTOR_SERVICE_TOKEN -u PURGATORY_DIRECTOR_SIGNING_KEY_FILE -u PURGATORY_DIRECTOR_SIGNING_KEY \
  "$BIN/purgatory-lobby" >"$RUN_DIR/lobby.log" 2>&1 &
LOBBY_PID=$!
PIDS+=($!)
lobby_up=0
for _ in $(seq 1 50); do
  if curl -fsS "http://127.0.0.1:7770/health" >/dev/null 2>&1; then
    lobby_up=1
    break
  fi
  sleep 0.2
done
(( lobby_up )) || die "lobby did not come up; see $RUN_DIR/lobby.log"
if (( DROP_REPLIES > 0 )); then
  rm -f "$RUN_DIR/drop.armed"
  python3 "$ROOT/scripts/h1_director_drop.py" 127.0.0.1 7789 127.0.0.1 7790 "$DROP_REPLIES" "$RUN_DIR/drop.armed" \
    >"$RUN_DIR/director-drop.log" 2>&1 &
  PROXY_PID=$!
  PIDS+=($!)
  export PURGATORY_DIRECTOR_URL="http://127.0.0.1:7789"
  sleep 0.3
fi
for n in $(seq 1 "$CHANNELS"); do
  start_channel "$n"
done
wait_channels_up "$CHANNELS" || die "the channels did not come up; see $RUN_DIR/channel-*.log"
echo ">> world up: director 127.0.0.1:7790, $CHANNELS channels"

if (( $(sql -c "$SOAK_CHARS_SQL" | tail -n 1) < BOTS )); then
  echo ">> warm-up: creating soak characters"
  "${SOAK[@]}" --duration 12s --no-items --out "$RUN_DIR/warmup.json" >"$RUN_DIR/warmup.stdout" 2>&1 || true
  wait_no_leases 30 || die "warm-up characters did not log out"
  wait_no_occupancy 60 || die "warm-up account occupancy did not clear"
fi
# Warm-up logout revokes a password session. The measured run needs a live token.
if (( AUTH )); then
  for n in $(seq 0 $((BOTS - 1))); do
    login_password "$(printf '%s.%04d' "$PREFIX" "$n")" "$RUN_DIR/session-$n.token"
  done
fi
sql -c "$SEED_SQL"
sql -c "$COUNTS_SQL" >"$RUN_DIR/counts_before.txt"
sql -c "$LEDGER_SQL" >"$RUN_DIR/ledger_before.txt"
echo ">> ledger before: $(wc -l <"$RUN_DIR/ledger_before.txt" | tr -d ' ') live items"
sql -c "SET search_path TO $SCHEMA;
UPDATE characters SET current_health = 12.5, health_revision = 1
WHERE starts_with(owner_login, '$PREFIX.');"
sql -c "$HEALTH_SQL" >"$RUN_DIR/health_before.txt"
if [[ "$SCENARIO" == cooldown ]]; then
  sql -c "SET search_path TO $SCHEMA;
INSERT INTO character_ability_cooldowns (character_id, ability_content_id, ready_at_unix_ms)
SELECT character_id, 40001, (extract(epoch FROM clock_timestamp()) * 1000)::bigint + 120000
FROM characters WHERE starts_with(owner_login, '$PREFIX.')
ON CONFLICT (character_id, ability_content_id)
DO UPDATE SET ready_at_unix_ms = EXCLUDED.ready_at_unix_ms;"
fi
sql -c "$COOLDOWN_SQL" >"$RUN_DIR/cooldown_before.txt"
if (( DROP_REPLIES > 0 )); then
  : >"$RUN_DIR/drop.armed"
fi
# Evidence written before this point is warm-up. The measured check reads
# only the bytes appended after this offset.
for n in $(seq 1 "$CHANNELS"); do
  wc -c <"$RUN_DIR/channel-$n.log" >"$RUN_DIR/channel-$n.offset"
done

echo ">> soak: $BOTS bots, $DURATION, channels $CHANNEL_LIST"
# A soak.json left by an earlier run in this directory must not pass for this one.
rm -f "$RUN_DIR/soak.json"
"${SOAK[@]}" --duration "$DURATION" --out "$RUN_DIR/soak.json" >"$RUN_DIR/soak.stdout" 2>&1 &
SOAK_PID=$!
RENEW_PID=""
if [[ "$SCENARIO" == bands ]]; then
  : >"$RUN_DIR/renewals.txt"
  (
    for _ in $(seq 1 14); do
      sql -c "SET search_path TO $SCHEMA;
SELECT generation::text || ' ' || extract(epoch FROM expires_at)::text
FROM character_leases
WHERE starts_with(owner_login, '$PREFIX.') AND expires_at > clock_timestamp()
ORDER BY 1;" >>"$RUN_DIR/renewals.txt" || true
      echo "---" >>"$RUN_DIR/renewals.txt"
      sleep 12
    done
  ) &
  RENEW_PID=$!
fi
if [[ "$SCENARIO" == password ]]; then
  python3 - "$RUN_DIR/lobby.token" "$RUN_DIR/lobby.txt" <<'PY' || die "lobby directory check failed"
import json, sys, time, urllib.request
token = open(sys.argv[1], encoding="utf-8").read().strip()
out = sys.argv[2]
body = json.dumps({"kind": "account", "token": token}).encode()
deadline = time.time() + 25
last = "lobby did not open"
while time.time() < deadline:
    try:
        request = urllib.request.Request(
            "http://127.0.0.1:7770/v1/sessions",
            data=body,
            headers={"content-type": "application/json"},
            method="POST",
        )
        with urllib.request.urlopen(request, timeout=3) as response:
            opened = json.load(response)
        session = opened["session_id"]
        generation = opened["generation"]
        directory_url = "http://127.0.0.1:7770/v1/sessions/{}/directory?generation={}".format(session, generation)
        with urllib.request.urlopen(directory_url, timeout=3) as response:
            directory = json.load(response)
        channels = directory.get("channels") or []
        full = [channel for channel in channels if channel.get("status") == "full"]
        if full and int(full[0].get("players") or 0) >= 1:
            with urllib.request.urlopen(directory_url, timeout=3) as response:
                again = json.load(response)
            open(out, "w", encoding="utf-8").write(
                "full_channels={} players={} still_open={}\n".format(
                    len(full), full[0].get("players"), again.get("directory")
                )
            )
            sys.exit(0)
        last = "directory has no full channel yet"
    except Exception as err:
        last = str(err)
    time.sleep(1)
open(out, "w", encoding="utf-8").write("FAIL {}\n".format(last))
sys.exit(1)
PY
fi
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
  victim_win="$(logged_pid "$RUN_DIR/channel-$KILL_CHANNEL.log" "PURGATORY server pid")"
  # Crash path only. This does not create the shutdown file, so the channel
  # generation stays fenced until it expires.
  force_stop "$victim" "$victim_win"
  echo ">> chaos: force-killed channel $KILL_CHANNEL winpid=${victim_win:-unknown} at +${KILL_AT}s" | tee -a "$RUN_DIR/chaos.txt"
  # Channel generation expiry is 60 s; wait past it before reclaiming.
  sleep 67
  start_channel "$KILL_CHANNEL"
  RESTART_AT_S=$((KILL_AT + 67))
  echo ">> chaos: restarted channel $KILL_CHANNEL at +${RESTART_AT_S}s" | tee -a "$RUN_DIR/chaos.txt"
fi
if (( RESTART_DIRECTOR > 0 )); then
  sleep "$RESTART_DIRECTOR"
  director_win="$(logged_pid "$RUN_DIR/director.log" "PURGATORY director pid")"
  echo ">> chaos: force-stop director at +${RESTART_DIRECTOR}s winpid=${director_win:-unknown}" | tee -a "$RUN_DIR/chaos.txt"
  force_stop "$DIRECTOR_PID" "$director_win"
  # Stay down long enough for the requested grace bands, then start again.
  sleep "$DIRECTOR_DOWN"
  rm -f "$DIRECTOR_STOP"
  PURGATORY_SHUTDOWN_FILE="$(win_path "$DIRECTOR_STOP")" \
    "$BIN/purgatory-world-director" >>"$RUN_DIR/director.log" 2>&1 &
  DIRECTOR_PID=$!
  PIDS+=($!)
  director_back=0
  for _ in $(seq 1 50); do
    if curl -fsS "$PURGATORY_DIRECTOR_URL/v1/channels" >/dev/null 2>&1; then
      director_back=1
      break
    fi
    sleep 0.2
  done
  if (( director_back )); then
    echo ">> chaos: director restarted at +$((RESTART_DIRECTOR + DIRECTOR_DOWN))s" | tee -a "$RUN_DIR/chaos.txt"
  else
    echo ">> chaos: director did not return" | tee -a "$RUN_DIR/chaos.txt"
  fi
fi
SOAK_EXIT=0
wait "$SOAK_PID" || SOAK_EXIT=$?
SOAK_PID=""
if [[ -n "$RENEW_PID" ]]; then
  kill "$RENEW_PID" 2>/dev/null || true
  wait "$RENEW_PID" 2>/dev/null || true
fi
sleep 3
{
  echo "revision=$(git -C "$ROOT" rev-parse HEAD)"
  echo "scenario=$SCENARIO"
  echo "channels=$CHANNELS"
  echo "bots=$BOTS"
  echo "duration=$DURATION"
  echo "hold_min=$HOLD_MIN"
  echo "hold_max=$HOLD_MAX"
  echo "prefix=$PREFIX"
  echo "schema=$SCHEMA"
  echo "director_pid=${DIRECTOR_PID:-}"
  echo "director_winpid=$(logged_pid "$RUN_DIR/director.log" "PURGATORY director pid")"
  for n in $(seq 1 "$CHANNELS"); do
    echo "channel_${n}_pid=${CHANNEL_PIDS[$n]:-}"
    echo "channel_${n}_winpid=$(logged_pid "$RUN_DIR/channel-$n.log" "PURGATORY server pid")"
  done
} >"$RUN_DIR/h1_evidence.txt"
stop_world
if (( GRACEFUL_STOP_OK )); then
  echo "shutdown=graceful" >>"$RUN_DIR/h1_evidence.txt"
else
  echo "shutdown=contained" >>"$RUN_DIR/h1_evidence.txt"
  echo ">> graceful shutdown failed; contained leftover processes and waiting out the generation fence"
  sleep 67
fi
echo ">> world stopped; waiting for leases to clear"
LEASES_CLEAR=1
wait_no_leases 90 || LEASES_CLEAR=0
sql -c "$COUNTS_SQL" >"$RUN_DIR/counts_after.txt"
sql -c "$LEDGER_SQL" >"$RUN_DIR/ledger_after.txt"
sql -c "$HEALTH_SQL" >"$RUN_DIR/health_after.txt"
sql -c "$COOLDOWN_SQL" >"$RUN_DIR/cooldown_after.txt"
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
for n in $(seq 1 "$CHANNELS"); do
  offset="$(tr -d '[:space:]' <"$RUN_DIR/channel-$n.offset")"
  tail -c +$((offset + 1)) "$RUN_DIR/channel-$n.log" \
    | grep '^PURGATORY transfer evidence ' || true
done >>"$RUN_DIR/h1_evidence.txt"

FAIL=0
# The soak binary exits 0 even with login failures, errors or no transfers at
# all, so soak.json decides. The summary exits 1 on any failure; a missing or
# unreadable soak.json fails the run too.
LEDGER_ITEMS_BEFORE="$(wc -l <"$RUN_DIR/ledger_before.txt" | tr -d ' ')"
python3 - "$RUN_DIR/soak.json" "$KILL_CHANNEL" "$LEDGER_ITEMS_BEFORE" "$KILL_AT" \
  "${HOLDERS_AT_KILL}" "$RUN_DIR/channel-${KILL_CHANNEL}.log" "$RUN_DIR/chaos.txt" \
  "${RESTART_AT_S}" "$SCENARIO" "$RUN_DIR/h1_evidence.txt" \
  "$RESTART_DIRECTOR" "$ROOT/scripts/h1_evidence_rules.py" "$DIRECTOR_DOWN" <<'PY' || { echo "SOAK RESULT CHECK FAILED"; FAIL=1; }
import importlib.util
import json, os, re, sys

path, kill_channel, ledger_items = sys.argv[1], int(sys.argv[2]), int(sys.argv[3])
kill_at = int(sys.argv[4])
holders_path = sys.argv[5]
channel_log = sys.argv[6]
chaos_path = sys.argv[7]
restart_arg = sys.argv[8]
scenario = sys.argv[9]
evidence_path = sys.argv[10]
director_at = int(sys.argv[11]) if sys.argv[11].isdigit() else 0
rules_path = sys.argv[12]
director_down = int(sys.argv[13]) if sys.argv[13].isdigit() else 12
try:
    s = json.load(open(path))
    t = s["transfer_ms"]
    errors = sum(s["errors"].values())
    print(f"soak scenario {scenario}: {s['transfers']} transfers of {s['change_requests']} requests; "
          f"transfer p50 {t['p50']} ms p95 {t['p95']} ms p99 {t['p99']} ms max {t['max']} ms; "
          f"equips accepted {s['equip_accepted']}; refused {s['refused']}; "
          f"TransferFailed {s['transfer_failed_disconnects']}; recoveries {s['recoveries']}; "
          f"login failures {s['login_failures']}; errors {errors}")
except (OSError, ValueError, KeyError, TypeError, AttributeError) as err:
    print(f"soak: no usable summary in {path}: {err!r} (see soak.stdout)")
    sys.exit(1)

problems = []
if scenario not in ("spam", "full", "slot") and s["transfers"] == 0:
    problems.append("no channel change completed")
if scenario not in ("spam", "orphan") and s["equip_accepted"] == 0:
    problems.append("no equip was accepted (the item ledger saw no item traffic)")
if ledger_items == 0:
    problems.append("the ledger before the soak is empty (no live items)")

# A killed process does not release its account occupancy. Reconnects during
# that fence are refused as already connected; that is the fence, and it is
# allowed only inside the kill window below.
ALLOWED_LOGIN = {
    "enter_Occupied",
    "lobby_409",
    "quic_timeout",
    "quic_failed",
    "hello_already connected",
}
events = s.get("error_events") or []
xfer_events = s.get("transfer_fail_events") or []
failed_transfers = int(s["change_requests"]) - int(s["transfers"])
GRACE_S = 15

if kill_channel == 0 and scenario == "spam":
    cooldown = int((s.get("refused") or {}).get("cooldown", 0))
    if cooldown < 1:
        problems.append("spam scenario produced no cooldown refusal")
    other_failures = [e for e in xfer_events if e.get("kind") != "refused_cooldown"]
    if other_failures:
        problems.append(
            f"spam scenario had non-cooldown transfer failures: {other_failures[:8]!r}"
        )
    if s["login_failures"] != 0:
        problems.append(f"{s['login_failures']} login failures")
    if errors != 0:
        problems.append(f"errors {s['errors']}")
    if s["transfer_failed_disconnects"] != 0:
        problems.append(f"{s['transfer_failed_disconnects']} TransferFailed disconnects")
elif kill_channel == 0 and scenario == "full":
    full = int((s.get("refused") or {}).get("channel full", 0))
    if full < 1:
        problems.append("full scenario produced no channel-full refusal")
    other_failures = [e for e in xfer_events if e.get("kind") != "refused_channel full"]
    if other_failures:
        problems.append(
            f"full scenario had a refusal other than channel full: {other_failures[:8]!r}"
        )
    if s["login_failures"] != 0:
        problems.append(f"{s['login_failures']} login failures")
    if errors != 0:
        problems.append(f"errors {s['errors']}")
    if s["transfer_failed_disconnects"] != 0:
        problems.append(f"{s['transfer_failed_disconnects']} TransferFailed disconnects")
elif kill_channel == 0 and scenario == "ambiguous":
    if int(s.get("transfer_failed_disconnects") or 0) < 1:
        problems.append("ambiguous scenario produced no TransferFailed disconnect")
    if int(s.get("recoveries") or 0) < 1:
        problems.append("ambiguous scenario did not log in again after the lost reply")
    allowed_login = {
        "enter_Occupied",
        "enter_GameplayEnterFailure",
        "lobby_409",
        "lobby_401",
        "auth_409",
        "hello_unauthenticated",
    }
    bad_login = [e for e in events if e.get("kind") not in allowed_login]
    if bad_login:
        problems.append(f"ambiguous scenario had an unexpected login failure: {bad_login[:8]!r}")
    bad_xfer = [
        e for e in xfer_events
        if e.get("kind") not in {"transfer_failed_disconnect", "connection_lost", "no_reply"}
    ]
    if bad_xfer:
        problems.append(f"ambiguous scenario had an unexpected transfer failure: {bad_xfer[:8]!r}")
    if errors != 0 and bad_login:
        pass
elif kill_channel == 0 and scenario == "cooldown":
    if int(s.get("ability_on_cooldown") or 0) < 2:
        problems.append(
            f"cooldown scenario saw {s.get('ability_on_cooldown')} OnCooldown replies; need one before and one after transfer"
        )
    if int(s.get("ability_accepted") or 0) != 0:
        problems.append("cooldown scenario accepted the basic strike while it was seeded")
    if int(s.get("ability_other") or 0) != 0:
        problems.append(f"cooldown scenario had a non-cooldown ability result: {s.get('ability_other')}")
    if s["login_failures"] != 0:
        problems.append(f"{s['login_failures']} login failures")
    if errors != 0:
        problems.append(f"errors {s['errors']}")
    if s["transfer_failed_disconnects"] != 0:
        problems.append(f"{s['transfer_failed_disconnects']} TransferFailed disconnects")
    if failed_transfers != 0:
        problems.append(f"{failed_transfers} failed transfers")
    if xfer_events:
        problems.append(f"transfer_fail_events: {xfer_events[:8]!r}")
elif kill_channel == 0 and scenario == "slot":
    occupied = [e for e in events if e.get("kind") in ("enter_Occupied", "lobby_409")]
    if not occupied:
        problems.append("slot scenario had no full-channel admission refusal")
    other_login = [e for e in events if e.get("kind") not in ("enter_Occupied", "lobby_409")]
    if other_login:
        problems.append(f"slot scenario had a login failure other than a full channel: {other_login[:8]!r}")
    full_log = any(e.get("kind") == "lobby_409" for e in occupied)
    run_dir = os.path.dirname(evidence_path)
    try:
        for name in os.listdir(run_dir):
            if name.startswith("channel-") and name.endswith(".log"):
                text = open(os.path.join(run_dir, name), encoding="utf-8", errors="replace").read()
                if "admit refused because the channel is full" in text:
                    full_log = True
    except OSError as err:
        problems.append(f"could not read channel logs: {err!r}")
    if not full_log:
        problems.append("slot scenario did not log a full-channel admission refusal")
    if int(s.get("logins") or 0) < 2:
        problems.append("slot scenario did not admit two characters")
elif kill_channel == 0 and scenario == "password":
    if s["login_failures"] != 0:
        problems.append(f"{s['login_failures']} login failures")
    if errors != 0:
        problems.append(f"errors {s['errors']}")
    if s["transfer_failed_disconnects"] != 0:
        problems.append(f"{s['transfer_failed_disconnects']} TransferFailed disconnects")
    if failed_transfers != 0:
        problems.append(f"{failed_transfers} failed transfers")
    if xfer_events:
        problems.append(f"transfer_fail_events: {xfer_events[:8]!r}")
    lobby_path = os.path.join(os.path.dirname(evidence_path), "lobby.txt")
    try:
        lobby_text = open(lobby_path, encoding="utf-8").read()
    except OSError as err:
        lobby_text = ""
        problems.append(f"lobby evidence missing: {err!r}")
    if "still_open=ok" not in lobby_text or "FAIL" in lobby_text:
        problems.append(f"lobby browsers did not stay on a full channel: {lobby_text.strip()!r}")
elif kill_channel == 0 and scenario in ("director", "bands"):
    if director_at <= 0:
        problems.append("director scenario requires --restart-director")
    try:
        chaos = open(chaos_path, encoding="utf-8", errors="replace").read()
    except OSError:
        chaos = ""
    if "director restarted at +" not in chaos:
        problems.append("the director did not come back")
    notice = False
    run_dir = os.path.dirname(evidence_path)
    try:
        for name in os.listdir(run_dir):
            if not (name.startswith("channel-") and name.endswith(".log")):
                continue
            text = open(os.path.join(run_dir, name), encoding="utf-8", errors="replace").read()
            if "band=notice" in text:
                notice = True
    except OSError as err:
        problems.append(f"could not read channel logs for the grace band: {err!r}")
    if not notice:
        problems.append("director outage did not reach the notice grace band")
    if scenario == "bands":
        degraded = sustained = False
        try:
            for name in os.listdir(run_dir):
                if not (name.startswith("channel-") and name.endswith(".log")):
                    continue
                text = open(os.path.join(run_dir, name), encoding="utf-8", errors="replace").read()
                degraded = degraded or "band=degraded" in text
                sustained = sustained or "band=sustained" in text
        except OSError:
            pass
        if not degraded:
            problems.append("director outage did not reach the degraded grace band")
        if not sustained:
            problems.append("director outage did not reach the sustained grace band")
        renewals = os.path.join(run_dir, "renewals.txt")
        try:
            samples = []
            for line in open(renewals, encoding="utf-8", errors="replace"):
                parts = line.split()
                if len(parts) == 2:
                    samples.append((int(float(parts[0])), float(parts[1])))
        except (OSError, ValueError):
            samples = []
        extensions = 0
        for previous, current in zip(samples, samples[1:]):
            if current[0] == previous[0] and current[1] >= previous[1] + 5:
                extensions += 1
        if extensions < 3:
            problems.append(f"lease expiry moved forward {extensions} times; need at least 3 renewals")
    window_start = director_at * 1000
    window_end = (director_at + director_down + 20) * 1000
    allowed_kinds = {
        "refused_director unavailable",
        "refused_channel down",
        "refused_unavailable",
        "connection_lost",
        "no_reply",
        "transfer_failed_disconnect",
    }

    def outside_director(ev):
        t_ms = int(ev.get("t_ms", 0))
        return t_ms < window_start or t_ms > window_end

    outside_xfer = [e for e in xfer_events if outside_director(e)]
    if outside_xfer:
        problems.append(
            f"transfer failures outside the director window: {outside_xfer[:8]!r}"
        )
    bad_inside = [
        e for e in xfer_events
        if not outside_director(e) and e.get("kind") not in allowed_kinds
    ]
    if bad_inside:
        problems.append(
            f"non-director failures inside the outage window: {bad_inside[:8]!r}"
        )
    outside_login = [e for e in events if outside_director(e)]
    if outside_login:
        problems.append(
            f"login errors outside the director window: {outside_login[:8]!r}"
        )
elif kill_channel == 0:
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
    if scenario == "valid" and int(s["transfers"]) < 10:
        problems.append(
            f"valid scenario completed {s['transfers']} transfers; need at least 10"
        )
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
            if scenario == "orphan" and not settled:
                problems.append("orphan scenario killed a channel that held no character")

def evidence_fields(line):
    fields = {}
    for part in line.split():
        if "=" in part:
            key, value = part.split("=", 1)
            fields[key] = value
    return fields

def check_evidence():
    try:
        lines = open(evidence_path, encoding="utf-8", errors="replace").read().splitlines()
    except OSError as err:
        problems.append(f"h1 evidence missing: {err!r}")
        return
    shutdown = ""
    events = []
    for line in lines:
        if line.startswith("shutdown="):
            shutdown = line.split("=", 1)[1].strip()
        elif line.startswith("PURGATORY transfer evidence "):
            events.append(evidence_fields(line))
    if shutdown != "graceful":
        problems.append(
            f"process shutdown was {shutdown or 'missing'}; graceful stop did not finish"
        )
    moved = 0
    for ev in events:
        if "read_failed" in ev:
            problems.append(f"evidence read failed: {ev.get('read_failed')}")
            continue
        outcome = ev.get("outcome")
        rows = ev.get("rows")
        live = ev.get("live_rows")
        pending = ev.get("pending")
        holder = ev.get("holder_channel")
        continuity = ev.get("continuity")
        if None in (outcome, rows, live, pending, holder, continuity):
            problems.append(f"incomplete evidence: {ev}")
            continue
        if int(rows) > 1 or int(live) > 1:
            problems.append(f"dual ownership: {ev}")
            continue
        if outcome == "armed":
            if rows != "1" or live != "1" or continuity != "live":
                problems.append(f"armed row is not one live lease: {ev}")
            if pending != ev.get("transfer_id"):
                problems.append(f"armed pending id mismatch: {ev}")
            if holder != ev.get("source_channel"):
                problems.append(f"armed holder is not the source: {ev}")
        elif outcome in ("moved", "moved_unstopped"):
            moved += 1
            if rows != "1" or pending != "-":
                problems.append(f"moved row is not one cleared lease: {ev}")
            if holder != ev.get("target_channel"):
                problems.append(f"moved holder is not the target: {ev}")
            if continuity == "settled" and live != "0":
                problems.append(f"settled move still counts a live row: {ev}")
            elif continuity == "live" and live != "1":
                problems.append(f"live move does not count one live row: {ev}")
            elif continuity not in ("settled", "live"):
                problems.append(f"moved continuity {continuity}: {ev}")
        elif outcome == "still_held":
            if rows != "1" or live != "1" or pending != "-" or holder != ev.get("source_channel"):
                problems.append(f"still_held is not one live source lease: {ev}")
        elif outcome in ("lost", "begin_lost"):
            if int(rows) > 1 or int(live) > 1:
                problems.append(f"lost row is not exclusive: {ev}")
        else:
            problems.append(f"unknown evidence outcome {outcome}")
    spec = importlib.util.spec_from_file_location("h1_evidence_rules", rules_path)
    rules = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(rules)
    problems.extend(rules.correlate(events, scenario, int(s["transfers"])))
    if scenario == "ambiguous":
        problems.extend(rules.ambiguous(events))
    print(f"evidence: {len(events)} measured rows, {moved} moved, shutdown={shutdown or 'missing'}")

check_evidence()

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
if ! grep -q '12.5' "$RUN_DIR/health_before.txt"; then
  echo "HEALTH SEED MISSING: the soak characters did not start at 12.5"
  FAIL=1
fi
if ! diff -u "$RUN_DIR/health_before.txt" "$RUN_DIR/health_after.txt" >"$RUN_DIR/health.diff"; then
  echo "HEALTH CHANGED: see $RUN_DIR/health.diff"
  FAIL=1
fi
if [[ "$SCENARIO" == cooldown ]]; then
  python3 - "$RUN_DIR/cooldown_before.txt" "$RUN_DIR/cooldown_after.txt" "$ROOT/scripts/h1_evidence_rules.py" <<'PY' || { echo "COOLDOWN CONTINUITY FAILED"; FAIL=1; }
import importlib.util, sys, time
spec = importlib.util.spec_from_file_location("h1_evidence_rules", sys.argv[3])
rules = importlib.util.module_from_spec(spec)
spec.loader.exec_module(rules)
before = open(sys.argv[1], encoding="utf-8").read()
after = open(sys.argv[2], encoding="utf-8").read()
problems = rules.cooldown_continuity(before, after, int(time.time() * 1000))
if problems:
    print("\n".join(problems))
    sys.exit(1)
print("cooldown continuity: seeded ability stayed active and its deadline was rewritten")
PY
else
  if ! diff -u "$RUN_DIR/cooldown_before.txt" "$RUN_DIR/cooldown_after.txt" >"$RUN_DIR/cooldown.diff"; then
    echo "COOLDOWNS CHANGED: see $RUN_DIR/cooldown.diff"
    FAIL=1
  fi
fi
(( LEASES_CLEAR )) || { echo "LEASES LEFT after 90 s"; FAIL=1; }
(( SOAK_EXIT == 0 )) || { echo "SOAK EXIT $SOAK_EXIT"; FAIL=1; }
echo "ledger: $(wc -l <"$RUN_DIR/ledger_after.txt" | tr -d ' ') live items after; $(sed 's/ /=/' "$RUN_DIR/counts_after.txt" | tr '\n' ' ')"
if (( FAIL )); then
  echo "PURGATORY channel soak FAILED ($RUN_DIR)"
  exit 1
fi
echo "PURGATORY channel soak OK: 0 items duplicated or lost, 0 leases left ($RUN_DIR)"
