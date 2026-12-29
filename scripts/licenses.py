"""Writes the licence texts of every library inside Walrust to the given file.
A second argument names the platform; without it, that of Windows."""
import json, pathlib, subprocess, sys

TARGET = sys.argv[2] if len(sys.argv) > 2 else "x86_64-pc-windows-msvc"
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
# Ours are not of others.
used = {i for i in used if packages[i]["source"]}

MIT = """Permission is hereby granted, free of charge, to any person obtaining a copy of this software
and associated documentation files (the "Software"), to deal in the Software without restriction,
including without limitation the rights to use, copy, modify, merge, publish, distribute,
sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or
substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT
NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT
OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
"""


def files_of(p):
    folder = pathlib.Path(p["manifest_path"]).parent
    names = ("license", "licence", "copying", "notice", "unlicense")
    return sorted(f for f in folder.iterdir() if f.is_file() and f.name.lower().startswith(names))

# Libraries from one repository share its licence, but not all of them pack the text.
shared = {}
for p in packages.values():
    if p["repository"] and files_of(p):
        shared.setdefault((p["repository"].rstrip("/"), p["license"]), files_of(p))

texts, without = {}, []
for p in sorted((packages[i] for i in used), key=lambda p: (p["name"], p["version"])):
    label = f"{p['name']} {p['version']} ({p['license'] or 'see text'})"
    files = files_of(p) or shared.get(((p["repository"] or "").rstrip("/"), p["license"]), [])
    if not files:
        by = ", ".join(p["authors"]) or "its contributors"
        without.append(f"{label}, by {by}. {p['repository'] or ''}")
    for f in files:
        text = f.read_text(encoding="utf-8", errors="replace").replace("\r\n", "\n").strip()
        texts.setdefault(text, []).append(label)

with open(sys.argv[1], "w", encoding="utf-8", newline="\n") as out:
    out.write("Walrust contains these open source libraries.\n")
    for text, labels in sorted(texts.items(), key=lambda t: t[1][0]):
        out.write("\n" + "=" * 78 + "\n" + "\n".join(dict.fromkeys(labels)) + "\n" + "-" * 78 + "\n" + text + "\n")
    out.write("\n" + "=" * 78 + "\nNo licence file in the package; licence as declared by its authors. The GPL is in LICENSE,\n"
              "the Apache License is above, and the MIT License follows.\n" + "\n".join(without) + "\n\n" + MIT)
print(f"{len(used)} libraries, {len(texts)} licence texts, {len(without)} without a file")
