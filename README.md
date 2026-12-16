# tvlauncher

This branch provides the native Home mode tested on LG C4 / webOS 25. See [Native Home](docs/native-home.md) for installation and recovery, and [C4 releases](docs/c4-release.md) for the release process.

**A native Home screen and media player for rooted LG webOS TVs.**

Press Home to pick up where you left off on Jellyfin or Plex, see what’s on live TV, or launch an app. tvlauncher puts them on one remote-friendly screen with an Android TV-style layout. Written in Rust, it draws through LG’s SDL2 and OpenGL ES stack without a browser or WebView.

[**Download a C4 release**](https://github.com/sorgelig/tvlauncher/releases) · [Installation and rollback](#install-on-your-tv) · [Screenshots](#screenshots) · [User and developer guide](docs/guide.md)

![tvlauncher Home with a movie backdrop, Continue watching cards with progress bars, and an app row](docs/home.png)

*Desktop simulator with real movie and TV titles, generated artwork and fictional watch history. The upstream project was developed on an LG C1 running webOS 6.5.3; this branch has been tested on an LG C4 running webOS 25 (firmware 33.31.24). Other models and firmware versions are unverified.*

## What you can do

- **Make Home yours.** Pin, reorder or hide apps, switch HDMI inputs, and choose which tabs appear, in what order, for each profile. Use the D-pad to move around and hold OK for an item’s menu. The Magic Remote’s pointer stays off; a click acts as OK.
- **Browse Jellyfin and Plex without opening another app.** Open a movie or episode from Continue watching to choose **Resume** or **From the start**, with Resume focused by default. On a Manager profile, hold OK to snooze a Continue watching card for a day, a week or a month. Use the magnifying glass to the left of Home to find titles across your visible libraries. The heading shows your query as you type, with live poster results even when the servers are offline. Posters grow slightly as you move focus between them. Browse poster libraries to explore seasons, episodes, cast and related titles. Cached rows stay visible when your server is asleep; tvlauncher doesn’t wake it.
- **Choose a library language per profile.** [Use a linked Seerr account](docs/guide.md#library-language) to show translated titles and summaries in your libraries without changing server metadata, audio or subtitles.
- **Discover something new.** [Connect Seerr and optionally Watcharr](docs/guide.md#discover) to browse missing titles, request films or seasons, and get suggestions from your watched history and ratings. Discover does not save outside-library artwork or metadata to disk; library Search still works offline.
- **Play films and episodes in the launcher.** Get chapters, seek thumbnails, subtitle and audio controls (including a wider audio selector with source codec and channels), and skip or next-episode prompts when the server provides the relevant metadata. The built-in player remembers your subtitle choices per title and profile. You can also open titles in an external app, such as Native Jelly or PlxNative.
- **Send surround audio to your receiver.** The player supports AAC, Dolby Digital (AC-3) and Dolby Digital Plus (E-AC-3, including Atmos). Native DTS core passthrough and local E-AC-3 conversion support ARC receivers. See [receiver compatibility](#dts-truehd-and-earc).
- **Watch live TV from your own source.** Bring an M3U playlist or Xtream Codes login and an XMLTV guide. Browse what’s on now and next, favourite channels and watch in the built-in player. No channels are bundled.
- **Give each viewer a profile.** Managers, Adults and Kids can have separate media sign-ins, tabs and playback preferences, with illustrated avatars and optional PINs. Managers can choose which apps Kids see.
- **Keep shared settings separate.** Use **This TV** to manage startup, receiver setup, live sources, opt-in unofficial YouTube recommendations and optional blocking of LG ads and telemetry. **Diagnostics** shows the TV model, firmware, fork and upstream launcher versions, and last completed library refreshes.

## Install on your TV

### LG C4 / webOS 25 (recommended)

You need a **rooted LG TV with the Homebrew Channel**, Python 3 and SSH for emergency recovery. This replaces the Home screen; it is not a store app.

1. Download the `org.sorgelig.tvlauncher.home_<version>_arm.ipk` from this fork's [C4 releases](https://github.com/sorgelig/tvlauncher/releases).
2. Install it with webOS Dev Manager and launch tvlauncher from LG Home.
3. In **Settings → This TV → Startup**, enable **Start as Home** if desired.

The IPK includes the native launcher, libraries and deployment scripts. For upgrades, install the newer IPK and launch it. User settings are preserved. Read [Native Home](docs/native-home.md) for safe uninstall, startup, recovery and prerequisites before enabling Home takeover.

### Legacy installation

For the upstream legacy installation method, see [the C4 integration notes](docs/webos25.md) and [upstream releases](https://github.com/Mokto/tvlauncher/releases). The following instructions describe the legacy tarball, not the C4 release IPK.

1. Download `tvlauncher-<version>-webos-arm.tar.gz` from [Releases](https://github.com/Mokto/tvlauncher/releases) and unpack it.
2. From the unpacked directory, run `./install.sh root@<tv-ip> on`. It copies the files to `/media/developer/tvlauncher` and activates tvlauncher as Home for this boot. No toolchain needed.
3. Press Home on your remote. To configure media, press Up from the first row and navigate to the cog. Start at boot and LG privacy switches are off by default.

**To go back:** run `ssh root@<tv-ip> sh /media/developer/tvlauncher/takeover.sh off`, or reboot if **Start as Home** is off. Three crashes in a minute also restore the previous Home; a hang needs a manual rollback or reboot.

**Optional app icon:** install the separate `org.sorgelig.tvlauncher_0.1.0_all.ipk` with webOS Dev Manager on a rooted TV with Homebrew Channel. The icon toggles the existing native launcher without changing its startup preference. See [standalone mode](docs/standalone.md).

**To keep it after reboot:** enable **Settings → This TV → Startup → Start as Home**. Turn that off before rolling back permanently, or run `ssh root@<tv-ip> sh /media/developer/tvlauncher/takeover.sh boot off` before `takeover.sh off`. To update, run the installer from the new release.

## Screenshots

### Movie library

Browse posters while the focused film’s backdrop and synopsis stay in view.

![Movies tab with Arrival selected above a grid of films](docs/movies.png)

### Built-in player

Scrub with a preview thumbnail or open subtitles, audio, chapters and playback options from the same bar. Show a second text subtitle track at the top for a translation. This simulator capture uses generated artwork in place of video.

![The Martian player controls with a seek thumbnail, timeline and audio and subtitle buttons](docs/player.png)

### Profiles

Choose who’s watching to load their media accounts, tabs and playback preferences.

![Who’s watching screen with three illustrated profile avatars](docs/profiles.png)

### Settings

Managers can edit or delete other profiles without switching viewers. Open **This TV** for settings shared by everyone.

![Settings with separate Profiles and This TV sections, showing the shared device settings](docs/settings.png)

<details>
<summary>More screenshots: Shows, movie details and Live TV</summary>

![Shows tab with Severance selected alongside Andor, Breaking Bad, Chernobyl, Planet Earth II and The Bear](docs/shows.png)

![Movie detail page for The Martian with a 4K label and a Resume button](docs/title.png)

![Live TV guide with channel logos, favourite markers and programme times](docs/live-tv.png)

</details>

## Set up your media

- **Jellyfin and Plex:** Go to **Settings → Profiles → [profile] → Media accounts**. Authorize Jellyfin via Quick Connect or Plex via `plex.tv/link`. More on [Jellyfin](docs/guide.md#jellyfin), [Plex](docs/guide.md#plex) and [library tabs](docs/guide.md#library-tabs).
- **Live TV:** Go to **Settings → This TV → Shared media → Channels** and add your source. Add an XMLTV address under **Guide** if your source doesn’t supply one. See [supported streams and guide setup](docs/guide.md#live-tv).
- **Kids:** Use a restricted media-server account as well as the launcher’s allowed-app list. A profile PIN protects the launcher’s profile picker, not webOS or what an approved external app can show. See [profile controls and limits](docs/guide.md#profiles).

## Playing films

The built-in player uses LG’s hardware decoder when the TV supports the stream. It can fall back to a server transcode rather than re-encoding the video on the TV. Direct Play supports compatible H.264, H.265, AV1 and VP9 streams, with HDR10 and supported Dolby Vision profiles. Subtitles include plain text, styled ASS/SSA and image-based tracks such as PGS on Direct Play. The player streams as it goes, including when resuming or seeking, without waiting for the whole file. The film player runs in a separate process so a player crash doesn’t take down Home. The player’s **Info** panel explains why the server is converting a title. See the [playback guide](docs/guide.md#playing-films) for format limits and controls.

### DTS, TrueHD and eARC

On TVs advertising native DTS, the player sends the DTS core directly. DTS, TrueHD and other supported decoded audio are locally converted to E-AC-3 when passthrough is unavailable. Full native DTS-HD MA/X and TrueHD from internal applications over eARC remain unverified on this branch.

Set LG's **Digital Sound Output** to **Pass Through**. For ARC receivers that decode DD+ but omit it from their CEC capabilities (verified on Yamaha RX-V771), enable **Settings → This TV → Receiver setup → Force E-AC3 on ARC**. The override is reapplied before built-in playback, only on ARC. Turning it off stops reapplying it; reboot to clear the current override.

Under **Settings → This TV → Receiver setup**, **Advanced audio passthrough** enables the optional legacy/HBR carrier. **Prefer E-AC3 transcoding** (off by default) decodes DTS-HD MA/X locally rather than sending the core if full HBR is unavailable; regular DTS remains native when possible. Both settings apply to all profiles. The local converter preserves 32, 44.1 and 48 kHz, resamples higher source rates to 48 kHz with libswresample, and folds 7.1 into 5.1. HBR requires an independently installed compatible `earc_route` driver; no driver or installer is bundled. [Native Jelly PR #46](https://github.com/sostk/native-jelly/pull/46) documents the original implementation.

## Build and contribute

See the [build and simulator guide](docs/guide.md#build-try-and-undo), [screenshot recipe](docs/guide.md#render-the-readme-screenshots), [compatibility and hardware checklist](docs/compatibility.md), and [changelog](CHANGELOG.md). If you test on hardware, include the TV model and firmware; for eARC, include what your receiver reports as the input format.

[GPL-3.0-or-later](LICENSE) · [Third-party notices](THIRD-PARTY-NOTICES.md)
