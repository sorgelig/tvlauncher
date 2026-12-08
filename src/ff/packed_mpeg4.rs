//! Repair legacy DivX-style packed MPEG-4 before ISO BMFF muxing.
use super::*;
use std::ptr::null_mut;

fn start_codes(d: &[u8]) -> impl Iterator<Item = (usize, u8)> + '_ {
    d.windows(4)
        .enumerate()
        .filter(|(_, w)| w[..3] == [0, 0, 1])
        .map(|(i, w)| (i, w[3]))
}

fn divx(s: &[u8]) -> bool {
    s.get(..4).is_some_and(|p| p.eq_ignore_ascii_case(b"DivX"))
}

pub fn packed_tag(d: &[u8]) -> bool {
    let mut codes = start_codes(d).peekable();
    while let Some((i, code)) = codes.next() {
        if code == 0xb2 {
            let end = codes.peek().map_or(d.len(), |&(j, _)| j);
            let tag = &d[i + 4..end];
            if divx(tag) && tag.iter().rev().find(|&&b| b != 0) == Some(&b'p') {
                return true;
            }
        }
    }
    false
}

pub fn multiple_vops(d: &[u8]) -> bool {
    start_codes(d).filter(|&(_, c)| c == 0xb6).take(2).count() == 2
}

/// Remove only complete DivX user-data units, preserving the VOL, XviD tag and VOP payloads.
/// Called only AFTER deciding that this stream needs unpacking.
fn clean(d: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(d.len());
    let mut from = 0;
    let mut codes = start_codes(d).peekable();
    while let Some((i, code)) = codes.next() {
        let end = codes.peek().map_or(d.len(), |&(j, _)| j);
        if code == 0xb2 && divx(&d[i + 4..end]) {
            out.extend_from_slice(&d[from..i]);
            from = end;
        }
    }
    out.extend_from_slice(&d[from..]);
    out
}

pub unsafe fn clean_extra(cp: *mut AVCodecParameters) {
    let (p, n) = ((*cp).extradata, (*cp).extradata_size);
    if !p.is_null() && n > 0 {
        let cleaned = clean(std::slice::from_raw_parts(p, n as usize));
        std::ptr::copy_nonoverlapping(cleaned.as_ptr(), p, cleaned.len());
        std::ptr::write_bytes(p.add(cleaned.len()), 0, n as usize - cleaned.len());
        (*cp).extradata_size = cleaned.len() as c_int;
    }
}

fn vop_type(d: &[u8]) -> Option<u8> {
    start_codes(d)
        .find(|&(_, c)| c == 0xb6)
        .and_then(|(i, _)| d.get(i + 4))
        .map(|b| b >> 6)
}

struct Picture {
    data: Vec<u8>,
    slot: i64,
    duration: i64,
    kind: u8,
}

// In packed AVI, the input clock advances once per packet, even when a
// reference picture and its B picture share a packet. After unpacking,
// decode order is reference, then B pictures in presentation order.
// Keep one reference group until the next reference to recover the PTS.
fn timing(group: &[Picture], i: usize) -> (i64, i64) {
    let p = &group[i];
    let dts = p.slot - p.duration;
    let pts = if i == 0 { group.last().unwrap().slot } else { dts };
    (pts, dts)
}

pub struct Repair<'a> {
    f: &'a Fns,
    ctx: *mut AVBSFContext,
    receive: *mut AVPacket,
    write: *mut AVPacket,
    tb: AVRational,
    default_duration: i64,
    group: Vec<Picture>,
    bytes: usize,
    pictures: usize,
}

fn check(r: c_int, what: &str) -> Result<(), String> {
    if r < 0 {
        Err(format!("Packed MPEG-4 {what} failed ({r})"))
    } else {
        Ok(())
    }
}

impl<'a> Repair<'a> {
    pub unsafe fn open(f: &'a Fns, cp: *const AVCodecParameters, tb: AVRational) -> Result<Self, String> {
        let mut r = Self {
            f,
            ctx: null_mut(),
            receive: null_mut(),
            write: null_mut(),
            tb,
            default_duration: 1,
            group: Vec::new(),
            bytes: 0,
            pictures: 0,
        };
        let filter = (f.av_bsf_get_by_name)(c"mpeg4_unpack_bframes".as_ptr());
        if filter.is_null() {
            return Err("FFmpeg packed MPEG-4 filter is unavailable".into());
        }
        check((f.av_bsf_alloc)(filter, &mut r.ctx), "filter allocation")?;
        check((f.avcodec_parameters_copy)((*r.ctx).par_in, cp), "parameters")?;
        (*r.ctx).time_base_in = tb;
        check((f.av_bsf_init)(r.ctx), "filter initialization")?;
        r.tb = (*r.ctx).time_base_out;
        let fps = (*cp).framerate;
        if fps.num > 0 && fps.den > 0 {
            r.default_duration = (f.av_rescale_q)(
                1,
                AVRational {
                    num: fps.den,
                    den: fps.num,
                },
                r.tb,
            )
            .max(1);
        }
        r.receive = (f.av_packet_alloc)();
        r.write = (f.av_packet_alloc)();
        if r.receive.is_null() || r.write.is_null() {
            return Err("Packed MPEG-4 packet allocation failed".into());
        }
        Ok(r)
    }

    pub unsafe fn push(&mut self, pkt: *mut AVPacket, mux: &mut tsmux::Mux<'_>, base: i64) -> Result<(), String> {
        check((self.f.av_bsf_send_packet)(self.ctx, pkt), "filter input")?;
        self.drain(mux, base)
    }

    unsafe fn drain(&mut self, mux: &mut tsmux::Mux<'_>, base: i64) -> Result<(), String> {
        loop {
            let ret = (self.f.av_bsf_receive_packet)(self.ctx, self.receive);
            if ret == -libc::EAGAIN || ret == AVERROR_EOF {
                return Ok(());
            }
            check(ret, "filter output")?;
            let p = &*self.receive;
            if p.data.is_null() || p.size <= 0 {
                (self.f.av_packet_unref)(self.receive);
                continue;
            }
            let d = std::slice::from_raw_parts(p.data, p.size as usize);
            let kind = vop_type(d).ok_or("Packed MPEG-4 packet has no VOP")?;
            if multiple_vops(d) {
                return Err("Packed MPEG-4 filter left multiple VOPs in one packet".into());
            }
            let slot = if p.dts != AV_NOPTS_VALUE { p.dts } else { p.pts };
            if slot == AV_NOPTS_VALUE {
                return Err("Packed MPEG-4 packet has no decode clock".into());
            }
            let picture = Picture {
                data: clean(d),
                slot,
                duration: if p.duration > 0 {
                    p.duration
                } else {
                    self.default_duration
                },
                kind,
            };
            (self.f.av_packet_unref)(self.receive);
            if kind != 2 {
                self.flush_group(mux, base)?;
            } else if self.group.is_empty() {
                // An open GOP can start with B pictures referring to a
                // reference before the seek point. They cannot be decoded.
                continue;
            }
            self.bytes += picture.data.len();
            if self.group.len() >= 32 || self.bytes > 32 * 1024 * 1024 {
                return Err("Packed MPEG-4 reference group is too large".into());
            }
            self.group.push(picture);
        }
    }

    unsafe fn flush_group(&mut self, mux: &mut tsmux::Mux<'_>, base: i64) -> Result<(), String> {
        let group = std::mem::take(&mut self.group);
        self.bytes = 0;
        for (i, p) in group.iter().enumerate() {
            let (pts, dts) = timing(&group, i);
            check(
                (self.f.av_new_packet)(self.write, p.data.len() as c_int),
                "output packet",
            )?;
            std::ptr::copy_nonoverlapping(p.data.as_ptr(), (*self.write).data, p.data.len());
            (*self.write).pts = pts;
            (*self.write).dts = dts;
            (*self.write).duration = p.duration;
            (*self.write).flags = if p.kind == 0 { AV_PKT_FLAG_KEY } else { 0 };
            mux.packet(self.write, self.tb, 0, base, &[])?;
            self.pictures += 1;
        }
        Ok(())
    }

    pub unsafe fn finish(&mut self, mux: &mut tsmux::Mux<'_>, base: i64) -> Result<(), String> {
        check((self.f.av_bsf_send_packet)(self.ctx, null_mut()), "filter flush")?;
        self.drain(mux, base)?;
        self.flush_group(mux, base)
    }
}

impl Drop for Repair<'_> {
    fn drop(&mut self) {
        crate::sdl::log(&format!("ff: packed MPEG-4 repaired {} pictures", self.pictures));
        unsafe {
            (self.f.av_packet_free)(&mut self.receive);
            (self.f.av_packet_free)(&mut self.write);
            (self.f.av_bsf_free)(&mut self.ctx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_flag_and_user_data() {
        let d = b"\x00\x00\x01\xb2DivX503b1393p\x00\x00\x01\xb2XviD0047\x00\x00\x01\xb6\x00";
        assert!(packed_tag(d));
        assert!(!packed_tag(b"\x00\x00\x01\xb2DivX503b1393"));
        assert_eq!(clean(d), b"\x00\x00\x01\xb2XviD0047\x00\x00\x01\xb6\x00");
        assert!(!multiple_vops(d));
        assert!(multiple_vops(b"\x00\x00\x01\xb6\x40\x00\x00\x01\xb6\x80"));
        assert_eq!(vop_type(d), Some(0));
    }

    #[test]
    fn reference_group_recovers_reordered_timestamps() {
        let group = [
            Picture {
                data: vec![],
                slot: 1,
                duration: 1,
                kind: 1,
            },
            Picture {
                data: vec![],
                slot: 2,
                duration: 1,
                kind: 2,
            },
            Picture {
                data: vec![],
                slot: 3,
                duration: 1,
                kind: 2,
            },
        ];
        assert_eq!(timing(&group, 0), (3, 0));
        assert_eq!(timing(&group, 1), (1, 1));
        assert_eq!(timing(&group, 2), (2, 2));
        assert_eq!(timing(&group[..1], 0), (1, 0));
    }
}
