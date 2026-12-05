//! Native audio capture. Callbacks only convert to mono, resample to 16 kHz and
//! append to a [`Feed`]; voice detection and inference run on other threads.
use super::segmenter::RATE;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::{
    atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    Mutex,
};
use std::time::{SystemTime, UNIX_EPOCH};

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis() as u64)
}

/// Linear-interpolating resampler that keeps phase across callbacks.
pub struct Resampler {
    source_rate: f64,
    index: u64,
    next: f64,
    previous: f32,
}

impl Resampler {
    pub fn new(source_rate: u32) -> Self {
        Self {
            source_rate: source_rate.max(1) as f64,
            index: 0,
            next: 0.0,
            previous: 0.0,
        }
    }

    pub fn rate(&self) -> u32 {
        self.source_rate as u32
    }

    pub fn push(&mut self, sample: f32, output: &mut Vec<f32>) {
        let sample = if sample.is_finite() {
            sample.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        while self.next <= self.index as f64 {
            let value = if self.index == 0 {
                sample
            } else {
                let fraction = (self.next - (self.index - 1) as f64).clamp(0.0, 1.0) as f32;
                self.previous + (sample - self.previous) * fraction
            };
            output.push(value);
            self.next += self.source_rate / RATE as f64;
        }
        self.previous = sample;
        self.index += 1;
    }
}

struct FeedState {
    resampler: Resampler,
    samples: Vec<f32>,
    first_time: Option<u64>,
}

/// Hand-off between an audio callback and the listening thread.
pub struct Feed {
    state: Mutex<FeedState>,
    pub last_packet: AtomicU64,
    pub failed: AtomicBool,
    level: AtomicU32,
}

impl Feed {
    pub fn new(source_rate: u32) -> Self {
        Self {
            state: Mutex::new(FeedState {
                resampler: Resampler::new(source_rate),
                samples: Vec::with_capacity(RATE),
                first_time: None,
            }),
            last_packet: AtomicU64::new(now_ms()),
            failed: AtomicBool::new(false),
            level: AtomicU32::new(0),
        }
    }

    /// Called from the audio callback. The lock is only ever held for a buffer swap.
    pub fn push_mono(&self, mono: &[f32], source_rate: u32, packet_start_ms: u64) {
        if mono.is_empty() {
            return;
        }
        self.last_packet.store(now_ms(), Ordering::Release);
        let energy = mono.iter().map(|value| value * value).sum::<f32>() / mono.len() as f32;
        let level = energy.sqrt().min(1.0);
        let previous = f32::from_bits(self.level.load(Ordering::Relaxed));
        self.level
            .store(previous.max(level).to_bits(), Ordering::Relaxed);
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if state.resampler.rate() != source_rate {
            state.resampler = Resampler::new(source_rate);
        }
        if state.first_time.is_none() {
            state.first_time = Some(packet_start_ms);
        }
        let FeedState {
            resampler, samples, ..
        } = &mut *state;
        for &value in mono {
            resampler.push(value, samples);
        }
        // Bound memory if the listening thread stalls (about 30 s of audio).
        if samples.len() > RATE * 30 {
            let excess = samples.len() - RATE * 30;
            samples.drain(..excess);
        }
    }

    /// Take everything captured since the last call.
    pub fn drain(&self) -> Option<(u64, Vec<f32>)> {
        let mut state = self.state.lock().ok()?;
        if state.samples.is_empty() {
            return None;
        }
        let time = state.first_time.take().unwrap_or_else(now_ms);
        Some((time, std::mem::replace(&mut state.samples, Vec::with_capacity(RATE))))
    }

    /// Peak level since the last call, for the input meter.
    pub fn take_level(&self) -> f32 {
        f32::from_bits(self.level.swap(0, Ordering::Relaxed))
    }
}

/// A capture that stops when dropped. Owned by the thread that created it.
pub enum Capture {
    Cpal(cpal::Stream),
    #[cfg(target_os = "macos")]
    System(mac::SystemCapture),
}

impl Capture {
    pub fn stop(self) -> Result<(), String> {
        match self {
            Self::Cpal(stream) => {
                drop(stream);
                Ok(())
            }
            #[cfg(target_os = "macos")]
            Self::System(capture) => capture.stop(),
        }
    }
}

pub fn is_mac_system(device: &str) -> bool {
    cfg!(target_os = "macos") && device == "system"
}

pub fn open(device: &str, feed: &std::sync::Arc<Feed>) -> Result<Capture, String> {
    #[cfg(target_os = "macos")]
    if is_mac_system(device) {
        return mac::SystemCapture::start(feed.clone()).map(Capture::System);
    }
    open_cpal(device, feed.clone()).map(Capture::Cpal)
}

fn find_device(selection: &str) -> Result<cpal::Device, String> {
    let host = cpal::default_host();
    if selection.is_empty() || selection == "default" {
        return host
            .default_input_device()
            .ok_or_else(|| "No microphone was found.".to_string());
    }
    if let Some(selection) = selection.strip_prefix("input:") {
        let (index, name) = selection
            .split_once(':')
            .ok_or("Invalid audio input selection.")?;
        let index = index
            .parse::<usize>()
            .map_err(|_| "Invalid audio input selection.")?;
        let device = host
            .input_devices()
            .map_err(|error| error.to_string())?
            .nth(index)
            .ok_or("The selected audio input is no longer connected.")?;
        if device.name().ok().as_deref() != Some(name) {
            return Err("Audio devices changed. Select the input again in Settings.".into());
        }
        return Ok(device);
    }
    host.input_devices()
        .map_err(|error| error.to_string())?
        .find(|device| device.name().ok().as_deref() == Some(selection))
        .ok_or_else(|| "The selected audio input is no longer connected.".to_string())
}

fn open_cpal(selection: &str, feed: std::sync::Arc<Feed>) -> Result<cpal::Stream, String> {
    let device = find_device(selection)?;
    let supported = device
        .default_input_config()
        .map_err(|error| format!("Cannot open audio input: {error}"))?;
    let format = supported.sample_format();
    let config: cpal::StreamConfig = supported.into();
    let stream = match format {
        cpal::SampleFormat::F32 => typed_stream::<f32>(&device, &config, feed),
        cpal::SampleFormat::I16 => typed_stream::<i16>(&device, &config, feed),
        cpal::SampleFormat::U16 => typed_stream::<u16>(&device, &config, feed),
        cpal::SampleFormat::I32 => typed_stream::<i32>(&device, &config, feed),
        _ => {
            return Err(
                "This audio input uses an unsupported sample format. Choose another input.".into(),
            )
        }
    }
    .map_err(|error| format!("Cannot capture audio. Check microphone permission: {error}"))?;
    stream
        .play()
        .map_err(|error| format!("Cannot start audio input. Check microphone permission: {error}"))?;
    Ok(stream)
}

fn typed_stream<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    feed: std::sync::Arc<Feed>,
) -> Result<cpal::Stream, cpal::BuildStreamError>
where
    T: cpal::SizedSample,
    f32: cpal::FromSample<T>,
{
    use cpal::Sample;
    let channels = (config.channels as usize).max(1);
    let rate = config.sample_rate.0;
    let error_feed = feed.clone();
    let mut mono = Vec::with_capacity(4_096);
    device.build_input_stream(
        config,
        move |data: &[T], info| {
            mono.clear();
            mono.extend(
                data.chunks_exact(channels)
                    .map(|frame| frame.iter().map(|s| f32::from_sample(*s)).sum::<f32>() / channels as f32),
            );
            let timestamp = info.timestamp();
            let delay = timestamp
                .callback
                .duration_since(&timestamp.capture)
                .map(|delay| delay.as_millis() as u64)
                .unwrap_or(mono.len() as u64 * 1_000 / rate.max(1) as u64);
            feed.push_mono(&mono, rate, now_ms().saturating_sub(delay));
        },
        move |_| error_feed.failed.store(true, Ordering::Release),
        None,
    )
}

#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use screencapturekit::{prelude::*, stream::ErrorHandler};
    use std::sync::Arc;

    // CoreMedia buffers are borrowed native objects. Copy PCM before returning the callback.
    fn pcm_mono(sample: &CMSampleBuffer) -> Option<(Vec<f32>, u32)> {
        let format = sample.format_description()?;
        if !format.is_pcm() || !format.audio_is_float() || format.audio_bits_per_channel()? != 32 {
            return None;
        }
        let rate = format.audio_sample_rate()? as u32;
        if !(8_000..=192_000).contains(&rate) {
            return None;
        }
        let list = sample.audio_buffer_list().ok()?;
        let buffers: Vec<_> = list.iter().collect();
        let channels: usize = buffers.iter().map(|b| b.number_channels as usize).sum();
        if channels == 0 {
            return None;
        }
        let frames = buffers
            .iter()
            .map(|b| {
                let channels = b.number_channels as usize;
                if channels == 0 {
                    0
                } else {
                    b.data().len() / (4 * channels)
                }
            })
            .min()?;
        if frames > rate as usize * 2 {
            return None;
        }
        let big_endian = format.audio_is_big_endian();
        let mut mono = Vec::with_capacity(frames);
        for frame in 0..frames {
            let mut sum = 0.0_f32;
            for buffer in &buffers {
                let count = buffer.number_channels as usize;
                for channel in 0..count {
                    let offset = (frame * count + channel) * 4;
                    let bytes: [u8; 4] = buffer.data()[offset..offset + 4].try_into().ok()?;
                    let value = if big_endian {
                        f32::from_be_bytes(bytes)
                    } else {
                        f32::from_le_bytes(bytes)
                    };
                    if value.is_finite() {
                        sum += value;
                    }
                }
            }
            mono.push(sum / channels as f32);
        }
        Some((mono, rate))
    }

    pub struct SystemCapture {
        stream: SCStream,
    }

    impl SystemCapture {
        pub fn start(feed: Arc<Feed>) -> Result<Self, String> {
            let content = SCShareableContent::get().map_err(|error| {
                format!("System audio needs Screen & System Audio Recording permission in macOS System Settings: {error}")
            })?;
            let display = content
                .displays()
                .into_iter()
                .next()
                .ok_or("No Mac display is available for system audio capture.")?;
            let filter = SCContentFilter::create()
                .with_display(&display)
                .with_excluding_windows(&[])
                .build()
                .map_err(|error| error.to_string())?;
            // Only an audio output is registered: a 2×2 pixel, 1 fps video stream is the
            // minimum ScreenCaptureKit allows, and no frames are read or kept.
            let configuration = SCStreamConfiguration::new()
                .with_width(2)
                .with_height(2)
                .with_minimum_frame_interval(&CMTime::new(1, 1))
                .with_captures_audio(true)
                .with_excludes_current_process_audio(true)
                .with_sample_rate(48_000)
                .with_channel_count(1);
            let error_feed = feed.clone();
            let delegate = ErrorHandler::new(move |_| {
                error_feed.failed.store(true, Ordering::Release);
            });
            let mut stream = SCStream::new_with_delegate(&filter, &configuration, delegate)
                .map_err(|error| error.to_string())?;
            let failures = AtomicU64::new(0);
            stream
                .add_output_handler(
                    move |sample: CMSampleBuffer, kind| {
                        if kind != SCStreamOutputType::Audio {
                            return;
                        }
                        let Some((mono, rate)) = pcm_mono(&sample) else {
                            if failures.fetch_add(1, Ordering::AcqRel) == 4 {
                                feed.failed.store(true, Ordering::Release);
                            }
                            return;
                        };
                        failures.store(0, Ordering::Release);
                        let start = now_ms().saturating_sub(mono.len() as u64 * 1_000 / rate as u64);
                        feed.push_mono(&mono, rate, start);
                    },
                    SCStreamOutputType::Audio,
                )
                .map_err(|error| error.to_string())?;
            stream.start_capture().map_err(|error| {
                format!("Cannot capture system audio. Allow Screen & System Audio Recording in macOS System Settings and restart NextCue: {error}")
            })?;
            Ok(Self { stream })
        }

        pub fn stop(self) -> Result<(), String> {
            self.stream
                .stop_capture()
                .map_err(|error| format!("Cannot stop system audio capture: {error}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resampling_is_continuous_and_bounded() {
        let mut resampler = Resampler::new(48_000);
        let mut output = Vec::new();
        for index in 0..48_000 {
            resampler.push((index as f32 / 100.0).sin(), &mut output);
        }
        assert!(output.len().abs_diff(RATE) <= 1);
        assert!(output.iter().all(|value| value.abs() <= 1.0));
    }

    #[test]
    fn feed_drains_once_and_reports_peak_level() {
        let feed = Feed::new(16_000);
        feed.push_mono(&[0.5; 160], 16_000, 1_000);
        feed.push_mono(&[0.1; 160], 16_000, 1_010);
        let (time, samples) = feed.drain().unwrap();
        assert_eq!(time, 1_000);
        assert_eq!(samples.len(), 320);
        assert!(feed.drain().is_none());
        assert!((feed.take_level() - 0.5).abs() < 1e-6);
        assert_eq!(feed.take_level(), 0.0);
    }

    #[test]
    fn non_finite_input_is_silenced() {
        let mut resampler = Resampler::new(16_000);
        let mut output = Vec::new();
        for value in [f32::NAN, f32::INFINITY, 2.0, -2.0] {
            resampler.push(value, &mut output);
        }
        assert_eq!(output, vec![0.0, 0.0, 1.0, -1.0]);
    }
}
