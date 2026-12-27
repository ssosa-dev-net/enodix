"""Compares enodix's TextFSM with Google's (see ntc-templates.mjs).

    ntc-templates-compare.py <ntc_tables program> <templates> <samples>

Each sample is the output of a command; both engines find the template by the
index and read it, and the tables must be the same, cell by cell.
"""

import collections
import concurrent.futures
import glob
import json
import os
import subprocess
import sys

from textfsm import clitable

PROGRAM, TEMPLATES, SAMPLES = sys.argv[1:]


def reference(tables, platform, command, text):
    """What Google's engine makes of it: None, a table or an error."""
    asked = {"Platform": platform, "Command": command}
    if not tables.index.GetRowMatch(asked):
        return None
    try:
        tables.ParseCmd(text, asked)
    except Exception as error:  # whatever it refuses it with
        return {"error": str(error)}
    header = [name.lower() for name in tables.header]
    return {"header": header, "rows": [list(row) for row in tables]}


def compare(files):
    tables = clitable.CliTable("index", TEMPLATES)
    asked, expected = [], []
    for name in files:
        platform, command = name.split(os.sep)[-3:-1]
        command = command.replace("_", " ")
        with open(name, encoding="utf-8") as file:
            text = file.read()
        asked.append({"platform": platform, "command": command, "text": text})
        expected.append(reference(tables, platform, command, text))
    done = subprocess.run(
        [PROGRAM],
        input="".join(json.dumps(line) + "\n" for line in asked),
        stdout=subprocess.PIPE,
        encoding="utf-8",
        check=True,
    )
    found = [json.loads(line) for line in done.stdout.splitlines()]
    return list(zip(files, expected, found, strict=True))


def main():
    files = sorted(glob.glob(os.path.join(SAMPLES, "*", "*", "*.raw")))
    parts = [files[start::16] for start in range(16)]
    count = collections.Counter()
    different = []
    with concurrent.futures.ProcessPoolExecutor() as pool:
        for part in pool.map(compare, parts):
            for name, expected, found in part:
                refused = [bool(it) and "error" in it for it in (expected, found)]
                if expected == found or all(refused):
                    count["same"] += 1
                    count["rows"] += len((found or {}).get("rows", []))
                    count["without a template"] += found is None
                else:
                    different.append((name, expected, found))
    print(
        f"{len(files)} samples, {count['rows']} rows: {count['same']} read the same, "
        f"{len(different)} differently ({count['without a template']} have no template)"
    )
    for name, expected, found in different:
        print(f"\n{os.path.relpath(name, SAMPLES)}")
        print(f"  Google's: {json.dumps(expected)[:400]}")
        print(f"  enodix's: {json.dumps(found)[:400]}")
    sys.exit(1 if different or not files else 0)


if __name__ == "__main__":
    main()
