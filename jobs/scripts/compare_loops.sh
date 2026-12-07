#!/usr/bin/env bash
# Compares the toolkit modules of the two loops of jobs/sample_loops.md.
#
# Usage: compare_loops.sh <module of the normal loop> <module of the long loop>
#
# Prints the score of each module with check_toolkit.py, its size, and then
# the differences between the two files. Always exits with 0, because a
# missing or failing module is a result to show, not an error.

set -u

if [ "$#" -ne 2 ]; then
    echo "usage: compare_loops.sh <normal module> <long module>" >&2
    exit 2
fi

checker="$(dirname "$0")/check_toolkit.py"

for label_and_file in "normal loop:$1" "long loop:$2"; do
    label="${label_and_file%%:*}"
    file="${label_and_file#*:}"
    echo "== $label: $file"
    if [ -f "$file" ]; then
        echo "lines: $(wc -l < "$file" | tr -d ' ')"
        python3 "$checker" "$file"
    else
        echo "no file"
    fi
    echo
done

echo "== diff -u $1 $2"
if [ -f "$1" ] && [ -f "$2" ]; then
    diff -u "$1" "$2"
    if [ "$?" -eq 0 ]; then
        echo "The two files are the same."
    fi
else
    echo "One of the files does not exist, so there is no diff."
fi
exit 0
