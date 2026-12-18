//! Raw PCM playback and the Audio Share wire format.
//!
//! ALSA is linked directly (`libasound`), and the device is resolved the same
//! way as in the C++ client: prefer PipeWire/PulseAudio for "default" so the
//! system volume and headphone routing apply, then fall back to plain ALSA.

use std::ffi::{CStr, CString, c_char, c_int, c_long, c_uint, c_ulong, c_void};
use std::ptr::null_mut;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Float = 1,
    U8 = 2,
    S16 = 3,
    S24 = 4,
    S32 = 5,
}

impl Encoding {
    pub fn name(self) -> &'static str {
        match self {
            Encoding::Float => "pcm_f32le",
            Encoding::U8 => "pcm_u8",
            Encoding::S16 => "pcm_s16le",
            Encoding::S24 => "pcm_s24le",
            Encoding::S32 => "pcm_s32le",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Format {
    pub encoding: Encoding,
    pub channels: i32,
    pub sample_rate: i32,
}

impl Format {
    pub fn bytes_per_sample(self) -> usize {
        match self.encoding {
            Encoding::U8 => 1,
            Encoding::S16 => 2,
            Encoding::S24 => 3,
            Encoding::S32 | Encoding::Float => 4,
        }
    }

    pub fn block_align(self) -> usize {
        self.bytes_per_sample() * self.channels.max(1) as usize
    }

    pub fn describe(self) -> String {
        format!(
            "{} Hz · {} ch · {}",
            self.sample_rate,
            self.channels,
            self.encoding.name()
        )
    }
}

fn read_varint(data: &[u8], at: &mut usize) -> Option<u64> {
    let mut value = 0u64;
    for shift in (0..64).step_by(7) {
        let byte = *data.get(*at)?;
        *at += 1;
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

/// Parses the protobuf `AudioFormat` message the server sends.
pub fn parse_format(data: &[u8]) -> Option<Format> {
    let mut at = 0;
    let (mut encoding, mut channels, mut sample_rate) = (0i32, 0i32, 0i32);

    while at < data.len() {
        let tag = read_varint(data, &mut at)?;
        let field = tag >> 3;
        match tag & 7 {
            0 => {
                let value = read_varint(data, &mut at)? as i32;
                match field {
                    1 => encoding = value,
                    2 => channels = value,
                    3 => sample_rate = value,
                    _ => {}
                }
            }
            1 => at += 8,
            2 => {
                let length = read_varint(data, &mut at)? as usize;
                at += length;
            }
            5 => at += 4,
            _ => return None,
        }
    }

    let encoding = match encoding {
        1 => Encoding::Float,
        2 => Encoding::U8,
        3 => Encoding::S16,
        4 => Encoding::S24,
        5 => Encoding::S32,
        _ => return None,
    };
    if channels <= 0 || sample_rate <= 0 {
        return None;
    }
    Some(Format {
        encoding,
        channels,
        sample_rate,
    })
}

// ------------------------------------------------------------------ ALSA

#[repr(C)]
struct SndPcm {
    _private: [u8; 0],
}

#[link(name = "asound")]
unsafe extern "C" {
    fn snd_pcm_open(
        pcm: *mut *mut SndPcm,
        name: *const c_char,
        stream: c_int,
        mode: c_int,
    ) -> c_int;
    fn snd_pcm_set_params(
        pcm: *mut SndPcm,
        format: c_int,
        access: c_int,
        channels: c_uint,
        rate: c_uint,
        soft_resample: c_int,
        latency: c_uint,
    ) -> c_int;
    fn snd_pcm_writei(pcm: *mut SndPcm, buffer: *const c_void, size: c_ulong) -> c_long;
    fn snd_pcm_recover(pcm: *mut SndPcm, err: c_int, silent: c_int) -> c_int;
    fn snd_pcm_close(pcm: *mut SndPcm) -> c_int;
    fn snd_strerror(errnum: c_int) -> *const c_char;
}

fn alsa_error(code: c_int) -> String {
    unsafe {
        let message = snd_strerror(code);
        if message.is_null() {
            format!("ALSA error {code}")
        } else {
            CStr::from_ptr(message).to_string_lossy().into_owned()
        }
    }
}

fn alsa_format(encoding: Encoding) -> c_int {
    match encoding {
        Encoding::U8 => 1,      // SND_PCM_FORMAT_U8
        Encoding::S16 => 2,     // SND_PCM_FORMAT_S16_LE
        Encoding::S32 => 10,    // SND_PCM_FORMAT_S32_LE
        Encoding::Float => 14,  // SND_PCM_FORMAT_FLOAT_LE
        Encoding::S24 => 32,    // SND_PCM_FORMAT_S24_3LE (packed 24-bit)
    }
}

pub struct Player {
    pcm: *mut SndPcm,
    format: Format,
}

// The player is moved to the playback thread and only used there.
unsafe impl Send for Player {}

impl Player {
    pub fn open(format: Format, device: &str, latency_ms: u32) -> Result<Self, String> {
        let candidates: Vec<&str> = if device.is_empty() || device == "default" {
            vec!["pipewire", "pulse", "default"]
        } else {
            vec![device]
        };

        let format_code = alsa_format(format.encoding);
        let latency_us = latency_ms.clamp(20, 2000) * 1000;
        let mut last_error = String::from("cannot open an audio output");

        for name in candidates {
            let Ok(c_name) = CString::new(name) else {
                continue;
            };
            let mut pcm: *mut SndPcm = null_mut();
            let rc = unsafe { snd_pcm_open(&mut pcm, c_name.as_ptr(), 0, 0) };
            if rc < 0 {
                last_error = format!("cannot open ALSA device '{name}': {}", alsa_error(rc));
                continue;
            }
            let rc = unsafe {
                snd_pcm_set_params(
                    pcm,
                    format_code,
                    3, // SND_PCM_ACCESS_RW_INTERLEAVED
                    format.channels as c_uint,
                    format.sample_rate as c_uint,
                    1,
                    latency_us,
                )
            };
            if rc < 0 {
                last_error = format!("cannot configure ALSA device '{name}': {}", alsa_error(rc));
                unsafe { snd_pcm_close(pcm) };
                continue;
            }
            return Ok(Self { pcm, format });
        }

        Err(last_error)
    }

    /// Writes a datagram of interleaved PCM, applying software gain.
    pub fn write(&mut self, data: &[u8], gain: f32) -> Result<(), String> {
        if data.is_empty() {
            return Ok(());
        }

        let mut scaled;
        let data = if (gain - 1.0).abs() > f32::EPSILON {
            scaled = data.to_vec();
            apply_gain(&mut scaled, self.format, gain);
            scaled.as_slice()
        } else {
            data
        };

        let block_align = self.format.block_align();
        if block_align == 0 {
            return Ok(());
        }
        let frames = data.len() / block_align;
        let mut done = 0usize;

        while done < frames {
            let rc = unsafe {
                snd_pcm_writei(
                    self.pcm,
                    data[done * block_align..].as_ptr() as *const c_void,
                    (frames - done) as c_ulong,
                )
            };
            if rc < 0 {
                let recovered = unsafe { snd_pcm_recover(self.pcm, rc as c_int, 1) };
                if recovered < 0 {
                    return Err(format!("ALSA write failed: {}", alsa_error(recovered)));
                }
                continue;
            }
            done += rc as usize;
        }
        Ok(())
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        unsafe {
            snd_pcm_close(self.pcm);
        }
    }
}

fn apply_gain(data: &mut [u8], format: Format, gain: f32) {
    match format.encoding {
        Encoding::U8 => {
            for sample in data.chunks_exact_mut(1) {
                let value = sample[0] as f32 - 128.0;
                sample[0] = ((value * gain).clamp(-128.0, 127.0) + 128.0) as u8;
            }
        }
        Encoding::S16 => {
            for sample in data.chunks_exact_mut(2) {
                let value = i16::from_le_bytes([sample[0], sample[1]]);
                let scaled = (value as f32 * gain).clamp(i16::MIN as f32, i16::MAX as f32) as i16;
                sample.copy_from_slice(&scaled.to_le_bytes());
            }
        }
        Encoding::S24 => {
            for sample in data.chunks_exact_mut(3) {
                let sign = if sample[2] & 0x80 != 0 { 0xff } else { 0 };
                let value = i32::from_le_bytes([sample[0], sample[1], sample[2], sign]);
                let scaled = (value as f64 * gain as f64).clamp(-8_388_608.0, 8_388_607.0) as i32;
                sample[0] = scaled as u8;
                sample[1] = (scaled >> 8) as u8;
                sample[2] = (scaled >> 16) as u8;
            }
        }
        Encoding::S32 => {
            for sample in data.chunks_exact_mut(4) {
                let value = i32::from_le_bytes([sample[0], sample[1], sample[2], sample[3]]);
                let scaled = (value as f64 * gain as f64).clamp(i32::MIN as f64, i32::MAX as f64) as i32;
                sample.copy_from_slice(&scaled.to_le_bytes());
            }
        }
        Encoding::Float => {
            for sample in data.chunks_exact_mut(4) {
                let value = f32::from_le_bytes([sample[0], sample[1], sample[2], sample[3]]);
                let scaled = (value * gain).clamp(-1.0, 1.0);
                sample.copy_from_slice(&scaled.to_le_bytes());
            }
        }
    }
}
