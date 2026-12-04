#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

if (( $# > 1 )) || [[ ${1:-} != "" && ${1:-} != "--skip-slow" ]]; then
    echo "Usage: bash scripts/check_guardrails.sh [--skip-slow]" >&2
    exit 2
fi

python3 scripts/test_check_english_only.py
python3 scripts/check_english_only.py
