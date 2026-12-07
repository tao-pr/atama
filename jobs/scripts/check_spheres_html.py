#!/usr/bin/env python3
"""Checks the HTML file of jobs/sample_autonomous_loop_render_html_graphics.md.

Usage: check_spheres_html.py <path of the HTML file>

Reads the file and runs a fixed list of static checks: one self-contained
HTML file, no external files, no images, no plug-ins, and signs of a
rotating 3D scene with axes and random spheres. If `node` is installed, it
also makes sure that each inline script has valid syntax.

Prints "passed <n> of <total>" and the first failures. Exits with 0 if all
checks pass, else with 1. The output has no times and no temporary paths,
so that two runs with the same failures print the same text.
"""

import os
import re
import shutil
import subprocess
import sys
import tempfile

MAX_SHOWN = 3

# The XML namespaces of inline SVG are URLs, but they load nothing.
NAMESPACE_URL = re.compile(r"https?://www\.w3\.org/[\w/.#-]*", re.IGNORECASE)

SCRIPT = re.compile(r"<script\b([^>]*)>(.*?)</script\s*>", re.IGNORECASE | re.DOTALL)

IMAGE_EXTENSIONS = r"\.(png|jpe?g|gif|webp|bmp|ico|avif|tiff?)\b"


def found(pattern, text):
    return re.search(pattern, text, re.IGNORECASE | re.DOTALL) is not None


def inline_scripts(text):
    """The code of each inline classic script, without JSON or modules."""
    scripts = []
    for attributes, code in SCRIPT.findall(text):
        kind = re.search(r"\btype\s*=\s*[\"']?([\w/+-]+)", attributes, re.IGNORECASE)
        if kind and kind.group(1).lower() not in ("text/javascript", "application/javascript"):
            continue
        if code.strip():
            scripts.append(code)
    return scripts


def syntax_errors(scripts):
    """The first syntax error of the inline scripts, or None.

    Without `node`, the check passes, because it cannot run.
    """
    node = shutil.which("node")
    if node is None:
        return None
    with tempfile.TemporaryDirectory() as directory:
        for number, code in enumerate(scripts, start=1):
            path = os.path.join(directory, f"script{number}.js")
            with open(path, "w", encoding="utf-8") as file:
                file.write(code)
            result = subprocess.run(
                [node, "--check", path], capture_output=True, text=True, check=False
            )
            if result.returncode != 0:
                lines = [line for line in result.stderr.splitlines() if "Error" in line]
                message = lines[0].strip() if lines else "syntax error"
                return f"inline script {number} has invalid syntax: {message}"
    return None


def checks(text):
    """Each check as (description of the failure, whether it passed)."""
    lower = text.lower()
    scripts = inline_scripts(text)
    code = "\n".join(scripts)
    without_namespaces = NAMESPACE_URL.sub("", text)
    syntax = syntax_errors(scripts)
    return [
        ("the file is not an HTML document with <html> and </html>",
         "<html" in lower and "</html>" in lower),
        ("the file has no inline <script> with code",
         bool(scripts)),
        ("a <script> loads an external file with src=",
         not found(r"<script\b[^>]*\bsrc\s*=", text)),
        ("a <link> element loads an external file",
         not found(r"<link\b", text)),
        ("the CSS loads a file with @import",
         not found(r"@import\b", text)),
        ("the code imports a module or fetches a file",
         not found(r"\bimport\s*\(|\bimport\s+[\w{*][^;\n]*\bfrom\s*['\"]|\bfetch\s*\(|XMLHttpRequest|importScripts", code)),
        ("the file has an http:// or https:// URL",
         not found(r"https?://", without_namespaces)),
        ("the file uses a plug-in with <iframe>, <object>, <embed> or <applet>",
         not found(r"<(iframe|object|embed|applet)\b", text)),
        ("the file uses an image with <img>, <image>, <picture> or new Image()",
         not found(r"<(img|image|picture)\b|\bnew\s+Image\s*\(", text)),
        ("the file uses url(...) or a data: image",
         not found(r"\burl\s*\(|data:image/", text)),
        ("the file names an image file",
         not found(IMAGE_EXTENSIONS, without_namespaces)),
        ("the page has nothing to draw on: no <canvas>, no <svg> and no CSS preserve-3d",
         found(r"<canvas\b|<svg\b|preserve-3d", text)),
        ("nothing animates the scene: no requestAnimationFrame, setInterval or @keyframes",
         found(r"requestAnimationFrame|setInterval|@keyframes", text)),
        ("nothing rotates: no rotate, rotation, Math.sin or Math.cos",
         found(r"rotat|Math\.(sin|cos)\b", text)),
        ("the file does not mention the axes (axis or axes)",
         found(r"\bax[ie]s", text)),
        ("the file does not mention the x, y and z axes",
         all(found(rf"\b{name}\b", text) for name in ("x", "y", "z"))),
        ("the file does not mention spheres (sphere)",
         found(r"sphere", text)),
        ("the code does not place spheres at random: no Math.random",
         "Math.random" in code),
        ("the spheres have no computed colors: no hsl(, rgb( or # color in the code",
         found(r"\bhsla?\s*\(|\brgba?\s*\(|['\"`]#[0-9a-f]{3,8}\b", code)),
        (syntax or "", syntax is None),
    ]


def main():
    if len(sys.argv) != 2:
        print("usage: check_spheres_html.py <path of the HTML file>")
        return 2
    path = sys.argv[1]
    try:
        with open(path, encoding="utf-8") as file:
            text = file.read()
    except FileNotFoundError:
        print(f"{path} does not exist")
        return 1
    except (OSError, UnicodeDecodeError) as error:
        print(f"{path} cannot be read: {type(error).__name__}: {error}")
        return 1
    results = checks(text)
    failures = [message for message, passed in results if not passed]
    print(f"passed {len(results) - len(failures)} of {len(results)}")
    for failure in failures[:MAX_SHOWN]:
        print(f"FAIL {failure}")
    if len(failures) > MAX_SHOWN:
        print(f"... and {len(failures) - MAX_SHOWN} more")
    return 0 if not failures else 1


if __name__ == "__main__":
    sys.exit(main())
