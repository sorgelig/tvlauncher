# Experimental local E-AC-3 conversion

This branch builds on the webOS 25 integration. It changes local conversion
to E-AC-3, declares the matching LG audio codec (AC3 PLUS), and reports
Dolby Digital Plus in playback information.

| Output | Nominal bitrate |
| --- | ---: |
| Mono | 768 kb/s |
| Stereo | 1536 kb/s |
| 5.1 | 3072 kb/s |

7.1 is mixed to 5.1 as before. Direct AC-3/E-AC-3/AAC, DTS and HBR routes
are unchanged. This is a fixed-format experiment; there is no configurable
UI or automatic local AC-3 fallback yet. Existing server recovery remains.

Update both the tvlauncher binary and matching bundled FFmpeg libraries.
The old package does not enable the E-AC-3 encoder.

## Test on TV

- Play TrueHD 7.1 with lossless receiver output disabled.
- Check converter log for TRUEHD 8ch -> EAC3 5.1 3072k.
- Verify the AVR reports Dolby Digital Plus, not PCM.
- Check sound, seeking, track changes, channel separation and CPU load.
- Verify Jellyfin does not start FFmpeg transcoding.
- Recheck native AC-3, E-AC-3 and DTS.

Host FFmpeg 7.1 successfully encoded 3072 kb/s at 48, 44.1 and 32 kHz.
At 48 kHz the encoder produces 4096-byte packets of 512 samples
(~10.67 ms) at 3072 kb/s. The C4 user confirmed playback and the new
bitrate display on the prior surround build. The higher mono and stereo
bitrates still require TV testing. Restore the matching binary and libraries from development
if playback fails.
