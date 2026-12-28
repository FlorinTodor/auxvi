//! Decodes one episode file to 48 kHz stereo, from any point in it. Taken from ViceRadio's library.rs.

use std::path::Path;

use rubato::Resampler;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::DecoderOptions;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;

pub use crate::audio::{CHANNELS, RATE};

pub struct Decoder {
    length: u64,
    format: Box<dyn FormatReader>,
    decoder: Box<dyn symphonia::core::codecs::Decoder>,
    track: u32,
    rate: u64,
    unwanted: usize,
    resampler: Option<rubato::FftFixedIn<f32>>,
    pending: [Vec<f32>; CHANNELS],
}

const RESAMPLE_FRAMES: usize = 1024;
const RESAMPLE_PARTS: usize = 2;

impl Decoder {
    /// Opens `path` so that the first frame given is frame `from` (at 48 kHz) of the episode.
    pub fn open(path: &Path, from: u64) -> Option<Decoder> {
        let file = std::fs::File::open(path).ok()?;
        let stream = MediaSourceStream::new(Box::new(file), Default::default());
        let mut hint = Hint::new();
        if let Some(extension) = path.extension().and_then(|e| e.to_str()) {
            hint.with_extension(extension);
        }
        let probed = symphonia::default::get_probe().format(&hint, stream, &FormatOptions::default(), &MetadataOptions::default()).ok()?;
        let track = probed.format.default_track()?.clone();
        let rate = track.codec_params.sample_rate.filter(|rate| *rate != 0)?;
        let length = track.codec_params.n_frames.unwrap_or(0);
        let decoder = symphonia::default::get_codecs().make(&track.codec_params, &DecoderOptions::default()).ok()?;
        let resampler = if u64::from(rate) == RATE {
            None
        } else {
            Some(rubato::FftFixedIn::new(rate as usize, RATE as usize, RESAMPLE_FRAMES, RESAMPLE_PARTS, CHANNELS).ok()?)
        };
        let rate = u64::from(rate);
        let mut decoder = Decoder { length, format: probed.format, decoder, track: track.id, rate, unwanted: 0, resampler, pending: Default::default() };
        decoder.seek(from);
        Some(decoder)
    }

    /// The episode's length in 48 kHz frames, 0 when the file does not say.
    pub fn length(&self) -> u64 {
        self.length * RATE / self.rate
    }

    fn seek(&mut self, from: u64) {
        if from == 0 {
            return;
        }
        let time = Time::new(from / RATE, (from % RATE) as f64 / RATE as f64);
        let landed = self.format.seek(SeekMode::Accurate, SeekTo::Time { time, track_id: Some(self.track) }).map_or(0, |to| to.actual_ts);
        self.decoder.reset();
        self.unwanted = from.saturating_sub(landed * RATE / self.rate) as usize * CHANNELS;
    }

    fn ready(&mut self) -> Option<Vec<i16>> {
        let need = self.resampler.as_ref().map_or(1, |resampler| resampler.input_frames_next());
        if self.pending[0].len() < need {
            return None;
        }
        let Some(resampler) = &mut self.resampler else {
            let [left, right] = std::mem::take(&mut self.pending);
            return Some(interleave(&left, &right));
        };
        let input = self.pending.each_mut().map(|channel| channel.drain(..need).collect::<Vec<f32>>());
        let output = resampler.process(&input, None).ok()?;
        Some(interleave(&output[0], &output[1]))
    }
}

impl Iterator for Decoder {
    type Item = Vec<i16>;

    fn next(&mut self) -> Option<Vec<i16>> {
        loop {
            if let Some(mut samples) = self.ready() {
                let unwanted = self.unwanted.min(samples.len());
                self.unwanted -= unwanted;
                samples.drain(..unwanted);
                if samples.is_empty() {
                    continue;
                }
                return Some(samples);
            }
            let packet = self.format.next_packet().ok()?;
            if packet.track_id() != self.track {
                continue;
            }
            let Ok(decoded) = self.decoder.decode(&packet) else {
                continue;
            };
            let spec = *decoded.spec();
            let channels = spec.channels.count().max(1);
            let mut buffer = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
            buffer.copy_interleaved_ref(decoded);
            for frame in buffer.samples().chunks_exact(channels) {
                self.pending[0].push(frame[0]);
                self.pending[1].push(frame[1.min(channels - 1)]);
            }
        }
    }
}

fn interleave(left: &[f32], right: &[f32]) -> Vec<i16> {
    left.iter().zip(right).flat_map(|(left, right)| [to_i16(*left), to_i16(*right)]).collect()
}

fn to_i16(value: f32) -> i16 {
    (value * 32768.0).round() as i16
}
