use librespot::playback::audio_backend::{Sink, SinkResult};
use librespot::playback::convert::Converter;
use librespot::playback::decoder::AudioPacket;
use librespot::playback::SAMPLE_RATE;
use std::f64::consts::PI;
use std::sync::{Arc, Mutex};

pub const EQ_BAND_LABELS: [&str; 5] = ["60 Hz", "230 Hz", "910 Hz", "3.6 kHz", "14 kHz"];
const EQ_FREQS: [f64; 5] = [60.0, 230.0, 910.0, 3600.0, 14000.0];

pub const EQ_PRESETS: [(&str, [f32; 5]); 6] = [
    ("Plano", [0.0, 0.0, 0.0, 0.0, 0.0]),
    ("Bass Booster", [6.5, 4.0, 0.0, 0.5, 1.0]),
    ("Vocal", [-2.0, 0.5, 4.5, 3.5, 0.5]),
    ("Rock", [4.5, 2.0, -1.0, 3.0, 4.5]),
    ("Pop", [-1.0, 2.5, 4.0, 2.0, -0.5]),
    ("Electrónica", [5.5, 3.0, 0.0, 2.5, 5.0]),
];

#[derive(Debug, Clone)]
pub struct DspParams {
    pub eq_enabled: bool,
    pub bands_db: [f32; 5],
    pub fade_secs: f32,
    pub karaoke_enabled: bool,
    pub karaoke_strength: f32,
    pub track_duration_ms: u64,
    pub position_ms: u64,
    pub version: u64,
}

impl Default for DspParams {
    fn default() -> Self {
        Self {
            eq_enabled: false,
            bands_db: [0.0; 5],
            fade_secs: 0.0,
            karaoke_enabled: false,
            karaoke_strength: 0.85,
            track_duration_ms: 0,
            position_ms: 0,
            version: 0,
        }
    }
}

#[derive(Clone, Default)]
pub struct SharedDspConfig {
    inner: Arc<Mutex<DspParams>>,
}

impl SharedDspConfig {
    pub fn new(
        eq_enabled: bool,
        bands_db: [f32; 5],
        fade_secs: f32,
        karaoke_enabled: bool,
        karaoke_strength: f32,
    ) -> Self {
        Self {
            inner: Arc::new(Mutex::new(DspParams {
                eq_enabled,
                bands_db,
                fade_secs,
                karaoke_enabled,
                karaoke_strength: karaoke_strength.clamp(0.0, 1.0),
                track_duration_ms: 0,
                position_ms: 0,
                version: 1,
            })),
        }
    }

    pub fn update_eq(&self, eq_enabled: bool, bands_db: [f32; 5]) {
        if let Ok(mut g) = self.inner.lock() {
            g.eq_enabled = eq_enabled;
            g.bands_db = bands_db;
            g.version = g.version.wrapping_add(1);
        }
    }

    pub fn update_fade(&self, fade_secs: f32) {
        if let Ok(mut g) = self.inner.lock() {
            g.fade_secs = fade_secs.clamp(0.0, 6.0);
        }
    }

    pub fn update_karaoke(&self, enabled: bool, strength: f32) {
        if let Ok(mut g) = self.inner.lock() {
            g.karaoke_enabled = enabled;
            g.karaoke_strength = strength.clamp(0.0, 1.0);
        }
    }

    pub fn set_track_timing(&self, duration_ms: u64, position_ms: u64) {
        if let Ok(mut g) = self.inner.lock() {
            g.track_duration_ms = duration_ms;
            g.position_ms = position_ms;
        }
    }

    pub fn snapshot(&self) -> DspParams {
        self.inner.lock().map(|g| g.clone()).unwrap_or_default()
    }
}

#[derive(Clone, Copy, Default)]
struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    // State for Left & Right channels
    z1: [f64; 2],
    z2: [f64; 2],
}

impl Biquad {
    fn passthrough() -> Self {
        Self {
            b0: 1.0,
            ..Default::default()
        }
    }

    fn set_peaking(&mut self, fs: f64, f0: f64, q: f64, gain_db: f64) {
        if gain_db.abs() < 0.05 {
            self.b0 = 1.0;
            self.b1 = 0.0;
            self.b2 = 0.0;
            self.a1 = 0.0;
            self.a2 = 0.0;
            return;
        }
        let a = 10.0_f64.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * f0 / fs;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / (2.0 * q);

        let b0 = 1.0 + alpha * a;
        let b1 = -2.0 * cos_w0;
        let b2 = 1.0 - alpha * a;
        let a0 = 1.0 + alpha / a;
        let a1 = -2.0 * cos_w0;
        let a2 = 1.0 - alpha / a;

        self.b0 = b0 / a0;
        self.b1 = b1 / a0;
        self.b2 = b2 / a0;
        self.a1 = a1 / a0;
        self.a2 = a2 / a0;
    }

    fn set_low_shelf(&mut self, fs: f64, f0: f64, gain_db: f64) {
        if gain_db.abs() < 0.05 {
            self.b0 = 1.0;
            self.b1 = 0.0;
            self.b2 = 0.0;
            self.a1 = 0.0;
            self.a2 = 0.0;
            return;
        }
        let a = 10.0_f64.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * f0 / fs;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let alpha = sin_w0 / 2.0 * ((a + 1.0 / a) * (1.0 / 0.9 - 1.0) + 2.0).sqrt();
        let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;

        let b0 = a * ((a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha);
        let b1 = 2.0 * a * ((a - 1.0) - (a + 1.0) * cos_w0);
        let b2 = a * ((a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha);
        let a0 = (a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha;
        let a1 = -2.0 * ((a - 1.0) + (a + 1.0) * cos_w0);
        let a2 = (a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha;

        self.b0 = b0 / a0;
        self.b1 = b1 / a0;
        self.b2 = b2 / a0;
        self.a1 = a1 / a0;
        self.a2 = a2 / a0;
    }

    fn set_high_shelf(&mut self, fs: f64, f0: f64, gain_db: f64) {
        if gain_db.abs() < 0.05 {
            self.b0 = 1.0;
            self.b1 = 0.0;
            self.b2 = 0.0;
            self.a1 = 0.0;
            self.a2 = 0.0;
            return;
        }
        let a = 10.0_f64.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * f0 / fs;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let alpha = sin_w0 / 2.0 * ((a + 1.0 / a) * (1.0 / 0.9 - 1.0) + 2.0).sqrt();
        let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;

        let b0 = a * ((a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha);
        let b1 = -2.0 * a * ((a - 1.0) + (a + 1.0) * cos_w0);
        let b2 = a * ((a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha);
        let a0 = (a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha;
        let a1 = 2.0 * ((a - 1.0) - (a + 1.0) * cos_w0);
        let a2 = (a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha;

        self.b0 = b0 / a0;
        self.b1 = b1 / a0;
        self.b2 = b2 / a0;
        self.a1 = a1 / a0;
        self.a2 = a2 / a0;
    }

    fn set_lowpass(&mut self, fs: f64, f0: f64, q: f64) {
        let w0 = 2.0 * PI * f0 / fs;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / (2.0 * q);
        let b0 = (1.0 - cos_w0) / 2.0;
        let b1 = 1.0 - cos_w0;
        let b2 = (1.0 - cos_w0) / 2.0;
        let a0 = 1.0 + alpha;
        let a1 = -2.0 * cos_w0;
        let a2 = 1.0 - alpha;

        self.b0 = b0 / a0;
        self.b1 = b1 / a0;
        self.b2 = b2 / a0;
        self.a1 = a1 / a0;
        self.a2 = a2 / a0;
    }

    #[inline]
    fn process(&mut self, x: f64, ch: usize) -> f64 {
        let y = self.b0 * x + self.z1[ch];
        self.z1[ch] = self.b1 * x - self.a1 * y + self.z2[ch];
        self.z2[ch] = self.b2 * x - self.a2 * y;
        y
    }
}

pub struct EqSink {
    inner: Box<dyn Sink>,
    config: SharedDspConfig,
    filters: [Biquad; 5],
    karaoke_bass_lp1: Biquad,
    karaoke_bass_lp2: Biquad,
    last_version: u64,
    local_pos_samples: u64,
    last_synced_pos_ms: u64,
}

impl EqSink {
    pub fn new(inner: Box<dyn Sink>, config: SharedDspConfig) -> Self {
        let fs = SAMPLE_RATE as f64;
        let mut karaoke_bass_lp1 = Biquad::passthrough();
        let mut karaoke_bass_lp2 = Biquad::passthrough();
        // Steep 24 dB/oct low-pass at 135 Hz to preserve kick/sub-bass in the Mid channel
        // while allowing phase-exact 100% cancellation of centered vocals above 135 Hz.
        karaoke_bass_lp1.set_lowpass(fs, 135.0, 0.7071);
        karaoke_bass_lp2.set_lowpass(fs, 135.0, 0.7071);

        Self {
            inner,
            config,
            filters: [Biquad::passthrough(); 5],
            karaoke_bass_lp1,
            karaoke_bass_lp2,
            last_version: u64::MAX,
            local_pos_samples: 0,
            last_synced_pos_ms: 0,
        }
    }

    fn refresh_filters(&mut self, params: &DspParams) {
        if self.last_version == params.version {
            return;
        }
        self.last_version = params.version;
        let fs = SAMPLE_RATE as f64;
        self.filters[0].set_low_shelf(fs, EQ_FREQS[0], params.bands_db[0] as f64);
        self.filters[1].set_peaking(fs, EQ_FREQS[1], 1.1, params.bands_db[1] as f64);
        self.filters[2].set_peaking(fs, EQ_FREQS[2], 1.1, params.bands_db[2] as f64);
        self.filters[3].set_peaking(fs, EQ_FREQS[3], 1.1, params.bands_db[3] as f64);
        self.filters[4].set_high_shelf(fs, EQ_FREQS[4], params.bands_db[4] as f64);
    }
}

impl Sink for EqSink {
    fn start(&mut self) -> SinkResult<()> {
        self.inner.start()
    }

    fn stop(&mut self) -> SinkResult<()> {
        self.inner.stop()
    }

    fn write(&mut self, packet: AudioPacket, converter: &mut Converter) -> SinkResult<()> {
        let params = self.config.snapshot();
        let need_eq = params.eq_enabled && params.bands_db.iter().any(|g| g.abs() >= 0.05);
        let need_fade = params.fade_secs >= 0.1 && params.track_duration_ms > 2000;
        let need_karaoke = params.karaoke_enabled && params.karaoke_strength >= 0.01;

        if !need_eq && !need_fade && !need_karaoke {
            return self.inner.write(packet, converter);
        }

        if let AudioPacket::Samples(mut samples) = packet {
            if need_eq {
                self.refresh_filters(&params);
            }

            // Re-sync local sample position when track changes or user seeks
            if params.position_ms != self.last_synced_pos_ms {
                self.last_synced_pos_ms = params.position_ms;
                self.local_pos_samples = (params.position_ms * SAMPLE_RATE as u64) / 1000;
            }

            let fade_samples = (params.fade_secs as f64 * SAMPLE_RATE as f64) as u64;
            let total_samples = (params.track_duration_ms * SAMPLE_RATE as u64) / 1000;
            let k_strength = params.karaoke_strength.clamp(0.0, 1.0) as f64;
            // Gentle stereo width makeup so the backing track stays full when Mid is removed
            let side_boost = 1.0 + 0.30 * k_strength;

            for (frame_offset, frame) in samples.chunks_exact_mut(2).enumerate() {
                let mut l = frame[0];
                let mut r = frame[1];

                if need_karaoke {
                    let mid = 0.5 * (l + r);
                    let side = 0.5 * (l - r) * side_boost;
                    // Keep sub-bass/kick (<135 Hz) in the center, and apply phase-exact
                    // cancellation to the rest of the centered Mid channel (vocals).
                    let mid_bass = self
                        .karaoke_bass_lp2
                        .process(self.karaoke_bass_lp1.process(mid, 0), 0);
                    let mid_vocal = mid - mid_bass;
                    let new_mid = mid_bass + mid_vocal * (1.0 - k_strength);
                    l = new_mid + side;
                    r = new_mid - side;
                }

                if need_eq {
                    for f in &mut self.filters {
                        l = f.process(l, 0);
                        r = f.process(r, 1);
                    }
                }

                if need_fade && fade_samples > 0 && total_samples > fade_samples * 2 {
                    let frame_idx = self.local_pos_samples + frame_offset as u64;
                    let fade_gain = if frame_idx < fade_samples {
                        frame_idx as f64 / fade_samples as f64
                    } else if frame_idx + fade_samples > total_samples {
                        let rem = total_samples.saturating_sub(frame_idx);
                        rem as f64 / fade_samples as f64
                    } else {
                        1.0
                    };
                    let fg = fade_gain.clamp(0.0, 1.0);
                    l *= fg;
                    r *= fg;
                }

                frame[0] = l.clamp(-1.0, 1.0);
                frame[1] = r.clamp(-1.0, 1.0);
            }

            self.local_pos_samples += (samples.len() as u64) / 2;
            self.inner.write(AudioPacket::Samples(samples), converter)
        } else {
            self.inner.write(packet, converter)
        }
    }
}
