#!/usr/bin/env python3
"""Compare `unc`'s Rust rules with Clippy on real crates.

Sonar's Rust rules (all but S2260 and S3776) are Clippy lints. This script runs `cargo clippy`
with exactly those lints enabled on each project, analyzes the same project with `unc`, and
reports per rule, at (file, line) granularity: issues both found, Clippy-only (missed by the
syntactic rule: usually needs types or is inside a macro call) and unc-only (to review: a false
positive, or something Clippy can't see because the code isn't compiled for this target/cfg).

usage: parity_rust.py --unc target/release/unc PROJECT_DIR... [--rules S1764,S2198]
                      [--all-targets] [--all-features] [--out report.json] [--show 5]

Each project must build (`cargo clippy` runs in it; its target dir is a temporary directory).
"""

import argparse
import collections
import json
import os
import re
import subprocess
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


RENAMED = {"misnamed_getter", "invalid_null_ptr_usage"}  # former names, not passed to Clippy


def lints():
    """{lint name: rule key} from crates/uc-rust/src/lints.rs, former names included."""
    text = open(os.path.join(ROOT, "crates/uc-rust/src/lints.rs"), encoding="utf-8").read()
    out = {}
    for key, lint in re.findall(r'Lint \{\s*key: "(S\d+)",\s*lint: "(\w+)"', text):
        out[lint] = key
    # Former names Clippy may still report.
    for old, new in re.findall(r'\("(\w+)", "(\w+)"\)', text.split("RENAMED", 1)[1].split(";", 1)[0]):
        if new in out:
            out[old] = out[new]
        elif old in out:
            out[new] = out[old]
    return out


def clippy(project, lint_map, keys, all_targets, all_features, target_dir):
    # `--keep-going`: a target that doesn't build (a nightly-only bench) mustn't hide the others.
    args = ["cargo", "clippy", "--quiet", "--message-format=json", "--workspace", "--keep-going"]
    if all_targets:
        args.append("--all-targets")
    if all_features:
        args.append("--all-features")
    # Not `-A warnings`: it would silence the `-W` lints too. Other warnings are filtered below.
    args += ["--", "-A", "clippy::all"]
    for lint, key in lint_map.items():
        if key in keys and lint not in RENAMED:
            # Lints that moved to rustc (invalid_null_ptr_usage → invalid_null_arguments) have no prefix.
            args += ["-W", lint if lint == "invalid_null_arguments" else f"clippy::{lint}"]
    env = dict(os.environ, CARGO_TARGET_DIR=target_dir)
    p = subprocess.run(args, cwd=project, capture_output=True, text=True, env=env)
    found = set()
    for line in p.stdout.splitlines():
        if '"compiler-message"' not in line:
            continue
        m = json.loads(line)
        msg = m["message"]
        code = (msg.get("code") or {}).get("code") or ""
        key = lint_map.get(code.removeprefix("clippy::"))
        if key not in keys:
            continue
        span = next((s for s in msg["spans"] if s["is_primary"]), None)
        if span is None:
            continue
        path = os.path.normpath(os.path.join(project, span["file_name"])) if not os.path.isabs(span["file_name"]) else span["file_name"]
        found.add((key, os.path.relpath(path, project), span["line_start"]))
    if p.returncode != 0:
        sys.stderr.write(f"{project}: cargo clippy failed:\n{p.stderr[-2000:]}\n")
    return found


def unc(binary, project, keys):
    p = subprocess.run([binary, project, "--no-cache", "--no-gate", "--profile", "all", "-f", "json"],
                       capture_output=True, text=True)
    d = json.loads(p.stdout)
    return {(i["rule"], i["file"], i["line"]) for i in d["issues"] if i.get("repo") == "rust" and i["rule"] in keys}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--unc", required=True)
    ap.add_argument("projects", nargs="+")
    ap.add_argument("--rules", help="comma-separated rule keys (default: every Clippy-backed rule)")
    ap.add_argument("--all-targets", action="store_true", help="also lint tests, benches and examples")
    ap.add_argument("--all-features", action="store_true", help="also lint feature-gated code")
    ap.add_argument("--out")
    ap.add_argument("--show", type=int, default=3, help="examples shown per rule and kind")
    a = ap.parse_args()

    lint_map = lints()
    keys = set(a.rules.split(",")) if a.rules else set(lint_map.values())
    stats = collections.defaultdict(lambda: collections.Counter())
    examples = collections.defaultdict(lambda: collections.defaultdict(list))
    with tempfile.TemporaryDirectory() as target_dir:
        for project in a.projects:
            project = os.path.abspath(project)
            c = clippy(project, lint_map, keys, a.all_targets, a.all_features, target_dir)
            u = unc(a.unc, project, keys)
            name = os.path.basename(project)
            for kind, items in (("both", c & u), ("clippy_only", c - u), ("unc_only", u - c)):
                for key, path, line in sorted(items):
                    stats[key][kind] += 1
                    examples[key][kind].append(f"{name}/{path}:{line}")

    print(f"{'rule':<7} {'lint':<36} {'both':>5} {'clippy':>7} {'unc':>5}")
    by_key = {v: k for k, v in lint_map.items()}
    for key in sorted(stats, key=lambda k: int(k[1:])):
        s = stats[key]
        print(f"{key:<7} {by_key.get(key, ''):<36} {s['both']:>5} {s['clippy_only']:>7} {s['unc_only']:>5}")
        for kind in ("unc_only", "clippy_only"):
            for e in examples[key][kind][: a.show]:
                print(f"    {kind:<11} {e}")
    total = collections.Counter()
    for s in stats.values():
        total.update(s)
    print(f"total: both {total['both']}, clippy only {total['clippy_only']}, unc only {total['unc_only']}")
    if a.out:
        with open(a.out, "w") as f:
            json.dump({k: {"stats": dict(stats[k]), "examples": examples[k]} for k in stats}, f, indent=1)


if __name__ == "__main__":
    main()
