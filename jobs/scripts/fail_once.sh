#!/usr/bin/env bash
# Simulates a flaky step: fails the first time, and succeeds after that.
# The file <marker> remembers the first run. Delete it to fail again.
#
# Usage: fail_once.sh <marker>
set -euo pipefail

marker="${1:?usage: fail_once.sh <marker>}"
if [[ -e "$marker" ]]; then
  echo "succeeded, because $marker exists"
  exit 0
fi
mkdir -p "$(dirname "$marker")"
touch "$marker"
echo "failed on purpose at the first run" >&2
exit 1
