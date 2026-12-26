#!/usr/bin/env python3
# Copyright (C) 2026 The Suhina contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Exercise the packager without launching programs, Git or a DAW."""

import importlib.util
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest import TestCase, main, mock
from zipfile import ZipFile

spec = importlib.util.spec_from_file_location("pilot", Path(__file__).with_name("pilot-package.py"))
pilot = importlib.util.module_from_spec(spec)
spec.loader.exec_module(pilot)


class PackageTests(TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.candidate = self.root / "candidate"
        self.candidate.mkdir()
        self.out = self.root / "out"
        for name in pilot.BINS:
            pe = b"MZ" + bytes(58) + (64).to_bytes(4, "little") + b"PE\0\0\x64\x86"
            (self.candidate / name).write_bytes(pe + name.encode())
        (self.candidate / "private.wav").write_bytes(b"never ship")
        self.extra = []
        stub = mock.patch.object(pilot, "git", side_effect=self.fake_git)
        stub.start()
        self.addCleanup(stub.stop)

    def fake_git(self, command, *args):
        if command == "rev-parse":
            return "a" * 40
        self.assertEqual(command, "archive")
        with ZipFile(args[1].removeprefix("--output="), "x") as source:
            source.comment = args[2].encode()
            for name in ["Cargo.toml", "Cargo.lock", "pressure-runtime/Cargo.toml",
                         "pressure-runtime/Cargo.lock", "LICENSE", "NOTICE", "ATTRIBUTION.md",
                         pilot.FAUST + "all.lib", "devices/fm-synth/LICENSE-APACHE",
                         "crates/stretch/LICENSE-signalsmith.txt", pilot.GUIDE, *self.extra]:
                source.writestr(name, name)

    def test_inventory_and_no_overwrite(self):
        pin = pilot.stage(self.candidate, self.out)
        self.assertEqual(pilot.verify(self.out, pin), "a" * 40)
        with ZipFile(self.out / pilot.APP) as app:
            self.assertNotIn("private.wav", app.namelist())
            self.assertIn("PILOT.md", app.namelist())
            self.assertIn("faust/all.lib", app.namelist())
        with self.assertRaisesRegex(ValueError, "Output must be new"):
            pilot.stage(self.candidate, self.out)
        with self.assertRaisesRegex(ValueError, "isolated"):
            pilot.stage(self.candidate, self.candidate / "inside")

    def test_tampering(self):
        pin = pilot.stage(self.candidate, self.out)
        with self.assertRaisesRegex(ValueError, "Manifest"):
            pilot.verify(self.out, "0" * 64)
        extra = self.out / "private.wav"
        extra.touch()
        with self.assertRaisesRegex(ValueError, "inventory"):
            pilot.verify(self.out, pin)
        extra.unlink()
        for name in (pilot.APP, pilot.SOURCE):
            archive = self.out / name
            original = archive.read_bytes()
            archive.write_bytes(original + b"edit")
            with self.assertRaisesRegex(ValueError, "Archive"):
                pilot.verify(self.out, pin)
            archive.write_bytes(original)

    def test_reject_unsafe_source(self):
        for name in ("../file", "C:/file", "LICENSE.", "license", ".env", "file.key"):
            self.extra = [name]
            with self.subTest(name=name), self.assertRaises(ValueError):
                pilot.stage(self.candidate, self.out)
            self.assertFalse(self.out.exists())

    def test_invalid_and_missing_programs(self):
        path = self.candidate / pilot.BINS[-1]
        path.write_bytes(b"wrong")
        with self.assertRaisesRegex(ValueError, "x64 PE"):
            pilot.stage(self.candidate, self.out)
        self.assertFalse(self.out.exists())
        path.unlink()
        with self.assertRaisesRegex(ValueError, "regular file"):
            pilot.stage(self.candidate, self.out)
        self.assertFalse(self.out.exists())


if __name__ == "__main__":
    main()
