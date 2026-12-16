WEBOS_SDK ?= $(HOME)/webos-ndk/arm-webos-linux-gnueabi_sdk-buildroot
TV        ?= lg-c1
DEST      ?= /media/developer/tvlauncher

NIGHTLY ?= nightly
CARGO   = PATH="$(HOME)/.cargo/bin:$$PATH" cargo
ARM_BIN = target/arm-unknown-linux-gnueabi/release/tvlauncher

# The TV build needs nightly: -Zbuild-std rebuilds std with the codegen flags from .cargo/config.toml.
# Do not set RUSTFLAGS here, it would replace them.
arm:
	WEBOS_SDK=$(WEBOS_SDK) CARGO_TARGET_ARM_UNKNOWN_LINUX_GNUEABI_LINKER=$(CURDIR)/tools/arm-gcc \
	  $(CARGO) +$(NIGHTLY) build --release --target arm-unknown-linux-gnueabi -Zbuild-std=std,panic_abort

sim: fixtures/luna/listLaunchPoints.json
	LAUNCHER_ROOT=$(CURDIR)/fixtures $(CARGO) run --release

# KEYS: R/L/U/D presses before the capture, e.g. `make shot KEYS=RRD`.
shot: fixtures/luna/listLaunchPoints.json
	@mkdir -p build
	LAUNCHER_ROOT=$(CURDIR)/fixtures $(CARGO) run --release -- --shot build/shot.bmp $(KEYS)
	sips -s format png build/shot.bmp --out build/shot.png >/dev/null && echo build/shot.png

fixtures/luna/listLaunchPoints.json:
	sh tools/pull-fixtures.sh $(TV)

# The FFmpeg libraries of the film player (LGPL, built from FFmpeg's own source; see tools/build-ffmpeg.sh).
FFMPEG_ARM = build/ffmpeg-arm/libswresample-plx.so.7
$(FFMPEG_ARM): tools/build-ffmpeg.sh
	sh tools/build-ffmpeg.sh arm

ffmpeg-host:
	sh tools/build-ffmpeg.sh host

# libass for styled ASS subtitles (tools/build-libass.sh): ISC, with FreeType, HarfBuzz and FriBidi inside.
LIBASS_ARM = build/libass-arm/libass-plx.so.0
$(LIBASS_ARM):
	sh tools/build-libass.sh arm

libass-host:
	sh tools/build-libass.sh host

deploy: arm $(FFMPEG_ARM) $(LIBASS_ARM)
	ssh $(TV) 'mkdir -p $(DEST)/lib && rm -f $(DEST)/tvlauncher.new'
	scp $(ARM_BIN) $(TV):$(DEST)/tvlauncher.new
	scp takeover.sh takeover-legacy.sh debloat.sh boot.sh native-home.py native-home-guard.sh $(TV):$(DEST)/
	scp build/ffmpeg-arm/*.so.* $(LIBASS_ARM) $(TV):$(DEST)/lib/
	ssh $(TV) 'chmod 755 $(DEST)/tvlauncher.new && mv $(DEST)/tvlauncher.new $(DEST)/tvlauncher && sh $(DEST)/takeover.sh prepare'

# The ARM build under QEMU, without a TV (needs Docker).
qemu: arm
	sh tools/qemu-smoke.sh

on:  ; ssh $(TV) sh $(DEST)/takeover.sh on

# Start at every boot, instead of CleanYourTV's Home: CleanYourTV's own DISABLE switch (its service keeps running)
# plus a hook in webosbrew's init.d. `make unboot` puts CleanYourTV's Home back from the next boot.
boot: ; ssh $(TV) sh $(DEST)/takeover.sh boot on
unboot: ; ssh $(TV) sh $(DEST)/takeover.sh boot off
off: ; ssh $(TV) sh $(DEST)/takeover.sh off

# A package for people without the toolchain: the prebuilt binary, the scripts and install.sh.
VERSION = $(shell sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
PKG     = tvlauncher-$(VERSION)-webos-arm
NATIVE_VERSION = $(shell python3 -c 'import json; print(json.load(open("native-home/appinfo.json"))["version"])')
NATIVE_IPK = dist/org.sorgelig.tvlauncher.home_$(NATIVE_VERSION)_arm.ipk
native-ipk: arm $(FFMPEG_ARM) $(LIBASS_ARM)
	rm -rf dist/$(PKG) && mkdir -p dist/$(PKG)/lib
	cp $(ARM_BIN) takeover.sh takeover-legacy.sh debloat.sh boot.sh native-home.py native-home-guard.sh install.sh LICENSE README.md THIRD-PARTY-NOTICES.md dist/$(PKG)/
	cp build/ffmpeg-arm/*.so.* $(LIBASS_ARM) dist/$(PKG)/lib/
	python3 tools/build-standalone-ipk.py $(NATIVE_IPK) --native --payload dist/$(PKG)

# Public C4 release: the self-contained native IPK and corresponding library sources.
native-release: native-ipk
	tar -C build/libass-src -cJf dist/libass-sources.tar.xz .
	cp build/ffmpeg-*.tar.xz dist/

# Extra distribution packages for the legacy installation method.
release: native-release
	tar -C dist -czf dist/$(PKG).tar.gz $(PKG)
	cd dist && shasum -a 256 $(PKG).tar.gz > $(PKG).tar.gz.sha256 && cat $(PKG).tar.gz.sha256
	python3 tools/build-standalone-ipk.py dist/org.sorgelig.tvlauncher_0.1.1_all.ipk

.PHONY: arm sim shot deploy native-ipk native-release release qemu on off boot unboot ffmpeg-host libass-host
