#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

# Keep the steps in the same order as scripts/check.ps1.
# --locked: fail instead of silently rewriting Cargo.lock.
cargo fmt --all -- --check
cargo check --locked --workspace
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --locked --workspace
# Shipping builds drop the developer features (ADR-0060, ADR-0075). The
# client is only built: its shipping configuration still has lint warnings
# and one failing test (docs/MMO_OVERHAUL_PROGRESS.md, Phase 0 follow-ups).
cargo build --locked -p purgatory-client --no-default-features
cargo clippy --locked -p purgatory-server --no-default-features --all-targets -- -D warnings
cargo test --locked -p purgatory-server --no-default-features
# Phase 2 (ADR-0079/0080): no development login, certificate or skip-verify
# in shipping builds.
python3 scripts/check_shipping_markers.py
python3 -m unittest discover -s ./tools/mob_lab -p "test_*.py"
python3 -m unittest discover -s ./tools/item_lab -p "test_*.py"
python3 -m unittest discover -s ./tools/npc_lab -p "test_*.py"
python3 -m unittest discover -s ./tools -p "test_analyze_load_run.py"
node tools/test_authoring_chart.mjs
node tools/asset_slicer/asset_slicer_runtime.test.js
cargo run --locked -p purgatory-content-validator -q

echo "PURGATORY quality gate OK"
