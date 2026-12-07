//! Mutable application state shared between the GTK shell surfaces: the
//! managed server runtime, the installed-model snapshot, the catalog, active
//! downloads, and the Hub search results.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use llama_backend::fit::{HardwareFitHeuristic, HardwareFitVerdict};
use llama_backend::memory::{self, LlamaDevice};
use llama_backend::presets::PresetConfig;
use llama_backend::LlamaServer;
use llama_backend::LlamaServerConfig;
use llama_backend::ServerStatus;

use crate::settings::Settings;

/// The managed llama server runtime shared by every surface.
pub struct ServerRuntime {
    pub server: LlamaServer,
    pub config: LlamaServerConfig,
}

impl ServerRuntime {
    pub fn new(config: LlamaServerConfig) -> Self {
        Self {
            server: LlamaServer::new(config.clone()),
            config,
        }
    }

    pub fn spawn(&mut self) -> std::io::Result<()> {
        self.server.spawn()
    }

    pub fn stop(&mut self) -> bool {
        self.server.stop()
    }

    pub fn status(&self) -> ServerStatus {
        self.server.status()
    }

    pub fn is_healthy(&self) -> bool {
        llama_backend::probe_health(&self.config)
    }

    pub fn config(&self) -> &LlamaServerConfig {
        &self.config
    }

    pub fn set_binary(&mut self, binary: PathBuf) {
        self.config.binary = binary.clone();
        self.server.set_config(self.config.clone());
    }

    /// Replaces the whole server configuration (next spawn/restart uses it).
    pub fn set_config(&mut self, config: LlamaServerConfig) {
        self.config = config.clone();
        self.server.set_config(config);
    }

    pub fn preset_file(&self) -> Option<PathBuf> {
        self.config.preset_file.clone()
    }
}

/// How an installed model is doing, in the UI's vocabulary.
#[derive(Debug, Clone)]
pub enum InstalledState {
    Downloading { fraction: f64 },
    Paused,
    Loading,
    Loaded,
    Unloaded,
    Failed,
}

impl InstalledState {
    pub fn label(&self) -> String {
        match self {
            Self::Downloading { fraction } if *fraction > 0.0 => {
                format!("{}%", (fraction * 100.0).round() as i64)
            }
            // The server's model snapshot reports the state but not a live
            // fraction; never print a fake "0%".
            Self::Downloading { .. } => "Downloading…".to_string(),
            Self::Paused => "Paused".to_string(),
            Self::Loading => "Loading".to_string(),
            Self::Loaded => "Running".to_string(),
            Self::Unloaded => "Ready".to_string(),
            Self::Failed => "Error".to_string(),
        }
    }
}

/// One installed model row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledModel {
    /// Server model id, e.g. `ggml-org/gpt-oss-20b-GGUF:Q4_K_M`.
    pub id: String,
    /// Absolute GGUF path, when known.
    pub path: Option<String>,
    /// Server-reported state.
    pub status: String,
    pub failed: bool,
    pub exit_code: Option<i64>,
    pub input_modalities: Vec<String>,
}

impl InstalledModel {
    pub fn download_state(&self) -> Option<InstalledState> {
        if self.status.eq_ignore_ascii_case("downloading") {
            return Some(InstalledState::Downloading { fraction: 0.0 });
        }
        if self.status.eq_ignore_ascii_case("paused") {
            return Some(InstalledState::Paused);
        }
        if self.status.eq_ignore_ascii_case("loading") {
            return Some(InstalledState::Loading);
        }
        if self.status.eq_ignore_ascii_case("loaded") {
            return Some(InstalledState::Loaded);
        }
        if self.status.eq_ignore_ascii_case("unloaded") || self.status.is_empty() {
            return Some(InstalledState::Unloaded);
        }
        if self.failed {
            return Some(InstalledState::Failed);
        }
        None
    }
}

impl From<llama_backend::models::ServerModel> for InstalledModel {
    fn from(model: llama_backend::models::ServerModel) -> Self {
        Self {
            id: model.id,
            path: model.path,
            status: model.status,
            failed: model.failed,
            exit_code: model.exit_code,
            input_modalities: model.input_modalities,
        }
    }
}

/// The Hub search state for the results panel.
#[derive(Debug, Clone, PartialEq)]
pub struct HubState {
    pub query: String,
    pub results: Vec<llama_huggingface::HubSearchResult>,
    pub shown: usize,
    pub skip: usize,
    pub status_text: String,
    pub searching: bool,
    pub no_results: bool,
}

/// What the flyout needs to render.
pub struct FlyoutState {
    pub settings: RefCell<Settings>,
    pub server: RefCell<ServerRuntime>,
    pub families: RefCell<Vec<llama_catalog::ModelFamily>>,
    pub installed: RefCell<Vec<InstalledModel>>,
    pub downloads: RefCell<HashMap<String, DownloadEntry>>,
    pub hub: RefCell<HubState>,
    /// Compute devices from `llama --list-devices`, refreshed after startup.
    pub devices: RefCell<Vec<LlamaDevice>>,
    /// `(total, available)` physical memory from `/proc/meminfo`.
    pub system_memory: RefCell<Option<(u64, u64)>>,
    /// The enrolled model roots the folder watcher polls. Kept in sync by
    /// [`crate::app::apply_settings`] so newly enrolled folders go live
    /// without a restart.
    pub enrolled_roots: Arc<Mutex<Vec<String>>>,
    /// A thread-safe copy of the launch config for the `/models` supervisor
    /// (the server runtime itself lives behind a `RefCell`).
    pub poll_config: Arc<Mutex<LlamaServerConfig>>,
}

/// An in-flight download.
pub struct DownloadEntry {
    pub handle: llama_backend::download::DownloadHandle,
    pub model_id: String,
    pub cancel_requested: bool,
    /// Paused through the row control. The server keeps the partial file, so
    /// resuming is just posting the same model id again.
    pub paused: bool,
    /// The list-row subtitle this download drives (progress / paused / error).
    pub subtitle: Option<crate::ui::widgets::ProgressText>,
}

impl DownloadEntry {
    pub fn new(handle: llama_backend::download::DownloadHandle, model_id: String) -> Self {
        Self {
            handle,
            model_id,
            cancel_requested: false,
            paused: false,
            subtitle: None,
        }
    }
}

/// App-wide intervals for the shell status loop.
pub const HEALTH_POLL_INTERVAL: Duration = Duration::from_millis(500);
pub const HEALTH_RUNNING_POLL: Duration = Duration::from_secs(2);
pub const DOWNLOAD_POLL_INTERVAL: Duration = Duration::from_millis(150);

impl FlyoutState {
    pub fn new(settings: Settings, config: LlamaServerConfig) -> Self {
        let enrolled_roots = Arc::new(Mutex::new(settings.model_folders.clone()));
        let poll_config = Arc::new(Mutex::new(config.clone()));
        Self {
            settings: RefCell::new(settings),
            server: RefCell::new(ServerRuntime::new(config)),
            families: RefCell::new(Vec::new()),
            installed: RefCell::new(Vec::new()),
            downloads: RefCell::new(HashMap::new()),
            hub: RefCell::new(HubState {
                query: String::new(),
                results: Vec::new(),
                shown: 0,
                skip: 0,
                status_text: "Search Hugging Face for models…".to_string(),
                searching: false,
                no_results: false,
            }),
            devices: RefCell::new(Vec::new()),
            system_memory: RefCell::new(memory::system_memory()),
            enrolled_roots,
            poll_config,
        }
    }

    /// Re-probes the machine's compute devices (on a worker) and stores the
    /// result for the fit badges.
    pub fn refresh_devices(&self, binary: &std::path::Path) {
        let probe = memory::probe_devices(binary);
        if probe.succeeded {
            *self.devices.borrow_mut() = probe.devices;
        }
        *self.system_memory.borrow_mut() = memory::system_memory();
    }

    /// The green/yellow/red "will this fit?" verdict for a catalog build.
    ///
    /// `ssd_table_bytes` is the part of `size_bytes` an engram/PLE model keeps
    /// on disk (zero for ordinary models); the verdict deducts it before
    /// comparing the footprint to the machine's memory.
    pub fn fit_verdict(
        &self,
        params: &str,
        quant: &str,
        size_bytes: u64,
        ssd_table_bytes: u64,
    ) -> HardwareFitVerdict {
        let estimate = memory::ModelMemoryEstimator::estimate(
            Some(params),
            Some(quant),
            size_bytes,
            memory::DEFAULT_CONTEXT_SIZE,
        )
        .with_ssd_table_bytes(ssd_table_bytes.min(size_bytes));
        let devices = self.devices.borrow();
        // Judge against installed memory: another app (or the app's own
        // server) holding gigabytes must not flip every badge to "won't fit".
        let total = self.system_memory.borrow().map(|(total, _)| total);
        HardwareFitHeuristic::verdict(estimate, &devices, total)
    }

    /// Reloads the installed list from the running server's `/models`.
    pub fn sync_installed(&self) -> Result<(), String> {
        let config = self.server.borrow().config().clone();
        let models = llama_backend::models::list_models(&config, false)?;
        *self.installed.borrow_mut() = models.into_iter().map(InstalledModel::from).collect();
        Ok(())
    }

    /// Asks the server to unload a model, then refreshes the list.
    pub fn unload(&self, model_id: &str) -> Result<(), String> {
        let config = self.server.borrow().config().clone();
        llama_backend::models::unload_model(&config, model_id)?;
        self.sync_installed()
    }

    /// Asks the server to load a model, then refreshes the list.
    pub fn load(&self, model_id: &str) -> Result<(), String> {
        let config = self.server.borrow().config().clone();
        llama_backend::models::load_model(&config, model_id, None)?;
        self.sync_installed()
    }

    /// Reloads the list, asking the router to re-scan its models directory
    /// (used after an import).
    pub fn reload_installed(&self) -> Result<(), String> {
        let config = self.server.borrow().config().clone();
        let models = llama_backend::models::list_models(&config, true)?;
        *self.installed.borrow_mut() = models.into_iter().map(InstalledModel::from).collect();
        Ok(())
    }

    /// Deletes a cached model and its files through the server.
    pub fn delete(&self, model_id: &str) -> Result<(), String> {
        let config = self.server.borrow().config().clone();
        llama_backend::models::delete_model(&config, model_id)?;
        self.sync_installed()
    }

    /// Pauses an in-flight download: cancels the current transfer but keeps
    /// the row, because llama.cpp retains the partial file and posting the
    /// same id resumes it (the Windows `LocalModelPauseDownload_Click` path).
    pub fn pause_download(&self, model_id: &str) {
        let mut downloads = self.downloads.borrow_mut();
        if let Some(entry) = downloads.get_mut(model_id) {
            if entry.paused {
                return;
            }
            entry.paused = true;
            if let Some(subtitle) = &entry.subtitle {
                subtitle.set_text("Paused");
            }
            entry.handle.cancel();
        }
    }

    /// Resumes a paused download by posting its model id again. The server
    /// continues from the retained partial bytes.
    pub fn resume_download(&self, model_id: &str) {
        let subtitle = {
            let downloads = self.downloads.borrow();
            let Some(entry) = downloads.get(model_id) else {
                return;
            };
            if !entry.paused {
                return;
            }
            entry.subtitle.clone()
        };
        self.start_download(model_id.to_string(), subtitle);
    }

    /// Cancels an in-flight download and drops its row. A paused first
    /// download also has a server-side unfinished record; ask the server to
    /// remove it so the row cannot be resurrected by the next list refresh.
    pub fn cancel_download(&self, model_id: &str) {
        let was_paused = {
            let mut downloads = self.downloads.borrow_mut();
            let Some(mut entry) = downloads.remove(model_id) else {
                return;
            };
            entry.cancel_requested = true;
            entry.handle.cancel();
            entry.paused
        };
        if was_paused {
            let installed = self
                .installed
                .borrow()
                .iter()
                .any(|model| model.id == model_id);
            if !installed {
                let config = self.server.borrow().config().clone();
                let _ = llama_backend::models::delete_model(&config, model_id);
            }
        }
    }

    /// Persists per-model context and speculative-decoding preferences and
    /// rewrites the preset INI the next load reads.
    pub fn set_model_options(
        &self,
        model_id: &str,
        context: Option<i64>,
        speculative: Option<String>,
    ) -> Result<(), String> {
        {
            let mut settings = self.settings.borrow_mut();
            match context {
                Some(context) if context > 0 => {
                    settings
                        .model_context_lengths
                        .insert(model_id.to_string(), context);
                }
                _ => {
                    settings.model_context_lengths.remove(model_id);
                }
            }
            let speculative = speculative.unwrap_or_default();
            if speculative.trim().is_empty() {
                settings.model_speculative_types.remove(model_id);
            } else {
                settings
                    .model_speculative_types
                    .insert(model_id.to_string(), speculative);
            }
            if !settings.save(&crate::app::settings_root()) {
                return Err("could not write settings.json".to_string());
            }
        }
        self.write_preset_file();
        Ok(())
    }

    pub fn server_status(&self) -> ServerStatus {
        self.server.borrow().status()
    }

    /// The id of the model the server currently has loaded, if any.
    pub fn loaded_model_id(&self) -> Option<String> {
        self.installed
            .borrow()
            .iter()
            .find(|model| model.status.eq_ignore_ascii_case("loaded"))
            .map(|model| model.id.clone())
    }

    pub fn preset_config(&self) -> PresetConfig {
        crate::app::preset_config(&self.settings.borrow())
    }

    pub fn write_preset_file(&self) -> Option<std::path::PathBuf> {
        crate::app::write_preset_file(&self.settings.borrow())
    }

    pub fn start_download(
        &self,
        model_id: String,
        subtitle: Option<crate::ui::widgets::ProgressText>,
    ) {
        let handle = llama_backend::download::DownloadHandle::start(
            self.server.borrow().config().clone(),
            model_id.clone(),
        );
        let mut entry = DownloadEntry::new(handle, model_id.clone());
        entry.subtitle = subtitle;
        self.downloads.borrow_mut().insert(model_id, entry);
    }

    pub fn finish_download(&self, model_id: &str) {
        self.downloads.borrow_mut().remove(model_id);
    }

    /// Whether an installed model belongs to `repo_id` (a Hub result names
    /// the repository without its quant suffix, e.g. `org/model-GGUF`).
    pub fn is_installed_repo(&self, repo_id: &str) -> bool {
        self.installed
            .borrow()
            .iter()
            .any(|model| model.id.split(':').next() == Some(repo_id))
    }

    /// Whether a download for `repo_id` is already tracked.
    pub fn has_download_repo(&self, repo_id: &str) -> bool {
        self.downloads
            .borrow()
            .keys()
            .any(|model_id| model_id.split(':').next() == Some(repo_id))
    }

    /// Whether this exact build (`repo:quant`) is installed or downloading —
    /// the repository-level checks above stay true for sibling quants, but
    /// the quantization page tracks each build individually.
    pub fn is_build_added(&self, server_model_id: &str) -> bool {
        self.installed
            .borrow()
            .iter()
            .any(|model| model.id == server_model_id)
            || self.downloads.borrow().contains_key(server_model_id)
    }

    pub fn fail_download(&self, model_id: &str, message: String) {
        if let Some(entry) = self.downloads.borrow().get(model_id) {
            if let Some(subtitle) = &entry.subtitle {
                subtitle.set_text(&message);
            }
        }
    }

    /// Drains download events: progress updates subtitles, terminal events
    /// retire the download. Returns the retired model ids.
    pub fn poll_downloads(&self) -> Vec<String> {
        let mut retired_ids = Vec::new();
        let downloads = self.downloads.borrow();
        for (model_id, entry) in downloads.iter() {
            while let Some(event) = entry.handle.try_recv() {
                let terminal = event.is_terminal();
                match event {
                    llama_backend::download::DownloadEvent::Progress(progress) => {
                        if let Some(subtitle) = &entry.subtitle {
                            subtitle.set_text(&format!(
                                "{}%",
                                (progress.fraction() * 100.0).round() as i64
                            ));
                        }
                    }
                    llama_backend::download::DownloadEvent::Finished => {
                        retired_ids.push(model_id.clone());
                        break;
                    }
                    llama_backend::download::DownloadEvent::Failed(detail) => {
                        if let Some(subtitle) = &entry.subtitle {
                            subtitle.set_text(&detail);
                        }
                    }
                    llama_backend::download::DownloadEvent::Cancelled => {
                        if !entry.paused {
                            retired_ids.push(model_id.clone());
                            break;
                        }
                    }
                }
                if terminal {
                    break;
                }
            }
        }
        drop(downloads);
        for model_id in retired_ids.iter() {
            self.downloads.borrow_mut().remove(model_id);
        }
        retired_ids
    }

    /// The active downloads as `(model id, subtitle)` pairs, creating the
    /// subtitle widget on first use so the row can show progress.
    pub fn download_rows(&self) -> Vec<(String, crate::ui::widgets::ProgressText, bool)> {
        let mut downloads = self.downloads.borrow_mut();
        let mut rows = Vec::with_capacity(downloads.len());
        for (model_id, entry) in downloads.iter_mut() {
            let subtitle = entry
                .subtitle
                .get_or_insert_with(crate::ui::widgets::ProgressText::new)
                .clone();
            rows.push((model_id.clone(), subtitle, entry.paused));
        }
        rows
    }
}
