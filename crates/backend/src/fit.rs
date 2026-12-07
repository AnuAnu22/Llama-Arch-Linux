//! Model-fit decisions: can this machine run a model, and where will it run?
//!
//! Two related verdicts share the same budget math:
//!
//! * [`MemoryFit::check`] — a binary fits/doesn't-fit answer used by the
//!   download preflight and the installed-model details.
//! * [`HardwareFitHeuristic`] — the four-level badge shown on browse rows and
//!   quant lists, which fails open ("might fit") when the estimate or the
//!   hardware probe is unknown.
//!
//! The badge verdict judges the machine's installed memory: total VRAM across
//! every accelerator (layers split across devices) plus physical system RAM —
//! a loaded model can split its layers between GPU and host. Free memory is
//! deliberately not used: another app holding VRAM would flip every badge to
//! "won't fit". The best tier requires the whole footprint (including an
//! engram/PLE table) in VRAM; mixture-of-experts models that fit across the
//! combined pool with KV-cache headroom are the great tier.

use std::sync::OnceLock;

use crate::memory::{
    format_bytes, has_ssd, sum_free_vram, sum_total_vram, LlamaDevice, MemoryEstimate,
};

/// Fraction of currently-available system RAM counted as usable for the
/// model. The OS, the app, and the server itself need the rest.
pub const CPU_RAM_BUDGET_FRACTION: f64 = 0.75;

/// Runs best when the footprint is at most this fraction of the budget. With
/// at least half the memory left over, the KV cache can grow and the context
/// can lengthen without the model ever spilling — the "it will run great"
/// band. This is the user-visible "half the VRAM" rule: a model that uses half
/// the accelerator memory leaves the other half for the cache and the OS.
pub const BEST_FACTOR: f64 = 0.5;

/// Fit when the footprint is at most this fraction of the budget — the slack
/// absorbs estimator error and leaves the OS room to breathe.
pub const COMFORT_FACTOR: f64 = 0.9;

/// Might (rather than NoWay) while the footprint is at most this fraction of
/// the budget — the estimator's error bars plus what a smaller context can
/// save.
pub const OPTIMISM_FACTOR: f64 = 1.25;

/// Mixture-of-experts best-tier headroom: when the combined budget minus the
/// footprint leaves more than this over, everything above it is free for the
/// KV cache to grow — the "runs great" band for MoE models.
pub const KV_HEADROOM_BYTES: u64 = 4_000_000_000;

/// Where the model would run if it fits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FitTarget {
    /// Doesn't fit anywhere the probe could see.
    None,
    /// Fits in accelerator memory (VRAM).
    Gpu,
    /// Fits in system RAM (CPU or partial offload).
    Cpu,
}

/// The verdict of a binary model-fit check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryFitResult {
    /// True when the estimate fits some target, or when nothing could be
    /// estimated (fail open).
    pub fits: bool,
    pub target: FitTarget,
    pub required_bytes: u64,
    pub available_bytes: u64,
}

/// Decides whether an estimate fits the device/RAM probe.
pub struct MemoryFit;

impl MemoryFit {
    /// The usable RAM share of a probe's available bytes.
    pub fn ram_budget(available_system_bytes: Option<u64>) -> Option<u64> {
        available_system_bytes.map(|bytes| (bytes as f64 * CPU_RAM_BUDGET_FRACTION) as u64)
    }

    /// Checks `estimate` against `devices` and the available system RAM
    /// (`None` when the RAM probe failed).
    pub fn check(
        estimate: MemoryEstimate,
        devices: &[LlamaDevice],
        available_system_bytes: Option<u64>,
    ) -> MemoryFitResult {
        let vram_free = sum_free_vram(devices);
        let ram_budget = Self::ram_budget(available_system_bytes);

        // Nothing to compare — fail open (unknown never blocks).
        if estimate.is_unknown() {
            return MemoryFitResult {
                fits: true,
                target: if devices.is_empty() {
                    FitTarget::Cpu
                } else {
                    FitTarget::Gpu
                },
                required_bytes: 0,
                available_bytes: vram_free.max(ram_budget.unwrap_or(0)),
            };
        }

        let required = estimate.total_bytes();

        if !devices.is_empty() && required <= vram_free {
            return MemoryFitResult {
                fits: true,
                target: FitTarget::Gpu,
                required_bytes: required,
                available_bytes: vram_free,
            };
        }

        // No accelerator devices AND the RAM probe failed: no budget at all,
        // so fail open. With devices present an exact VRAM budget was checked
        // above, so a missing RAM number stays a conservative "doesn't fit".
        if devices.is_empty() && ram_budget.is_none() {
            return MemoryFitResult {
                fits: true,
                target: FitTarget::Cpu,
                required_bytes: required,
                available_bytes: 0,
            };
        }

        if let Some(budget) = ram_budget {
            if required <= budget {
                return MemoryFitResult {
                    fits: true,
                    target: FitTarget::Cpu,
                    required_bytes: required,
                    available_bytes: budget,
                };
            }
        }

        MemoryFitResult {
            fits: false,
            target: FitTarget::None,
            required_bytes: required,
            available_bytes: vram_free.max(ram_budget.unwrap_or(0)),
        }
    }

    /// One-line human summary for logs and tooltips.
    pub fn describe(result: &MemoryFitResult, devices: &[LlamaDevice]) -> String {
        match result.target {
            FitTarget::Gpu => format!(
                "{} fits in {} free VRAM across {} device(s): {}",
                format_bytes(result.required_bytes),
                format_bytes(result.available_bytes),
                devices.len(),
                device_names(devices)
            ),
            FitTarget::Cpu if result.fits => format!(
                "{} fits in {} usable RAM{}",
                format_bytes(result.required_bytes),
                format_bytes(result.available_bytes),
                if devices.is_empty() {
                    " (CPU)"
                } else {
                    " (CPU/partial offload)"
                }
            ),
            _ => format!(
                "{} needed; only {} usable",
                format_bytes(result.required_bytes),
                format_bytes(result.available_bytes)
            ),
        }
    }
}

/// The verdict of a hardware fit check, worst to best.
///
/// The four user-facing tiers are "Runs best", "Runs great", "Runs ok" and
/// "Won't fit"; [`Self::Might`] is the "ok" tier and doubles as the fail-open
/// level when the estimate or the hardware probe is unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HardwareFitLevel {
    /// Past the budget by more than the estimator's error bars.
    NoWay,
    /// Runs, but tightly: dense layers spilling into RAM, a tight KV cache,
    /// or an estimate too uncertain to promise more.
    Might,
    /// Fits across GPU memory and system RAM with real KV-cache room.
    Fit,
    /// The whole resident footprint fits fully in GPU memory.
    Best,
}

/// A [`HardwareFitHeuristic`] verdict plus the one-line user-facing note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HardwareFitVerdict {
    pub level: HardwareFitLevel,
    pub required_bytes: u64,
    pub budget_bytes: u64,
    pub note: String,
}

impl HardwareFitLevel {
    /// The short badge label.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Best => "Runs best",
            Self::Fit => "Runs great",
            Self::Might => "Runs ok",
            Self::NoWay => "Won't fit",
        }
    }

    /// The CSS class used for the row badge.
    pub fn css_class(&self) -> &'static str {
        match self {
            Self::Best => "llama-fit-best",
            Self::Fit => "llama-fit-yes",
            Self::Might => "llama-fit-maybe",
            Self::NoWay => "llama-fit-no",
        }
    }
}

/// Decides the green/yellow/red verdict from catalog metadata alone.
pub struct HardwareFitHeuristic;

impl HardwareFitHeuristic {
    /// The band decision itself: required bytes against budget bytes. An
    /// unknown requirement (0) or budget (0) is `Might`.
    pub fn classify(required_bytes: u64, budget_bytes: u64) -> HardwareFitLevel {
        if required_bytes == 0 || budget_bytes == 0 {
            return HardwareFitLevel::Might;
        }
        let required = required_bytes as f64;
        let budget = budget_bytes as f64;
        if required <= budget * BEST_FACTOR {
            HardwareFitLevel::Best
        } else if required <= budget * COMFORT_FACTOR {
            HardwareFitLevel::Fit
        } else if required <= budget * OPTIMISM_FACTOR {
            HardwareFitLevel::Might
        } else {
            HardwareFitLevel::NoWay
        }
    }

    /// Classifies an estimate against the machine's hardware.
    ///
    /// The tier plan follows how llama.cpp actually runs each model class:
    ///
    /// * **Runs best** — the full footprint *including* an engram/PLE table,
    ///   the KV cache and overhead fits entirely in VRAM: nothing spills and
    ///   the whole model stays on the GPU.
    /// * **Runs great** — a mixture-of-experts model that fits across
    ///   VRAM+RAM with more than [`KV_HEADROOM_BYTES`] left after the resident
    ///   footprint, so the KV cache still has room. Better than a spilled
    ///   dense model of the same size.
    /// * **Runs ok** — dense layers above the VRAM fitting the rest of the
    ///   combined budget (they spill into RAM), an MoE whose KV cache is
    ///   tight, or a machine with no GPU at all.
    /// * **Won't fit** — past the combined VRAM+RAM budget.
    ///
    /// The comparison uses installed memory, not free memory: another app (or
    /// the app's own server) holding VRAM must not turn every badge red.
    /// An engram/PLE table is mapped from SSD instead of RAM/VRAM, so its
    /// bytes are deducted from the requirement first (and an SSD download is
    /// recommended in the note). `system_total_bytes` is the machine's
    /// physical RAM.
    pub fn verdict(
        estimate: MemoryEstimate,
        devices: &[LlamaDevice],
        system_total_bytes: Option<u64>,
    ) -> HardwareFitVerdict {
        let vram = sum_total_vram(devices);
        let ram = system_total_bytes.unwrap_or(0);
        let budget = vram.saturating_add(ram);

        if estimate.is_unknown() {
            return HardwareFitVerdict {
                level: HardwareFitLevel::Might,
                required_bytes: 0,
                budget_bytes: budget,
                note: "Runs ok: the catalog doesn't say how big this one is.".to_string(),
            };
        }

        // The engram/PLE table is mapped from disk, never loaded into RAM or
        // VRAM — deduct it before comparing the footprint to the budget.
        let full = estimate.total_bytes();
        let required = full.saturating_sub(estimate.ssd_table_bytes);
        if budget == 0 {
            return HardwareFitVerdict {
                level: HardwareFitLevel::Might,
                required_bytes: required,
                budget_bytes: 0,
                note: "Runs ok: this machine's memory couldn't be measured.".to_string(),
            };
        }

        let has_gpu = !devices.is_empty();
        let level = if has_gpu && full <= vram {
            // Everything, table included, stays on the GPU: the best case.
            HardwareFitLevel::Best
        } else if required > budget {
            HardwareFitLevel::NoWay
        } else if !has_gpu {
            // Fits, but in system memory only — usable, never fast.
            HardwareFitLevel::Might
        } else if estimate.is_moe && budget - required > KV_HEADROOM_BYTES {
            // Every expert resident across VRAM+RAM, with a real KV cache.
            HardwareFitLevel::Fit
        } else {
            // Dense layers spilling into RAM, or an MoE with a tight cache.
            HardwareFitLevel::Might
        };

        let note = match level {
            HardwareFitLevel::Best => format!(
                "Runs best: needs about {} and fits fully in {} of GPU memory — the whole model stays on the GPU.",
                format_bytes(full),
                format_bytes(vram)
            ),
            HardwareFitLevel::Fit => format!(
                "Runs great: needs about {} of the {} across GPU memory and system RAM, leaving {} for the KV cache so long chats stay in memory.",
                format_bytes(required),
                format_bytes(budget),
                format_bytes(budget - required)
            ),
            HardwareFitLevel::Might if !has_gpu => format!(
                "Runs ok: needs about {}; it runs in system memory — loading and responses are slow without GPU acceleration.",
                format_bytes(required)
            ),
            HardwareFitLevel::Might if estimate.is_moe => format!(
                "Runs ok: needs about {} of the {} across GPU memory and system RAM — it runs, but the KV cache has little room to grow.",
                format_bytes(required),
                format_bytes(budget)
            ),
            HardwareFitLevel::Might => format!(
                "Runs ok: needs about {} — part runs in GPU memory and the rest spills into system RAM, so it is slower than a fully GPU-resident model.",
                format_bytes(required)
            ),
            HardwareFitLevel::NoWay => format!(
                "Won't fit: needs about {}, but this machine has only {} of GPU memory and RAM combined — try a smaller quantization or model.",
                format_bytes(required),
                format_bytes(budget)
            ),
        };

        let mut note = note;
        if estimate.ssd_table_bytes > 0 {
            note.push_str(&format!(
                " The ~{} engram table stays on disk instead of in memory.",
                format_bytes(estimate.ssd_table_bytes)
            ));
            if machine_has_ssd() {
                note.push_str(" Download the model to an SSD for fast loads.");
            }
        }

        HardwareFitVerdict {
            level,
            required_bytes: required,
            budget_bytes: budget,
            note,
        }
    }
}

/// Whether this machine has an SSD, cached for the process lifetime — the
/// sysfs scan is cheap but the verdict runs once per visible row.
fn machine_has_ssd() -> bool {
    static SSD: OnceLock<bool> = OnceLock::new();
    *SSD.get_or_init(has_ssd)
}

fn device_names(devices: &[LlamaDevice]) -> String {
    devices
        .iter()
        .map(|device| device.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::ModelMemoryEstimator;

    fn device(free_gib: u64) -> LlamaDevice {
        LlamaDevice {
            id: "CUDA0".into(),
            name: "Test GPU".into(),
            total_bytes: free_gib * 1_073_741_824,
            free_bytes: free_gib * 1_073_741_824,
            kind: crate::memory::DeviceKind::Cuda,
        }
    }

    fn estimate(bytes: u64) -> MemoryEstimate {
        MemoryEstimate {
            weight_bytes: bytes,
            ..Default::default()
        }
    }

    fn moe_estimate(bytes: u64) -> MemoryEstimate {
        MemoryEstimate {
            weight_bytes: bytes,
            is_moe: true,
            ..Default::default()
        }
    }

    #[test]
    fn bands_are_best_comfort_optimism_then_no_way() {
        // Half the budget or less leaves room for the KV cache: runs best.
        assert_eq!(
            HardwareFitHeuristic::classify(50, 100),
            HardwareFitLevel::Best
        );
        assert_eq!(
            HardwareFitHeuristic::classify(49, 100),
            HardwareFitLevel::Best
        );
        // Just over half but still comfortably under: fits.
        assert_eq!(
            HardwareFitHeuristic::classify(51, 100),
            HardwareFitLevel::Fit
        );
        assert_eq!(
            HardwareFitHeuristic::classify(90, 100),
            HardwareFitLevel::Fit
        );
        assert_eq!(
            HardwareFitHeuristic::classify(91, 100),
            HardwareFitLevel::Might
        );
        assert_eq!(
            HardwareFitHeuristic::classify(125, 100),
            HardwareFitLevel::Might
        );
        assert_eq!(
            HardwareFitHeuristic::classify(126, 100),
            HardwareFitLevel::NoWay
        );
        assert_eq!(
            HardwareFitHeuristic::classify(0, 100),
            HardwareFitLevel::Might
        );
        assert_eq!(
            HardwareFitHeuristic::classify(50, 0),
            HardwareFitLevel::Might
        );
    }

    #[test]
    fn a_full_vram_fit_runs_best() {
        // The user's rule: best if and only if the whole footprint fits in VRAM.
        let devices = [device(8)];
        let verdict = HardwareFitHeuristic::verdict(estimate(4_000_000_000), &devices, None);
        assert_eq!(verdict.level, HardwareFitLevel::Best);
        assert!(verdict.note.contains("Runs best"));
        assert!(verdict.note.contains("GPU memory"));
    }

    #[test]
    fn dense_above_vram_spills_to_ram_and_runs_ok() {
        // The user's plan: a dense model above the VRAM spills into RAM —
        // the "ok" tier. 10 GB > 8 GiB VRAM, but 8 GiB + 16 GiB holds it.
        let devices = [device(8)];
        let verdict =
            HardwareFitHeuristic::verdict(estimate(10_000_000_000), &devices, Some(16 << 30));
        assert_eq!(verdict.level, HardwareFitLevel::Might);
        assert!(verdict.note.contains("spills"));
    }

    #[test]
    fn dense_past_the_combined_budget_is_wont_fit() {
        let devices = [device(8)];
        let verdict =
            HardwareFitHeuristic::verdict(estimate(30_000_000_000), &devices, Some(16 << 30));
        assert_eq!(verdict.level, HardwareFitLevel::NoWay);
        assert!(verdict.note.contains("Won't fit"));
    }

    #[test]
    fn moe_with_kv_headroom_runs_great() {
        // An 8 GiB GPU with 16 GiB RAM and a 10 GB MoE: too big for the GPU
        // alone, but the combined pool leaves far more than 4 GB for the KV
        // cache — the MoE great tier.
        let devices = [device(8)];
        let verdict =
            HardwareFitHeuristic::verdict(moe_estimate(10_000_000_000), &devices, Some(16 << 30));
        assert_eq!(verdict.level, HardwareFitLevel::Fit);
        assert!(verdict.note.contains("Runs great"));
        assert!(verdict.note.contains("KV cache"));
    }

    #[test]
    fn tight_moe_is_ok_not_great() {
        // Same class on 8 GiB VRAM + 8 GiB RAM: the fit leaves under 4 GB for
        // the KV cache — the ok tier.
        let devices = [device(8)];
        let verdict =
            HardwareFitHeuristic::verdict(moe_estimate(14_000_000_000), &devices, Some(8 << 30));
        assert_eq!(verdict.level, HardwareFitLevel::Might);
        assert!(verdict.note.contains("little room"));
    }

    #[test]
    fn moe_past_the_combined_budget_is_wont_fit() {
        let devices = [device(4)];
        let verdict =
            HardwareFitHeuristic::verdict(moe_estimate(10_000_000_000), &devices, Some(4 << 30));
        assert_eq!(verdict.level, HardwareFitLevel::NoWay);
    }

    #[test]
    fn ssd_table_bytes_leave_the_memory_requirement() {
        // A 12 GB MoE with a 5 GB SSD-resident engram table needs 7 GB of
        // memory — the table itself never lands in RAM or VRAM.
        let devices = [device(8)];
        let estimate = moe_estimate(12_000_000_000).with_ssd_table_bytes(5_000_000_000);
        let verdict = HardwareFitHeuristic::verdict(estimate, &devices, Some(8 << 30));
        // 7 GB resident + 10% compute overhead.
        assert_eq!(verdict.required_bytes, 7_700_000_000);
        assert_eq!(verdict.level, HardwareFitLevel::Fit);
        assert!(verdict.note.contains("engram table"));
    }

    #[test]
    fn cpu_fallback_runs_ok_in_system_memory() {
        let verdict = HardwareFitHeuristic::verdict(estimate(10_000_000_000), &[], Some(16 << 30));
        assert_eq!(verdict.level, HardwareFitLevel::Might);
        assert!(verdict.note.contains("system memory"));
    }

    #[test]
    fn unknown_budget_and_size_both_fail_open() {
        let unknown_size = HardwareFitHeuristic::verdict(MemoryEstimate::default(), &[], None);
        assert_eq!(unknown_size.level, HardwareFitLevel::Might);

        let unknown_ram = HardwareFitHeuristic::verdict(estimate(1_000_000), &[], None);
        assert_eq!(unknown_ram.level, HardwareFitLevel::Might);
    }

    #[test]
    fn memory_fit_prefers_vram_then_ram_then_fails() {
        let gpu = MemoryFit::check(estimate(4 << 30), &[device(8)], None);
        assert!(gpu.fits);
        assert_eq!(gpu.target, FitTarget::Gpu);

        let cpu = MemoryFit::check(estimate(10 << 30), &[], Some(16 << 30));
        assert!(cpu.fits);
        assert_eq!(cpu.target, FitTarget::Cpu);

        let no = MemoryFit::check(estimate(100 << 30), &[], Some(16 << 30));
        assert!(!no.fits);
        assert_eq!(no.target, FitTarget::None);
    }

    #[test]
    fn memory_fit_describe_names_devices() {
        let devices = [device(8)];
        let result = MemoryFit::check(estimate(4 << 30), &devices, None);
        let text = MemoryFit::describe(&result, &devices);
        assert!(text.contains("free VRAM"));
        assert!(text.contains("Test GPU"));
    }

    #[test]
    fn a_catalog_entry_fits_fully_in_vram() {
        let estimate =
            ModelMemoryEstimator::estimate(Some("7B"), Some("Q4_K_M"), 4_400_000_000, 4096);
        let verdict = HardwareFitHeuristic::verdict(estimate, &[device(8)], Some(32 << 30));
        assert_eq!(verdict.level, HardwareFitLevel::Best);
    }

    #[test]
    fn qwen4_35b_iq4_runs_great_on_a_12gb_gpu_and_16gb_ram() {
        // The user's machine (RTX 3060 12 GB + 16 GB RAM). The 32 GB build is
        // ~20.5 GB of resident weights plus the 11.5 GB engram table on SSD.
        // Ground truth: these quants run fine.
        let devices = [device(12)];
        let estimate =
            ModelMemoryEstimator::estimate(Some("35B-A3B"), Some("IQ4_XS"), 32_036_540_704, 4096)
                .with_ssd_table_bytes(11_520_258_240);
        assert_eq!(estimate.ssd_table_bytes, 11_520_258_240);
        let verdict = HardwareFitHeuristic::verdict(estimate, &devices, Some(16 << 30));
        assert_eq!(verdict.level, HardwareFitLevel::Fit);
        assert!(verdict.note.contains("Runs great"));
        assert!(verdict.note.contains("engram table"));
    }
}
