#!/usr/bin/env python3
"""Appends the per-crate size of a name-preserving wasm to the job summary, with the change from the
PR base branch's latest successful run, and writes the crate and depth-2 module sizes as a CSV.
Usage: attribute-wasm-size.py <label> <names wasm> <artifact name> <csv path>"""
import csv
import os
import re
import subprocess
import sys
import tempfile
from collections import Counter

PATH = re.compile(r"^[<&*\[ ]*(?:dyn |mut |const )?([A-Za-z_]\w*)(?:\[[0-9a-f]+\])?::([A-Za-z_]\w*)?")


def attribute(wasm):
    top = subprocess.run(["twiggy", "top", "-n", "100000000", "-f", "csv", wasm], check=True, capture_output=True, text=True).stdout
    sizes = Counter()

    for row in csv.DictReader(top.splitlines()):
        name = row["Name"]

        if name.endswith("subsection"):
            continue

        match = PATH.match(name)
        sizes[(match.group(1), match.group(2) or "") if match else ("(data)" if name.startswith("data segment") else "(other)", "")] += int(row["ShallowSize"])

    return sizes


def read_csv(path):
    with open(path, newline="") as file:
        return Counter({(row["crate"], row["module"]): int(row["bytes"]) for row in csv.DictReader(file)})


def by_crate(sizes):
    crates = Counter()

    for (crate, _), size in sizes.items():
        crates[crate] += size

    return crates


def base_sizes(artifact, name):
    base_ref = os.environ.get("BASE_REF")

    if not base_ref:
        return None

    repo = os.environ["GITHUB_REPOSITORY"]
    run = subprocess.run(["gh", "run", "list", "-R", repo, "--workflow", "ci.yml", "--branch", base_ref, "--status", "success", "-L", "1", "--json", "databaseId", "-q", ".[0].databaseId"], capture_output=True, text=True).stdout.strip()

    if not run:
        return None

    with tempfile.TemporaryDirectory() as directory:
        if subprocess.run(["gh", "run", "download", run, "-R", repo, "-n", artifact, "-D", directory], capture_output=True).returncode != 0:
            return None

        path = os.path.join(directory, name)
        return read_csv(path) if os.path.exists(path) else None


label, wasm, artifact, csv_path = sys.argv[1:]
sizes = attribute(wasm)

with open(csv_path, "w", newline="") as file:
    writer = csv.writer(file)
    writer.writerow(["crate", "module", "bytes"])
    writer.writerows((crate, module, size) for (crate, module), size in sorted(sizes.items()))

crates = by_crate(sizes)
base = base_sizes(artifact, os.path.basename(csv_path))
base_crates = by_crate(base) if base is not None else None
shown = {crate for crate, _ in crates.most_common(12)}

if base_crates is not None:
    shown |= {crate for crate in crates.keys() | base_crates.keys() if abs(crates[crate] - base_crates[crate]) >= 1024}

lines = [f"| {label} crate | bytes | change from `{os.environ.get('BASE_REF') or 'base'}` |", "| --- | ---: | ---: |"]

for crate in sorted(shown, key=lambda crate: -crates[crate]):
    change = "n/a" if base_crates is None else f"{crates[crate] - base_crates[crate]:+d}"
    lines.append(f"| {crate} | {crates[crate]} | {change} |")

with open(os.environ["GITHUB_STEP_SUMMARY"], "a") as summary:
    summary.write("\n".join(lines) + "\n")
