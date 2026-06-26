use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrafficCounters {
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub interface: String,
    pub source: CollectorSource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CollectorSource {
    ProcNetDev,
    Ebpf,
    Dummy,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RateSample {
    pub rx_bps: f64,
    pub tx_bps: f64,
    pub interface: String,
    pub source: CollectorSource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Position {
    BottomRight,
}

impl Default for Position {
    fn default() -> Self {
        Self::BottomRight
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub position: Position,
    pub update_interval_ms: u64,
    pub smoothing_window_ms: u64,
    pub click_through: bool,
    pub opacity: f64,
    pub font_size: u16,
    pub units: UnitMode,
    pub interface: InterfaceSelection,
    pub skin: SkinConfig,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SkinConfig {
    pub name: String,
    pub background: String,
    pub border: String,
    pub text: String,
    pub rx: String,
    pub tx: String,
}

impl Default for SkinConfig {
    fn default() -> Self {
        Self {
            name: "classic-blue".to_string(),
            background: "#061c3d".to_string(),
            border: "#2f7ed8".to_string(),
            text: "#e8f3ff".to_string(),
            rx: "#4dd2ff".to_string(),
            tx: "#ffd166".to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UnitMode {
    Bytes,
}

impl Default for UnitMode {
    fn default() -> Self {
        Self::Bytes
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InterfaceSelection {
    Auto,
    Named(String),
}

impl Default for InterfaceSelection {
    fn default() -> Self {
        Self::Auto
    }
}

impl Serialize for InterfaceSelection {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match self {
            Self::Auto => serializer.serialize_str("auto"),
            Self::Named(name) => serializer.serialize_str(name),
        }
    }
}

impl<'de> Deserialize<'de> for InterfaceSelection {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        let trimmed = value.trim();

        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
            Ok(Self::Auto)
        } else {
            Ok(Self::Named(trimmed.to_string()))
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            position: Position::BottomRight,
            update_interval_ms: 250,
            smoothing_window_ms: 1_000,
            click_through: true,
            opacity: 0.86,
            font_size: 12,
            units: UnitMode::Bytes,
            interface: InterfaceSelection::Auto,
            skin: SkinConfig::default(),
        }
    }
}

impl Config {
    pub fn from_toml(input: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(input)
    }

    pub fn update_interval(&self) -> Duration {
        Duration::from_millis(self.update_interval_ms)
    }

    pub fn smoothing_window(&self) -> Duration {
        Duration::from_millis(self.smoothing_window_ms)
    }
}

#[derive(Debug, Default)]
pub struct RateCalculator {
    previous: Option<(TrafficCounters, Instant)>,
}

impl RateCalculator {
    pub fn sample(&mut self, counters: TrafficCounters, now: Instant) -> Option<RateSample> {
        let Some((previous, previous_at)) = self.previous.replace((counters.clone(), now)) else {
            return None;
        };

        let elapsed = now.checked_duration_since(previous_at)?.as_secs_f64();
        if elapsed <= 0.0 {
            return None;
        }

        if counters.interface != previous.interface || counters.source != previous.source {
            return None;
        }

        let rx_delta = counters.rx_bytes.checked_sub(previous.rx_bytes)?;
        let tx_delta = counters.tx_bytes.checked_sub(previous.tx_bytes)?;

        Some(RateSample {
            rx_bps: rx_delta as f64 / elapsed,
            tx_bps: tx_delta as f64 / elapsed,
            interface: counters.interface,
            source: counters.source,
        })
    }
}

#[derive(Debug)]
pub struct RollingSmoother {
    window: Duration,
    samples: VecDeque<(Instant, RateSample)>,
}

impl RollingSmoother {
    pub fn new(window: Duration) -> Self {
        Self {
            window,
            samples: VecDeque::new(),
        }
    }

    pub fn push(&mut self, sample: RateSample, now: Instant) -> RateSample {
        self.samples.push_back((now, sample.clone()));

        while let Some((sample_at, _)) = self.samples.front() {
            if now
                .checked_duration_since(*sample_at)
                .map_or(true, |age| age <= self.window)
            {
                break;
            }
            self.samples.pop_front();
        }

        let count = self.samples.len() as f64;
        if count == 0.0 {
            return sample;
        }

        let (rx_bps, tx_bps) = self
            .samples
            .iter()
            .fold((0.0, 0.0), |(rx, tx), (_, sample)| {
                (rx + sample.rx_bps, tx + sample.tx_bps)
            });

        RateSample {
            rx_bps: rx_bps / count,
            tx_bps: tx_bps / count,
            interface: sample.interface,
            source: sample.source,
        }
    }
}

pub fn format_speed(bytes_per_second: f64) -> String {
    let safe_value = bytes_per_second.max(0.0);
    let kib_per_second = safe_value / 1024.0;

    if kib_per_second < 1024.0 {
        format!("{kib_per_second:.0} KB/s")
    } else {
        format!("{:.1} MB/s", kib_per_second / 1024.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counters(rx_bytes: u64, tx_bytes: u64, interface: &str) -> TrafficCounters {
        TrafficCounters {
            rx_bytes,
            tx_bytes,
            interface: interface.to_string(),
            source: CollectorSource::ProcNetDev,
        }
    }

    #[test]
    fn formats_kilobytes_until_megabytes_make_sense() {
        assert_eq!(format_speed(-1.0), "0 KB/s");
        assert_eq!(format_speed(842.0 * 1024.0), "842 KB/s");
        assert_eq!(format_speed(1024.0 * 1024.0), "1.0 MB/s");
        assert_eq!(format_speed(12.4 * 1024.0 * 1024.0), "12.4 MB/s");
    }

    #[test]
    fn config_defaults_fill_partial_toml() {
        let config = Config::from_toml("opacity = 0.7\ninterface = \"wlan0\"\n")
            .expect("partial config should parse with defaults");

        assert_eq!(config.position, Position::BottomRight);
        assert_eq!(config.update_interval_ms, 250);
        assert_eq!(config.update_interval(), Duration::from_millis(250));
        assert_eq!(config.smoothing_window_ms, 1_000);
        assert_eq!(config.smoothing_window(), Duration::from_secs(1));
        assert!(config.click_through);
        assert_eq!(config.opacity, 0.7);
        assert_eq!(
            config.interface,
            InterfaceSelection::Named("wlan0".to_string())
        );
        assert_eq!(config.skin.name, "classic-blue");
    }

    #[test]
    fn config_accepts_auto_interface_string() {
        let config = Config::from_toml("interface = \"AUTO\"\n")
            .expect("auto interface should be case-insensitive");

        assert_eq!(config.interface, InterfaceSelection::Auto);
        assert_eq!(
            serde_json::to_string(&config.interface).expect("interface should serialize"),
            "\"auto\""
        );
    }

    #[test]
    fn config_defaults_fill_partial_skin_toml() {
        let config = Config::from_toml("[skin]\nrx = \"#ffffff\"\n")
            .expect("partial skin config should parse with defaults");

        assert_eq!(config.skin.name, "classic-blue");
        assert_eq!(config.skin.background, "#061c3d");
        assert_eq!(config.skin.rx, "#ffffff");
        assert_eq!(config.skin.tx, "#ffd166");
    }

    #[test]
    fn calculates_rates_from_counter_deltas() {
        let mut calculator = RateCalculator::default();
        let start = Instant::now();

        assert!(calculator
            .sample(counters(100, 200, "eth0"), start)
            .is_none());

        let sample = calculator
            .sample(counters(1124, 1224, "eth0"), start + Duration::from_secs(1))
            .expect("second counter sample should produce a rate");

        assert_eq!(sample.rx_bps, 1024.0);
        assert_eq!(sample.tx_bps, 1024.0);
    }

    #[test]
    fn rate_calculator_ignores_resets_and_interface_switches() {
        let mut calculator = RateCalculator::default();
        let start = Instant::now();

        assert!(calculator
            .sample(counters(5_000, 5_000, "eth0"), start)
            .is_none());
        assert!(calculator
            .sample(counters(100, 100, "eth0"), start + Duration::from_secs(1))
            .is_none());
        assert!(calculator
            .sample(counters(500, 500, "wlan0"), start + Duration::from_secs(2))
            .is_none());

        let sample = calculator
            .sample(
                counters(1_500, 2_500, "wlan0"),
                start + Duration::from_secs(3),
            )
            .expect("matching interface after reset should produce a rate");

        assert_eq!(sample.rx_bps, 1_000.0);
        assert_eq!(sample.tx_bps, 2_000.0);
        assert_eq!(sample.interface, "wlan0");
    }

    #[test]
    fn rolling_smoother_averages_windowed_samples() {
        let mut smoother = RollingSmoother::new(Duration::from_millis(500));
        let start = Instant::now();

        let first = smoother.push(
            RateSample {
                rx_bps: 100.0,
                tx_bps: 300.0,
                interface: "eth0".to_string(),
                source: CollectorSource::ProcNetDev,
            },
            start,
        );
        assert_eq!(first.rx_bps, 100.0);

        let second = smoother.push(
            RateSample {
                rx_bps: 300.0,
                tx_bps: 500.0,
                interface: "eth0".to_string(),
                source: CollectorSource::ProcNetDev,
            },
            start + Duration::from_millis(250),
        );
        assert_eq!(second.rx_bps, 200.0);
        assert_eq!(second.tx_bps, 400.0);

        let third = smoother.push(
            RateSample {
                rx_bps: 900.0,
                tx_bps: 1_300.0,
                interface: "eth0".to_string(),
                source: CollectorSource::ProcNetDev,
            },
            start + Duration::from_millis(700),
        );
        assert_eq!(third.rx_bps, 600.0);
        assert_eq!(third.tx_bps, 900.0);
    }
}
