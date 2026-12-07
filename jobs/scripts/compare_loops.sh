#!/usr/bin/env bash
# Compares the results of the two loops of jobs/sample_autonomous_loop_render_html_graphics.md.
#
# Usage: compare_loops.sh <checker> <file of the normal loop> <file of the long loop>
#
# Prints the score of each file with the checker, a Python script such as
# check_spheres_html.py, its size, and then the differences between the two
# files. Always exits with 0, because a missing or failing file is a result
# to show, not an error.

set -u

if [ "$#" -ne 3 ]; then
    echo "usage: compare_loops.sh <checker> <normal file> <long file>" >&2
    exit 2
fi

checker="$1"
shift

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
