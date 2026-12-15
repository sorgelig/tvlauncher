# LG C4 / webOS 25 integration

The C4 on webOS 25 (10.x, firmware 33.31.24) uses Flutter Home rather than the legacy executable. The native launcher binary was tested on this TV with a Yamaha RX-V771 over ARC.

## Tested on the TV
- Manual and cold-boot Home takeover, app/HDMI switching and Home during film playback.
- Jellyfin direct playback, fast seeking, DTS passthrough, and local TrueHD-to-AC3 conversion.
- Optional generic compositor-based early startup: trigger about 14.6 s, mapper starts about 16.1 s, takeover completes about 21.4 s versus about 32 s previously.

This branch incorporates the tested v2 takeover script and preserves the upstream native-Home implementation as takeover-legacy.sh. The package/deploy changes and automatic role installation are new and need hardware regression testing. Audio conversion is unchanged. The C1-specific HBR module is no longer bundled. The userspace HBR route is retained for independently installed compatible drivers.

## Installation
Install the release package or deploy as usual. On Flutter Home, takeover.sh prepare installs the same dedicated LS2 role used in the successful manual tests, if both role and manifest are absent. Existing files are preserved. The role is privileged and scoped to the launcher executable; it includes wildcard bus permissions for unnamed clients and the player name. It persists on /var, including when stock Home is restored, to permit standalone playback. It can be removed manually if no longer needed (see below).

With SSH available:
```sh
cd /media/developer/tvlauncher
sh takeover.sh prepare
sh takeover.sh on
sh takeover.sh boot on
```
Start as Home in the GUI controls the same boot hook. Normal startup does not install a compositor filter on Flutter Home.

## Optional early start
The tested generic installer is archived in tools/webosbrew-early.sh; it is not installed or run by the standard package. It is specific to a setup that already has /home/root/magic_mapper.py and the normal start_magic_mapper hook. Copy it to the TV and run it explicitly as root (on/off/status). It manages its own filter and LS2 service and retains ordinary boot hooks as fallbacks. Do not enable it on an unrelated configuration without reviewing the code. Disable only early Home takeover using /var/lib/webosbrew/early-start/DISABLE_TVLAUNCHER.

## Recovery
```sh
cd /media/developer/tvlauncher
sh takeover.sh boot off
sh takeover.sh off
```
If needed, disable early startup with the optional installer's off command. NOBOOT prevents the normal and optional early Home hooks from activating. A full reboot with startup disabled restores the stock manifest; the bind mount is RAM-only. To remove the dedicated playback role after stopping the launcher:
```sh
rm -f /var/luna-service2/manifests.d/tvlauncher.json /var/luna-service2/roles.d/tvlauncher.role.json
ls-control scan-volatile-dirs
```
Only remove these files if they were installed for tvlauncher. The watchdog restores stock Home after three recorded crashes within a minute. Hangs may require manual recovery.

## Scope
Legacy early-start tests continue to exercise the original script. The integrated packaging, role preparation and workflow changes are not yet tested on hardware.
