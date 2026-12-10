#!/usr/bin/env python3
"""Checks the toolkit module of jobs/tasks/toolkit_task.md.

Usage: check_toolkit.py <path of the module>

Loads the module from the path and runs a fixed list of cases. Prints
"passed <n> of <total>" and the first failures. Exits with 0 if all cases
pass, else with 1. The output has no times, so that two runs with the same
failures print the same text.
"""

import importlib.util
import sys

MAX_SHOWN = 3


def load(path):
    # No __pycache__ next to the module, so the check changes no files.
    sys.dont_write_bytecode = True
    spec = importlib.util.spec_from_file_location("toolkit", path)
    if spec is None or spec.loader is None:
        raise ImportError(f"cannot load {path}")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def returns(name, args, expected):
    return (name, args, ("returns", expected))


def raises(name, args):
    return (name, args, ("raises", ValueError))


CASES = [
    returns("to_roman", (1,), "I"),
    returns("to_roman", (4,), "IV"),
    returns("to_roman", (9,), "IX"),
    returns("to_roman", (14,), "XIV"),
    returns("to_roman", (1994,), "MCMXCIV"),
    returns("to_roman", (3999,), "MMMCMXCIX"),
    raises("to_roman", (0,)),
    raises("to_roman", (4000,)),
    returns("from_roman", ("XLII",), 42),
    returns("from_roman", ("MCMXCIV",), 1994),
    raises("from_roman", ("IIII",)),
    raises("from_roman", ("IC",)),
    raises("from_roman", ("",)),
    raises("from_roman", ("ABC",)),
    returns("slugify", ("Hello, World!",), "hello-world"),
    returns("slugify", ("  Many   spaces  ",), "many-spaces"),
    returns("slugify", ("C++ & Rust -- 2026",), "c-rust-2026"),
    returns("slugify", ("---",), ""),
    returns("parse_duration", ("90s",), 90),
    returns("parse_duration", ("1h30m",), 5400),
    returns("parse_duration", ("2h5s",), 7205),
    raises("parse_duration", ("",)),
    raises("parse_duration", ("5x",)),
    raises("parse_duration", ("m5",)),
    raises("parse_duration", ("30m1h",)),
    returns("wrap", ("the quick brown fox", 10), ["the quick", "brown fox"]),
    returns("wrap", ("a b c", 1), ["a", "b", "c"]),
    returns("wrap", ("abcdefghij", 4), ["abcd", "efgh", "ij"]),
    returns("wrap", ("", 5), []),
    returns("wrap", ("  one   two  ", 20), ["one two"]),
]


def run_case(module, case):
    """Returns None if the case passes, else the text of the failure."""
    name, args, (kind, expected) = case
    call = f"{name}{args!r}" if len(args) != 1 else f"{name}({args[0]!r})"
    function = getattr(module, name, None)
    if not callable(function):
        return f"{name} is not defined"
    try:
        result = function(*args)
    except Exception as error:  # noqa: BLE001, the model's code can raise anything
        if kind == "raises" and isinstance(error, expected):
            return None
        return f"{call} raised {type(error).__name__}: {error}"
    if kind == "raises":
        return f"{call} returned {result!r}, expected ValueError"
    if result != expected:
        return f"{call} returned {result!r}, expected {expected!r}"
    return None


def main():
    if len(sys.argv) != 2:
        print("usage: check_toolkit.py <path of the module>")
        return 2
    path = sys.argv[1]
    try:
        module = load(path)
    except FileNotFoundError:
        print(f"{path} does not exist")
        return 1
    except Exception as error:  # noqa: BLE001
        print(f"{path} does not load: {type(error).__name__}: {error}")
        return 1
    failures = [f for f in (run_case(module, case) for case in CASES) if f]
    print(f"passed {len(CASES) - len(failures)} of {len(CASES)}")
    for failure in failures[:MAX_SHOWN]:
        print(f"FAIL {failure}")
    if len(failures) > MAX_SHOWN:
        print(f"... and {len(failures) - MAX_SHOWN} more")
    return 0 if not failures else 1


if __name__ == "__main__":
    sys.exit(main())
