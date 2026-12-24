#!/usr/bin/env bash
# List the mlx-lm models as tables: the models in the Hugging Face cache of
# this machine, and the models of a running mlx_lm.server.
#
# Usage: mlx-list-models.sh [--all] [host]
#   --all  List each model of the cache with safetensors weights, not only
#          the MLX models.
#   host   The mlx_lm.server host, for example 192.168.1.10, mac-mini:8080
#          or https://mlx.example.com. A host without a scheme gets http://
#          and, if it has no port, the port 8080. A full URL stays as it is.
#
# Without a host, the script lists the models of the Hugging Face cache
# (HF_HUB_CACHE, else HF_HOME/hub, else ~/.cache/huggingface/hub). Then it
# lists the models of localhost:8080, if a server answers there. With a
# host, it lists only the models of that server.
#
# A model is an MLX model if its config.json has a "quantization" key, or if
# its name has "mlx" in it.
set -euo pipefail

usage="usage: mlx-list-models.sh [--all] [host]"
all=0
host=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --all) all=1; shift ;;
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

# Prints the models of the mlx_lm.server at <url>. Fails if no server answers.
list_running() {
  local url="$1" models
  models=$(curl -fsS --max-time 3 "$url/v1/models" 2>/dev/null) || return 1
  echo "Running on $url:"
  jq -r '
    ["MODEL","CREATED"],
    (.data[] | [.id, (.created // 0 | if . == 0 then "-" else todate end)])
    | @tsv' <<<"$models" | column -t -s $'\t'
}

if [[ -n "$host" ]]; then
  url=$(server_url "$host")
  if ! list_running "$url"; then
    echo "no mlx_lm.server answers at $url" >&2
    exit 1
  fi
  exit 0
fi

hub="${HF_HUB_CACHE:-${HF_HOME:-$HOME/.cache/huggingface}/hub}"

# Prints the snapshot directory of a repository of the cache: the one that
# refs/main names, else the newest one.
snapshot_of() {
  local repo="$1" ref
  if [[ -f "$repo/refs/main" ]]; then
    ref=$(<"$repo/refs/main")
    if [[ -d "$repo/snapshots/$ref" ]]; then
      echo "$repo/snapshots/$ref"
      return
    fi
  fi
  ls -td "$repo"/snapshots/*/ 2>/dev/null | head -n 1 | sed 's:/$::'
}

rows=""
for repo in "$hub"/models--*; do
  [[ -d "$repo" ]] || continue
  snap=$(snapshot_of "$repo")
  [[ -n "$snap" && -f "$snap/config.json" ]] || continue
  compgen -G "$snap/*.safetensors" >/dev/null || continue

  name="${repo##*/models--}"
  name="${name/--//}"
  row=$(jq -r --arg name "$name" --argjson all "$all" '
    (.quantization // .quantization_config // null) as $q
    | (if .quantization != null or ($name | ascii_downcase | test("mlx"))
       then "mlx" else "hf" end) as $format
    | select($all == 1 or $format == "mlx")
    | [
        $name,
        $format,
        (.model_type // .text_config.model_type // "-"),
        (if $q == null then (.torch_dtype // .text_config.torch_dtype // "-")
         else (($q.bits // "?") | tostring) + "bit" end),
        (.max_position_embeddings // .text_config.max_position_embeddings // "-")
      ]
    | @tsv' "$snap/config.json" 2>/dev/null) || continue
  [[ -n "$row" ]] || continue

  kb=$(du -skL "$snap" 2>/dev/null | cut -f1)
  gb=$(awk -v kb="$kb" 'BEGIN { printf "%.2f", kb * 1024 / 1e9 }')
  rows+=$(awk -F'\t' -v OFS='\t' -v gb="$gb" '{ print $1, gb, $2, $3, $4, $5 }' <<<"$row")$'\n'
done

echo "Downloaded:"
if [[ -z "$rows" ]]; then
  if [[ "$all" == 1 ]]; then
    echo "no models with safetensors weights in $hub"
  else
    echo "no MLX models in $hub (use --all to list each model)"
  fi
else
  {
    printf 'MODEL\tSIZE_GB\tFORMAT\tTYPE\tQUANT\tCONTEXT\n'
    printf '%s' "$rows" | sort -t $'\t' -k1,1
  } | column -t -s $'\t'
fi

echo
if ! list_running "$(server_url localhost)"; then
  echo "Running: no mlx_lm.server answers at localhost:8080"
fi
