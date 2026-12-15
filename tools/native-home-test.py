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

    def test_uninstall_grace_and_upgrade(self):
        root = m.STATE
        apps = root / "apps"
        apps.mkdir()
        app = apps / m.APP
        app.mkdir()
        info = app / "appinfo.json"
        with patch.object(m, "APPINFO", info), patch.object(m, "uninstall", return_value=True) as remove:
            with patch.object(m.time, "monotonic", return_value=100):
                self.assertEqual(m.watch_step(None), (100, False))
            with patch.object(m.time, "monotonic", return_value=159):
                self.assertEqual(m.watch_step(100), (100, False))
            info.touch()
            self.assertEqual(m.watch_step(100), (None, False))
            info.unlink()
            with patch.object(m.time, "monotonic", return_value=200):
                self.assertEqual(m.watch_step(100), (100, True))
            remove.assert_called_once()
            app.rmdir()
            apps.rmdir()
            self.assertEqual(m.watch_step(100), (None, False))

    def test_uninstall_restores_before_cleanup(self):
        m.enable()
        with patch.object(m, "SUPERVISOR_LOCK", m.STATE / "supervisor.lock"), \
                patch.object(m, "package_missing", return_value=True), \
                patch.object(m, "luna"), \
                patch.object(m, "cleanup_runtime", side_effect=lambda: self.assertTrue(m.verify(m.LG))) as cleanup:
            self.assertTrue(m.uninstall())
            cleanup.assert_called_once()
        self.assertFalse(m.ENABLED.exists())
        self.assertIn(("launch", m.LG), self.calls)

    def test_uninstall_restores_home_while_supervisor_busy(self):
        m.enable()
        lock = m.STATE / "supervisor.lock"
        with lock.open("a") as f:
            m.fcntl.flock(f, m.fcntl.LOCK_EX)
            with patch.object(m, "SUPERVISOR_LOCK", lock), \
                    patch.object(m, "package_missing", return_value=True), \
                    patch.object(m, "luna"), patch.object(m, "cleanup_runtime") as cleanup:
                self.assertFalse(m.uninstall())
                cleanup.assert_not_called()
                self.assertTrue(m.verify(m.LG))
                self.assertFalse(m.ENABLED.exists())
        with patch.object(m, "SUPERVISOR_LOCK", lock), \
                patch.object(m, "package_missing", return_value=True), \
                patch.object(m, "luna"), patch.object(m, "cleanup_runtime") as cleanup:
            self.assertTrue(m.uninstall())
            cleanup.assert_called_once()

    def test_uninstall_without_home_enabled(self):
        with patch.object(m, "SUPERVISOR_LOCK", m.STATE / "supervisor.lock"), \
                patch.object(m, "package_missing", return_value=True), \
                patch.object(m, "luna"), patch.object(m, "cleanup_runtime") as cleanup:
            self.assertTrue(m.uninstall())
            cleanup.assert_called_once()
        self.assertEqual(self.calls, [])

    def test_failed_stock_launch_retains_recovery_state(self):
        m.enable()
        with patch.object(m, "launch", side_effect=RuntimeError("temporary LS2 failure")):
            with self.assertRaises(RuntimeError):
                m.disable(show=True)
        self.assertTrue(m.ENABLED.exists())
        self.assertFalse(m.PROFILE.exists())
        m.disable(show=True)
        self.assertFalse(m.ENABLED.exists())

    def test_self_uninstall_order(self):
        m.enable()
        with patch.object(m, "RUNTIME", m.D), patch.object(m, "luna",
                side_effect=lambda uri, args: self.calls.append((uri, args))):
            m.self_uninstall()
        self.assertTrue(m.verify(m.LG))
        self.assertFalse(m.ENABLED.exists())
        self.assertEqual(self.calls[-2:], [
            ("launch", m.LG),
            ("luna://com.webos.appInstallService/remove", {"id": m.APP})])

    def test_self_uninstall_refuses_when_stock_launch_fails(self):
        m.enable()
        with patch.object(m, "RUNTIME", m.D), patch.object(m, "luna") as remove, \
                patch.object(m, "launch", side_effect=RuntimeError("LG Home unavailable")):
            with self.assertRaises(RuntimeError):
                m.self_uninstall()
            remove.assert_not_called()
        self.assertTrue(m.ENABLED.exists())

    def test_self_uninstall_with_home_off(self):
        with patch.object(m, "RUNTIME", m.D), patch.object(m, "luna",
                side_effect=lambda uri, args: self.calls.append((uri, args))):
            m.self_uninstall()
        self.assertEqual(self.calls, [
            ("launch", m.LG),
            ("luna://com.webos.appInstallService/remove", {"id": m.APP})])

    def test_lightweight_poll_skips_home_services(self):
        m.enable()
        with patch.object(m, "package_missing", return_value=False), \
                patch.object(m, "present", return_value=True), \
                patch.object(m, "installed") as installed, patch.object(m, "luna") as luna:
            self.assertEqual(m.watch_step(None, check_home=False), (None, False))
            installed.assert_not_called()
            luna.assert_not_called()

    def test_crash_rollback(self):
        m.enable()
        for _ in range(3):
            m.crash()
        self.assertFalse(m.ENABLED.exists())
        self.assertTrue(m.verify(m.LG))
        self.assertIn(("launch", m.LG), self.calls)

if __name__ == "__main__":
    unittest.main()
