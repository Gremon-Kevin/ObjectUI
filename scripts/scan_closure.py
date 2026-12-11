#!/usr/bin/env python3
"""Recursively scan gpui's Zed-internal path-dep closure + third-party workspace deps.

Outputs two lists:
  - VENDOR: Zed-internal crates to vendor (name -> rel path under zed/)
  - THIRD_PARTY: workspace keys gpui's closure uses that resolve to crates.io
                 (name -> version spec from zed root Cargo.toml)
"""
import os
import re
import sys
from pathlib import Path

ZED = Path("D:/ObjectUI/zed").resolve()
ROOT_CARGO = ZED / "Cargo.toml"


def parse_toml_sections(text):
    """Yield (section_header, list_of_lines_until_next_section)."""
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
    """Parse a dependency table body. Returns list of (key, raw_value_string).
    Handles multi-line tables with `key = { ... }` (possibly multi-line) and
    `key = "version"`."""
    # Join then split on top-level commas inside {...}
    joined = "\n".join(lines)
    # We parse key = value pairs where value may be inline table or string.
    entries = []
    # Simple state machine
    i = 0
    n = len(joined)
    while i < n:
        # skip whitespace/newlines
        while i < n and joined[i] in " \t\r\n":
            i += 1
        if i >= n:
            break
        # read key until '='
        m = re.match(r'([A-Za-z0-9_.\-]+)\s*=', joined[i:])
        if not m:
            # unknown line, skip to newline
            nl = joined.find("\n", i)
            if nl == -1:
                break
            i = nl + 1
            continue
        key = m.group(1)
        i += m.end()
        # skip spaces
        while i < n and joined[i] in " \t":
            i += 1
        if i >= n:
            break
        if joined[i] == "{":
            # inline table, possibly multi-line; find matching brace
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
            # string or bare value until newline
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
    """A dep inherits from workspace if either:
       (a) key is `<name>.workspace` with value `true` (shorthand), or
       (b) value is an inline table containing `workspace = true`.
    """
    if key.endswith(".workspace") and val.strip().rstrip() == "true":
        return True
    if "workspace=true" in val.replace(" ", "") or "workspace = true" in val:
        return True
    return False


def dep_base_key(key):
    """Strip `.workspace` suffix for shorthand form -> the dep name."""
    if key.endswith(".workspace"):
        return key[: -len(".workspace")]
    return key


def main():
    root_text = ROOT_CARGO.read_text(encoding="utf-8")

    # Build workspace member map: name -> (path, full_value_string)
    ws_members = {}      # name -> path string (relative to zed root)
    ws_third = {}        # name -> full value string (crates.io spec)
    for section, lines in parse_toml_sections(root_text):
        if section != "workspace.dependencies":
            continue
        for key, val in parse_dep_table(lines):
            pm = re.search(r'path\s*=\s*"([^"]+)"', val)
            if pm:
                ws_members[key] = pm.group(1)
            else:
                ws_third[key] = val
    print(f"# zed workspace has {len(ws_members)} path members, {len(ws_third)} third-party keys", file=sys.stderr)

    visited = set()
    vendor = {}   # name -> path
    third_used = {}  # name -> spec

    def visit(crate_name):
        if crate_name in visited:
            return
        visited.add(crate_name)
        rel = ws_members.get(crate_name)
        if rel is None:
            return  # not a path member
        vendor[crate_name] = rel
        cargo = ZED / rel / "Cargo.toml"
        if not cargo.exists():
            print(f"# WARN missing {cargo}", file=sys.stderr)
            return
        text = cargo.read_text(encoding="utf-8")
        for section, lines in parse_toml_sections(text):
            # only dep-like sections
            if not (section == "dependencies" or section == "dev-dependencies"
                    or section.startswith("target.") and ".dependencies" in section
                    or section == "build-dependencies"):
                continue
            for key, val in parse_dep_table(lines):
                if not is_workspace_dep(key, val):
                    continue
                name = dep_base_key(key)
                # name resolves through workspace.dependencies
                if name in ws_members:
                    visit(name)
                elif name in ws_third:
                    third_used[name] = ws_third[name]
                else:
                    print(f"# WARN {crate_name}: '{name}' .workspace=true but not in zed workspace", file=sys.stderr)

    visit("gpui")

    # Also pull gpui_platform (dev-dep) and others already in closure
    # Print results
    print("=== VENDOR (Zed-internal path crates in gpui closure) ===")
    for name in sorted(vendor):
        print(f"{name}\t{vendor[name]}")
    print()
    print("=== THIRD_PARTY (workspace keys resolving to crates.io) ===")
    for name in sorted(third_used):
        print(f"{name}\t{third_used[name]}")


if __name__ == "__main__":
    main()
