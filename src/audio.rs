//! The microphone: records at whatever rate the device has and delivers 16 kHz mono, what the engines take.

use std::sync::mpsc::{Receiver, channel};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, FromSample, SampleFormat, SizedSample, Stream, SupportedStreamConfig};
use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Resampler as _};

pub const SAMPLE_RATE: usize = 16_000;
/// Device samples resampled at once: about 20 ms at 48 kHz
const BLOCK: usize = 1024;

/// Records from the default microphone until the stream is dropped; the sound then ends too.
pub fn record() -> Result<(Stream, Sound), String> {
    let device = cpal::default_host().default_input_device().ok_or("мікрофон не знайдено")?;
    let failed = |e: cpal::Error| format!("мікрофон не працює: {e}");
    let config = device.default_input_config().map_err(failed)?;
    let (stream, pieces) = match config.sample_format() {
        SampleFormat::F32 => open::<f32>(&device, &config),
        SampleFormat::I16 => open::<i16>(&device, &config),
        SampleFormat::I32 => open::<i32>(&device, &config),
        SampleFormat::U8 => open::<u8>(&device, &config),
        other => return Err(format!("мікрофон дає звук у невідомому форматі {other}")),
    }
    .map_err(failed)?;
    stream.play().map_err(failed)?;
    Ok((stream, Sound { pieces, resampler: Some(Resampler::new(config.sample_rate() as usize)?) }))
}

fn open<T>(device: &Device, config: &SupportedStreamConfig) -> Result<(Stream, Receiver<Vec<f32>>), cpal::Error>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let (sender, pieces) = channel();
    let channels = usize::from(config.channels()).max(1);
    let on_sound = move |samples: &[T], _: &cpal::InputCallbackInfo| {
        let mono = |frame: &[T]| frame.iter().map(|&s| f32::from_sample_(s)).sum::<f32>() / channels as f32;
        // Nobody listens any more after an engine failed: then the sound is not needed
        let _ = sender.send(samples.chunks_exact(channels).map(mono).collect());
    };
    let stream = device.build_input_stream(config.config(), on_sound, |e| eprintln!("[!] Microphone: {e}"), None)?;
    Ok((stream, pieces))
}

/// The recording as it comes, 16 kHz mono; waits for more until the stream is dropped.
pub struct Sound {
    pieces: Receiver<Vec<f32>>,
    /// None after the end
    resampler: Option<Resampler>,
}

impl Iterator for Sound {
    type Item = Vec<f32>;

    fn next(&mut self) -> Option<Vec<f32>> {
        match self.pieces.recv() {
            Ok(piece) => Some(self.resampler.as_mut()?.push(&piece)),
            Err(_) => Some(self.resampler.take()?.finish()),
        }
    }
}

struct Resampler {
    /// None: the device records at 16 kHz itself
    fft: Option<Fft<f32>>,
    waiting: Vec<f32>,
    /// Silence the filter puts before the sound, still to be cut off
    delay: usize,
    received: usize,
    returned: usize,
}

impl Resampler {
    fn new(rate: usize) -> Result<Self, String> {
        let new = |rate| Fft::new(rate, SAMPLE_RATE, BLOCK, 1, FixedSync::Both);
        let fft = (rate != SAMPLE_RATE).then(|| new(rate)).transpose().map_err(|e| format!("мікрофон: {e}"))?;
        let delay = fft.as_ref().map_or(0, |fft| fft.output_delay());
        Ok(Self { fft, waiting: Vec::new(), delay, received: 0, returned: 0 })
    }

    fn push(&mut self, samples: &[f32]) -> Vec<f32> {
        self.received += samples.len();
        self.waiting.extend_from_slice(samples);
        self.convert()
    }

    /// The rest, pushed out of the filter with silence.
    fn finish(mut self) -> Vec<f32> {
        let Some(fft) = &self.fft else { return Vec::new() };
        let expected = (self.received as f64 * fft.resample_ratio()).ceil() as usize - self.returned;
        let block = fft.input_frames_next();
        let mut rest = Vec::new();
        while rest.len() < expected {
            self.waiting.resize(self.waiting.len().next_multiple_of(block).max(block), 0.0);
            rest.append(&mut self.convert());
        }
        rest.truncate(expected);
        rest
    }

    /// Converts the whole blocks among the waiting samples.
    fn convert(&mut self) -> Vec<f32> {
        let Some(fft) = &mut self.fft else { return std::mem::take(&mut self.waiting) };
        let block = fft.input_frames_next();
        let mut result = Vec::new();
        for samples in self.waiting.chunks_exact(block) {
            let input = InterleavedSlice::new(samples, 1, block).expect("a block has the size of a block");
            result.extend(fft.process(&input, None).expect("the block has the size it asked for").take_data());
        }
        self.waiting.drain(..self.waiting.len() / block * block);
        let cut = self.delay.min(result.len());
        self.delay -= cut;
        result.drain(..cut);
        self.returned += result.len();
        result
    }
}

#[cfg(test)]
mod tests {
    use std::f32::consts::TAU;

    use super::*;

    /// One second of a tone, delivered in uneven pieces, must come out as the same tone at 16 kHz.
    #[test]
    fn a_tone_stays_the_same_tone() {
        let tone = |rate: usize| (0..rate).map(move |i| (i as f32 * 440.0 / rate as f32 * TAU).sin() / 2.0);
        for rate in [16_000, 44_100, 48_000, 8_000] {
            let (sender, pieces) = channel();
            let sound = Sound { pieces, resampler: Some(Resampler::new(rate).unwrap()) };
            tone(rate).collect::<Vec<_>>().chunks(701).for_each(|piece| sender.send(piece.to_vec()).unwrap());
            drop(sender);
            let result: Vec<f32> = sound.flatten().collect();
            assert_eq!(result.len(), SAMPLE_RATE, "{rate}");
            let errors = result.iter().zip(tone(SAMPLE_RATE)).map(|(a, b)| (a - b).abs());
            // The very edges ring: the tone starts and ends at once there
            let worst = errors.skip(200).take(SAMPLE_RATE - 400).fold(0.0, f32::max);
            // At 44.1 kHz the filter's delay is not a whole number of samples: a fifth of one stays
            assert!(worst < 0.02, "{rate}: {worst}");
        }
    }

    #[test]
    fn an_empty_recording_ends() {
        let (_, pieces) = channel();
        let sound = Sound { pieces, resampler: Some(Resampler::new(48_000).unwrap()) };
        assert_eq!(sound.flatten().count(), 0);
    }
}
