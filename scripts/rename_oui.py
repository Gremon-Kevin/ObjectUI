#!/usr/bin/env python3
"""Rename: objui-* -> objectui-* (member crates); objui:: facade -> oui::; oui::oui! -> oui::dsl!."""
import re, pathlib

ROOT = pathlib.Path("docs")
FILES = [
    ROOT / "DESIGN.md",
    ROOT / "dsl_spec.md",
    ROOT / "dsl_spec.zh.md",
    ROOT / "examples" / "todo_view.oui",
]

# Order matters: most specific first.
SUFFIXES = [
    "codegen", "interp", "core", "render", "vulkano",
    "wayland", "win32", "smithay", "kit", "dsl", "theme",
]

def rename(text: str) -> str:
    # 1. member crate names (dash and underscore forms)
    for suf in SUFFIXES:
        text = text.replace(f"objui-{suf}", f"objectui-{suf}")
        text = text.replace(f"objui_{suf}", f"objectui_{suf}")
    # 2. DSL macro rename: objui::oui! -> oui::dsl!
    text = text.replace("objui::oui!", "oui::dsl!")
    # 3. facade paths: objui:: -> oui::
    text = text.replace("objui::", "oui::")
    # 4. standalone facade crate name (word-boundary)
    text = re.sub(r"\bobjui\b", "oui", text)
    return text

for f in FILES:
    src = f.read_text(encoding="utf-8")
    dst = rename(src)
    if dst != src:
        f.write_text(dst, encoding="utf-8")
        print(f"updated: {f}")
    else:
        print(f"no change: {f}")
