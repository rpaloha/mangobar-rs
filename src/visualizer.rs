use gtk::{cairo, glib, prelude::*};
use std::{
    cell::RefCell,
    f32::consts::TAU,
    f64::consts::{FRAC_PI_2, PI},
    io::{self, BufRead, BufReader, Read},
    process::{Command, Stdio},
    rc::Rc,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

const SAMPLE_RATE: u32 = 48_000;
const FFT_SIZE: usize = 2048;
const BANDS: usize = 16;
const F_MIN: f32 = 50.0;
const F_MAX: f32 = 12_000.0;
const FLOOR_DB: f32 = -55.0;
const WIDGET_WIDTH: i32 = 128;
const WIDGET_HEIGHT: i32 = 14;
const REFRESH: Duration = Duration::from_millis(33);

pub fn build() -> Option<gtk::DrawingArea> {
    if glib::find_program_in_path("parec").is_none() {
        eprintln!("mangobar-rs: visualizer: parec not found");
        return None;
    }

    let levels = Arc::new(Mutex::new(vec![0.0f32; BANDS]));
    spawn_capture(levels.clone());

    let area = gtk::DrawingArea::new();
    area.set_content_width(WIDGET_WIDTH);
    area.set_content_height(WIDGET_HEIGHT);
    area.set_valign(gtk::Align::Center);
    area.set_hexpand(false);
    area.set_vexpand(false);
    area.set_margin_start(2);
    area.set_margin_end(2);
    area.add_css_class("visualizer");
    area.set_tooltip_text(Some("Wizualizator audio (PipeWire)"));

    let draw_levels = levels.clone();
    area.set_draw_func(move |area, cr, width, height| {
        let values = lock_levels(&draw_levels);
        draw(area, cr, width, height, &values);
    });

    let last = Rc::new(RefCell::new(vec![0.0f32; BANDS]));
    let area_weak = area.downgrade();
    glib::timeout_add_local(REFRESH, move || {
        let Some(area) = area_weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        let current = lock_levels(&levels);
        let mut last = last.borrow_mut();
        let changed = current
            .iter()
            .zip(last.iter())
            .any(|(new, old)| (new - old).abs() > 0.004);
        if changed {
            last.copy_from_slice(&current);
            drop(last);
            drop(current);
            area.queue_draw();
        }
        glib::ControlFlow::Continue
    });

    Some(area)
}

fn lock_levels(levels: &Mutex<Vec<f32>>) -> MutexGuard<'_, Vec<f32>> {
    levels
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn spawn_capture(levels: Arc<Mutex<Vec<f32>>>) {
    let restart = spawn_default_sink_watcher();
    let spawned = thread::Builder::new()
        .name("mangobar-visualizer".into())
        .spawn(move || {
            let mut analyzer = Analyzer::new(SAMPLE_RATE as f32);
            let mut backoff = Duration::from_millis(250);
            let mut failing = false;
            loop {
                let started = Instant::now();
                let outcome = capture_once(&levels, restart.as_deref(), &mut analyzer);
                match outcome {
                    CaptureEnd::Restarted => {
                        failing = false;
                        backoff = Duration::from_millis(250);
                    }
                    CaptureEnd::Eof => {
                        if !failing {
                            eprintln!(
                                "mangobar-rs: visualizer: capture stream ended; reconnecting"
                            );
                            failing = true;
                        }
                        if started.elapsed() > Duration::from_secs(2) {
                            backoff = Duration::from_millis(250);
                        }
                    }
                    CaptureEnd::Failed(error) => {
                        if !failing {
                            eprintln!("mangobar-rs: visualizer: {error}");
                            failing = true;
                        }
                        if started.elapsed() > Duration::from_secs(2) {
                            backoff = Duration::from_millis(250);
                        }
                    }
                }
                lock_levels(&levels).fill(0.0);
                thread::sleep(backoff);
                backoff = (backoff * 2).min(Duration::from_secs(5));
            }
        });
    if let Err(error) = spawned {
        eprintln!("mangobar-rs: visualizer: {error}");
    }
}

/// Reconnects the capture when the default sink changes so the monitor
/// follows the newly selected output (for example the headphone profiles).
fn spawn_default_sink_watcher() -> Option<Arc<AtomicBool>> {
    if glib::find_program_in_path("pactl").is_none() {
        return None;
    }
    let restart = Arc::new(AtomicBool::new(false));
    let signal = restart.clone();
    let spawned = thread::Builder::new()
        .name("mangobar-visualizer-sink".into())
        .spawn(move || {
            let mut backoff = Duration::from_millis(500);
            let mut failing = false;
            loop {
                let started = Instant::now();
                match Command::new("pactl")
                    .arg("subscribe")
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .spawn()
                {
                    Ok(mut child) => {
                        failing = false;
                        backoff = Duration::from_millis(500);
                        if let Some(stdout) = child.stdout.take() {
                            let mut reader = BufReader::new(stdout);
                            let mut line = String::new();
                            loop {
                                line.clear();
                                match reader.read_line(&mut line) {
                                    Ok(0) | Err(_) => break,
                                    Ok(_) if line.contains("on server #") => {
                                        signal.store(true, Ordering::Relaxed);
                                    }
                                    Ok(_) => {}
                                }
                            }
                        }
                        let _ = child.kill();
                        let _ = child.wait();
                    }
                    Err(error) => {
                        if !failing {
                            eprintln!("mangobar-rs: visualizer: pactl subscribe: {error}");
                            failing = true;
                        }
                    }
                }
                if started.elapsed() > Duration::from_secs(2) {
                    backoff = Duration::from_millis(500);
                }
                thread::sleep(backoff);
                backoff = (backoff * 2).min(Duration::from_secs(30));
            }
        });
    match spawned {
        Ok(_) => Some(restart),
        Err(error) => {
            eprintln!("mangobar-rs: visualizer: {error}");
            None
        }
    }
}

enum CaptureEnd {
    Restarted,
    Eof,
    Failed(io::Error),
}

fn capture_once(
    levels: &Mutex<Vec<f32>>,
    restart: Option<&AtomicBool>,
    analyzer: &mut Analyzer,
) -> CaptureEnd {
    let child = Command::new("parec")
        .args([
            "--device=@DEFAULT_MONITOR@",
            "--format=float32le",
            "--rate=48000",
            "--channels=1",
            "--latency-msec=20",
            "--client-name=mangobar-rs",
            "--stream-name=MangoBar visualizer",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let mut child = match child {
        Ok(child) => child,
        Err(error) => return CaptureEnd::Failed(error),
    };
    let outcome = if let Some(mut stdout) = child.stdout.take() {
        let mut bytes = [0u8; FFT_SIZE * 4];
        let mut samples = [0.0f32; FFT_SIZE];
        loop {
            if restart.is_some_and(|flag| flag.swap(false, Ordering::Relaxed)) {
                break CaptureEnd::Restarted;
            }
            match stdout.read_exact(&mut bytes) {
                Ok(()) => {
                    for (sample, chunk) in samples.iter_mut().zip(bytes.chunks_exact(4)) {
                        *sample = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                    }
                    analyzer.process(&samples);
                    lock_levels(levels).copy_from_slice(&analyzer.levels);
                }
                Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => {
                    break CaptureEnd::Eof;
                }
                Err(error) => break CaptureEnd::Failed(error),
            }
        }
    } else {
        CaptureEnd::Failed(io::Error::other("parec stdout unavailable"))
    };
    let _ = child.kill();
    let _ = child.wait();
    analyzer.reset();
    outcome
}

struct Analyzer {
    window: Vec<f32>,
    bitrev: Vec<usize>,
    cos: Vec<f32>,
    sin: Vec<f32>,
    band_ranges: Vec<(usize, usize)>,
    re: Vec<f32>,
    im: Vec<f32>,
    levels: Vec<f32>,
}

impl Analyzer {
    fn new(sample_rate: f32) -> Self {
        let window = (0..FFT_SIZE)
            .map(|i| 0.5 - 0.5 * (TAU * i as f32 / (FFT_SIZE as f32 - 1.0)).cos())
            .collect();
        let bits = FFT_SIZE.trailing_zeros();
        let bitrev = (0..FFT_SIZE)
            .map(|i| i.reverse_bits() >> (usize::BITS - bits))
            .collect();
        let cos = (0..FFT_SIZE / 2)
            .map(|k| (TAU * k as f32 / FFT_SIZE as f32).cos())
            .collect();
        let sin = (0..FFT_SIZE / 2)
            .map(|k| (TAU * k as f32 / FFT_SIZE as f32).sin())
            .collect();
        Self {
            window,
            bitrev,
            cos,
            sin,
            band_ranges: band_ranges(sample_rate),
            re: vec![0.0; FFT_SIZE],
            im: vec![0.0; FFT_SIZE],
            levels: vec![0.0; BANDS],
        }
    }

    fn reset(&mut self) {
        self.levels.fill(0.0);
    }

    fn process(&mut self, samples: &[f32]) {
        for i in 0..FFT_SIZE {
            self.re[i] = samples[i] * self.window[i];
            self.im[i] = 0.0;
        }
        self.fft();
        let scale = 4.0 / FFT_SIZE as f32;
        for (band, &(lo, hi)) in self.band_ranges.iter().enumerate() {
            let mut peak = 0.0f32;
            for k in lo..=hi {
                let peak_bin = (self.re[k] * self.re[k] + self.im[k] * self.im[k]).sqrt() * scale;
                if peak_bin > peak {
                    peak = peak_bin;
                }
            }
            let db = 20.0 * peak.max(1e-7).log10();
            let target = ((db - FLOOR_DB) / -FLOOR_DB).clamp(0.0, 1.0);
            let level = &mut self.levels[band];
            *level = if target > *level {
                *level * 0.35 + target * 0.65
            } else {
                *level * 0.78 + target * 0.22
            };
        }
    }

    fn fft(&mut self) {
        let n = FFT_SIZE;
        for i in 0..n {
            let j = self.bitrev[i];
            if i < j {
                self.re.swap(i, j);
                self.im.swap(i, j);
            }
        }
        let mut len = 2;
        while len <= n {
            let half = len / 2;
            let step = n / len;
            for start in (0..n).step_by(len) {
                for j in 0..half {
                    let k = j * step;
                    let wr = self.cos[k];
                    let wi = -self.sin[k];
                    let a = start + j;
                    let b = a + half;
                    let tr = self.re[b] * wr - self.im[b] * wi;
                    let ti = self.re[b] * wi + self.im[b] * wr;
                    self.re[b] = self.re[a] - tr;
                    self.im[b] = self.im[a] - ti;
                    self.re[a] += tr;
                    self.im[a] += ti;
                }
            }
            len <<= 1;
        }
    }
}

fn band_ranges(sample_rate: f32) -> Vec<(usize, usize)> {
    let bin_hz = sample_rate / FFT_SIZE as f32;
    let max_bin = FFT_SIZE / 2 - 1;
    let ratio = (F_MAX / F_MIN).powf(1.0 / BANDS as f32);
    (0..BANDS)
        .map(|i| {
            let lo_hz = F_MIN * ratio.powi(i as i32);
            let hi_hz = F_MIN * ratio.powi(i as i32 + 1);
            let lo = ((lo_hz / bin_hz).round() as usize).clamp(1, max_bin);
            let hi = ((hi_hz / bin_hz).floor() as usize).clamp(lo, max_bin);
            (lo, hi)
        })
        .collect()
}

#[allow(deprecated)]
fn foreground(widget: &gtk::DrawingArea) -> gtk::gdk::RGBA {
    widget.style_context().color()
}

fn draw(area: &gtk::DrawingArea, cr: &cairo::Context, width: i32, height: i32, levels: &[f32]) {
    if width <= 0 || height <= 0 || levels.is_empty() {
        return;
    }
    let color = foreground(area);
    let width = width as f64;
    let height = height as f64;
    let gap = 2.0;
    let count = levels.len() as f64;
    let bar_width = ((width - gap * (count - 1.0)) / count).max(1.0);
    let radius = bar_width / 2.0;
    let min_height = (height * 0.14).max(2.0);
    for (index, &raw) in levels.iter().enumerate() {
        let level = raw.clamp(0.0, 1.0) as f64;
        let bar_height = min_height + (height - min_height) * level;
        let x = index as f64 * (bar_width + gap);
        let y = height - bar_height;
        let alpha = 0.28 + 0.72 * level;
        cr.set_source_rgba(
            color.red() as f64,
            color.green() as f64,
            color.blue() as f64,
            alpha,
        );
        rounded_rect(cr, x, y, bar_width, bar_height, radius);
        let _ = cr.fill();
    }
}

fn rounded_rect(cr: &cairo::Context, x: f64, y: f64, width: f64, height: f64, radius: f64) {
    let r = radius.min(width / 2.0).min(height / 2.0).max(0.0);
    cr.new_sub_path();
    cr.arc(x + width - r, y + r, r, -FRAC_PI_2, 0.0);
    cr.arc(x + width - r, y + height - r, r, 0.0, FRAC_PI_2);
    cr.arc(x + r, y + height - r, r, FRAC_PI_2, PI);
    cr.arc(x + r, y + r, r, PI, 3.0 * FRAC_PI_2);
    cr.close_path();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bands_are_ordered_and_cover_the_spectrum() {
        let ranges = band_ranges(SAMPLE_RATE as f32);
        assert_eq!(ranges.len(), BANDS);
        for &(lo, hi) in &ranges {
            assert!(lo >= 1);
            assert!(lo <= hi);
            assert!(hi <= FFT_SIZE / 2 - 1);
        }
        assert!(ranges.windows(2).all(|pair| pair[1].0 >= pair[0].0));
        assert_eq!(
            ranges[0].0,
            ((F_MIN / (SAMPLE_RATE as f32 / FFT_SIZE as f32)).round()) as usize
        );
    }

    #[test]
    fn sine_raises_the_matching_band() {
        let mut analyzer = Analyzer::new(SAMPLE_RATE as f32);
        let samples: Vec<f32> = (0..FFT_SIZE)
            .map(|i| (TAU * 1000.0 * i as f32 / SAMPLE_RATE as f32).sin() * 0.5)
            .collect();
        for _ in 0..12 {
            analyzer.process(&samples);
        }
        let peak = analyzer
            .levels
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map(|(index, _)| index)
            .unwrap();
        let bin_hz = SAMPLE_RATE as f32 / FFT_SIZE as f32;
        let target = ((1000.0 / bin_hz).round() as usize).clamp(1, FFT_SIZE / 2 - 1);
        let (lo, hi) = analyzer.band_ranges[peak];
        assert!(
            lo <= target && target <= hi,
            "peak band {peak} does not contain 1 kHz"
        );
        assert!(analyzer.levels[peak] > 0.7);
        assert!(analyzer.levels[0] < 0.1);
    }

    #[test]
    fn silence_stays_at_the_bottom() {
        let mut analyzer = Analyzer::new(SAMPLE_RATE as f32);
        let silence = [0.0f32; FFT_SIZE];
        for _ in 0..8 {
            analyzer.process(&silence);
        }
        assert!(analyzer.levels.iter().all(|&level| level < 0.01));
    }
}
