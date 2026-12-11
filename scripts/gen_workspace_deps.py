#!/usr/bin/env python3
"""Emit [workspace.dependencies] entries for our root Cargo.toml:
   (1) Zed-internal path crates (vendored) in gpui's closure,
   (2) third-party workspace keys the closure uses (copied verbatim from zed root).
"""
import re
import subprocess
import sys
from pathlib import Path

ZED = Path("D:/ObjectUI/zed").resolve()
ROOT_CARGO = ZED / "Cargo.toml"


def parse_toml_sections(text):
    cur_section = None
    cur_lines = []
    for line in text.splitlines():
        m = re.match(r'^\s*\[([^\]]+)\]\s*$', line)
        if m:
            if cur_section is not None:
                yield cur_section, cur_lines
            cur_section = m.group(1)
            cur_lines = []
        else:
            cur_lines.append(line)
    if cur_section is not None:
        yield cur_section, cur_lines


def parse_dep_table(lines):
    joined = "\n".join(lines)
    entries = []
    i = 0
    n = len(joined)
    while i < n:
        while i < n and joined[i] in " \t\r\n":
            i += 1
        if i >= n:
            break
        m = re.match(r'([A-Za-z0-9_.\-]+)\s*=', joined[i:])
        if not m:
            nl = joined.find("\n", i)
            if nl == -1:
                break
            i = nl + 1
            continue
        key = m.group(1)
        i += m.end()
        while i < n and joined[i] in " \t":
            i += 1
        if i >= n:
            break
        if joined[i] == "{":
            depth = 0
            start = i
            while i < n:
                if joined[i] == "{":
                    depth += 1
                elif joined[i] == "}":
                    depth -= 1
                    if depth == 0:
                        i += 1
                        break
                i += 1
            val = joined[start:i]
        else:
            nl = joined.find("\n", i)
            if nl == -1:
                val = joined[i:].rstrip()
                i = n
            else:
                val = joined[i:nl].rstrip()
                i = nl + 1
        entries.append((key, val))
    return entries


def is_workspace_dep(key, val):
    if key.endswith(".workspace") and val.strip() == "true":
        return True
    if "workspace=true" in val.replace(" ", "") or "workspace = true" in val:
        return True
    return False


def dep_base_key(key):
    if key.endswith(".workspace"):
        return key[: -len(".workspace")]
    return key


def main():
    root_text = ROOT_CARGO.read_text(encoding="utf-8")
    ws_members = {}
    ws_third = {}
    # Parse both inline-form (`key = ...`) and table-form
    # (`[workspace.dependencies.key]` sub-table) workspace deps.
    # Store raw spec text for third-party keys (verbatim copy).
    third_raw = {}
    cur_key = None
    cur_buf = []
    mode = None  # 'inline' inside [workspace.dependencies], 'table' for sub-table
    for line in root_text.splitlines():
        m = re.match(r'^\s*\[([^\]]+)\]\s*$', line)
        if m:
            # Save whichever mode's cur_key is pending before resetting.
            if mode in ("inline", "table") and cur_key:
                third_raw[cur_key] = "\n".join(cur_buf).rstrip()
            cur_key = None
            cur_buf = []
            sec = m.group(1)
            if sec == "workspace.dependencies":
                mode = "inline"
            elif sec.startswith("workspace.dependencies."):
                # table-form sub-table: key = sec[len("workspace.dependencies."):]
                cur_key = sec[len("workspace.dependencies."):]
                mode = "table"
                cur_buf = []  # table body has the `version=`, `features=` keys
            else:
                mode = None
            continue
        if mode is None:
            continue
        if mode == "inline":
            km = re.match(r'^([A-Za-z0-9_\-]+)\s*=\s*(.*)$', line)
            if km and not line.strip().startswith("#"):
                if cur_key:
                    third_raw[cur_key] = "\n".join(cur_buf).rstrip()
                cur_key = km.group(1)
                cur_buf = [km.group(2).rstrip()]
            else:
                if cur_key:
                    cur_buf.append(line.rstrip())
        else:  # table mode: accumulate body lines (version=, features=, etc.)
            cur_buf.append(line.rstrip())
    if mode in ("inline", "table") and cur_key:
        third_raw[cur_key] = "\n".join(cur_buf).rstrip()

    # Now classify: path members vs third-party, and build ws_members map.
    for key, raw in third_raw.items():
        pm = re.search(r'path\s*=\s*"([^"]+)"', raw)
        if pm:
            ws_members[key] = pm.group(1)
        else:
            ws_third[key] = raw

    visited = set()
    vendor = {}
    third_used = set()

    def visit(name):
        if name in visited:
            return
        visited.add(name)
        rel = ws_members.get(name)
        if rel is None:
            return
        vendor[name] = rel
        cargo = ZED / rel / "Cargo.toml"
        if not cargo.exists():
            print(f"# WARN missing {cargo}", file=sys.stderr)
            return
        text = cargo.read_text(encoding="utf-8")
        for section, lines in parse_toml_sections(text):
            if not (section == "dependencies" or section == "dev-dependencies"
                    or section.startswith("target.") and ".dependencies" in section
                    or section == "build-dependencies"):
                continue
            for key, val in parse_dep_table(lines):
                if not is_workspace_dep(key, val):
                    continue
                dn = dep_base_key(key)
                if dn in ws_members:
                    visit(dn)
                elif dn in ws_third:
                    third_used.add(dn)
                else:
                    print(f"# WARN {name}: '{dn}' .workspace=true not in zed ws", file=sys.stderr)

    visit("gpui")

    print("# ---- VENDOR path crates (in gpui closure) ----")
    # Mirror zed root's default-features=false for these path crates.
    DEFAULT_FALSE = {"gpui", "gpui_linux", "gpui_macos", "gpui_platform", "gpui_windows"}
    for name in sorted(vendor):
        rel = vendor[name]  # actual path from zed root (e.g. "tooling/perf")
        if name in DEFAULT_FALSE:
            print(f'{name} = {{ path = "zed/{rel}", default-features = false }}')
        else:
            print(f'{name} = {{ path = "zed/{rel}" }}')
    print()
    print("# ---- THIRD-PARTY workspace keys (verbatim from zed root) ----")
    for name in sorted(third_used):
        raw = third_raw.get(name)
        if raw is None:
            print(f"# WARN no raw for {name}", file=sys.stderr)
            continue
        stripped = raw.strip()
        first = stripped[0] if stripped else ""
        # Table sub-section form: body is `version = ...` / `features = [...]`
        # (does NOT start with `{` or `"`)
        if first not in ('{', '"'):
            print(f"[workspace.dependencies.{name}]")
            print(stripped)
            print()
        else:
            # Inline table (possibly multi-line) or bare string
            print(f"{name} = {stripped}")


if __name__ == "__main__":
    main()
