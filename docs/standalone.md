# Standalone icon and temporary Home switching

Install the native package as usual, then install the optional
`org.sorgelig.tvlauncher_0.1.0_all.ipk` with webOS Dev Manager.
It uses the installed, root-enabled Homebrew Channel service to invoke its
local switch script. It requires the existing executable and LS2 playback
role under `/media/developer/tvlauncher`; it does not include another binary.

Select **tvlauncher** in the app list (including tvlauncher's own Apps row).

| Current mode | Icon action |
| --- | --- |
| tvlauncher is Home | Restore LG Home for this session |
| LG Home, Start as Home enabled | Reactivate tvlauncher Home |
| LG Home, Start as Home disabled (or NOBOOT present) | Open standalone tvlauncher |
| Standalone tvlauncher running | Request a clean exit |

The shortcut never changes the startup preference, early-start hooks,
or NOBOOT. Standalone mode uses a distinct window identity, skips Home's
registration/crash counter, and exits on Back from its landing page.
The Home key also requests a clean exit when received by the raw Home
watcher. All modes share settings, accounts and media libraries.

This experimental integration requires hardware testing. For diagnostics,
see `/tmp/tvlauncher-standalone-launch.log` and `/tmp/tvlauncher.log`.
Uninstalling the IPK removes the shortcut only; it does not remove the native
installation or change startup.
