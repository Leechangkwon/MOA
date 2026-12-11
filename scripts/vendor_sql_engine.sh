#!/usr/bin/env bash
# MOA SQL Workbench self-hosted vendor builder (DuckDB-Wasm + fflate XLSX).
set -euo pipefail
task_root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$task_root/tools/sql-vendor"
if [[ "${1:-}" != "" && "${1:-}" != "--verify" ]]; then
  echo 'Usage: vendor_sql_engine.sh [--verify]' >&2
  exit 2
fi
npm ci --ignore-scripts --no-fund --no-audit >/dev/null
node build.mjs "${1:-}"
