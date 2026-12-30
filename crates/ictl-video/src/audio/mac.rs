//! AAC-ELD to Opus with AudioToolbox's `AudioConverter`: one converter to 16-bit samples, one from them.

use std::ffi::c_void;

const RATE: f64 = 48_000.0;
const CHANNELS: usize = 2;
/// Samples (per channel) in an access unit of the phone's, and in an Opus packet
const ELD_FRAMES: usize = 480;
const OPUS_FRAMES: usize = 960;
/// Sound this faint counts as silence; after [`QUIET_PACKETS`] of it nothing is sent
const QUIET: u16 = 2;
const QUIET_PACKETS: u32 = 25;

const LPCM: u32 = u32::from_be_bytes(*b"lpcm");
const AAC_ELD: u32 = u32::from_be_bytes(*b"aace");
const OPUS: u32 = u32::from_be_bytes(*b"opus");
/// Signed integer, packed
const S16_FLAGS: u32 = 4 | 8;
const DECOMPRESSION_COOKIE: u32 = u32::from_be_bytes(*b"dmgc");
const BIT_RATE: u32 = u32::from_be_bytes(*b"brat");
/// Our own answer for "no more input for now": unlike 0 packets without an error, it doesn't end the stream
const NO_MORE_NOW: i32 = i32::from_be_bytes(*b"wait");

#[repr(C)]
struct Format {
    rate: f64,
    id: u32,
    flags: u32,
    bytes_per_packet: u32,
    frames_per_packet: u32,
    bytes_per_frame: u32,
    channels: u32,
    bits: u32,
    reserved: u32,
}

#[repr(C)]
struct Buffer {
    channels: u32,
    bytes: u32,
    data: *mut c_void,
}

/// With its one buffer
#[repr(C)]
struct BufferList {
    count: u32,
    buffer: Buffer,
}

impl BufferList {
    fn one(data: *mut u8, bytes: usize) -> Self {
        Self { count: 1, buffer: Buffer { channels: CHANNELS as u32, bytes: bytes as u32, data: data.cast() } }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct PacketDescription {
    offset: i64,
    frames: u32,
    bytes: u32,
}

type Input = extern "C" fn(*mut c_void, *mut u32, *mut BufferList, *mut *mut PacketDescription, *mut c_void) -> i32;

#[link(name = "AudioToolbox", kind = "framework")]
unsafe extern "C" {
    fn AudioConverterNew(from: *const Format, to: *const Format, out: *mut *mut c_void) -> i32;
    fn AudioConverterDispose(c: *mut c_void) -> i32;
    fn AudioConverterReset(c: *mut c_void) -> i32;
    fn AudioConverterSetProperty(c: *mut c_void, id: u32, size: u32, data: *const c_void) -> i32;
    fn AudioConverterFillComplexBuffer(
        c: *mut c_void,
        input: Input,
        user: *mut c_void,
        packets: *mut u32,
        out: *mut BufferList,
        descriptions: *mut PacketDescription,
    ) -> i32;
}

fn pcm() -> Format {
    let frame = (CHANNELS * 2) as u32;
    Format {
        rate: RATE,
        id: LPCM,
        flags: S16_FLAGS,
        bytes_per_packet: frame,
        frames_per_packet: 1,
        bytes_per_frame: frame,
        channels: CHANNELS as u32,
        bits: 16,
        reserved: 0,
    }
}

fn compressed(id: u32, frames: usize) -> Format {
    Format {
        rate: RATE,
        id,
        flags: 0,
        bytes_per_packet: 0,
        frames_per_packet: frames as u32,
        bytes_per_frame: 0,
        channels: CHANNELS as u32,
        bits: 0,
        reserved: 0,
    }
}

/// The decoder's cookie: the AudioSpecificConfig inside an MPEG-4 ES descriptor (it refuses the bare config)
fn esds(config: [u8; 4]) -> Vec<u8> {
    let mut d = vec![0x03, 27, 0, 0, 0];
    // MPEG-4 audio, an audio stream; buffer size and bit rates unknown
    d.extend([0x04, 19, 0x40, 0x15, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    d.extend([0x05, 4]);
    d.extend(config);
    d.extend([0x06, 1, 0x02]);
    d
}

/// What one call converts, handed out as the converter asks for it
struct Feed<'a> {
    data: &'a [u8],
    packet_bytes: usize,
    description: PacketDescription,
}

extern "C" fn feed(
    _: *mut c_void,
    packets: *mut u32,
    list: *mut BufferList,
    descriptions: *mut *mut PacketDescription,
    user: *mut c_void,
) -> i32 {
    // SAFETY: `user` is the `Feed` that `Converter::run` keeps alive for the whole call, and nothing else uses it
    // meanwhile; the other pointers are the converter's, valid during the call (`descriptions` may be null)
    unsafe {
        let f = &mut *user.cast::<Feed>();
        // never more than asked for: the encoders refuse that
        let n = (*packets as usize).min(f.data.len() / f.packet_bytes);
        *packets = n as u32;
        if n == 0 {
            return NO_MORE_NOW;
        }
        let (data, rest) = f.data.split_at(n * f.packet_bytes);
        f.data = rest;
        *list = BufferList::one(data.as_ptr().cast_mut(), data.len());
        if !descriptions.is_null() {
            f.description = PacketDescription { offset: 0, frames: 0, bytes: data.len() as u32 };
            *descriptions = &raw mut f.description;
        }
        0
    }
}

/// The converter, and the last input: that has to stay valid until the converter asks again
struct Converter(*mut c_void, Vec<u8>);

// SAFETY: an AudioConverter isn't tied to a thread; it is only used through `&mut self`
unsafe impl Send for Converter {}

impl Drop for Converter {
    fn drop(&mut self) {
        // SAFETY: made by `AudioConverterNew`, disposed of once
        unsafe { AudioConverterDispose(self.0) };
    }
}

impl Converter {
    fn new(from: &Format, to: &Format) -> Result<Self, String> {
        let mut c = std::ptr::null_mut();
        // SAFETY: two valid descriptions and a place for the result
        match unsafe { AudioConverterNew(from, to, &raw mut c) } {
            0 if !c.is_null() => Ok(Self(c, Vec::new())),
            e => Err(format!("AudioConverterNew: {e}")),
        }
    }

    fn set(&self, id: u32, value: &[u8]) -> Result<(), String> {
        // SAFETY: the value is read during the call, with its length
        match unsafe { AudioConverterSetProperty(self.0, id, value.len() as u32, value.as_ptr().cast()) } {
            0 => Ok(()),
            e => Err(format!("AudioConverterSetProperty: {e}")),
        }
    }

    /// Converts `data` (`packets` packets) into `out`, at most `want` packets: the packets and bytes that came out
    fn run(&mut self, data: &[u8], packets: usize, out: &mut [u8], want: usize) -> Result<(usize, usize), i32> {
        if data.is_empty() {
            return Ok((0, 0));
        }
        let data = data.to_vec();
        let mut f = Feed { data: &data, packet_bytes: data.len() / packets, description: PacketDescription::default() };
        let mut got = want as u32;
        let mut list = BufferList::one(out.as_mut_ptr(), out.len());
        let mut descriptions = [PacketDescription::default(); 1];
        // SAFETY: `f`, `list`, `out` and `descriptions` outlive the call. Descriptions are only written for compressed
        // output, where `want` is 1; for samples null is passed
        let e = unsafe {
            let d = if want == 1 { descriptions.as_mut_ptr() } else { std::ptr::null_mut() };
            AudioConverterFillComplexBuffer(self.0, feed, (&raw mut f).cast(), &raw mut got, &raw mut list, d)
        };
        self.1 = data;
        if e != 0 && e != NO_MORE_NOW {
            // SAFETY: a live converter
            unsafe { AudioConverterReset(self.0) };
            return Err(e);
        }
        Ok((got as usize, list.buffer.bytes as usize))
    }
}

/// The phone's access units in, Opus packets out
pub(super) struct Transcoder {
    eld: Converter,
    opus: Converter,
    /// Decoded samples (interleaved, native-endian) waiting for a whole Opus packet
    samples: Vec<u8>,
    quiet: u32,
    failed: bool,
}

impl Transcoder {
    pub(super) fn new(bit_rate: u32) -> Result<Self, String> {
        let eld = Converter::new(&compressed(AAC_ELD, ELD_FRAMES), &pcm())?;
        eld.set(DECOMPRESSION_COOKIE, &esds(ictl_protocol::SOUND_CONFIG))?;
        let opus = Converter::new(&pcm(), &compressed(OPUS, OPUS_FRAMES))?;
        // its own default otherwise
        if let Err(e) = opus.set(BIT_RATE, &bit_rate.to_ne_bytes()) {
            tracing::debug!("sound: bit rate not set: {e}");
        }
        Ok(Self { eld, opus, samples: Vec::new(), quiet: 0, failed: false })
    }

    pub(super) fn push(&mut self, unit: &[u8]) -> Vec<Vec<u8>> {
        const PACKET: usize = OPUS_FRAMES * CHANNELS * 2;
        let mut out = Vec::new();
        let mut pcm = [0u8; ELD_FRAMES * 2 * CHANNELS * 2];
        match self.eld.run(unit, 1, &mut pcm, ELD_FRAMES * 2) {
            Ok((frames, _)) => self.samples.extend_from_slice(&pcm[..(frames * CHANNELS * 2).min(pcm.len())]),
            Err(e) => self.report("AAC-ELD", e),
        }
        while self.samples.len() >= PACKET {
            let chunk: Vec<u8> = self.samples.drain(..PACKET).collect();
            let silent = chunk.as_chunks::<2>().0.iter().all(|s| i16::from_ne_bytes(*s).unsigned_abs() <= QUIET);
            self.quiet = if silent { self.quiet.saturating_add(1) } else { 0 };
            if self.quiet > QUIET_PACKETS {
                continue;
            }
            let mut packet = [0u8; 4000];
            match self.opus.run(&chunk, OPUS_FRAMES, &mut packet, 1) {
                Ok((1, bytes)) if bytes > 0 => out.push(packet[..bytes.min(packet.len())].to_vec()),
                // the encoder holds the first samples back
                Ok(_) => {}
                Err(e) => self.report("Opus", e),
            }
        }
        out
    }

    /// Once: a bad packet would otherwise fill the log 100 times a second
    fn report(&mut self, what: &str, status: i32) {
        if !std::mem::replace(&mut self.failed, true) {
            tracing::warn!("sound: {what} conversion failed: {status}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tone as the phone would send it: the system's own AAC-ELD encoder, 480 samples in a unit
    fn tone(units: usize) -> Vec<Vec<u8>> {
        let mut enc = Converter::new(&pcm(), &compressed(AAC_ELD, ELD_FRAMES)).unwrap();
        (0..units)
            .filter_map(|u| {
                let samples: Vec<u8> = (u * ELD_FRAMES..(u + 1) * ELD_FRAMES)
                    .flat_map(|i| {
                        let v = ((i as f64 * 440.0 * std::f64::consts::TAU / RATE).sin() * 12_000.0) as i16;
                        [v, v]
                    })
                    .flat_map(i16::to_ne_bytes)
                    .collect();
                let mut out = [0u8; 4000];
                match enc.run(&samples, ELD_FRAMES, &mut out, 1).unwrap() {
                    (1, n) => Some(out[..n].to_vec()),
                    _ => None,
                }
            })
            .collect()
    }

    #[test]
    fn a_tone_comes_out_as_opus_with_its_loudness() {
        let mut t = Transcoder::new(48_000).unwrap();
        let packets: Vec<Vec<u8>> = tone(200).iter().flat_map(|u| t.push(u)).collect();
        assert!(!t.failed);
        // 2 s are 100 packets, less what the codecs hold back
        assert!((90..=100).contains(&packets.len()), "{} packets", packets.len());
        let bytes: usize = packets.iter().map(Vec::len).sum();
        assert!((2_000..=20_000).contains(&bytes), "{bytes} bytes in 2 s");

        let mut dec = Converter::new(&compressed(OPUS, OPUS_FRAMES), &pcm()).unwrap();
        let mut heard = Vec::new();
        for p in &packets {
            let mut out = [0u8; OPUS_FRAMES * 2 * CHANNELS * 2];
            let (frames, _) = dec.run(p, 1, &mut out, OPUS_FRAMES * 2).unwrap();
            heard.extend(
                out[..frames * CHANNELS * 2].as_chunks::<2>().0.iter().map(|s| f64::from(i16::from_ne_bytes(*s))),
            );
        }
        let middle = &heard[heard.len() / 4..heard.len() * 3 / 4];
        let rms = (middle.iter().map(|v| v * v).sum::<f64>() / middle.len() as f64).sqrt();
        assert!((7_000.0..10_000.0).contains(&rms), "a sine of 12000 is about 8485 rms, got {rms}");
    }

    /// The unit a phone sends while it is quiet: half a second of it goes out, then nothing
    #[test]
    fn silence_stops_being_sent() {
        let mut t = Transcoder::new(48_000).unwrap();
        let sent = |t: &mut Transcoder| (0..200).map(|_| t.push(&[0x00, 0x68, 0x34, 0x00]).len()).sum::<usize>();
        assert!(sent(&mut t) <= QUIET_PACKETS as usize);
        assert_eq!(sent(&mut t), 0);
        assert!(!t.failed);
        let back: usize = tone(50).iter().map(|u| t.push(u).len()).sum();
        assert!(back > 15, "sound again: {back} packets");
    }

    #[test]
    fn a_broken_unit_does_not_stop_the_sound() {
        let mut t = Transcoder::new(24_000).unwrap();
        t.push(&[0xFF; 40]);
        assert!(tone(100).iter().map(|u| t.push(u).len()).sum::<usize>() > 35);
    }
}
