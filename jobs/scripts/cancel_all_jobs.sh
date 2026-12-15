#!/usr/bin/env bash
# Cancels each pending and running job of the job server.
#
# Usage: cancel_all_jobs.sh [--pending | --running] [--root <dir>]
#
# --pending cancels only the pending jobs, and --running only the running
# jobs. Without them, the script cancels both. --root goes to each
# `atama jobserver` command. Without it, the root is $ATAMA_JOBSERVER_ROOT,
# else ~/.atama/jobserver. $ATAMA sets the atama binary (default: atama).
#
# If a server runs, each cancel only makes the .cancel file (--no-wait),
# and the server cancels all jobs at its next tick. Else each cancel does
# the work itself, and waits for its job.
#
# The exit status is 0 if each cancel worked or no job was there, else 1.
# Needs jq.
set -euo pipefail

atama="${ATAMA:-atama}"
groups='.running + .pending'
root_args=()
while (($#)); do
  case "$1" in
    --pending) groups='.pending' ;;
    --running) groups='.running' ;;
    --root)
      root_args=(--root "${2:?--root needs a directory}")
      shift
      ;;
    *)
      echo "usage: cancel_all_jobs.sh [--pending | --running] [--root <dir>]" >&2
      exit 2
      ;;
  esac
  shift
done

listing="$("$atama" jobserver ${root_args[@]+"${root_args[@]}"} list --json)"
ids="$(jq -r "($groups)[].id" <<<"$listing")"
if [[ -z "$ids" ]]; then
  echo "no job to cancel"
  exit 0
fi

wait_args=()
if [[ "$(jq -r '.server.running' <<<"$listing")" == "true" ]]; then
  wait_args=(--no-wait)
fi

status=0
while IFS= read -r id; do
  "$atama" jobserver ${root_args[@]+"${root_args[@]}"} cancel "$id" ${wait_args[@]+"${wait_args[@]}"} || status=1
done <<<"$ids"
exit "$status"
