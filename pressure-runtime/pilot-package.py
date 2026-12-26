#!/usr/bin/env python3
# Copyright (C) 2026 The Suhina contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Stage and check a private, portable Windows x64 rehearsal with Python 3.11+."""

import argparse
import hashlib
import json
from pathlib import Path, PurePosixPath
import re
import stat
import subprocess
import tempfile
from zipfile import ZipFile, ZipInfo, ZIP_DEFLATED

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
BINS = ("Pressure.exe", "pressure-runtime.exe", "suhina-cli.exe",
        "suhina-lua-runner.exe", "suhina-plugin-host.exe")
APP = "pressure-windows-x64.zip"
SOURCE = "source.zip"
MANIFEST = "manifest.json"
GUIDE = "pressure-runtime/pilot-windows.md"
FAUST = "third_party/faust-libraries/"
STATUS = "private rehearsal only, binary-to-source correspondence unverified"


def require(ok, message):
    if not ok:
        raise ValueError(message)


def regular(path):
    require(path.is_file() and not (
        getattr(path.lstat(), "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT
    ) and not path.is_symlink(), f"Expected a regular file: {path.name}")
    return path


def digest(path):
    with regular(path).open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def check_pe(data, name):
    offset = int.from_bytes(data[60:64], "little")
    require(data.startswith(b"MZ") and offset >= 64 and
            data[offset:offset + 6] == b"PE\0\0\x64\x86", f"Expected x64 PE: {name}")


def members(archive):
    names = set()
    folded = set()
    for entry in archive.infolist():
        name = entry.filename.rstrip("/")
        parts = name.split("/")
        require(name.casefold() not in folded and "\\" not in name and ":" not in name
                and all(p not in ("", ".", "..") and not p.endswith((" ", ".")) for p in parts)
                and not stat.S_ISLNK(entry.external_attr >> 16), f"Unsafe ZIP entry: {name}")
        folded.add(name.casefold())
        if not entry.is_dir():
            names.add(name)
    return names


def resources(source):
    names = members(source)
    required = {"Cargo.toml", "Cargo.lock", "pressure-runtime/Cargo.toml",
                "pressure-runtime/Cargo.lock", "LICENSE", "NOTICE", "ATTRIBUTION.md",
                FAUST + "all.lib", "devices/fm-synth/LICENSE-APACHE",
                "crates/stretch/LICENSE-signalsmith.txt"}
    require(required <= names, "Incomplete source archive")
    files = {}
    for name in sorted(names):
        path = PurePosixPath(name)
        require(not any(p.lower() in (".git", ".env", "credentials.json", ".ssh")
                        for p in path.parts)
                and path.suffix.lower() not in (".pem", ".key", ".pfx", ".exe", ".dll"),
                f"Review unexpected source entry: {name}")
        if name.startswith(FAUST):
            files["faust/" + name[len(FAUST):]] = name
        elif name in ("LICENSE", "NOTICE", "ATTRIBUTION.md", "README.md"):
            files[name] = name
        elif (path.name.startswith(("LICENSE", "NOTICE", "COPYING", "OFL."))
              or "licenses" in path.parts or (name.startswith("packs/") and path.name == "README.md")):
            files["notices/" + name] = name
    if GUIDE in names:
        files["PILOT.md"] = GUIDE
    return files


def verify(folder, expected):
    require({p.name for p in folder.iterdir()} == {MANIFEST, SOURCE, APP},
            "Unexpected package inventory")
    manifest = folder / MANIFEST
    require(digest(manifest) == expected.lower(), "Manifest SHA-256 mismatch")
    info = json.loads(manifest.read_bytes())
    require(info["status"] == STATUS and info["schema"] == 1, "Wrong package type")
    require(info["archives"] == {n: digest(folder / n) for n in (SOURCE, APP)},
            "Archive SHA-256 mismatch")
    with ZipFile(folder / SOURCE) as source, ZipFile(folder / APP) as app:
        require(source.comment.decode("ascii") == info["commit"]
                and re.fullmatch("[0-9a-f]{40,64}", info["commit"]), "Wrong source commit")
        require(source.testzip() is None, "Invalid source CRC")
        files = resources(source)
        require(members(app) == set(BINS) | set(files), "Wrong application inventory")
        for name, src in files.items():
            require(app.read(name) == source.read(src), f"Resource mismatch: {name}")
        hashes = {}
        for name in BINS:
            data = app.read(name)
            check_pe(data, name)
            hashes[name] = hashlib.sha256(data).hexdigest()
        require(hashes == info["binaries"], "Binary SHA-256 mismatch")
    return info["commit"]


def git(*args):
    return subprocess.check_output(["git", *args], cwd=ROOT).decode("ascii").strip()


def stage(candidate, out):
    candidate = candidate.resolve(strict=True)
    out = out.absolute()
    require(not out.exists() and not out.is_symlink(), "Output must be new")
    for protected in (ROOT, candidate, ROOT.parent / "PressureStudioMain"):
        require(not out.resolve().is_relative_to(protected.resolve()), "Use isolated output")
    commit = git("rev-parse", "--verify", "HEAD")
    out.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=out.parent) as temp:
        folder = Path(temp) / "bundle"
        folder.mkdir()
        git("archive", "--format=zip", "--output=" + str(folder / SOURCE), commit)
        hashes = {}
        with ZipFile(folder / SOURCE) as source, ZipFile(folder / APP, "x") as app:
            files = resources(source)
            for name in sorted(set(BINS) | set(files)):
                if name in BINS:
                    data = regular(candidate / name).read_bytes()
                    check_pe(data, name)
                    hashes[name] = hashlib.sha256(data).hexdigest()
                else:
                    data = source.read(files[name])
                app.writestr(ZipInfo(name), data, compress_type=ZIP_DEFLATED, compresslevel=6)
        info = {"schema": 1, "status": STATUS, "commit": commit, "binaries": hashes,
                "archives": {n: digest(folder / n) for n in (SOURCE, APP)}}
        manifest = folder / MANIFEST
        manifest.write_bytes((json.dumps(info, indent=2, sort_keys=True) + "\n").encode())
        pin = digest(manifest)
        verify(folder, pin)
        folder.rename(out)
    return pin


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="action", required=True)
    build = commands.add_parser("stage")
    build.add_argument("--candidate", type=Path, required=True)
    build.add_argument("--out", type=Path, required=True)
    check = commands.add_parser("verify")
    check.add_argument("folder", type=Path)
    check.add_argument("--sha256", required=True)
    args = parser.parse_args()
    if args.action == "stage":
        print("Manifest SHA-256", stage(args.candidate, args.out))
    else:
        print("Verified", verify(args.folder, args.sha256), STATUS)
