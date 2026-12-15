#!/usr/bin/env python3
"""Host tests of the self-installing IPK payload (no LS2 or real TV writes)."""
import hashlib
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("deploy", Path(__file__).resolve().parents[1] / "native-home/deploy.py")
m = importlib.util.module_from_spec(spec)
spec.loader.exec_module(m)

class Deploy(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        self.dest = root / "installed"
        self.data = root / "data"
        self.source = root / "payload"
        self.source.mkdir()
        for name, value in {"DEST": self.dest, "DATA": self.data, "SOURCE": self.source,
                            "ROLE": root / "role", "LS_MANIFEST": root / "manifest"}.items():
            p = patch.object(m, name, value)
            p.start()
            self.addCleanup(p.stop)
        # CI normally runs unprivileged: mock ownership checks only for the fixture.
        self.secure_dir = m.secure_dir
        self.trusted_file = m.trusted_file
        self.trusted_marker = m.trusted_marker
        p = patch.object(m, "prepare", side_effect=self.prepare)
        self.prepare_mock = p.start()
        self.addCleanup(p.stop)
        p = patch.object(m.subprocess, "run")
        p.start()
        self.addCleanup(p.stop)
        self.files = sorted(m.REQUIRED | {"lib/libavformat-plx.so.63"})
        self.manifest = self.payload("1")
        # The deployment is run through sudo in CI, as on the TV.

    def prepare(self):
        m.ROLE.touch()
        m.LS_MANIFEST.touch()

    def payload(self, version):
        files = {}
        for name in self.files:
            data = (version + ":" + name).encode()
            path = self.source / name
            path.parent.mkdir(exist_ok=True)
            path.write_bytes(data)
            files[name] = {"size": len(data), "sha256": hashlib.sha256(data).hexdigest(),
                           "mode": 0o755 if name == "tvlauncher" or name.endswith(".sh") else 0o644}
        return {"version": version, "files": files}

    def test_first_install_and_fast_path(self):
        self.assertTrue(m.deploy(self.manifest))
        self.assertEqual((self.dest / "tvlauncher").read_bytes(), b"1:tvlauncher")
        self.assertFalse(m.deploy(self.manifest))
        self.assertEqual(self.prepare_mock.call_count, 1)
        m.ROLE.unlink()
        self.assertFalse(m.deploy(self.manifest))
        self.assertEqual(self.prepare_mock.call_count, 2)

    def test_upgrade_preserves_user_data(self):
        m.deploy(self.manifest)
        for name in ("prefs.json", "NOBOOT", "cache.jpg"):
            (self.data / name).write_bytes(b"user data")
        (self.dest / "hbr").mkdir()
        (self.dest / "hbr" / "earc_route-4.4.ko").write_bytes(b"old module")
        old_source = self.dest / "earc_route-0.1.0-source.tar.gz"
        old_source.write_bytes(b"old source")
        new = self.payload("2")
        self.assertTrue(m.deploy(new))
        self.assertFalse((self.dest / "hbr").exists())
        self.assertFalse(old_source.exists())
        self.assertEqual((self.dest / "tvlauncher").read_bytes(), b"2:tvlauncher")
        for name in ("prefs.json", "NOBOOT", "cache.jpg"):
            self.assertEqual((self.data / name).read_bytes(), b"user data")

    def test_corrupt_payload_does_not_replace_existing_program(self):
        m.deploy(self.manifest)
        new = self.payload("2")
        (self.source / "tvlauncher").write_bytes(b"X:tvlauncher")
        with self.assertRaises(RuntimeError):
            m.deploy(new)
        self.assertEqual((self.dest / "tvlauncher").read_bytes(), b"1:tvlauncher")
        self.assertEqual(json.loads((self.dest / m.MARKER).read_text()), self.manifest)

    def test_missing_file_and_repair(self):
        m.deploy(self.manifest)
        (self.dest / "lib/libavformat-plx.so.63").unlink()
        self.assertTrue(m.deploy(self.manifest))

    def test_symlink_source_refused(self):
        target = self.source / "tvlauncher"
        target.unlink()
        target.symlink_to("/etc/passwd")
        with self.assertRaises(OSError):
            m.deploy(self.manifest)
        self.assertFalse((self.dest / m.MARKER).exists())

    def test_writable_source_parent_allowed(self):
        self.source.chmod(0o777)
        self.assertTrue(m.deploy(self.manifest))
        self.assertTrue((self.dest / "tvlauncher").exists())

    def test_writable_runtime_parent_refused(self):
        self.dest.parent.chmod(0o777)
        with self.assertRaises(RuntimeError):
            m.deploy(self.manifest)
        self.assertFalse(self.dest.exists())

    def test_path_traversal_refused(self):
        self.manifest["files"]["../outside"] = self.manifest["files"]["tvlauncher"]
        with self.assertRaises(RuntimeError):
            m.deploy(self.manifest)

if __name__ == "__main__":
    unittest.main()
