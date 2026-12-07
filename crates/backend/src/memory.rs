//! Memory footprint estimates for models and the hardware they run on.
//!
//! Two independent jobs live here, both pure where it matters:
//!
//! * [`ModelMemoryEstimator`] estimates how many bytes a model occupies when
//!   llama.cpp loads it — weights (the GGUF file size when known), the KV cache
//!   for a context length, and compute overhead. Every value is derived from
//!   catalog metadata so the browse list can answer "will this fit?" before
//!   anything is downloaded.
//! * [`DeviceQuery`] and [`system_memory`] answer "how much memory does this
//!   machine have free?" by parsing `llama --list-devices` and `/proc/meminfo`.
//!
//! The fit decision itself (how the two are compared) lives in
//! [`crate::fit`].

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Context size the estimator assumes when the caller has no preference —
/// llama-server's default `--ctx-size 4096`.
pub const DEFAULT_CONTEXT_SIZE: i32 = 4096;

/// Compute-graph / allocation overhead never drops below this, even for a
/// tiny model (llama.cpp still needs real scratch buffers).
const MIN_OVERHEAD_BYTES: u64 = 256 * 1024 * 1024;

/// An estimated memory footprint of a model when loaded by llama.cpp.
/// Weights, KV cache, and compute overhead, all in bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MemoryEstimate {
    /// Weight bytes: the GGUF file size when known, otherwise derived from
    /// the parameter count and quantization.
    pub weight_bytes: u64,
    /// Estimated KV cache bytes for [`MemoryEstimate::context_size`].
    pub kv_cache_bytes: u64,
    /// Compute-graph / allocation overhead on top of the weights.
    pub overhead_bytes: u64,
    /// The context size the KV cache estimate was computed for.
    pub context_size: i32,
    /// True when the parameter label marks a mixture-of-experts model (the
    /// `-a` suffix, e.g. `"35B-A3B"`). MoE models keep every expert in memory
    /// but only run the active ones, so the fit rules differ from dense.
    pub is_moe: bool,
    /// Bytes of an engram / PLE (per-layer embedding) table that llama.cpp
    /// keeps resident on SSD instead of loading into RAM or VRAM. Zero for
    /// models without such a table. The fit decision deducts this from the
    /// memory requirement and recommends downloading the model to an SSD.
    pub ssd_table_bytes: u64,
}

impl MemoryEstimate {
    /// Total bytes the model is expected to occupy when loaded.
    pub fn total_bytes(&self) -> u64 {
        self.weight_bytes
            .saturating_add(self.kv_cache_bytes)
            .saturating_add(self.overhead_bytes)
    }

    /// Records how many of [`Self::weight_bytes`] are an engram/PLE table that
    /// llama.cpp keeps on disk instead of in RAM or VRAM.
    ///
    /// Compute overhead tracks the bytes actually loaded, so it is recomputed
    /// from the resident weights rather than the on-disk file size.
    pub fn with_ssd_table_bytes(mut self, bytes: u64) -> Self {
        self.ssd_table_bytes = bytes.min(self.weight_bytes);
        let resident = self.weight_bytes.saturating_sub(self.ssd_table_bytes);
        self.overhead_bytes = if resident == 0 {
            0
        } else {
            (resident / 10).max(MIN_OVERHEAD_BYTES)
        };
        self
    }

    /// True when nothing could be estimated (no file size and no parseable
    /// parameter count) — callers fail open instead of blocking on a guess.
    pub fn is_unknown(&self) -> bool {
        self.weight_bytes == 0
    }
}

/// Pure estimation math for deciding whether a model fits, from catalog
/// metadata alone.
pub struct ModelMemoryEstimator;

impl ModelMemoryEstimator {
    /// Estimates the memory a model occupies when loaded.
    ///
    /// Weights are the on-disk GGUF size when known (the loaded weights are
    /// essentially the mapped file); otherwise `parameters × bits/weight`.
    /// The KV cache is a heuristic over the active parameter count. Overhead
    /// is 10% of the weights, floored at 256 MiB.
    pub fn estimate(
        parameter_count: Option<&str>,
        quant: Option<&str>,
        file_size_bytes: u64,
        context_size: i32,
    ) -> MemoryEstimate {
        let parameters = parse_parameter_count(parameter_count);
        let active_parameters = parse_active_parameter_count(parameter_count);

        let weights = if file_size_bytes > 0 {
            file_size_bytes
        } else {
            match (parameters, bits_per_weight(quant)) {
                (parameters, Some(bits)) if parameters > 0 => {
                    (parameters as f64 * bits / 8.0) as u64
                }
                _ => 0,
            }
        };

        let kv = estimate_kv_cache_bytes(active_parameters, context_size);
        let overhead = if weights == 0 {
            0
        } else {
            (weights / 10).max(MIN_OVERHEAD_BYTES)
        };

        // The `-a` suffix marks mixture-of-experts: an active count lower than
        // the total ("35B-A3B") means the model holds every expert in memory.
        let is_moe = parameters > 0 && active_parameters > 0 && active_parameters < parameters;

        MemoryEstimate {
            weight_bytes: weights,
            kv_cache_bytes: kv,
            overhead_bytes: overhead,
            context_size,
            is_moe,
            ssd_table_bytes: 0,
        }
    }
}

/// Parses a catalog parameter-count label into a raw number of parameters:
/// `"20B"` → 20e9, `"270M"` → 270e6, `"0.8B"` → 0.8e9. MoE labels like
/// `"26B-A4B"` return the TOTAL count (26e9) — memory holds every expert.
/// Returns 0 when no number is extractable (e.g. `"Flash"`).
pub fn parse_parameter_count(label: Option<&str>) -> u64 {
    let Some(label) = label else { return 0 };
    let lower = label.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if !bytes[index].is_ascii_digit() {
            index += 1;
            continue;
        }
        let start = index;
        while index < bytes.len() && (bytes[index].is_ascii_digit() || bytes[index] == b'.') {
            index += 1;
        }
        let number: f64 = match lower[start..index].parse() {
            Ok(number) => number,
            Err(_) => continue,
        };
        let mut unit = index;
        while unit < bytes.len() && bytes[unit] == b' ' {
            unit += 1;
        }
        if unit >= bytes.len() {
            return 0;
        }
        let factor = match bytes[unit] {
            b'b' => 1_000_000_000f64,
            b'm' => 1_000_000f64,
            b'k' => 1_000f64,
            _ => continue,
        };
        return (number * factor) as u64;
    }
    0
}

/// The parameter count the KV cache scales with: for MoE labels like
/// `"26B-A4B"` the ACTIVE count (4e9) — experts duplicate the FFN, not the
/// attention. Non-MoE labels return [`parse_parameter_count`].
pub fn parse_active_parameter_count(label: Option<&str>) -> u64 {
    let Some(label) = label else { return 0 };
    let lower = label.to_ascii_lowercase();
    if let Some(position) = lower.find("-a") {
        let tail = &lower[position + 2..];
        let active = parse_parameter_count(Some(tail));
        if active > 0 {
            return active;
        }
    }
    parse_parameter_count(Some(label))
}

/// Average bits per weight for a GGUF quant label (standard per-block
/// averages). `None` for an unknown label; callers then rely on file size.
pub fn bits_per_weight(quant: Option<&str>) -> Option<f64> {
    let quant = quant?;
    Some(match quant.trim().to_ascii_uppercase().as_str() {
        "F32" => 32.0,
        "F16" | "BF16" => 16.0,
        "Q8_0" => 8.5,
        "Q6_K" => 6.5625,
        "Q5_K_M" => 5.68,
        "Q5_K_S" => 5.54,
        "Q5_0" => 5.5,
        "Q5_1" => 6.0,
        "Q4_K_M" => 4.85,
        "Q4_K_S" => 4.58,
        "Q4_0" => 4.5,
        "Q4_1" => 5.0,
        "Q3_K_L" => 4.27,
        "Q3_K_M" => 3.91,
        "Q3_K_S" => 3.5,
        "Q2_K" => 2.56,
        "IQ4_NL" => 4.5,
        "IQ4_XS" => 4.25,
        "IQ3_M" => 3.66,
        "IQ3_S" => 3.44,
        "IQ3_XS" => 3.3,
        "IQ2_S" => 2.5,
        "IQ2_XS" => 2.31,
        "IQ2_XXS" => 2.06,
        "IQ1_M" => 1.75,
        "IQ1_S" => 1.56,
        "MXFP4" => 4.25,
        _ => return None,
    })
}

/// Heuristic KV-cache estimate: `ctx × √params × 1.5` bytes (f16 KV). The
/// square root tracks how width × depth (and KV head counts) grow with model
/// size. Returns 0 when the parameter count is unknown — an unknown KV is
/// safer than an invented one.
pub fn estimate_kv_cache_bytes(parameter_count: u64, context_size: i32) -> u64 {
    if parameter_count == 0 || context_size <= 0 {
        return 0;
    }
    (context_size as f64 * (parameter_count as f64).sqrt() * 1.5) as u64
}

/// GGUF attention metadata needed to compute an exact KV cache size.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GgufContextInfo {
    pub block_count: i32,
    pub embedding_length: i32,
    pub head_count: Option<i32>,
    pub head_count_kv: Option<i32>,
    pub key_length: Option<i32>,
}

/// Exact KV cache sizing from GGUF architecture metadata: one K and one V
/// tensor per layer, `tokens × kv-width`, f16 (2 bytes).
pub fn estimate_gguf_kv_cache_bytes(context_tokens: i32, info: &GgufContextInfo) -> u64 {
    let kv_width = kv_width(info);
    (context_tokens.max(0) as u64)
        * (info.block_count.max(0) as u64)
        * (kv_width.max(0) as u64)
        * 2
        * 2
}

/// Weights plus the exact KV cache for the context.
pub fn estimate_total_with_context(
    model_size_bytes: u64,
    context_tokens: i32,
    info: &GgufContextInfo,
) -> u64 {
    model_size_bytes.saturating_add(estimate_gguf_kv_cache_bytes(context_tokens, info))
}

fn kv_width(info: &GgufContextInfo) -> i32 {
    let head_dim = info.key_length.unwrap_or_else(|| {
        if info.head_count.unwrap_or(0) > 0 {
            info.embedding_length / info.head_count.unwrap()
        } else {
            0
        }
    });
    match (info.head_count_kv.unwrap_or(0), head_dim) {
        (heads, dim) if heads > 0 && dim > 0 => heads * dim,
        _ => info.embedding_length,
    }
}

/// Total free memory across all accelerator devices.
pub fn sum_free_vram(devices: &[LlamaDevice]) -> u64 {
    devices.iter().map(|device| device.free_bytes).sum()
}

/// Total physical memory across all accelerator devices.
///
/// The fit badges judge what the machine can hold, not what happens to be free
/// while another app (or the app's own server) is holding memory — free VRAM
/// swings by gigabytes and would flip every badge to "won't fit".
pub fn sum_total_vram(devices: &[LlamaDevice]) -> u64 {
    devices.iter().map(|device| device.total_bytes).sum()
}

/// Formats bytes as a human-readable decimal-unit size (1 GB = 1e9 B), the
/// same convention as the catalog's size strings.
pub fn format_bytes(bytes: u64) -> String {
    if bytes >= 1_000_000_000_000 {
        format!("{:.1} TB", bytes as f64 / 1_000_000_000_000.0)
    } else if bytes >= 1_000_000_000 {
        format!("{:.1} GB", bytes as f64 / 1_000_000_000.0)
    } else if bytes >= 1_000_000 {
        format!("{:.0} MB", bytes as f64 / 1_000_000.0)
    } else {
        format!("{:.0} KB", bytes as f64 / 1_000.0)
    }
}

/// The machine's physical memory from `/proc/meminfo` (total, available).
/// `None` when the file cannot be read or parsed — callers treat "unknown"
/// as "allow", never as "no memory".
pub fn system_memory() -> Option<(u64, u64)> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    let mut total = None;
    let mut available = None;
    for line in text.lines() {
        let (key, rest) = line.split_once(':')?;
        let value = rest
            .trim()
            .trim_end_matches(" kB")
            .trim()
            .parse::<u64>()
            .ok()?
            .saturating_mul(1024);
        match key {
            "MemTotal" => total = Some(value),
            "MemAvailable" => available = Some(value),
            _ => {}
        }
    }
    Some((total?, available?))
}

/// Whether this machine has at least one solid-state disk. Scans
/// `/sys/block/*/queue/rotational` (`0` = SSD); loop, RAM, and zram devices
/// don't count — a zram-backed "SSD" is still system memory.
pub fn has_ssd() -> bool {
    let Ok(entries) = std::fs::read_dir("/sys/block") else {
        return false;
    };
    entries.flatten().any(|entry| {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with("loop")
            || name.starts_with("ram")
            || name.starts_with("zram")
            || name.starts_with("dm-")
        {
            return false;
        }
        std::fs::read_to_string(entry.path().join("queue/rotational"))
            .ok()
            .and_then(|text| text.trim().parse::<u8>().ok())
            .is_some_and(|rotational| rotational == 0)
    })
}

/// The backend class a device belongs to, from its id prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceKind {
    Unknown,
    Cuda,
    Vulkan,
    Metal,
    Cpu,
}

/// A compute device reported by `llama --list-devices`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LlamaDevice {
    /// Device id as printed, e.g. `CUDA0`, `Vulkan1`.
    pub id: String,
    /// Device name as printed.
    pub name: String,
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub kind: DeviceKind,
}

/// A `--list-devices` probe result. `succeeded == false` means the binary
/// failed, timed out, or printed unrecognizable output — which must be told
/// apart from a genuinely device-less CPU machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceProbe {
    pub succeeded: bool,
    pub devices: Vec<LlamaDevice>,
}

/// Runs `llama cli --list-devices` (the app-managed launcher) or
/// `llama --list-devices` (a standalone CLI) and parses the result.
pub fn probe_devices(binary: &Path) -> DeviceProbe {
    // The app-managed launcher wraps the real CLI under `cli`; a bare
    // `list-devices` answers "unknown command" but still exits 0, so accept
    // output only when it contains the device header.
    for args in [&["cli", "--list-devices"][..], &["--list-devices"][..]] {
        if let Some(output) = run_with_timeout(binary, args, Duration::from_secs(5)) {
            if output.contains("Available devices:") {
                let devices = parse_devices(&output);
                return DeviceProbe {
                    succeeded: true,
                    devices,
                };
            }
        }
    }
    DeviceProbe {
        succeeded: false,
        devices: Vec::new(),
    }
}

/// Parses the `Available devices:` section of `llama --list-devices` output.
///
/// ```text
/// Available devices:
///   CUDA0: NVIDIA GeForce RTX 4060 Ti (15944 MiB, 14143 MiB free)
/// ```
pub fn parse_devices(output: &str) -> Vec<LlamaDevice> {
    let mut devices = Vec::new();
    let mut in_section = false;
    for line in output.lines() {
        if line.trim() == "Available devices:" {
            in_section = true;
            continue;
        }
        if !in_section {
            continue;
        }
        let line = line.trim();
        if line.is_empty() || line.starts_with('(') {
            continue;
        }
        let Some((id, rest)) = line.split_once(':') else {
            continue;
        };
        let id = id.trim();
        if id.is_empty() || id.contains(' ') {
            continue;
        }
        let (name, memory) = match rest.rsplit_once('(') {
            Some((name, memory)) => (name.trim(), Some(memory.trim_end_matches(')'))),
            None => (rest.trim(), None),
        };
        let mut total = 0;
        let mut free = 0;
        if let Some(memory) = memory {
            let mut parts = memory.split(',');
            if let Some(total_part) = parts.next() {
                total = parse_mib(total_part);
            }
            for part in parts {
                if part.trim().ends_with("free") {
                    free = parse_mib(part);
                }
            }
        }
        let kind = if id.starts_with("CUDA") {
            DeviceKind::Cuda
        } else if id.starts_with("Vulkan") {
            DeviceKind::Vulkan
        } else if id.starts_with("Metal") {
            DeviceKind::Metal
        } else if id == "CPU" {
            DeviceKind::Cpu
        } else {
            DeviceKind::Unknown
        };
        devices.push(LlamaDevice {
            id: id.to_string(),
            name: name.to_string(),
            total_bytes: total,
            free_bytes: free,
            kind,
        });
    }
    devices
}

fn parse_mib(text: &str) -> u64 {
    let Some(number) = text
        .split_whitespace()
        .find_map(|token| token.parse::<f64>().ok())
    else {
        return 0;
    };
    (number * 1024.0 * 1024.0) as u64
}

fn run_with_timeout(binary: &Path, args: &[&str], timeout: Duration) -> Option<String> {
    let mut child = Command::new(binary)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(25));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let output = child.wait_with_output().ok()?;
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parameter_labels_parse_total_and_active_counts() {
        assert_eq!(parse_parameter_count(Some("20B")), 20_000_000_000);
        assert_eq!(parse_parameter_count(Some("270M")), 270_000_000);
        assert_eq!(parse_parameter_count(Some("0.8B")), 800_000_000);
        assert_eq!(parse_parameter_count(Some("26B-A4B")), 26_000_000_000);
        assert_eq!(parse_parameter_count(Some("E4B")), 4_000_000_000);
        assert_eq!(parse_parameter_count(Some("3B Reasoning")), 3_000_000_000);
        assert_eq!(parse_parameter_count(Some("Flash")), 0);
    }

    #[test]
    fn active_parameter_count_uses_the_moe_part_for_kv() {
        assert_eq!(parse_active_parameter_count(Some("26B-A4B")), 4_000_000_000);
        assert_eq!(parse_active_parameter_count(Some("20B")), 20_000_000_000);
        assert_eq!(parse_active_parameter_count(Some("E4B")), 4_000_000_000);
    }

    #[test]
    fn bits_per_weight_matches_standard_quant_averages() {
        assert_eq!(bits_per_weight(Some("Q4_K_M")), Some(4.85));
        assert_eq!(bits_per_weight(Some("f16")), Some(16.0));
        assert_eq!(bits_per_weight(Some("MXFP4")), Some(4.25));
        assert_eq!(bits_per_weight(Some("made-up")), None);
        assert_eq!(bits_per_weight(None), None);
    }

    #[test]
    fn file_size_wins_over_parameter_math() {
        let estimate =
            ModelMemoryEstimator::estimate(Some("7B"), Some("Q4_K_M"), 4_000_000_000, 4096);
        assert_eq!(estimate.weight_bytes, 4_000_000_000);
        assert!(estimate.kv_cache_bytes > 0);
        assert_eq!(estimate.overhead_bytes, 400_000_000);
        assert_eq!(estimate.context_size, 4096);
        assert!(!estimate.is_moe);
        assert_eq!(estimate.ssd_table_bytes, 0);
    }

    #[test]
    fn moe_labels_are_detected_from_the_active_suffix() {
        let moe = ModelMemoryEstimator::estimate(Some("35B-A3B"), Some("IQ4_XS"), 0, 4096);
        assert!(moe.is_moe);

        let dense = ModelMemoryEstimator::estimate(Some("20B"), Some("Q4_K_M"), 0, 4096);
        assert!(!dense.is_moe);

        // Equal counts ("4B-A4B") are not a mixture of experts.
        let equal = ModelMemoryEstimator::estimate(Some("4B-A4B"), Some("Q4_K_M"), 0, 4096);
        assert!(!equal.is_moe);
    }

    #[test]
    fn ssd_probe_reports_this_machine_without_panicking() {
        // Whether it's true here doesn't matter — the scan must not fail.
        let _ = has_ssd();
    }

    #[test]
    fn parameter_fallback_produces_weights_and_unknown_stays_zero() {
        let estimate = ModelMemoryEstimator::estimate(Some("7B"), Some("Q4_K_M"), 0, 4096);
        assert_eq!(
            estimate.weight_bytes,
            (7_000_000_000f64 * 4.85 / 8.0) as u64
        );
        assert_eq!(estimate.overhead_bytes, estimate.weight_bytes / 10);

        let tiny = ModelMemoryEstimator::estimate(Some("20M"), Some("Q4_K_M"), 0, 4096);
        assert_eq!(tiny.overhead_bytes, MIN_OVERHEAD_BYTES);

        let unknown = ModelMemoryEstimator::estimate(None, None, 0, 4096);
        assert!(unknown.is_unknown());
        assert_eq!(unknown.total_bytes(), 0);
    }

    #[test]
    fn kv_estimate_scales_with_context_and_ignores_unknowns() {
        assert_eq!(estimate_kv_cache_bytes(0, 4096), 0);
        let short = estimate_kv_cache_bytes(7_000_000_000, 4096);
        let long = estimate_kv_cache_bytes(7_000_000_000, 32768);
        assert!(short > 0);
        assert!((long as i64 - (short * 8) as i64).abs() <= 8);
    }

    #[test]
    fn gguf_kv_width_uses_gqa_heads_with_fallbacks() {
        let gqa = GgufContextInfo {
            block_count: 32,
            embedding_length: 4096,
            head_count: Some(32),
            head_count_kv: Some(8),
            key_length: Some(128),
        };
        assert_eq!(
            estimate_gguf_kv_cache_bytes(4096, &gqa),
            4096 * 32 * 8 * 128 * 2 * 2
        );

        let mha = GgufContextInfo {
            head_count: None,
            head_count_kv: None,
            key_length: None,
            ..gqa
        };
        assert_eq!(
            estimate_gguf_kv_cache_bytes(4096, &mha),
            4096 * 32 * 4096 * 2 * 2
        );
    }

    #[test]
    fn device_output_parses_accelerators_and_cpu() {
        let output = "\
Available devices:
  CUDA0: NVIDIA GeForce RTX 4060 Ti (15944 MiB, 14143 MiB free)
  Vulkan0: AMD Radeon RX 6800 (16384 MiB, 12000 MiB free)
";
        let devices = parse_devices(output);
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0].id, "CUDA0");
        assert_eq!(devices[0].kind, DeviceKind::Cuda);
        assert_eq!(devices[0].name, "NVIDIA GeForce RTX 4060 Ti");
        assert_eq!(devices[0].total_bytes, 15_944 * 1024 * 1024);
        assert_eq!(devices[0].free_bytes, 14_143 * 1024 * 1024);
        assert_eq!(devices[1].kind, DeviceKind::Vulkan);
    }

    #[test]
    fn device_output_without_devices_is_empty_but_parsable() {
        assert!(parse_devices("Available devices:\n  (none)\n").is_empty());
        assert!(parse_devices("garbage").is_empty());
    }

    #[test]
    fn byte_formatting_uses_decimal_units() {
        assert_eq!(format_bytes(999), "1 KB");
        assert_eq!(format_bytes(1_500_000), "2 MB");
        assert_eq!(format_bytes(4_000_000_000), "4.0 GB");
        assert_eq!(format_bytes(2_000_000_000_000), "2.0 TB");
    }

    #[test]
    fn system_memory_reads_this_machine() {
        if let Some((total, available)) = system_memory() {
            assert!(total > 0);
            assert!(available <= total);
        }
    }
}
