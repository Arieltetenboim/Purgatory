#!/usr/bin/env bash
# Requires: cargo, rustfmt, clippy, python3, node
# Fails on the first failing command. Keep steps in parity with check.ps1.
# HUB_GATE markers are a small stable contract consumed by Developer Hub UI
# (apps/dev_hub/src/ui/gate_pipeline.rs); step ids must match check.ps1.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

gate_step() {
    local id="$1" label="$2"
    shift 2
    echo "HUB_GATE|START|$id|$label"
    echo ">> $*"
    local code=0
    "$@" || code=$?
    if [ "$code" -ne 0 ]; then
        echo "HUB_GATE|FAIL|$id|$label|exit=$code"
        exit "$code"
    fi
    echo "HUB_GATE|PASS|$id|$label"
}

gate_step fmt "Format" cargo fmt --all -- --check
gate_step check "Cargo Check" cargo check --workspace
gate_step clippy "Clippy" cargo clippy --workspace --all-targets --all-features -- -D warnings
gate_step clippy-shipping "Clippy (shipping client)" cargo clippy -p purgatory-client --no-default-features --all-targets -- -D warnings
gate_step tests "Workspace Tests" cargo test --workspace
gate_step mob-lab "Mob Lab Tests" python3 -m unittest discover -s ./tools/mob_lab -p "test_*.py"
gate_step item-lab "Item Lab Tests" python3 -m unittest discover -s ./tools/item_lab -p "test_*.py"
gate_step npc-lab "NPC Lab Tests" python3 -m unittest discover -s ./tools/npc_lab -p "test_*.py"
gate_step load-analysis "Load Analysis Tests" python3 -m unittest discover -s ./tools -p "test_analyze_load_run.py"
gate_step authoring-chart "Shared drop chart" node tools/test_authoring_chart.mjs
gate_step content "Content Validation" cargo run -p purgatory-content-validator -q

echo "HUB_GATE|DONE|quality|Quality Gate"
echo "PURGATORY quality gate OK"
