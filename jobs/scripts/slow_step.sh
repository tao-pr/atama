#!/usr/bin/env bash
# Simulates a slow step: prints a start line, waits <seconds>, and prints
# a done line. If <label> is `-`, the label is the first line of stdin, so
# that `foreach` can give each run one item.
#
# SLOW_STEP_SECONDS replaces <seconds> of each step, for example 0 for a
# quick run of the whole job.
#
# Usage: slow_step.sh <seconds> <label>
set -euo pipefail

usage="usage: slow_step.sh <seconds> <label>"
seconds="${SLOW_STEP_SECONDS:-${1:?$usage}}"
label="${2:?$usage}"
if [[ "$label" == "-" ]]; then
  IFS= read -r label || true
fi
if ! [[ "$seconds" =~ ^[0-9]+$ ]]; then
  echo "$usage: <seconds> must be a whole number, not \`$seconds\`" >&2
  exit 2
fi

echo "$label: started"
sleep "$seconds"
echo "$label: done after ${seconds}s"
