#!/usr/bin/env python3
"""Writes crates/openfilter-core/src/opcode_names.tsv from OpenSRO's source.

OpenFilter names an opcode the way OpenSRO's server code names it, and no
other way: this reads the `Op...` constants of an OpenSRO checkout and turns
each into a few plain words. Nothing is taken from anywhere else.

    tools/opcode_names.py /path/to/opensro [revision]

The checkout is only read (`git grep` on the revision, `origin/dev` unless
given). Run it again when OpenSRO adds opcodes, and commit the result.
"""

import re
import subprocess
import sys
from pathlib import Path

CONST = re.compile(
    r"^(?P<path>[^:]+):\s*(?:const\s+)?(?P<name>(?:legacy)?[Oo]p[A-Z][A-Za-z0-9_]*)\s+(?:uint16\s+)?=\s*0x(?P<hex>[0-9A-Fa-f]{4})\b"
)
WORD = re.compile(r"[A-Z]+(?![a-z])|[A-Z][a-z0-9]*|[a-z0-9]+")

# Short forms the constants use, written out.
LONGER = {
    "ack": "answer",
    "r": "answer",
    "res": "answer",
    "result": "answer",
    "req": "request",
    "cos": "pet or mount",
    "alc": "alchemy",
    "pvp": "pvp",
    "npc": "npc",
    "gm": "gm",
    "hp": "hp",
    "mp": "mp",
    "sp": "sp",
    "exp": "exp",
    "id": "id",
    "ibuv": "captcha",
    "term": "terminate",
    "unsum": "unsummon",
    "reg": "register",
    "chg": "change",
    "del": "delete",
    "grad": "graduation",
    "char": "character",
}
# File and package names that run words together, written apart; an empty
# one adds nothing to its constants' own words.
SUBJECTS = {
    "avatarwire": "avatar",
    "characterlock": "",
    "compositeextra": "composite",
    "deadstate": "",
    "destmove": "",
    "freepvp": "free pvp",
    "grounditem": "ground item",
    "guildgphistory": "guild",
    "guildplate": "guild",
    "guildrecall": "guild",
    "guildvote": "guild",
    "itemop": "",
    "jobsuit": "job suit",
    "loginack": "",
    "monstermove": "",
    "npcspawn": "npc spawn",
    "npctalk": "npc talk",
    "retailgw": "retail gateway",
    "servicescroll": "service scroll",
    "skillwithdraw": "skill",
    "specialtytrade": "specialty trade",
    "stallnet": "stall",
    "titlescroll": "title scroll",
}
# File names that say nothing about the subject.
PLAIN_FILES = {"wire", "opcodes", "handler", "handlers", "session", "codec", "proto", "types"}


def words(text):
    return [w.lower() for w in WORD.findall(text.replace("PvP", "Pvp"))]


def subject(path):
    """The words a constant's file adds: its package, or its file in the
    session package."""
    parts = Path(path).parts
    package, stem = parts[-2], Path(parts[-1]).stem
    stem = re.sub(r"\d+$", "", stem)
    name = stem if package in ("session", "proto") else package
    if name in PLAIN_FILES:
        return []
    if name in SUBJECTS:
        return SUBJECTS[name].split()
    return [w for part in name.split("_") for w in words(part)]


def plain(name, path):
    if name == "OpHwanLevel":
        return "title scroll level"
    legacy = name.startswith("legacy")
    core = re.sub(r"^(legacy)?[Oo]p", "", name)
    out = [LONGER.get(w, w) for w in words(core)]
    lead = [LONGER.get(w, w) for w in subject(path)]
    joined = "".join(words(core))
    # Say the subject once: not when the constant already names it.
    if lead and not all(w.rstrip("s") in joined for w in subject(path)):
        # "specialty trade" before "trade prices" says trade once.
        while lead and out and lead[-1] == out[0]:
            lead = lead[:-1]
        out = lead + out
    text = " ".join(out)
    return text + " (older clients)" if legacy else text


def rank(path, name):
    """Which of two constants with one number names it: the session code
    first, the retail gateway's and the older clients' names last."""
    return (
        name.startswith("legacy"),
        "/retailgw/" in path,
        "/session/" not in path,
        path,
        name,
    )


def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    checkout = sys.argv[1]
    revision = sys.argv[2] if len(sys.argv) > 2 else "origin/dev"
    commit = subprocess.run(
        ["git", "-C", checkout, "rev-parse", "--short=12", revision],
        check=True, capture_output=True, text=True,
    ).stdout.strip()
    grep = subprocess.run(
        ["git", "-C", checkout, "grep", "-h", "--full-name", "-H", "-E",
         r"^\s*(const\s+)?(legacy)?[Oo]p[A-Z][A-Za-z0-9_]*\s+(uint16\s+)?=\s*0x[0-9A-Fa-f]{4}\b",
         revision, "--", "server/internal"],
        check=True, capture_output=True, text=True,
    ).stdout
    found = {}
    for line in grep.splitlines():
        line = line.split(":", 1)[1] if line.startswith(revision + ":") else line
        m = CONST.match(line)
        if not m or m["path"].endswith("_test.go"):
            continue
        code = int(m["hex"], 16)
        entry = (rank(m["path"], m["name"]), m["name"], m["path"])
        if code not in found or entry < found[code]:
            found[code] = entry
    out = Path(__file__).resolve().parent.parent / "crates/openfilter-core/src/opcode_names.tsv"
    with out.open("w", encoding="utf-8", newline="\n") as f:
        f.write("# OpenSRO's opcodes by name. Written by tools/opcode_names.py: do not edit.\n")
        f.write(f"# From the Op constants of OpenSRO's server/internal at {commit}.\n")
        f.write("# opcode\tname\tconstant\twhere\n")
        for code in sorted(found):
            _, name, path = found[code]
            f.write(f"0x{code:04X}\t{plain(name, path)}\t{name}\t{path}\n")
    print(f"{len(found)} opcodes from {commit} -> {out}")


if __name__ == "__main__":
    main()
