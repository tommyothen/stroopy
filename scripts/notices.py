#!/usr/bin/env python3
"""Writes THIRD-PARTY-NOTICES, the licences that ship with the app.

Run it after changing a dependency: python3 scripts/notices.py
"""
import collections
import json
import pathlib
import re
import subprocess

root = pathlib.Path(__file__).resolve().parent.parent
metadata = json.loads(subprocess.check_output(
    ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", "x86_64-unknown-linux-gnu"], cwd=root))
ours = set(metadata["workspace_members"])
files = re.compile(r"(?i)^(licen[cs]e|copying|notice|unlicense|copyright)")

texts = collections.defaultdict(list)
missing = []
for package in sorted(metadata["packages"], key=lambda p: p["name"]):
    if package["id"] in ours:
        continue
    name = f'{package["name"]} {package["version"]} ({package["license"]})'
    found = [f for f in sorted(pathlib.Path(package["manifest_path"]).parent.iterdir()) if f.is_file() and files.match(f.name)]
    for file in found:
        texts[file.read_text(errors="replace").strip()].append(name)
    if not found:
        missing.append(f'{name} {re.sub(r" <.*?>", "", ", ".join(package["authors"]))} {package["repository"] or ""}'.strip())

parts = ["Licences of the libraries, fonts and word lists that ship with the app.\n"
         "The app's own licence is in LICENSE."]
for title, path in [("Onest, the font", "window/OFL.txt"), ("English word lists from SCOWL", "crates/stroopy-core/words/COPYRIGHT"),
                    ("Brand and language names", "crates/stroopy-core/words/COPYRIGHT-brands"),
                    ("CMU Pronouncing Dictionary", "crates/stroopy-screen/words/LICENSE"),
                    ("Blood, which the windows are built with", "window/BLOOD-LICENSE"), ("wgpu-native, which draws them", "window/WGPU-LICENSE")]:
    parts.append(f"{title}\n\n{(root / path).read_text().strip()}")
parts += ["\n".join(dict.fromkeys(names)) + "\n\n" + text for text, names in texts.items()]
if missing:
    parts.append("These ship no licence file of their own. Each is used under the licence named beside it.\n\n" + "\n".join(missing))
(root / "THIRD-PARTY-NOTICES").write_text(("\n\n" + "-" * 78 + "\n\n").join(parts) + "\n")
print(f"{len(texts)} licence texts, {len(missing)} packages without one")
print("\n".join(missing))
