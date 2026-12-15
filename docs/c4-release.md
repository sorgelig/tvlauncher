# C4 / webOS 25 releases

The public release branch is `c4_webos25`. Development and on-TV testing can
continue on separate branches using their existing IPK-only Build workflow.

## Versioning

`native-home/appinfo.json` is the single source of truth for the native IPK
version. It uses three numeric components, for example `0.1.34`.
The Makefile derives the IPK filename from it, the package builder embeds it in
the webOS manifest and package metadata, and the validator checks both.
The Rust crate retains the upstream version separately.

Use a higher patch version for fixes or small changes, and a higher minor
version for a larger release. Do not reuse an already published version.
C4 releases use tags such as `c4-v0.1.34` to avoid upstream `v*` tags and
their release workflows.

## Publish

GitHub requires a manually dispatched workflow to be present on the repository's
default branch. Set the default branch to `c4_webos25` if you want to keep
the original `main` unchanged and use the C4 release workflow.

1. Promote the tested changes to `c4_webos25`, without the development
   workflow, and update the version in `native-home/appinfo.json` if needed.
2. Open Actions → C4 webOS 25 release → Run workflow; select `c4_webos25`.
3. Optionally select dry_run to build, validate and download only the IPK without
   publishing, or prerelease to publish a prerelease. Leave both unchecked
   for a normal public release.
4. The workflow runs the regression checks, compiles the ARM binary and
   validates the native IPK. Only on success does it publish a GitHub Release
   and tag the exact tested commit.

Release assets are the self-contained native IPK, SHA256SUMS, the corresponding
FFmpeg source archive, and libass-sources.tar.xz. GitHub also provides its
normal source-code archives. No redundant legacy tarball or shortcut IPK is
published by this workflow. Normal releases do not consume Actions artifact
storage; only dry runs upload an IPK artifact.

To build locally: `make native-ipk` for testing or `make native-release` for
the IPK and library sources. Run `python3 tools/check-native-ipk.py dist/org.sorgelig.tvlauncher.home_<version>_arm.ipk`
to validate the package. The version in the filename must match the manifest.
