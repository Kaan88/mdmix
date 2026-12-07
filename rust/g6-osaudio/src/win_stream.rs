//! WASAPI shared-mode streams on the G6 endpoints, for [`crate::signal`]'s speaker test and the voice test. Polling
//! (no event handle): the buffer is one second long and refilled every 10 ms. Same COM rules as `win.rs`.

#![deny(unsafe_op_in_unsafe_fn)]

use std::time::{Duration, Instant};

use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, IAudioCaptureClient, IAudioClient,
    IAudioRenderClient, IMMDevice, WAVEFORMATEX, WAVEFORMATEXTENSIBLE, eRender,
};
use windows::Win32::Media::KernelStreaming::WAVE_FORMAT_EXTENSIBLE;
use windows::Win32::System::Com::{CLSCTX_ALL, CoTaskMemFree};
use windows::core::GUID;

use crate::Flow;
use crate::signal::{
    SampleFormat, channels_of_mask, decode, encode, place, resample, test_noise, to_mono,
};
use crate::win::{ComGuard, core_error, endpoint_of};
use crate::win_settings::endpoint_named;

const SUBTYPE_PCM: GUID = GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);
const SUBTYPE_FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);
const WAVE_FORMAT_PCM: u16 = 1;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
/// One second, in Core Audio's 100 ns units.
const BUFFER_100NS: i64 = 10_000_000;
const TICK: Duration = Duration::from_millis(10);

type R<T> = std::result::Result<T, String>;

/// An initialised (not started) shared-mode client and its mix format.
struct Stream {
    client: IAudioClient,
    channels: usize,
    rate: u32,
    format: SampleFormat,
    mask: u32,
}

fn sample_format(tag: u16, bits: u16, sub: Option<GUID>) -> Option<SampleFormat> {
    let float = tag == WAVE_FORMAT_IEEE_FLOAT || sub == Some(SUBTYPE_FLOAT);
    let pcm = tag == WAVE_FORMAT_PCM || sub == Some(SUBTYPE_PCM);
    match (float, pcm, bits) {
        (true, _, 32) => Some(SampleFormat::F32),
        (_, true, 16) => Some(SampleFormat::I16),
        (_, true, 32) => Some(SampleFormat::I32),
        _ => None,
    }
}

fn open(dev: &IMMDevice) -> R<Stream> {
    // SAFETY: Activate gives this thread its own client; the mix format is a CoTaskMem block that we read (as the
    // extensible struct only when its tag and size say it is one), hand to Initialize while it is alive, and free
    // once.
    unsafe {
        let client: IAudioClient = dev.Activate(CLSCTX_ALL, None).map_err(core_error)?;
        let p = client.GetMixFormat().map_err(core_error)?;
        let f: WAVEFORMATEX = std::ptr::read_unaligned(p);
        let ext = (u32::from(f.wFormatTag) == WAVE_FORMAT_EXTENSIBLE
            && usize::from(f.cbSize) + std::mem::size_of::<WAVEFORMATEX>()
                >= std::mem::size_of::<WAVEFORMATEXTENSIBLE>())
        .then(|| std::ptr::read_unaligned(p.cast::<WAVEFORMATEXTENSIBLE>()));
        let format = sample_format(f.wFormatTag, f.wBitsPerSample, ext.map(|e| e.SubFormat));
        let channels = usize::from(f.nChannels);
        let mask = ext.map_or(if channels == 2 { 0x3 } else { 0 }, |e| e.dwChannelMask);
        let init = client.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, BUFFER_100NS, 0, p, None);
        CoTaskMemFree(Some(p as *const std::ffi::c_void));
        let format = format.ok_or("Windows' shared-mode format of the G6 is not float or PCM.")?;
        init.map_err(|e| format!("Windows did not open a stream on the G6: {e}"))?;
        Ok(Stream {
            client,
            channels,
            rate: f.nSamplesPerSec,
            format,
            mask,
        })
    }
}

/// The speaker test's answer when it was stopped part way.
pub const CANCELLED: &str = crate::settings::SPEAKER_TEST_CANCELLED;

/// Plays interleaved `frames` to the end, then waits for the buffer to drain. `stop` is asked every tick: when it
/// says so the stream stops at once with [`CANCELLED`].
fn play(s: &Stream, frames: &[f32], stop: &dyn Fn() -> bool) -> R<()> {
    let total = frames.len() / s.channels.max(1);
    let deadline = Instant::now() + Duration::from_secs_f64(total as f64 / f64::from(s.rate) + 3.0);
    // SAFETY: COM calls on interfaces this thread owns. GetBuffer hands a writable block of `n` frames of the
    // stream's format, which we fill completely before ReleaseBuffer gives it back.
    unsafe {
        let render: IAudioRenderClient = s.client.GetService().map_err(core_error)?;
        let size = s.client.GetBufferSize().map_err(core_error)?;
        s.client.Start().map_err(core_error)?;
        let mut pos = 0usize;
        let result = loop {
            if stop() {
                break Err(CANCELLED.to_string());
            }
            if Instant::now() > deadline {
                break Err("The G6 stopped taking sound.".to_string());
            }
            let pad = match s.client.GetCurrentPadding() {
                Ok(p) => p,
                Err(e) => break Err(core_error(e)),
            };
            if pos >= total {
                if pad == 0 {
                    break Ok(());
                }
            } else {
                let n = (size - pad).min((total - pos) as u32);
                if n > 0 {
                    let buf = match render.GetBuffer(n) {
                        Ok(b) => b,
                        Err(e) => break Err(core_error(e)),
                    };
                    let len = n as usize * s.channels * s.format.bytes();
                    let out = std::slice::from_raw_parts_mut(buf, len);
                    let from = pos * s.channels;
                    encode(&frames[from..from + n as usize * s.channels], s.format, out);
                    if let Err(e) = render.ReleaseBuffer(n, 0) {
                        break Err(core_error(e));
                    }
                    pos += n as usize;
                }
            }
            std::thread::sleep(TICK);
        };
        let _ = s.client.Stop();
        result
    }
}

/// Records `seconds` of interleaved frames.
fn record(s: &Stream, seconds: f64) -> R<Vec<f32>> {
    let want = (f64::from(s.rate) * seconds) as usize * s.channels;
    let deadline = Instant::now() + Duration::from_secs_f64(seconds + 3.0);
    let mut out = Vec::with_capacity(want);
    // SAFETY: COM calls on interfaces this thread owns. GetBuffer hands a readable block of `frames` frames, read
    // once before ReleaseBuffer.
    unsafe {
        let capture: IAudioCaptureClient = s.client.GetService().map_err(core_error)?;
        s.client.Start().map_err(core_error)?;
        let result = (|| {
            while out.len() < want {
                if Instant::now() > deadline {
                    return Err("The G6 sent no sound from the microphone.".to_string());
                }
                std::thread::sleep(TICK);
                while capture.GetNextPacketSize().map_err(core_error)? > 0 {
                    let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0u32, 0u32);
                    capture
                        .GetBuffer(&mut data, &mut frames, &mut flags, None, None)
                        .map_err(core_error)?;
                    let len = frames as usize * s.channels;
                    if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                        out.extend(std::iter::repeat_n(0.0, len));
                    } else {
                        let bytes = std::slice::from_raw_parts(data, len * s.format.bytes());
                        out.extend(decode(bytes, s.format));
                    }
                    capture.ReleaseBuffer(frames).map_err(core_error)?;
                }
            }
            Ok(())
        })();
        let _ = s.client.Stop();
        result?;
    }
    out.truncate(want);
    Ok(out)
}

/// Noise level of the speaker test: about -10 dBFS before the Windows volume.
const TEST_LEVEL: f32 = 0.3;

pub fn speaker_test(
    channel: Option<&str>,
    report: &mut dyn FnMut(&str),
    stop: &dyn Fn() -> bool,
) -> R<()> {
    let _com = ComGuard::new();
    let dev = endpoint_of(eRender, None)?;
    let s = open(&dev)?;
    let all = channels_of_mask(s.mask);
    let chosen: Vec<_> = match channel {
        None => all.clone(),
        Some(want) => all
            .iter()
            .filter(|c| c.1.eq_ignore_ascii_case(want))
            .cloned()
            .collect(),
    };
    if chosen.is_empty() {
        let names: Vec<_> = all.iter().map(|c| c.1).collect();
        return Err(format!(
            "The G6's speaker setup has no {} channel; it has {}.",
            channel.unwrap_or("named"),
            names.join(", ")
        ));
    }
    for (index, short, long) in chosen {
        report(&format!("playing noise on {long} ({short})"));
        let mut noise = test_noise(s.rate, 1.0, TEST_LEVEL, short == "LFE");
        // a short pause after each channel, so they don't run together
        noise.extend(std::iter::repeat_n(0.0, s.rate as usize * 3 / 10));
        if stop() {
            return Err(CANCELLED.into());
        }
        play(&s, &place(&noise, s.channels, &[index]), stop)?;
    }
    Ok(())
}

pub fn voice_test(seconds: f64, report: &mut dyn FnMut(&str)) -> R<()> {
    let _com = ComGuard::new();
    let (flow, mic) = endpoint_named("External Mic")?;
    if flow != Flow::Recording {
        return Err("The G6's External Mic is not a recording endpoint.".into());
    }
    let cap = open(&mic)?;
    report(&format!("recording {seconds} s from External Mic"));
    let recorded = to_mono(&record(&cap, seconds)?, cap.channels);
    let capture_rate = cap.rate;
    drop(cap);
    let out = open(&endpoint_of(eRender, None)?)?;
    let mono = resample(&recorded, capture_rate, out.rate);
    let fronts: Vec<usize> = channels_of_mask(out.mask)
        .iter()
        .filter(|c| c.1 == "FL" || c.1 == "FR")
        .map(|c| c.0)
        .collect();
    let fronts = if fronts.is_empty() {
        vec![0, 1]
    } else {
        fronts
    };
    report("playing it back on the G6");
    play(&out, &place(&mono, out.channels, &fronts), &|| false)
}
