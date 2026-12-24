#!/usr/bin/env bash
# List the llama.cpp models as tables: the GGUF files on this machine, and
# the models of a running llama-server.
#
# Usage: llamacpp-list-models.sh [--dir <path>]... [host]
#   --dir <path>  Also search this directory for GGUF files. You can give
#                 it more than once.
#   host          The llama-server host, for example 192.168.1.10,
#                 gpu-box:8080 or https://llama.example.com. A host without
#                 a scheme gets http:// and, if it has no port, the port
#                 8080. A full URL stays as it is.
#
# Without a host, the script lists the GGUF files of the llama.cpp cache
# (LLAMA_CACHE, else the default cache directory), of the Hugging Face cache
# and of each --dir. Then it lists the models of localhost:8080, if a
# server answers there. With a host, it lists only the models of that server.
set -euo pipefail

usage="usage: llamacpp-list-models.sh [--dir <path>]... [host]"
dirs=()
host=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --dir) dirs+=("${2:?$usage}"); shift 2 ;;
    -h|--help) echo "$usage"; exit 0 ;;
    -*) echo "$usage" >&2; exit 2 ;;
    *) host="$1"; shift ;;
  esac
done

server_url() {
  local h="$1"
  if [[ "$h" != *://* ]]; then
    if [[ "$h" != *:* ]]; then
      h="$h:8080"
    fi
    h="http://$h"
  fi
  echo "${h%/}"
}

# Prints the models of the llama-server at <url>. Fails if no server answers.
list_running() {
  local url="$1" models ctx
  models=$(curl -fsS --max-time 3 "$url/v1/models" 2>/dev/null) || return 1
  ctx=$(curl -fsS --max-time 3 "$url/props" 2>/dev/null \
    | jq -r '.default_generation_settings.n_ctx // empty' 2>/dev/null || true)
  echo "Running on $url:"
  jq -r --arg ctx "${ctx:--}" '
    def gb: if . == null or . == 0 then "-" else (. / 1e9 * 100 | round / 100) end;
    def params: if . == null or . == 0 then "-" else ((. / 1e9 * 10 | round / 10 | tostring) + "B") end;
    ["MODEL","SIZE_GB","PARAMS","CONTEXT","TRAIN_CONTEXT","STATUS"],
    (.data[] | [
      .id,
      (.meta.size | gb),
      (.meta.n_params | params),
      $ctx,
      (.meta.n_ctx_train // "-"),
      (.status.value // "loaded")
    ])
    | @tsv' <<<"$models" | column -t -s $'\t'
}

if [[ -n "$host" ]]; then
  url=$(server_url "$host")
  if ! list_running "$url"; then
    echo "no llama-server answers at $url" >&2
    exit 1
  fi
  exit 0
fi

# The default cache directories of llama.cpp and of Hugging Face.
if [[ -n "${LLAMA_CACHE:-}" ]]; then
  dirs+=("$LLAMA_CACHE")
elif [[ "$(uname)" == "Darwin" ]]; then
  dirs+=("$HOME/Library/Caches/llama.cpp")
else
  dirs+=("${XDG_CACHE_HOME:-$HOME/.cache}/llama.cpp")
fi
dirs+=("${HF_HUB_CACHE:-${HF_HOME:-$HOME/.cache/huggingface}/hub}")

# One line for each GGUF file: <dir> TAB <path> TAB <bytes>.
files=$(
  for dir in "${dirs[@]}"; do
    [[ -d "$dir" ]] || continue
    find -L "$dir" -type f -name '*.gguf' 2>/dev/null | while IFS= read -r f; do
      printf '%s\t%s\t%s\n' "$dir" "$f" "$(wc -c <"$f" | tr -d ' ')"
    done
  done
)

echo "Downloaded:"
if [[ -z "$files" ]]; then
  echo "no GGUF files in ${dirs[*]}"
else
  # A file of the Hugging Face cache gets the name <org>/<repo>:<file>.
  # The parts of a split model (-00001-of-00003.gguf) become one line.
  {
  printf 'MODEL\tSIZE_GB\tQUANT\tPARTS\tTYPE\n'
  awk -F'\t' '
    {
      dir = $1; path = $2; bytes = $3
      name = substr(path, length(dir) + 2)
      if (match(path, /models--[^\/]+--[^\/]+\/snapshots\/[^\/]+\//)) {
        repo = substr(path, RSTART + 8, RLENGTH - 8)
        sub(/\/snapshots\/.*/, "", repo)
        sub(/--/, "/", repo)
        name = repo ":" substr(path, RSTART + RLENGTH)
      }
      part = name
      if (match(name, /-[0-9]+-of-[0-9]+\.gguf$/)) {
        name = substr(name, 1, RSTART - 1) ".gguf"
      }
      if (seen[part]++) next
      if (!(name in size)) order[n++] = name
      size[name] += bytes
      parts[name]++
    }
    END {
      for (i = 0; i < n; i++) {
        name = order[i]
        upper = toupper(name)
        quant = "-"
        if (match(upper, /(IQ[1-4]_[A-Z0-9]+(_[A-Z])?|Q[2-8]_[0-9A-Z]+(_[A-Z])?|BF16|F16|F32|MXFP4)/)) {
          quant = substr(upper, RSTART, RLENGTH)
        }
        type = (upper ~ /MMPROJ/) ? "mmproj" : "model"
        printf "%s\t%.2f\t%s\t%d\t%s\n", name, size[name] / 1e9, quant, parts[name], type
      }
    }' <<<"$files" | sort -t $'\t' -k1,1
  } | column -t -s $'\t'
fi

echo
if ! list_running "$(server_url localhost)"; then
  echo "Running: no llama-server answers at localhost:8080"
fi
