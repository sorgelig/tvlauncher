//! In-memory, two-stream MPEG-TS or fragmented MP4 output for LG's container feed.
//! FFmpeg does the muxing; original compressed packets are never decoded here.
use super::*;
use crate::ts::{Au, TransportClock};
use std::ptr::{null, null_mut};

const IO_BYTES: usize = 188 * 87;

#[repr(C)]
struct AvioHead {
    _class: *const c_void,
    buffer: *mut u8,
}

#[derive(Default)]
struct Output {
    bytes: Vec<u8>,
}

extern "C" fn write_cb(opaque: *mut c_void, buf: *mut u8, n: c_int) -> c_int {
    if n < 0 {
        return -libc::EINVAL;
    }
    if n > 0 {
        // Called synchronously by FFmpeg while the boxed Output is alive.
        let out = unsafe { &mut *opaque.cast::<Output>() };
        let bytes = unsafe { std::slice::from_raw_parts(buf, n as usize) };
        out.bytes.extend_from_slice(bytes);
    }
    n
}

pub struct Mux<'a> {
    f: &'a Fns,
    fmt: *mut AVFormatContext,
    io: *mut AVIOContext,
    out: Box<Output>,
    streams: [*mut AVStream; 2],
    clock: TransportClock,
    last_ns: i64,
    latest_pts: i64,
    timestamps: [Timestamps; 2],
    mp4: bool,
}

// The muxer requires strictly increasing DTS for each stream. MKV MPEG-2 can
// have duplicate decode timestamps, particularly just after a seek. Fix them
// in the output time base, rather than changing the compressed pictures or
// deriving all DTS from PTS (which would break B-frame reordering).
#[derive(Default)]
struct Timestamps {
    last_dts: Option<i64>,
    corrections: u64,
}

impl Timestamps {
    fn normalize(&mut self, pts: i64, dts: i64, duration: i64) -> (i64, i64) {
        let mut out_dts = if dts != AV_NOPTS_VALUE {
            dts
        } else if let Some(last) = self.last_dts {
            let next = last.saturating_add(duration.max(1));
            if pts == AV_NOPTS_VALUE {
                next
            } else {
                next.min(pts)
            }
        } else if pts != AV_NOPTS_VALUE {
            pts
        } else {
            0
        };
        if let Some(last) = self.last_dts {
            out_dts = out_dts.max(last.saturating_add(1));
        }
        // FFmpeg also requires PTS >= DTS, but PTS itself need not increase in decode order.
        let out_pts = if pts == AV_NOPTS_VALUE {
            out_dts
        } else {
            pts.max(out_dts)
        };
        if (out_pts, out_dts) != (pts, dts) {
            self.corrections += 1;
        }
        self.last_dts = Some(out_dts);
        (out_pts, out_dts)
    }
}

fn check(r: c_int, what: &str) -> Result<(), String> {
    if r < 0 {
        Err(format!("MPEG-TS {what} failed ({r})"))
    } else {
        Ok(())
    }
}

impl<'a> Mux<'a> {
    pub unsafe fn open(
        f: &'a Fns,
        video: *mut AVStream,
        audio: *mut AVStream,
        mp4: bool,
        packed: bool,
    ) -> Result<Self, String> {
        let mut m = Self {
            f,
            fmt: null_mut(),
            io: null_mut(),
            out: Box::default(),
            streams: [null_mut(); 2],
            clock: TransportClock::default(),
            last_ns: 0,
            latest_pts: 0,
            timestamps: [Timestamps::default(), Timestamps::default()],
            mp4,
        };
        let format = if mp4 { c"mp4" } else { c"mpegts" };
        check(
            (f.avformat_alloc_output_context2)(&mut m.fmt, null(), format.as_ptr(), null()),
            "output allocation",
        )?;
        if m.fmt.is_null() {
            return Err("MPEG-TS output allocation returned no context".into());
        }
        for (lane, input) in [video, audio].into_iter().enumerate() {
            let st = (f.avformat_new_stream)(m.fmt, null());
            if st.is_null() {
                return Err("MPEG-TS stream allocation failed".into());
            }
            let cp = stream_codecpar(st);
            check(
                (f.avcodec_parameters_copy)(cp, stream_codecpar(input)),
                "codec parameter copy",
            )?;
            // Let the output muxer choose its own codec tags (XVID becomes mp4v).
            (*cp).codec_tag = 0;
            if packed && lane == 0 {
                super::packed_mpeg4::clean_extra(cp);
            }
            if mp4 && lane == 1 && codec_name(f, (*cp).codec_id) == "mp3" && (*cp).frame_size == 0 {
                (*cp).frame_size = if (*cp).sample_rate >= 32_000 { 1152 } else { 576 };
            }
            set_stream_time_base(st, stream_time_base(input));
            m.streams[lane] = st;
        }
        let buf = (f.av_malloc)(IO_BYTES).cast::<u8>();
        if buf.is_null() {
            return Err("MPEG-TS I/O buffer allocation failed".into());
        }
        m.io = (f.avio_alloc_context)(
            buf,
            IO_BYTES as c_int,
            1,
            (&mut *m.out as *mut Output).cast(),
            None,
            Some(write_cb),
            None,
        );
        if m.io.is_null() {
            let mut buf = buf;
            (f.av_freep)((&mut buf as *mut *mut u8).cast());
            return Err("MPEG-TS I/O context allocation failed".into());
        }
        (*m.fmt).pb = m.io;
        if mp4 {
            let priv_data = (*m.fmt).priv_data;
            check(
                (f.av_opt_set)(
                    priv_data,
                    c"movflags".as_ptr(),
                    c"delay_moov+default_base_moof+frag_keyframe+skip_trailer".as_ptr(),
                    0,
                ),
                "fragment flags",
            )?;
            check(
                (f.av_opt_set)(priv_data, c"frag_duration".as_ptr(), c"500000".as_ptr(), 0),
                "fragment duration",
            )?;
        }
        check((f.avformat_write_header)(m.fmt, null_mut()), "header")?;
        Ok(m)
    }

    /// Keep the original PTS/DTS difference (including reordered MPEG-2 B pictures).
    /// Rebase both streams against the same keyframe, with a small positive lead for DTS.
    /// FFmpeg takes ownership of the packet on the interleaved write, even on failure.
    pub unsafe fn packet(
        &mut self,
        pkt: *mut AVPacket,
        tb: AVRational,
        lane: usize,
        base_ns: i64,
        prefix: &[u8],
    ) -> Result<(), String> {
        let f = self.f;
        if !prefix.is_empty() {
            let n = (*pkt).size.max(0) as usize;
            check((f.av_packet_make_writable)(pkt), "writable packet")?;
            check((f.av_grow_packet)(pkt, prefix.len() as c_int), "sequence header")?;
            let data = (*pkt).data;
            std::ptr::copy(data, data.add(prefix.len()), n);
            std::ptr::copy_nonoverlapping(prefix.as_ptr(), data, prefix.len());
        }
        let pts = (*pkt).pts;
        let dts = (*pkt).dts;
        let time = if pts != AV_NOPTS_VALUE { pts } else { dts };
        if time != AV_NOPTS_VALUE {
            self.latest_pts = self.latest_pts.max((f.av_rescale_q)(time, tb, NS_TB) - base_ns);
        }
        let lead = if self.mp4 { 0 } else { 1_000_000_000 };
        let offset = (f.av_rescale_q)(base_ns - lead, NS_TB, tb);
        if pts != AV_NOPTS_VALUE {
            (*pkt).pts = pts - offset;
        }
        if dts != AV_NOPTS_VALUE {
            (*pkt).dts = dts - offset;
        }
        (f.av_packet_rescale_ts)(pkt, tb, stream_time_base(self.streams[lane]));
        let original = ((*pkt).pts, (*pkt).dts);
        let timestamps = &mut self.timestamps[lane];
        let fixed = timestamps.normalize(original.0, original.1, (*pkt).duration);
        if fixed != original && timestamps.corrections <= 5 {
            crate::sdl::log(&format!(
                "ff: TS timestamp correction stream {lane}: PTS/DTS {original:?} -> {fixed:?}"
            ));
        }
        ((*pkt).pts, (*pkt).dts) = fixed;
        (*pkt).stream_index = lane as c_int;
        (*pkt).pos = -1;
        let r = (f.av_interleaved_write_frame)(self.fmt, pkt);
        check(r, "packet write")?;
        (f.avio_flush)(self.io);
        Ok(())
    }

    /// Whole TS packets timed by PCR, or fragmented MP4 timed by the input timeline.
    pub fn take(&mut self, force: bool) -> Result<Option<Au>, String> {
        if self.out.bytes.is_empty() || (!self.mp4 && !force && self.out.bytes.len() < IO_BYTES) {
            return Ok(None);
        }
        let bytes = std::mem::take(&mut self.out.bytes);
        if self.mp4 {
            // Fragment output can lag the input packet by one fragment. Use the
            // input timeline for pacing, while the MP4 carries its own timestamps.
            self.last_ns = self.last_ns.max(self.latest_pts);
        } else {
            let (packets, tail) = bytes.as_chunks::<188>();
            if !tail.is_empty() || packets.iter().any(|p| p[0] != 0x47) {
                return Err("The MPEG-TS muxer produced an unaligned packet".into());
            }
            self.last_ns = self.last_ns.max(self.clock.stamp(&bytes));
        }
        if force {
            self.last_ns = self.last_ns.max(self.latest_pts);
        }
        Ok(Some(Au {
            video: true,
            key: false,
            pts_ns: self.last_ns,
            data: bytes,
        }))
    }

    pub unsafe fn finish(&mut self) -> Result<(), String> {
        let r = (self.f.av_write_trailer)(self.fmt);
        (self.f.avio_flush)(self.io);
        check(r, "trailer")
    }
}

impl Drop for Mux<'_> {
    fn drop(&mut self) {
        let [video, audio] = self.timestamps.each_ref().map(|t| t.corrections);
        crate::sdl::log(&format!(
            "ff: container timestamp corrections: video {video}, audio {audio}"
        ));
        unsafe {
            if !self.fmt.is_null() {
                (*self.fmt).pb = null_mut();
                (self.f.avformat_free_context)(self.fmt);
            }
            if !self.io.is_null() {
                let buf = std::ptr::addr_of_mut!((*self.io.cast::<AvioHead>()).buffer);
                (self.f.av_freep)(buf.cast());
                (self.f.avio_context_free)(&mut self.io);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_dts_is_repaired_without_changing_presentation_order() {
        let mut t = Timestamps::default();
        assert_eq!(t.normalize(90_000, 90_000, 3003), (90_000, 90_000));
        assert_eq!(t.normalize(99_009, 90_000, 3003), (99_009, 90_001));
        assert_eq!(t.normalize(93_003, 93_003, 3003), (93_003, 93_003));
        assert_eq!(t.normalize(96_006, 96_006, 3003), (96_006, 96_006));
        assert_eq!(t.corrections, 1);
    }

    #[test]
    fn missing_dts_and_equal_pts_are_handled_per_stream() {
        let mut video = Timestamps::default();
        let mut audio = Timestamps::default();
        assert_eq!(video.normalize(90_000, AV_NOPTS_VALUE, 3003), (90_000, 90_000));
        assert_eq!(video.normalize(90_000, 90_000, 3003), (90_001, 90_001));
        assert_eq!(audio.normalize(90_000, 90_000, 2880), (90_000, 90_000));
        assert_eq!(video.normalize(96_006, AV_NOPTS_VALUE, 3003), (96_006, 93_004));
    }
}
