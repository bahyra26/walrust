"""Writes the licence texts of every library inside walrust.exe to the given file."""
import json, pathlib, subprocess, sys

TARGET = "x86_64-pc-windows-msvc"
meta = json.loads(subprocess.run(
    ["cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", TARGET],
    capture_output=True, check=True, encoding="utf-8").stdout)
nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
packages = {p["id"]: p for p in meta["packages"]}
root = meta["resolve"]["root"]

used, todo = set(), [root]
while todo:
    current = todo.pop()
    if current in used:
        continue
    used.add(current)
    todo += [d["pkg"] for d in nodes[current]["deps"] if any(k["kind"] is None for k in d["dep_kinds"])]
used.remove(root)

texts, without = {}, []
for p in sorted((packages[i] for i in used), key=lambda p: (p["name"], p["version"])):
    label = f"{p['name']} {p['version']} ({p['license'] or 'see text'})"
    folder = pathlib.Path(p["manifest_path"]).parent
    files = sorted(f for f in folder.iterdir()
                   if f.is_file() and f.name.lower().startswith(("license", "licence", "copying", "notice", "unlicense")))
    if not files:
        without.append(f"{label} {p['repository'] or ''}")
    for f in files:
        text = f.read_text(encoding="utf-8", errors="replace").replace("\r\n", "\n").strip()
        texts.setdefault(text, []).append(label)

with open(sys.argv[1], "w", encoding="utf-8", newline="\n") as out:
    out.write("Walrust contains these open source libraries.\n")
    for text, labels in sorted(texts.items(), key=lambda t: t[1][0]):
        out.write("\n" + "=" * 78 + "\n" + "\n".join(dict.fromkeys(labels)) + "\n" + "-" * 78 + "\n" + text + "\n")
    out.write("\n" + "=" * 78 + "\nNo licence file in the package; licence as declared by its authors:\n" + "\n".join(without) + "\n")
print(f"{len(used)} libraries, {len(texts)} licence texts, {len(without)} without a file")
