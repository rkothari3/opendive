"""Write the licence files for the setup. Run by the bundled Python:
python -I licences.py <repo root> <stage folder>"""

import json
import pathlib
import shutil
import subprocess
import sys
from importlib.metadata import distributions

root, stage = map(pathlib.Path, sys.argv[1:3])
out = stage / "licences"
out.mkdir(exist_ok=True)
shutil.copy(root / "LICENSE", out / "OpenDive.txt")
shutil.copy(root / "THIRD_PARTY_NOTICES.md", out / "third-party-notices.txt")
fonts = list((root / "clients/app/ui/fonts").glob("OFL-*.txt"))
assert fonts, "no font licences"
for f in fonts:
    shutil.copy(f, out / f"font-{f.name}")

manifest = str(root / "clients/Cargo.toml")
target = "x86_64-pc-windows-msvc"


def cargo(*args):
    return subprocess.run(
        ["cargo", *args, "--locked", "--manifest-path", manifest],
        check=True, capture_output=True, text=True, encoding="utf-8",
    ).stdout


tree = cargo("tree", "-p", "opendive-app", "--target", target, "-e", "normal", "--prefix", "none", "-f", "{p}")
used = {tuple(line.split()[:2]) for line in tree.splitlines() if line.strip()}
parts = []
for p in json.loads(cargo("metadata", "--format-version", "1", "--filter-platform", target))["packages"]:
    if p["source"] is None or (p["name"], "v" + p["version"]) not in used:
        continue
    folder = pathlib.Path(p["manifest_path"]).parent
    files = sorted(
        f for f in folder.iterdir()
        if f.is_file() and f.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE", "UNLICENSE"))
    )
    head = f"{'=' * 78}\n{p['name']} {p['version']}: {p['license']}\n{p.get('repository') or ''}\n"
    if not files:
        head += f"Authors: {', '.join(p['authors'])}\n(the crate ships no licence file)\n"
    parts.append(head + "".join(f"\n--- {f.name}\n{f.read_text('utf-8', 'replace')}" for f in files))
assert len(parts) > 50, f"only {len(parts)} crates found"
(out / "rust-crates.txt").write_text("\n".join(sorted(parts)), "utf-8")

rows = sorted(
    f"{d.name} {d.version}: "
    + (d.metadata.get("License-Expression") or (d.metadata.get("License") or "see its dist-info").splitlines()[0])
    for d in distributions()
)
(out / "python-packages.txt").write_text(
    "Python itself: see brain\\LICENSE.txt. Each package's full licence text is in its\n"
    "folder brain\\Lib\\site-packages\\<name>-<version>.dist-info.\n\n" + "\n".join(rows) + "\n",
    "utf-8",
)
print(f"licences: {len(parts)} crates, {len(rows)} Python packages")
