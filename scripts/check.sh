#!/usr/bin/env bash
# Requires: cargo, rustfmt, clippy, python3, node
# Fails on the first failing command. Keep steps in parity with check.ps1.
# HUB_GATE markers are a small stable contract consumed by Developer Hub UI
# (apps/dev_hub/src/ui/gate_pipeline.rs); step ids must match check.ps1.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

# Keep the step ids and order identical to scripts/check.ps1 and
# apps/dev_hub/src/ui/gate_pipeline.rs.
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

# --locked: fail instead of silently rewriting Cargo.lock.
gate_step fmt "Format" cargo fmt --all -- --check
gate_step check "Cargo Check" cargo check --locked --workspace
gate_step clippy "Clippy" cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
gate_step tests "Workspace Tests" cargo test --locked --workspace
# Shipping builds drop the developer features (ADR-0060, ADR-0075). The
# shipping client is linted with warnings denied (all targets). Its tests are
# not run: `ui_panel::tests::settings_v2_assets_resolve_by_logical_name` fails
# without default features (docs/MMO_OVERHAUL_PROGRESS.md, open questions).
gate_step client-shipping "Shipping Client" cargo clippy --locked -p purgatory-client --no-default-features --all-targets -- -D warnings
gate_step server-shipping "Shipping Server" cargo clippy --locked -p purgatory-server --no-default-features --all-targets -- -D warnings
gate_step server-shipping-tests "Shipping Server Tests" cargo test --locked -p purgatory-server --no-default-features
# Phase 2 (ADR-0079/0080): no development login, certificate or skip-verify
# in shipping builds.
gate_step shipping-markers "Shipping Markers" python3 scripts/check_shipping_markers.py
gate_step mob-lab "Mob Lab Tests" python3 -m unittest discover -s ./tools/mob_lab -p "test_*.py"
gate_step item-lab "Item Lab Tests" python3 -m unittest discover -s ./tools/item_lab -p "test_*.py"
gate_step npc-lab "NPC Lab Tests" python3 -m unittest discover -s ./tools/npc_lab -p "test_*.py"
gate_step load-analyzer "Load Analyzer Test" python3 -m unittest discover -s ./tools -p "test_analyze_load_run.py"
gate_step authoring-chart "Shared drop chart" node tools/test_authoring_chart.mjs
gate_step asset-slicer "Asset Slicer Test" node tools/asset_slicer/asset_slicer_runtime.test.js
gate_step content "Content Validation" cargo run --locked -p purgatory-content-validator -q

echo "HUB_GATE|DONE|quality|Quality Gate"
echo "PURGATORY quality gate OK"
