//! Model-fit decisions: can this machine run a model, and where will it run?
//!
//! Two related verdicts share the same budget math:
//!
//! * [`MemoryFit::check`] — a binary fits/doesn't-fit answer used by the
//!   download preflight and the installed-model details.
//! * [`HardwareFitHeuristic`] — the three-level green/yellow/red verdict shown
//!   on browse rows, which fails open (yellow) when the estimate or the
//!   hardware probe is unknown.
//!
//! The budget is the combined pool llama.cpp can use: free VRAM across every
//! accelerator (layers split across devices) plus the usable share of free
//! system RAM — a loaded model can split its layers between GPU and host.

use crate::memory::{format_bytes, sum_free_vram, LlamaDevice, MemoryEstimate};

/// Fraction of currently-available system RAM counted as usable for the
/// model. The OS, the app, and the server itself need the rest.
pub const CPU_RAM_BUDGET_FRACTION: f64 = 0.75;

/// Fit when the footprint is at most this fraction of the budget — the slack
/// absorbs estimator error and leaves the OS room to breathe.
pub const COMFORT_FACTOR: f64 = 0.9;

/// Might (rather than NoWay) while the footprint is at most this fraction of
/// the budget — the estimator's error bars plus what a smaller context can
/// save.
pub const OPTIMISM_FACTOR: f64 = 1.25;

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

/// The three-level verdict of a hardware fit check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HardwareFitLevel {
    /// Comfortably within the memory budget.
    Fit,
    /// Tight, slightly over, or unknown.
    Might,
    /// Past the budget by more than the estimator's error bars.
    NoWay,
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
            Self::Fit => "Fits",
            Self::Might => "Might fit",
            Self::NoWay => "Won't fit",
        }
    }

    /// The CSS class used for the row badge.
    pub fn css_class(&self) -> &'static str {
        match self {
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
        if required <= budget * COMFORT_FACTOR {
            HardwareFitLevel::Fit
        } else if required <= budget * OPTIMISM_FACTOR {
            HardwareFitLevel::Might
        } else {
            HardwareFitLevel::NoWay
        }
    }

    /// Classifies an estimate against devices and available RAM.
    pub fn verdict(
        estimate: MemoryEstimate,
        devices: &[LlamaDevice],
        available_system_bytes: Option<u64>,
    ) -> HardwareFitVerdict {
        let vram = sum_free_vram(devices);
        let ram_budget = MemoryFit::ram_budget(available_system_bytes).unwrap_or(0);
        let budget = vram + ram_budget;

        if estimate.is_unknown() {
            return HardwareFitVerdict {
                level: HardwareFitLevel::Might,
                required_bytes: 0,
                budget_bytes: budget,
                note: "Might fit: the catalog doesn't say how big this one is.".to_string(),
            };
        }

        let required = estimate.total_bytes();
        if budget == 0 {
            return HardwareFitVerdict {
                level: HardwareFitLevel::Might,
                required_bytes: required,
                budget_bytes: 0,
                note: "Might fit: this machine's free memory couldn't be measured.".to_string(),
            };
        }

        let level = Self::classify(required, budget);
        let note = match level {
            HardwareFitLevel::Fit => {
                let where_it_runs = if !devices.is_empty() && required <= vram {
                    format!("runs fully in {} of GPU memory", format_bytes(vram))
                } else if !devices.is_empty() {
                    "runs split across GPU memory and system RAM; loading and responses may be slower than with full GPU offload".to_string()
                } else {
                    "runs in system memory; loading and responses may be slow without GPU acceleration".to_string()
                };
                format!(
                    "Fits: needs about {}, {where_it_runs}.",
                    format_bytes(required)
                )
            }
            HardwareFitLevel::Might => {
                if required <= budget {
                    format!(
                        "Tight fit: needs about {}, only {} usable — little headroom for longer chats.",
                        format_bytes(required),
                        format_bytes(budget)
                    )
                } else {
                    format!(
                        "Might fit: needs about {}, only {} usable — a smaller version or closing other apps may make it fit.",
                        format_bytes(required),
                        format_bytes(budget)
                    )
                }
            }
            HardwareFitLevel::NoWay => format!(
                "Won't fit: needs about {}, but only {} is usable on this machine.",
                format_bytes(required),
                format_bytes(budget)
            ),
        };

        HardwareFitVerdict {
            level,
            required_bytes: required,
            budget_bytes: budget,
            note,
        }
    }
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

    #[test]
    fn bands_are_comfort_optimism_then_no_way() {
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
    fn gpu_budget_is_free_vram() {
        let devices = [device(8)];
        let verdict = HardwareFitHeuristic::verdict(estimate(4_000_000_000), &devices, None);
        assert_eq!(verdict.level, HardwareFitLevel::Fit);
        assert!(verdict.note.contains("GPU memory"));
    }

    #[test]
    fn cpu_fallback_uses_three_quarters_of_available_ram() {
        let verdict = HardwareFitHeuristic::verdict(estimate(10_000_000_000), &[], Some(16 << 30));
        assert_eq!(verdict.level, HardwareFitLevel::Fit);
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
    fn estimator_and_fit_agree_on_a_catalog_entry() {
        let estimate =
            ModelMemoryEstimator::estimate(Some("7B"), Some("Q4_K_M"), 4_400_000_000, 4096);
        let verdict = HardwareFitHeuristic::verdict(estimate, &[device(8)], Some(32 << 30));
        assert_eq!(verdict.level, HardwareFitLevel::Fit);
    }
}
