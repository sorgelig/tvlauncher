# Native Home (webOS 25)

Experimental alternative to the bind mount, tested on an LG C4. The native IPK's
registered Home app uses the rooted Homebrew service and a supervisor to run the
shared launcher binary outside the jail. Requires root-enabled Homebrew,
Python 3, and SSH for recovery. No system partition or snapshot is changed.

Install the self-contained org.sorgelig.tvlauncher.home IPK using Dev Manager,
then open tvlauncher from LG Home. No SSH, SCP or separate binary is needed
for normal installation. The root-enabled bridge verifies and deploys the
included executable, libraries and scripts into /var/lib/webosbrew/tvlauncher-runtime,
with a separate LS2 role for that executable. User data stays at
/media/developer/tvlauncher. No LG directory permissions are changed.
prepares the playback role, and preserves all user files. Later launches skip
deployment when the installed payload matches. Install a newer IPK and open
it to update. Disable any existing mount takeover before opening the native app. In its Settings > This TV > Startup,
enable Start as Home. Turning the switch off restores the stock Home profile
and bootd configuration. Home/Back then exit the ordinary native app. The
Open LG Home action explicitly launches LG Home without changing startup;
Home returns to tvlauncher. The older shortcut IPK is optional.

For the previously tested manual configuration, copy the new native-home.py
and native-home-guard.sh scripts to /media/developer/tvlauncher and run:

    chmod 755 /media/developer/tvlauncher/native-home-guard.sh
    python3 /media/developer/tvlauncher/native-home.py adopt

This only adopts matching profile and boot overrides. Then update the binary
and native IPK. Do not use adopt for someone else's configuration.

SSH control: native-home.py on, off, status, stock. The old takeover is kept,
but NOBOOT prevents its boot hook from competing with native Home. To return
to the original takeover after disabling native Home, run takeover.sh boot on
and takeover.sh on. The native Home guard is independent of Magic Mapper.

Bootd loads its rules at full power-on. After changing modes, power off with
the remote and turn the TV back on normally. The persistent IPK guard runs even when Start as Home is off. After the
application has been continuously absent for at least 60 seconds, it restores
and launches LG Home if needed, then waits for the supervisor to exit before
removing the dedicated runtime, matching LS2 role/manifest and its boot hook. Settings, accounts, artwork, NOBOOT and the legacy installation remain.
An upgrade that restores appinfo within the grace period is not an uninstall.
Recovery retries transient service failures; foreign overrides are retained.
When uninstalling tvlauncher from its own Apps menu, a detached root helper
restores and launches LG Home before requesting IPK removal. If recovery
fails, removal is not requested; diagnostics are in
/var/lib/webosbrew/tvlauncher-native/self-uninstall.log.
The guard checks package presence every 15 seconds, but verifies Home via LS2
only once per minute to reduce service traffic during playback.
For firmware updates, disable Start as Home first. The guard cannot repair a
loss of root access or foreign modifications. SSH remains useful for recovery.

Emergency SSH rollback:

    python3 /var/lib/webosbrew/tvlauncher-runtime/native-home.py off

If the manager cannot run, remove only this project's bootd override
(/var/luna/preferences/bootd.json) and profile override
(/var/webos-profile/override/tvlauncher_native_test_profile.json), rescan the
system profile, set default Home back to com.webos.app.home, and remove
/var/lib/webosbrew/tvlauncher-native/enabled.json. Power-cycle normally.
Never remove another application's overrides. NOBOOT can stay in place to
keep the original takeover off.
