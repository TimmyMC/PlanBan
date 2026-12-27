#!/usr/bin/env bash
# Packs a built program and its sample project for a trial.
#
#   pack.sh PROGRAM > trial.tar
set -euo pipefail
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cp "$1" "$work/clabby"
cd "$(dirname "$0")/../.."
tar -c -C "$work" clabby -C "$PWD" docs/examples/tracker.mjs docs/examples/jira .github/ux-trial/sample
