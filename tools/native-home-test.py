#!/usr/bin/env python3
"""Exercise native Home ownership and transaction handling without a TV."""
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("native_home", Path(__file__).resolve().parents[1] / "native-home.py")
m = importlib.util.module_from_spec(spec)
spec.loader.exec_module(m)

class NativeHome(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        root = Path(self.tmp.name)
        self.stock = {"common": {"firstApp": {"firstAppInNormal": m.LG},
                                "firstAppByPowerOnReason": {"remoteKey": "{LAST_APP}",
                                "localKey": "{LAST_APP}", "upDownKey": "{LAST_APP}"}},
                      "other": {"untouched": True}}
        self.current = {"defaultApps": {"support": True, "_packageIncluded": True,
                                       "categories": {"home": m.LG, "aod": "aod", "kidsApp": "kids"}},
                        "idleApp": {"support": True, "appId": m.LG, "_configuration": "idleApp.json"}}
        self.calls = []
        for name in ("STOCK", "RULES", "PROFILE", "ENABLED", "NOBOOT", "GUARD", "CRASHES"):
            p = patch.object(m, name, root / name)
            p.start()
            self.addCleanup(p.stop)
        p = patch.object(m, "STATE", root)
        p.start()
        self.addCleanup(p.stop)
        m.STOCK.write_text(json.dumps(self.stock))
        for name, func in {
            "installed": lambda: True,
            "safe_installation": lambda: None,
            "guard_link": lambda: None,
            "profiles": lambda: self.current,
            "rescan": self.rescan,
            "select": lambda app: self.calls.append(app),
            "launch": lambda app: self.calls.append(("launch", app)),
        }.items():
            p = patch.object(m, name, func)
            p.start()
            self.addCleanup(p.stop)
        p = patch.object(m.subprocess, "run")
        p.start()
        self.addCleanup(p.stop)

    def rescan(self):
        app = m.read(m.PROFILE)["idleApp"]["appId"] if m.PROFILE.exists() else m.LG
        self.current["idleApp"]["appId"] = app
        self.current["defaultApps"]["categories"]["home"] = app

    def test_rules_preserve_other_config(self):
        d = m.desired(self.current)
        self.assertEqual(d["profile"]["defaultApps"]["categories"]["kidsApp"], "kids")
        self.assertEqual(d["rules"]["common"]["firstApp"], self.stock["common"]["firstApp"])
        self.assertEqual(d["rules"]["other"], self.stock["other"])
        self.assertEqual(d["rules"]["common"]["firstAppByPowerOnReason"]["upDownKey"], "{LAST_APP}")

    def test_enable_disable(self):
        m.enable()
        self.assertTrue(m.ENABLED.exists())
        self.assertTrue(m.NOBOOT.exists())
        self.assertTrue(m.verify(m.APP))
        self.assertEqual(m.read(m.RULES), m.read(m.ENABLED)["rules"])
        m.disable()
        self.assertFalse(m.RULES.exists())
        self.assertFalse(m.PROFILE.exists())
        self.assertFalse(m.ENABLED.exists())
        self.assertTrue(m.verify(m.LG))

    def test_adopt(self):
        cfg = m.desired(self.current)
        m.write(m.PROFILE, cfg["profile"])
        m.write(m.RULES, cfg["rules"])
        self.rescan()
        m.enable(adopt=True)
        self.assertEqual(m.read(m.ENABLED), cfg)

    def test_refuse_foreign_override(self):
        m.write(m.RULES, {"foreign": True})
        with self.assertRaises(RuntimeError):
            m.enable()
        self.assertEqual(m.read(m.RULES), {"foreign": True})
        self.assertFalse(m.ENABLED.exists())

    def test_refuse_external_change_on_disable(self):
        m.enable()
        m.write(m.RULES, {"foreign": True})
        with self.assertRaises(RuntimeError):
            m.disable()
        self.assertTrue(m.ENABLED.exists())
        self.assertTrue(m.PROFILE.exists())

    def test_crash_rollback(self):
        m.enable()
        for _ in range(3):
            m.crash()
        self.assertFalse(m.ENABLED.exists())
        self.assertTrue(m.verify(m.LG))
        self.assertIn(("launch", m.LG), self.calls)

if __name__ == "__main__":
    unittest.main()
