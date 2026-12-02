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
the remote and turn the TV back on normally. Do not uninstall the native IPK
or update TV firmware while native Home is enabled. Turn it off first.
The guard attempts recovery after an uninstall or repeated launcher failures,
but cannot repair a loss of root access or foreign modifications.

Emergency SSH rollback:

    python3 /var/lib/webosbrew/tvlauncher-runtime/native-home.py off

If the manager cannot run, remove only this project's bootd override
(/var/luna/preferences/bootd.json) and profile override
(/var/webos-profile/override/tvlauncher_native_test_profile.json), rescan the
system profile, set default Home back to com.webos.app.home, and remove
/var/lib/webosbrew/tvlauncher-native/enabled.json. Power-cycle normally.
Never remove another application's overrides. NOBOOT can stay in place to
keep the original takeover off.
