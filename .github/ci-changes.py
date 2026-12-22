#!/usr/bin/env python3
"""The parts of the workflow swiss-army-knife to run, by the lists of .github/ci-areas.yml.

    ci-changes.py <base> [<head>]   the parts the files changed from <base> to <head> (HEAD) need
    ci-changes.py --all             every part (a push to main, a tag, a run started by hand)

Writes <job>=true|false for each job and <job>=<json list of rows> for each matrix to $GITHUB_OUTPUT
(stdout when it is not set), and a table to $GITHUB_STEP_SUMMARY when that is set. Only the standard
library: the job runs it with the python of the runner, without mise.
"""

import json
import os
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
AREAS = ROOT / ".github" / "ci-areas.yml"


def fail(message):
    print(f"ci-changes: {message}", file=sys.stderr)
    sys.exit(1)


def parse(text):
    """The lists of ci-areas.yml: `name:` lines, each followed by `  - path` lines. Nothing else of yaml."""
    lists = {}
    current = None
    for number, line in enumerate(text.splitlines(), 1):
        stripped = line.strip()
        if not stripped or stripped.startswith("#"):
            continue
        if m := re.fullmatch(r"([A-Za-z0-9_][A-Za-z0-9_./-]*):", line.rstrip()):
            current = m.group(1)
            if current in lists:
                fail(f"{AREAS.name}:{number}: {current} twice")
            lists[current] = []
        elif m := re.fullmatch(r"\s+-\s+(\"[^\"]+\"|[^\s\"#]+)\s*(#.*)?", line):
            if current is None:
                fail(f"{AREAS.name}:{number}: a path before the first list")
            lists[current].append(m.group(1).strip('"'))
        else:
            fail(f"{AREAS.name}:{number}: not a list or a path: {line}")
    return lists


def expand(lists, name, seen=()):
    """The paths of a list with those of its @<list>, as (include, exclude)."""
    if name in seen:
        fail(f"{name} adds itself: {' -> '.join(seen + (name,))}")
    include, exclude = [], []
    for path in lists[name]:
        if path.startswith("@"):
            if path[1:] not in lists:
                fail(f"{name}: no list {path[1:]}")
            inc, exc = expand(lists, path[1:], seen + (name,))
            include += inc
            exclude += exc
        elif path.startswith("!"):
            exclude.append(path[1:])
        else:
            include.append(path)
    return include, exclude


def regex(path):
    """A path of ci-areas.yml as a regular expression for a whole file path."""
    if path.endswith("/"):
        path += "**"
    out = ""
    i = 0
    while i < len(path):
        if path.startswith("**/", i):
            out += "(?:.*/)?"
            i += 3
        elif path.startswith("**", i):
            out += ".*"
            i += 2
        elif path[i] == "*":
            out += "[^/]*"
            i += 1
        elif path[i] == "?":
            out += "[^/]"
            i += 1
        else:
            out += re.escape(path[i])
            i += 1
    return re.compile(out)


def matches(files, include, exclude):
    inc = [regex(p) for p in include]
    exc = [regex(p) for p in exclude]
    return [f for f in files if any(r.fullmatch(f) for r in inc) and not any(r.fullmatch(f) for r in exc)]


def git(*args):
    return subprocess.run(["git", *args], cwd=ROOT, check=True, capture_output=True, text=True).stdout.splitlines()


def main(argv):
    if argv == ["--all"]:
        changed = None
    elif 1 <= len(argv) <= 2 and not argv[0].startswith("-"):
        base, head = argv[0], argv[1] if len(argv) == 2 else "HEAD"
        # both names of a moved file
        changed = git("diff", "--name-only", "--no-renames", base, head, "--")
    else:
        fail(__doc__)

    lists = parse(AREAS.read_text())
    if "_all" not in lists:
        fail("no list _all")

    # every path must still name a file: a moved directory would otherwise run nothing
    tracked = git("ls-files")
    for name, paths in lists.items():
        for path in paths:
            if path[0] in "@!":
                continue
            if not matches(tracked, [path], []):
                fail(f"{name}: {path} matches no file of the repository")

    everything = changed is None or bool(matches(changed, *expand(lists, "_all")))
    jobs = {}
    for name in lists:
        if name.startswith("_"):
            continue
        hit = everything or bool(matches(changed, *expand(lists, name)))
        job, _, row = name.partition("/")
        if row:
            jobs.setdefault(job, [])
            if hit:
                jobs[job].append(row)
        else:
            jobs[job] = hit

    lines = [f"{job}={json.dumps(value, separators=(',', ':')) if isinstance(value, list) else str(value).lower()}"
             for job, value in jobs.items()]
    if output := os.environ.get("GITHUB_OUTPUT"):
        with open(output, "a") as f:
            f.write("".join(line + "\n" for line in lines))
    print("\n".join(lines))

    if summary := os.environ.get("GITHUB_STEP_SUMMARY"):
        why = "everything" if everything else f"{len(changed)} changed files"
        rows = "".join(f"| {job} | {', '.join(v) if isinstance(v, list) else ('yes' if v else '')} |\n"
                       for job, v in jobs.items())
        with open(summary, "a") as f:
            f.write(f"### What runs ({why})\n\n| job | runs |\n|---|---|\n{rows}")


if __name__ == "__main__":
    main(sys.argv[1:])
