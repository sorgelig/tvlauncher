//! Audio the television cannot decode — DTS, TrueHD, FLAC, ALAC, Vorbis, LPCM — decoded here with the
//! bundled libavcodec and re-encoded to E-AC-3 in this experimental ARC build. A track in one of
//! those formats (`devcaps::CONVERTED_AUDIO_CODECS`) then direct-plays: the server sends the file's
//! own bytes and converts nothing. The idea is SchulzCode/WebOS-Jellyfin-Native's (0BSD).
//!
//! **Output.** Mono, stereo or 5.1 E-AC-3 at 48, 44.1 or 32 kHz (higher source rates are
//! resampled to 48 kHz with libswresample):
//! 3072 kb/s for 5.1, 1536 kb/s for stereo, 768 kb/s for mono. 7.1 folds into 5.1
//! (each back channel joins its side channel at -3 dB). At high bitrates the encoder may
//! use fewer than six blocks per frame; the FIFO uses the encoder's actual frame size.
//! CPU load and LG receiver compatibility need measurement on the C4.
//!
//! **Refusal is a route decision, not a silence.** A track this module cannot open (an unsupported
//! rate or channel layout, no decoder) is refused before the first audio access unit, through the
//! same `Shared::native_audio_header_refused` door an unfeedable Opus header uses: the open
//! recovery converts that audio on the server instead (`route::open_recovery`).
//!
//! **Timing.** Output time is counted in samples from an anchor: the first decoded audio after an
//! open or a seek takes its packet's timestamp, and every E-AC-3 frame after it is
//! `anchor + samples emitted / rate`. A packet that lands more than [`REANCHOR_NS`] away from that
//! count (a gap or overlap in the source) re-anchors on it and drops the partial frame and
//! resampler history. The timestamp comparison includes the resampler's buffered samples.
//!
//! The mixing, sample conversion and framing below are pure and host-tested; the resampler and
//! [`Converter`] use FFmpeg.
use super::*;
use crate::sdl::log;
fn ff() -> &'static Fns {
    lib().expect("FFmpeg loaded before a track is opened")
}

/// The rates the E-AC-3 encoder can carry.
const AC3_RATES: [i32; 3] = [48_000, 44_100, 32_000];

/// Keep already supported rates unchanged; higher rates use the movie/ARC rate.
fn output_rate(rate: i32) -> Option<i32> {
    if AC3_RATES.contains(&rate) {
        Some(rate)
    } else if rate > 48_000 {
        Some(48_000)
    } else {
        None
    }
}

/// How far a packet's timestamp may stray from the sample count before the count is re-anchored.
pub const REANCHOR_NS: i64 = 100_000_000;

// FFmpeg's `AV_CH_*` channel bits (libavutil/channel_layout.h), stable across majors.
const FL: u64 = 1 << 0;
const FR: u64 = 1 << 1;
const FC: u64 = 1 << 2;
const LFE: u64 = 1 << 3;
const BL: u64 = 1 << 4;
const BR: u64 = 1 << 5;
const FLC: u64 = 1 << 6;
const FRC: u64 = 1 << 7;
const BC: u64 = 1 << 8;
const SL: u64 = 1 << 9;
const SR: u64 = 1 << 10;
/// `AV_CH_LAYOUT_5POINT1` (side surrounds): the E-AC-3 output's 5.1, in native order FL FR FC LFE SL SR.
const OUT_5_1: u64 = FL | FR | FC | LFE | SL | SR;

/// `AVChannelOrder`: `AV_CHANNEL_ORDER_UNSPEC` and `AV_CHANNEL_ORDER_NATIVE`.
const ORDER_UNSPEC: c_int = 0;
const ORDER_NATIVE: c_int = 1;

/// `AVSampleFormat`, a plain sequential enum unchanged since FFmpeg 1.x.
mod fmt {
    pub const U8: i32 = 0;
    pub const S16: i32 = 1;
    pub const S32: i32 = 2;
    pub const FLT: i32 = 3;
    pub const DBL: i32 = 4;
    pub const U8P: i32 = 5;
    pub const S16P: i32 = 6;
    pub const S32P: i32 = 7;
    pub const FLTP: i32 = 8;
    pub const DBLP: i32 = 9;
    pub const S64: i32 = 10;
    pub const S64P: i32 = 11;
}

/// How each source channel reaches the E-AC-3 output.
#[derive(Clone, Debug, PartialEq)]
pub struct Mix {
    /// Output channels: 1, 2 or 6.
    pub out_channels: usize,
    /// The output layout's mask, in the same bits.
    pub out_mask: u64,
    /// FFmpeg's name for the output layout, for the encoder's `ch_layout` option.
    pub out_name: &'static str,
    /// Per source channel, in source order: (output channel, gain).
    pub routes: Vec<Vec<(usize, f32)>>,
}

/// The default layout FFmpeg gives a channel count it was told nothing else about.
fn default_mask(channels: i32) -> Option<u64> {
    match channels {
        1 => Some(FC),
        2 => Some(FL | FR),
        6 => Some(OUT_5_1),
        8 => Some(OUT_5_1 | BL | BR),
        _ => None,
    }
}

/// The mix for a source layout: `order`/`channels`/`mask` as `AVChannelLayout` carries them.
/// `None` for a layout the E-AC-3 output cannot represent without losing a channel (heights, wides,
/// custom maps), and for more than 7.1.
pub fn plan_mix(order: c_int, channels: i32, mask: u64) -> Option<Mix> {
    let mask = match order {
        ORDER_NATIVE if mask.count_ones() as i32 == channels => mask,
        ORDER_UNSPEC => default_mask(channels)?,
        _ => return None,
    };
    if !(1..=8).contains(&channels) {
        return None;
    }
    if mask & !(FL | FR | FC | LFE | BL | BR | FLC | FRC | BC | SL | SR) != 0 {
        return None;
    }
    if mask == FC {
        return Some(Mix {
            out_channels: 1,
            out_mask: FC,
            out_name: "mono",
            routes: vec![vec![(0, 1.0)]],
        });
    }
    if mask == FL | FR {
        return Some(Mix {
            out_channels: 2,
            out_mask: FL | FR,
            out_name: "stereo",
            routes: vec![vec![(0, 1.0)], vec![(1, 1.0)]],
        });
    }
    // Everything else becomes 5.1: fronts to fronts, every surround pair to the side pair.
    let target = |bit: u64| -> &'static [usize] {
        match bit {
            FL | FLC => &[0],
            FR | FRC => &[1],
            FC => &[2],
            LFE => &[3],
            SL | BL => &[4],
            SR | BR => &[5],
            BC => &[4, 5],
            _ => &[],
        }
    };
    let bits: Vec<u64> = (0..64).map(|i| 1u64 << i).filter(|b| mask & b != 0).collect();
    let mut sources = [0u32; 6];
    for b in &bits {
        for &o in target(*b) {
            sources[o] += 1;
        }
    }
    let routes = bits
        .iter()
        .map(|b| {
            let outs = target(*b);
            outs.iter()
                .map(|&o| {
                    // A channel shared out (the back centre) or joining another goes in at -3 dB, so
                    // two full-scale sources summed stay near full scale; the clamp catches the rest.
                    let gain = if outs.len() > 1 || sources[o] > 1 {
                        std::f32::consts::FRAC_1_SQRT_2
                    } else {
                        1.0
                    };
                    (o, gain)
                })
                .collect()
        })
        .collect();
    Some(Mix {
        out_channels: 6,
        out_mask: OUT_5_1,
        out_name: "5.1",
        routes,
    })
}

/// Bytes per sample of a sample format, planar or not; `None` for one this module does not read.
pub fn bytes_per_sample(format: i32) -> Option<usize> {
    match format {
        fmt::U8 | fmt::U8P => Some(1),
        fmt::S16 | fmt::S16P => Some(2),
        fmt::S32 | fmt::S32P | fmt::FLT | fmt::FLTP => Some(4),
        fmt::DBL | fmt::DBLP | fmt::S64 | fmt::S64P => Some(8),
        _ => None,
    }
}

fn is_planar(format: i32) -> bool {
    (fmt::U8P..=fmt::DBLP).contains(&format) || format == fmt::S64P
}

/// One sample as a float in [-1, 1].
fn sample(format: i32, b: &[u8]) -> f32 {
    match format {
        fmt::U8 | fmt::U8P => (f32::from(b[0]) - 128.0) / 128.0,
        fmt::S16 | fmt::S16P => f32::from(i16::from_ne_bytes([b[0], b[1]])) / 32_768.0,
        fmt::S32 | fmt::S32P => i32::from_ne_bytes([b[0], b[1], b[2], b[3]]) as f32 / 2_147_483_648.0,
        fmt::FLT | fmt::FLTP => f32::from_ne_bytes([b[0], b[1], b[2], b[3]]),
        fmt::DBL | fmt::DBLP => f64::from_ne_bytes(b[..8].try_into().unwrap()) as f32,
        fmt::S64 | fmt::S64P => {
            (i64::from_ne_bytes(b[..8].try_into().unwrap()) as f64 / 9_223_372_036_854_775_808.0) as f32
        }
        _ => 0.0,
    }
}

/// Convert `samples` frames of decoded audio (`planes` as the decoder left them: one plane per
/// channel when planar, else one interleaved plane) through `mix`, appending to `out`, one `Vec`
/// per output channel. False when the planes are shorter than the frame says.
pub fn mix_into(
    format: i32,
    planes: &[&[u8]],
    channels: usize,
    samples: usize,
    mix: &Mix,
    out: &mut [Vec<f32>],
) -> bool {
    let Some(bps) = bytes_per_sample(format) else {
        return false;
    };
    let planar = is_planar(format);
    let need = if planar {
        samples * bps
    } else {
        samples * channels * bps
    };
    let wanted_planes = if planar { channels } else { 1 };
    if planes.len() < wanted_planes
        || planes[..wanted_planes].iter().any(|p| p.len() < need)
        || mix.routes.len() != channels
    {
        return false;
    }
    let base: Vec<usize> = out.iter().map(Vec::len).collect();
    for o in out.iter_mut() {
        o.resize(o.len() + samples, 0.0);
    }
    for (ch, routes) in mix.routes.iter().enumerate() {
        for i in 0..samples {
            let at = if planar {
                &planes[ch][i * bps..]
            } else {
                &planes[0][(i * channels + ch) * bps..]
            };
            let v = sample(format, at);
            for &(o, gain) in routes {
                out[o][base[o] + i] += v * gain;
            }
        }
    }
    for (o, start) in out.iter_mut().zip(base) {
        for v in &mut o[start..] {
            *v = v.clamp(-1.0, 1.0);
        }
    }
    true
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Anchor {
    Missing,
    Ready,
    Reset,
}

/// Mixed samples waiting for a whole E-AC-3 frame, and the clock that stamps each frame.
#[derive(Debug)]
pub struct Fifo {
    pub chans: Vec<Vec<f32>>,
    rate: i64,
    /// Content time of the first sample counted by `emitted`.
    base_ns: Option<i64>,
    /// Samples handed out since `base_ns`.
    emitted: i64,
}

impl Fifo {
    pub fn new(channels: usize, rate: i32) -> Self {
        Self {
            chans: vec![Vec::new(); channels],
            rate: i64::from(rate),
            base_ns: None,
            emitted: 0,
        }
    }

    fn pending(&self) -> i64 {
        self.chans[0].len() as i64
    }

    fn at(&self, samples: i64) -> i64 {
        let base = self.base_ns.unwrap_or(0);
        base + (i128::from(samples) * 1_000_000_000 / i128::from(self.rate)) as i64
    }

    /// Before appending decoded audio whose packet said `pts_ns`. The delayed samples are still
    /// held by the resampler, but count towards the time of the next incoming packet.
    fn anchor(&mut self, pts_ns: Option<i64>, delayed: i64) -> Anchor {
        match (self.base_ns, pts_ns) {
            (None, None) => Anchor::Missing,
            (None, Some(pts)) => {
                self.base_ns = Some(pts);
                self.emitted = 0;
                Anchor::Ready
            }
            (Some(_), None) => Anchor::Ready,
            (Some(_), Some(pts)) => {
                let expected = self.at(self.emitted + self.pending() + delayed);
                if (pts - expected).abs() > REANCHOR_NS {
                    for c in &mut self.chans {
                        c.clear();
                    }
                    self.base_ns = Some(pts);
                    self.emitted = 0;
                    Anchor::Reset
                } else {
                    Anchor::Ready
                }
            }
        }
    }

    /// Take one frame of `n` samples per channel, if there is one: its content time and samples.
    pub fn pop(&mut self, n: usize) -> Option<(i64, Vec<Vec<f32>>)> {
        if n == 0 || self.chans[0].len() < n {
            return None;
        }
        let pts = self.at(self.emitted);
        self.emitted += n as i64;
        Some((pts, self.chans.iter_mut().map(|c| c.drain(..n).collect()).collect()))
    }
}

/// The E-AC-3 bit rate for an output width.
pub fn eac3_bitrate(channels: usize) -> i64 {
    match channels {
        1 => 768_000,
        2 => 1_536_000,
        _ => 3_072_000,
    }
}

/// Whether `Converter::open` will take this track: a rate and a channel layout the E-AC-3 encoder can carry.
pub unsafe fn can_convert(cp: *const AVCodecParameters) -> bool {
    let layout = &(*cp).ch_layout;
    !(ff().avcodec_find_decoder)((*cp).codec_id).is_null()
        && output_rate((*cp).sample_rate).is_some()
        && plan_mix(layout.order, layout.nb_channels, layout.u_mask).is_some()
}

/// Output information for the current local conversion run.
#[derive(Clone, Copy, Debug)]
pub struct ConversionInfo {
    pub layout: &'static str,
    pub target_kbps: u32,
    pub measured_kbps: Option<u32>,
}

impl ConversionInfo {
    pub fn describe(self) -> String {
        match self.measured_kbps {
            Some(kbps) => format!("E-AC3 {} · {kbps} kbps", self.layout),
            None => format!("E-AC3 {} · {} kbps (target)", self.layout, self.target_kbps),
        }
    }
}

/// A complete independent E-AC-3 syncframe's sample count and sample rate.
/// Read the actual encoded header, not the input or requested bitrate.
fn eac3_frame(data: &[u8]) -> Option<(u32, u32)> {
    if data.len() < 6 || data[..2] != [0x0b, 0x77] || data[2] >> 6 != 0 {
        return None;
    }
    let bytes = (usize::from(u16::from_be_bytes([data[2], data[3]]) & 0x07ff) + 1) * 2;
    if bytes != data.len() || !(11..=16).contains(&(data[5] >> 3)) {
        return None;
    }
    let fscod = data[4] >> 6;
    if fscod == 3 {
        let rate = *[24_000, 22_050, 16_000].get(usize::from((data[4] >> 4) & 3))?;
        Some((1536, rate))
    } else {
        let rate = [48_000, 44_100, 32_000][usize::from(fscod)];
        let blocks = [1, 2, 3, 6][usize::from((data[4] >> 4) & 3)];
        Some((blocks * 256, rate))
    }
}

#[derive(Default)]
struct BitrateMeter {
    bytes: u64,
    samples: u64,
}

impl BitrateMeter {
    fn add(&mut self, data: &[u8], rate: u32) -> Option<u32> {
        let (samples, actual_rate) = eac3_frame(data)?;
        if actual_rate != rate {
            return None;
        }
        self.bytes += data.len() as u64;
        self.samples += u64::from(samples);
        if self.samples < u64::from(rate) {
            return None;
        }
        let divisor = self.samples * 1000;
        let kbps = (self.bytes * 8 * u64::from(rate) + divisor / 2) / divisor;
        *self = Self::default();
        Some(kbps as u32)
    }
}

/// Stateful planar-float resampler, after the existing channel mix. It has the same input and
/// output layout, so libswresample only changes the sampling rate, never the channel routing.
struct Resampler {
    ctx: *mut SwrContext,
    mixed: Vec<Vec<f32>>,
}

impl Resampler {
    unsafe fn open(mix: &Mix, input_rate: i32, output_rate: i32) -> Result<Self, String> {
        let layout = AVChannelLayout {
            order: ORDER_NATIVE,
            nb_channels: mix.out_channels as c_int,
            u_mask: mix.out_mask,
            opaque: std::ptr::null_mut(),
        };
        let mut resampler = Self {
            ctx: std::ptr::null_mut(),
            mixed: vec![Vec::new(); mix.out_channels],
        };
        let r = (ff().swr_alloc_set_opts2)(
            &mut resampler.ctx,
            &layout,
            fmt::FLTP,
            output_rate,
            &layout,
            fmt::FLTP,
            input_rate,
            0,
            std::ptr::null_mut(),
        );
        if r < 0 {
            return Err(format!("audio resampler allocation failed ({r})"));
        }
        let r = (ff().swr_init)(resampler.ctx);
        if r < 0 {
            return Err(format!("audio resampler would not open ({r})"));
        }
        Ok(resampler)
    }

    unsafe fn reset(&mut self) -> Result<(), String> {
        (ff().swr_close)(self.ctx);
        let r = (ff().swr_init)(self.ctx);
        if r < 0 {
            return Err(format!("audio resampler reset failed ({r})"));
        }
        Ok(())
    }

    unsafe fn delay(&self, rate: i32) -> i64 {
        (ff().swr_get_delay)(self.ctx, i64::from(rate)).max(0)
    }

    /// Append the actual number of output samples to the FIFO. The bound includes buffered input,
    /// and the next call keeps the fractional phase and filter history, even for tiny packets.
    unsafe fn convert(&mut self, out: &mut [Vec<f32>], flush: bool) -> Result<usize, String> {
        let count = if flush { 0 } else { self.mixed[0].len() as c_int };
        let capacity = (ff().swr_get_out_samples)(self.ctx, count);
        if capacity < 0 {
            return Err(format!("audio resampler output bound failed ({capacity})"));
        }
        let base = out[0].len();
        let mut inputs = [std::ptr::null(); 6];
        let mut outputs = [std::ptr::null_mut(); 6];
        for (i, channel) in out.iter_mut().enumerate() {
            channel.resize(base + capacity as usize, 0.0);
            outputs[i] = channel.as_mut_ptr().add(base).cast::<u8>();
            inputs[i] = self.mixed[i].as_ptr().cast::<u8>();
        }
        let r = (ff().swr_convert)(
            self.ctx,
            outputs.as_ptr(),
            capacity,
            if flush { std::ptr::null() } else { inputs.as_ptr() },
            count,
        );
        for channel in out {
            channel.truncate(base + r.max(0) as usize);
        }
        if r < 0 {
            return Err(format!("audio resampling failed ({r})"));
        }
        Ok(r as usize)
    }
}

impl Drop for Resampler {
    fn drop(&mut self) {
        unsafe { (ff().swr_free)(&mut self.ctx) };
    }
}

/// The decoder, the E-AC-3 encoder and the mix between them, for one opened track.
pub struct Converter {
    dec: *mut AVCodecContext,
    enc: *mut AVCodecContext,
    dec_frame: *mut c_void,
    enc_frame: *mut c_void,
    pkt: *mut AVPacket,
    mix: Mix,
    resampler: Option<Resampler>,
    fifo: Fifo,
    frame_size: usize,
    rate: i32,
    input_rate: i32,
    in_channels: i32,
    /// Packets the decoder rejected, for one log line per run of them.
    bad_packets: u32,
    meter: BitrateMeter,
    measured_kbps: Option<u32>,
    /// "TRUEHD 8ch -> EAC3 5.1 3072k", for the log.
    pub desc: String,
}

// The contexts are only ever touched by the demux thread that owns the Converter.
unsafe impl Send for Converter {}

impl Converter {
    pub fn conversion_info(&self) -> ConversionInfo {
        ConversionInfo {
            layout: self.mix.out_name,
            target_kbps: (eac3_bitrate(self.mix.out_channels) / 1000) as u32,
            measured_kbps: self.measured_kbps,
        }
    }

    /// Open a converter for the stream `cp` describes, or say why not.
    pub unsafe fn open(cp: *const AVCodecParameters) -> Result<Converter, String> {
        let name = std::ffi::CStr::from_ptr((ff().avcodec_get_name)((*cp).codec_id))
            .to_string_lossy()
            .into_owned();
        let input_rate = (*cp).sample_rate;
        let Some(rate) = output_rate(input_rate) else {
            return Err(format!("{name} at {input_rate} Hz: unsupported sample rate"));
        };
        let layout = &(*cp).ch_layout;
        let Some(mix) = plan_mix(layout.order, layout.nb_channels, layout.u_mask) else {
            return Err(format!(
                "{name} layout order={} channels={} mask={:#x} has no E-AC-3 mix",
                layout.order, layout.nb_channels, layout.u_mask
            ));
        };
        let codec = (ff().avcodec_find_decoder)((*cp).codec_id);
        if codec.is_null() {
            return Err(format!("no {name} decoder in this build"));
        }
        let resampler = if input_rate != rate {
            Some(Resampler::open(&mix, input_rate, rate)?)
        } else {
            None
        };
        let mut c = Converter {
            dec: (ff().avcodec_alloc_context3)(codec),
            enc: std::ptr::null_mut(),
            dec_frame: (ff().av_frame_alloc)(),
            enc_frame: (ff().av_frame_alloc)(),
            pkt: (ff().av_packet_alloc)(),
            resampler,
            fifo: Fifo::new(mix.out_channels, rate),
            frame_size: 0,
            rate,
            input_rate,
            in_channels: layout.nb_channels,
            bad_packets: 0,
            meter: BitrateMeter::default(),
            measured_kbps: None,
            desc: String::new(),
            mix,
        };
        if c.dec.is_null() || c.dec_frame.is_null() || c.enc_frame.is_null() || c.pkt.is_null() {
            return Err("allocation failed".into());
        }
        if (ff().avcodec_parameters_to_context)(c.dec, cp) < 0
            || (ff().avcodec_open2)(c.dec, codec, std::ptr::null_mut()) < 0
        {
            return Err(format!("{name} decoder would not open"));
        }
        let eac3 = (ff().avcodec_find_encoder_by_name)(c"eac3".as_ptr());
        if eac3.is_null() {
            return Err("no E-AC-3 encoder in this build".into());
        }
        c.enc = (ff().avcodec_alloc_context3)(eac3);
        if c.enc.is_null() {
            return Err("allocation failed".into());
        }
        let bitrate = eac3_bitrate(c.mix.out_channels);
        // Format, rate and layout go in through a library-allocated AVCodecParameters (its fields
        // are modelled and asserted; AVCodecContext's are not, and FFmpeg 9 has no `sample_fmt`
        // option): read the fresh context out, set the three, copy it back. The bit rate is an
        // ordinary option, set after, since the copy carries the parameters' own (zero) rate.
        let par = (ff().avcodec_parameters_alloc)();
        if par.is_null() {
            return Err("allocation failed".into());
        }
        let copied = (ff().avcodec_parameters_from_context)(par, c.enc) >= 0 && {
            (*par).format = fmt::FLTP;
            (*par).sample_rate = rate;
            (*par).ch_layout = AVChannelLayout {
                order: ORDER_NATIVE,
                nb_channels: c.mix.out_channels as c_int,
                u_mask: c.mix.out_mask,
                opaque: std::ptr::null_mut(),
            };
            (ff().avcodec_parameters_to_context)(c.enc, par) >= 0
        };
        (ff().avcodec_parameters_free)(&mut { par });
        if !copied {
            return Err("E-AC-3 encoder parameters would not copy".into());
        }
        let b = std::ffi::CString::new(bitrate.to_string()).unwrap();
        let r = (ff().av_opt_set)(c.enc as *mut c_void, c"b".as_ptr(), b.as_ptr(), 0);
        if r < 0 {
            return Err(format!("E-AC-3 encoder refused b={bitrate} ({r})"));
        }
        let r = (ff().avcodec_open2)(c.enc, eac3, std::ptr::null_mut());
        if r < 0 {
            return Err(format!("E-AC-3 encoder would not open ({r})"));
        }
        // Read the encoder's settings back through the library's own copy (sizes are its
        // problem): the rate, width, format and frame size it actually opened with.
        let par = (ff().avcodec_parameters_alloc)();
        if par.is_null() {
            return Err("allocation failed".into());
        }
        let ok = (ff().avcodec_parameters_from_context)(par, c.enc) >= 0
            && (*par).sample_rate == rate
            && (*par).ch_layout.nb_channels as usize == c.mix.out_channels
            && (*par).format == fmt::FLTP
            && (*par).frame_size > 0;
        let frame_size = (*par).frame_size;
        (ff().avcodec_parameters_free)(&mut { par });
        if !ok {
            return Err("E-AC-3 encoder self-check failed".into());
        }
        c.frame_size = frame_size as usize;
        let f = c.enc_frame;
        poke_i32(f, FRAME_NB_SAMPLES, frame_size);
        poke_i32(f, FRAME_FORMAT, fmt::FLTP);
        poke_i32(f, FRAME_SAMPLE_RATE, rate);
        *((f as *mut u8).add(FRAME_CH_LAYOUT) as *mut AVChannelLayout) = AVChannelLayout {
            order: ORDER_NATIVE,
            nb_channels: c.mix.out_channels as c_int,
            u_mask: c.mix.out_mask,
            opaque: std::ptr::null_mut(),
        };
        if (ff().av_frame_get_buffer)(f, 0) < 0 {
            return Err("E-AC-3 frame buffer allocation failed".into());
        }
        c.desc = format!(
            "{} {}ch -> EAC3 {} {}k",
            name.to_uppercase(),
            c.in_channels,
            c.mix.out_name,
            bitrate / 1000
        );
        if input_rate != rate {
            c.desc.push_str(&format!(" ({input_rate} -> {rate} Hz)"));
        }
        Ok(c)
    }

    /// Decode one demuxed packet and append the finished E-AC-3 frames to `out` as (content time ns,
    /// bytes). `pts_ns` is the packet's own timestamp. An undecodable packet is skipped; `Err` is
    /// a stream that changed shape mid-play, which the caller treats as unfeedable.
    pub unsafe fn push(
        &mut self,
        pkt: *mut AVPacket,
        pts_ns: Option<i64>,
        out: &mut Vec<(i64, Vec<u8>)>,
    ) -> Result<(), String> {
        if (ff().avcodec_send_packet)(self.dec, pkt) < 0 {
            self.bad_packets += 1;
            if self.bad_packets == 1 {
                log("ff: audio convert: the decoder rejected a packet; skipping");
            }
            return Ok(());
        }
        self.bad_packets = 0;
        let f = self.dec_frame;
        let mut first = true;
        while (ff().avcodec_receive_frame)(self.dec, f) == 0 {
            let samples = peek_i32(f, FRAME_NB_SAMPLES).max(0) as usize;
            let format = peek_i32(f, FRAME_FORMAT);
            let rate = peek_i32(f, FRAME_SAMPLE_RATE);
            let channels = peek_i32(f, FRAME_CH_LAYOUT + 4);
            if rate != self.input_rate || channels != self.in_channels {
                (ff().av_frame_unref)(f);
                return Err(format!("source changed to {rate} Hz / {channels}ch mid-stream"));
            }
            // Only the packet's first frame carries its timestamp; the rest continue the count.
            let delayed = self.resampler.as_ref().map_or(0, |s| s.delay(self.rate));
            let anchored = self.fifo.anchor(if first { pts_ns } else { None }, delayed);
            first = false;
            if let (Anchor::Reset, Some(s)) = (anchored, &mut self.resampler) {
                if let Err(e) = s.reset() {
                    (ff().av_frame_unref)(f);
                    return Err(e);
                }
            }
            if anchored != Anchor::Missing {
                let Some(bps) = bytes_per_sample(format) else {
                    (ff().av_frame_unref)(f);
                    return Err(format!(
                        "decoder sample format {format} is not one this converter reads"
                    ));
                };
                let ch = channels as usize;
                let (n_planes, len) = if is_planar(format) {
                    (ch, samples * bps)
                } else {
                    (1, samples * ch * bps)
                };
                let planes: Vec<&[u8]> = (0..n_planes)
                    .map(|i| {
                        let p = frame_plane(f, i);
                        if p.is_null() {
                            &[][..]
                        } else {
                            std::slice::from_raw_parts(p, len)
                        }
                    })
                    .collect();
                let mixed = if let Some(s) = &mut self.resampler {
                    for channel in &mut s.mixed {
                        channel.clear();
                    }
                    mix_into(format, &planes, ch, samples, &self.mix, &mut s.mixed)
                } else {
                    mix_into(format, &planes, ch, samples, &self.mix, &mut self.fifo.chans)
                };
                if !mixed {
                    (ff().av_frame_unref)(f);
                    return Err("decoded frame is shorter than it says".into());
                }
                if let Some(s) = &mut self.resampler {
                    if let Err(e) = s.convert(&mut self.fifo.chans, false) {
                        (ff().av_frame_unref)(f);
                        return Err(e);
                    }
                }
            }
            (ff().av_frame_unref)(f);
            self.encode(out)?;
        }
        Ok(())
    }

    /// Drain the resampling filter at EOF, then encode any complete remaining frame.
    /// As with the original same-rate conversion, an incomplete final encoder frame is dropped.
    pub unsafe fn finish(&mut self, out: &mut Vec<(i64, Vec<u8>)>) -> Result<(), String> {
        if let Some(s) = &mut self.resampler {
            while s.convert(&mut self.fifo.chans, true)? != 0 {}
            self.encode(out)?;
        }
        Ok(())
    }

    unsafe fn encode(&mut self, out: &mut Vec<(i64, Vec<u8>)>) -> Result<(), String> {
        while let Some((pts, planes)) = self.fifo.pop(self.frame_size) {
            let f = self.enc_frame;
            if (ff().av_frame_make_writable)(f) < 0 {
                return Err("E-AC-3 frame not writable".into());
            }
            for (c, plane) in planes.iter().enumerate() {
                std::ptr::copy_nonoverlapping(plane.as_ptr(), frame_plane(f, c) as *mut f32, self.frame_size);
            }
            poke_i64(
                f,
                FRAME_PTS,
                (i128::from(pts) * i128::from(self.rate) / 1_000_000_000) as i64,
            );
            if (ff().avcodec_send_frame)(self.enc, f) < 0 {
                return Err("E-AC-3 encoder refused a frame".into());
            }
            while (ff().avcodec_receive_packet)(self.enc, self.pkt) == 0 {
                let p = self.pkt;
                if !(*p).data.is_null() && (*p).size > 0 {
                    let data = std::slice::from_raw_parts((*p).data, (*p).size as usize);
                    if let Some(kbps) = self.meter.add(data, self.rate as u32) {
                        if self.measured_kbps.is_none() {
                            log(&format!("ff: audio E-AC3 measured {kbps} kbps"));
                        }
                        self.measured_kbps = Some(kbps);
                    }
                    out.push((pts, data.to_vec()));
                }
                (ff().av_packet_unref)(p);
            }
        }
        Ok(())
    }
}

impl Drop for Converter {
    fn drop(&mut self) {
        unsafe {
            (ff().av_packet_free)(&mut self.pkt);
            (ff().av_frame_free)(&mut self.enc_frame);
            (ff().av_frame_free)(&mut self.dec_frame);
            if !self.enc.is_null() {
                (ff().avcodec_free_context)(&mut self.enc);
            }
            if !self.dec.is_null() {
                (ff().avcodec_free_context)(&mut self.dec);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NATIVE: c_int = ORDER_NATIVE;

    #[test]
    fn supported_rates_are_preserved_and_high_rates_become_48k() {
        for rate in [32_000, 44_100, 48_000] {
            assert_eq!(output_rate(rate), Some(rate));
        }
        for rate in [64_000, 88_200, 96_000, 176_400, 192_000, 384_000] {
            assert_eq!(output_rate(rate), Some(48_000));
        }
        for rate in [0, -1, 22_050] {
            assert_eq!(output_rate(rate), None);
        }
    }

    #[test]
    fn resampler_delay_counts_towards_the_next_packet_timestamp() {
        let mut f = Fifo::new(1, 48_000);
        assert_eq!(f.anchor(Some(0), 0), Anchor::Ready);
        fill(&mut f, 4700);
        // At precisely the discontinuity threshold relative to the total source time.
        assert_eq!(f.anchor(Some(200_000_000), 100), Anchor::Ready);
        assert_eq!(f.chans[0].len(), 4700);
        assert_eq!(f.anchor(Some(200_000_001), 100), Anchor::Reset);
        assert!(f.chans[0].is_empty());
        fill(&mut f, 512);
        assert_eq!(f.pop(512).unwrap().0, 200_000_001);
    }

    // This test runs against the very same FFmpeg release used on the TV. Ordinary host unit
    // tests need no FFmpeg libraries; run this one after `make ffmpeg-host`.
    #[test]
    #[ignore = "needs the bundled host FFmpeg libraries"]
    fn host_resampler_preserves_time_channels_and_filters_aliases() {
        let mix = plan_mix(NATIVE, 6, OUT_5_1).unwrap();
        for rate in [88_200, 96_000, 176_400, 192_000] {
            unsafe {
                let mut s = Resampler::open(&mix, rate, 48_000).unwrap();
                let mut out = vec![Vec::new(); 6];
                // Deliberately uneven packet lengths, including the fractional-rate cases.
                for start in (0..rate).step_by(137) {
                    let end = (start + 137).min(rate);
                    for (channel, freq) in s.mixed.iter_mut().zip([1000.0, 30_000.0, 0.0, 0.0, 0.0, 0.0]) {
                        channel.clear();
                        channel.extend(
                            (start..end)
                                .map(|i| (std::f64::consts::TAU * freq * f64::from(i) / f64::from(rate)).sin() as f32),
                        );
                    }
                    s.convert(&mut out, false).unwrap();
                }
                while s.convert(&mut out, true).unwrap() != 0 {}
                assert!(out.iter().all(|c| c.len() == 48_000), "{rate} Hz");
                let rms = |c: &[f32]| {
                    let middle = &c[100..c.len() - 100];
                    (middle.iter().map(|v| v * v).sum::<f32>() / middle.len() as f32).sqrt()
                };
                assert!((rms(&out[0]) - std::f32::consts::FRAC_1_SQRT_2).abs() < 0.01);
                assert!(rms(&out[1]) < 0.01, "30 kHz must not alias into the 48 kHz output");
                assert!(out[2..].iter().flatten().all(|&v| v == 0.0));

                // Reset with pending history, then ensure no samples from the previous section leak.
                s.reset().unwrap();
                for c in &mut s.mixed {
                    c.clear();
                    c.resize(1000, 0.8);
                }
                s.convert(&mut vec![Vec::new(); 6], false).unwrap();
                s.reset().unwrap();
                for c in &mut s.mixed {
                    c.fill(0.0);
                }
                let mut clean = vec![Vec::new(); 6];
                s.convert(&mut clean, false).unwrap();
                while s.convert(&mut clean, true).unwrap() != 0 {}
                assert!(!clean[0].is_empty());
                assert!(clean.iter().flatten().all(|&v| v == 0.0));
            }
        }
    }

    #[test]
    #[ignore = "needs the bundled host FFmpeg libraries"]
    fn host_resampler_and_encoder_emit_48k_eac3() {
        unsafe {
            for rate in [96_000, 192_000] {
                let f = ff();
                let mut cp = (f.avcodec_parameters_alloc)();
                assert!(!cp.is_null());
                (*cp).codec_type = AVMEDIA_TYPE_AUDIO;
                (*cp).codec_id = 0x10000; // AV_CODEC_ID_PCM_S16LE
                (*cp).format = fmt::S16;
                (*cp).sample_rate = rate;
                (*cp).bits_per_coded_sample = 16;
                (*cp).block_align = 12;
                (*cp).ch_layout = AVChannelLayout {
                    order: ORDER_NATIVE,
                    nb_channels: 6,
                    u_mask: OUT_5_1,
                    opaque: std::ptr::null_mut(),
                };
                assert!(can_convert(cp));
                let converter = Converter::open(cp);
                (f.avcodec_parameters_free)(&mut cp);
                let mut converter = converter.unwrap();
                let mut pkt = (f.av_packet_alloc)();
                assert!(!pkt.is_null());
                let mut out = Vec::new();
                for i in 0..40 {
                    // 25 ms of 5.1 PCM at the source rate.
                    assert_eq!((f.av_new_packet)(pkt, rate / 40 * 12), 0);
                    std::ptr::write_bytes((*pkt).data, 0, (*pkt).size as usize);
                    converter.push(pkt, Some(i * 25_000_000), &mut out).unwrap();
                    (f.av_packet_unref)(pkt);
                }
                (f.av_packet_free)(&mut pkt);
                converter.finish(&mut out).unwrap();
                let mut samples = 0i64;
                for (pts, bytes) in out {
                    let (count, rate) = eac3_frame(&bytes).unwrap();
                    assert_eq!(rate, 48_000);
                    assert_eq!(pts, samples * 1_000_000_000 / i64::from(rate));
                    assert_eq!(bytes.len() as u64 * 8 * u64::from(rate) / u64::from(count), 3_072_000);
                    samples += i64::from(count);
                }
                assert!((48_000 - 2 * converter.frame_size as i64..=48_000).contains(&samples));
            }
        }
    }

    #[test]
    fn mono_and_stereo_pass_straight_through() {
        let mono = plan_mix(NATIVE, 1, FC).unwrap();
        assert_eq!((mono.out_channels, mono.out_name), (1, "mono"));
        let stereo = plan_mix(NATIVE, 2, FL | FR).unwrap();
        assert_eq!((stereo.out_channels, stereo.out_name), (2, "stereo"));
        assert_eq!(stereo.routes, vec![vec![(0, 1.0)], vec![(1, 1.0)]]);
    }

    #[test]
    fn five_one_maps_one_to_one_whichever_surround_pair_it_names() {
        let side = plan_mix(NATIVE, 6, OUT_5_1).unwrap();
        assert_eq!(side.out_name, "5.1");
        assert_eq!(side.routes, (0..6).map(|o| vec![(o, 1.0)]).collect::<Vec<_>>());
        // 5.1(back) in native order: FL FR FC LFE BL BR — the backs become the sides.
        let back = plan_mix(NATIVE, 6, FL | FR | FC | LFE | BL | BR).unwrap();
        assert_eq!(back.routes, (0..6).map(|o| vec![(o, 1.0)]).collect::<Vec<_>>());
    }

    #[test]
    fn seven_one_folds_each_back_channel_into_its_side_at_minus_3_db() {
        // Native order: FL FR FC LFE BL BR SL SR.
        let m = plan_mix(NATIVE, 8, OUT_5_1 | BL | BR).unwrap();
        let h = std::f32::consts::FRAC_1_SQRT_2;
        assert_eq!(m.out_channels, 6);
        assert_eq!(
            m.routes,
            vec![
                vec![(0, 1.0)],
                vec![(1, 1.0)],
                vec![(2, 1.0)],
                vec![(3, 1.0)],
                vec![(4, h)],
                vec![(5, h)],
                vec![(4, h)],
                vec![(5, h)],
            ]
        );
    }

    #[test]
    fn an_unspecified_order_takes_ffmpegs_default_for_the_count() {
        assert_eq!(plan_mix(ORDER_UNSPEC, 2, 0).unwrap().out_name, "stereo");
        assert_eq!(plan_mix(ORDER_UNSPEC, 8, 0).unwrap().routes.len(), 8);
        assert!(plan_mix(ORDER_UNSPEC, 5, 0).is_none(), "no default this module trusts");
    }

    #[test]
    fn layouts_without_an_honest_ac3_mix_are_refused() {
        const TOP_CENTER: u64 = 1 << 11;
        assert!(
            plan_mix(NATIVE, 7, OUT_5_1 | TOP_CENTER).is_none(),
            "a height channel would be lost"
        );
        assert!(plan_mix(NATIVE, 3, FL | FR).is_none(), "mask and count disagree");
        assert!(plan_mix(2, 2, 0).is_none(), "custom channel maps");
        assert!(
            plan_mix(NATIVE, 10, OUT_5_1 | BL | BR | FLC | FRC).is_none(),
            "past 7.1"
        );
    }

    #[test]
    fn three_point_oh_and_quad_become_5_1_with_silent_gaps() {
        let surround = plan_mix(NATIVE, 3, FL | FR | FC).unwrap();
        assert_eq!(surround.routes, vec![vec![(0, 1.0)], vec![(1, 1.0)], vec![(2, 1.0)]]);
        let h = std::f32::consts::FRAC_1_SQRT_2;
        let four = plan_mix(NATIVE, 4, FL | FR | FC | BC).unwrap();
        assert_eq!(four.routes[3], vec![(4, h), (5, h)], "the back centre feeds both sides");
    }

    fn bytes<T: Copy, const N: usize>(values: &[T], to: impl Fn(T) -> [u8; N]) -> Vec<u8> {
        values.iter().flat_map(|v| to(*v)).collect()
    }

    #[test]
    fn interleaved_integer_samples_are_scaled_and_deinterleaved() {
        let mix = plan_mix(NATIVE, 2, FL | FR).unwrap();
        let s16 = bytes(&[16_384i16, -32_768, 0, 32_767], i16::to_ne_bytes);
        let mut out = vec![Vec::new(), Vec::new()];
        assert!(mix_into(fmt::S16, &[&s16], 2, 2, &mix, &mut out));
        assert_eq!(out[0], vec![0.5, 0.0]);
        assert_eq!(out[1][0], -1.0);
        assert!((out[1][1] - 1.0).abs() < 1e-4);
        // TrueHD's own output: 24-bit audio in the top of an s32.
        let s32 = bytes(&[i32::MIN, 1 << 30], i32::to_ne_bytes);
        let mut out = vec![Vec::new(), Vec::new()];
        assert!(mix_into(fmt::S32, &[&s32], 2, 1, &mix, &mut out));
        assert_eq!((out[0][0], out[1][0]), (-1.0, 0.5));
    }

    #[test]
    fn planar_float_and_u8_read_one_plane_per_channel() {
        let mix = plan_mix(NATIVE, 2, FL | FR).unwrap();
        let left = bytes(&[0.25f32, -0.25], f32::to_ne_bytes);
        let right = bytes(&[0.75f32, 2.0], f32::to_ne_bytes);
        let mut out = vec![Vec::new(), Vec::new()];
        assert!(mix_into(fmt::FLTP, &[&left, &right], 2, 2, &mix, &mut out));
        assert_eq!(out, vec![vec![0.25, -0.25], vec![0.75, 1.0]], "out of range clamps");
        let u8s = [128u8, 0];
        let mut out = vec![Vec::new()];
        let mono = plan_mix(NATIVE, 1, FC).unwrap();
        assert!(mix_into(fmt::U8P, &[&u8s], 1, 2, &mono, &mut out));
        assert_eq!(out[0], vec![0.0, -1.0]);
    }

    #[test]
    fn a_fold_sums_into_the_side_channel_and_appends_after_what_is_queued() {
        let m = plan_mix(NATIVE, 8, OUT_5_1 | BL | BR).unwrap();
        // One sample: every channel at 0.5.
        let frame = bytes(&[0.5f32; 8], f32::to_ne_bytes);
        let mut out = vec![vec![9.0]; 6];
        assert!(mix_into(fmt::FLT, &[&frame], 8, 1, &m, &mut out));
        assert_eq!(out[0], vec![9.0, 0.5], "appended, the queued sample untouched");
        let side = out[4][1];
        assert!((side - 0.5 * 2.0 * std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-6);
    }

    #[test]
    fn short_planes_and_unknown_formats_are_refused() {
        let mix = plan_mix(NATIVE, 2, FL | FR).unwrap();
        let mut out = vec![Vec::new(), Vec::new()];
        assert!(!mix_into(fmt::S16, &[&[0u8; 6]], 2, 2, &mix, &mut out));
        assert!(!mix_into(99, &[&[0u8; 64]], 2, 2, &mix, &mut out));
        assert!(
            !mix_into(fmt::S16P, &[&[0u8; 4]], 2, 2, &mix, &mut out),
            "one plane for two channels"
        );
        assert!(out.iter().all(Vec::is_empty), "nothing appended on refusal");
    }

    fn fill(f: &mut Fifo, n: usize) {
        for c in &mut f.chans {
            c.extend(std::iter::repeat_n(0.0, n));
        }
    }

    #[test]
    fn frames_are_stamped_by_sample_count_from_the_first_timestamp() {
        let mut f = Fifo::new(2, 48_000);
        assert_eq!(f.anchor(None, 0), Anchor::Missing, "nothing to count from yet");
        assert_eq!(f.anchor(Some(10_000_000_000), 0), Anchor::Ready);
        fill(&mut f, 1536 * 2 + 10);
        assert_eq!(f.pop(1536).unwrap().0, 10_000_000_000);
        assert_eq!(
            f.pop(1536).unwrap().0,
            10_032_000_000,
            "1536 samples at 48 kHz are 32 ms"
        );
        assert!(f.pop(1536).is_none(), "10 samples are not a frame");
        assert_eq!(f.chans[0].len(), 10);
    }

    #[test]
    fn a_timestamp_close_to_the_count_keeps_it_and_a_far_one_reanchors() {
        let mut f = Fifo::new(1, 48_000);
        f.anchor(Some(0), 0);
        fill(&mut f, 4800); // 100 ms queued
        assert_eq!(f.anchor(Some(100_000_000 + REANCHOR_NS / 2), 0), Anchor::Ready);
        assert_eq!(f.chans[0].len(), 4800);
        assert_eq!(f.anchor(Some(5_000_000_000), 0), Anchor::Reset);
        assert!(f.chans[0].is_empty(), "a gap drops the partial frame");
        fill(&mut f, 1536);
        assert_eq!(f.pop(1536).unwrap().0, 5_000_000_000);
    }

    #[test]
    fn measures_encoded_eac3_frames() {
        let mut frame = vec![0; 4096];
        frame[..6].copy_from_slice(&[0x0b, 0x77, 0x07, 0xff, 0x10, 0x80]);
        assert_eq!(eac3_frame(&frame), Some((512, 48_000)));
        let mut meter = BitrateMeter::default();
        for _ in 0..93 {
            assert_eq!(meter.add(&frame, 48_000), None);
        }
        assert_eq!(meter.add(&frame, 48_000), Some(3072));
        assert_eq!(meter.add(&frame[..100], 48_000), None);
    }

    #[test]
    fn bitrates_follow_the_output_width() {
        assert_eq!(
            (eac3_bitrate(1), eac3_bitrate(2), eac3_bitrate(6)),
            (768_000, 1_536_000, 3_072_000)
        );
    }
}
