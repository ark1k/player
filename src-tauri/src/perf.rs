//! 背景資源管理（省電模式的核心）。
//!
//! 原則：
//! - 前景時一切正常；一旦視窗最小化 / 隱藏 / 移到系統匣，
//!   或使用者開啟「省電/背景模式」，就立即降級：
//!   * 停止所有每秒輪詢，只保留一個低頻計時器（預設 5 秒，
//!     只做檔案監看 debounce 與資源讀數）；
//!   * Discord 最多每 15 秒更新一次，且只在曲目/狀態改變時送；
//!   * 不再抽取封面主色、不再跑背景漂移/模糊動畫；
//!   * 暫停時 AudioContext 掛起（suspend），不佔用音訊執行緒。
//! - 單一實例：第二個實例啟動時只會喚醒已有的視窗，不會多開進程。

use serde::Serialize;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use sysinfo::{CpuRefreshKind, MemoryRefreshKind, ProcessRefreshKind, ProcessesToUpdate, RefreshKind, System};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PowerMode {
    /// 前景：正常更新（歌詞/進度即時，頻譜 ~30fps）。
    Foreground,
    /// 背景：節流更新（歌詞/進度 1 秒，Discord ≤15 秒，頻譜停）。
    Background,
}

pub struct PerfState {
    pub power_saving: AtomicBool,
    pub background: Arc<AtomicBool>,
    pub spectrum_in_background: AtomicBool,
    pub low_update_in_background: AtomicBool,
    pub pause_animations_when_idle: AtomicBool,
    /// 背景時 Discord 最後送出時間（秒），節流用。
    pub last_discord_sent: AtomicU64,
    sys: Mutex<System>,
}

impl Default for PerfState {
    fn default() -> Self {
        Self {
            power_saving: AtomicBool::new(true),
            background: Arc::new(AtomicBool::new(false)),
            spectrum_in_background: AtomicBool::new(false),
            low_update_in_background: AtomicBool::new(true),
            pause_animations_when_idle: AtomicBool::new(true),
            last_discord_sent: AtomicU64::new(0),
            sys: Mutex::new(System::new_with_specifics(
                RefreshKind::new()
                    .with_cpu(CpuRefreshKind::everything())
                    .with_memory(MemoryRefreshKind::everything()),
            )),
        }
    }
}

impl PerfState {
    pub fn mode(&self) -> PowerMode {
        if self.background.load(Ordering::Relaxed) && self.power_saving.load(Ordering::Relaxed) {
            PowerMode::Background
        } else {
            PowerMode::Foreground
        }
    }

    pub fn set_background(&self, background: bool) {
        self.background.store(background, Ordering::Relaxed);
    }

    /// 背景時歌詞/進度更新間隔（毫秒）：前景 100ms 級即時，
    /// 背景 1000ms；若關閉「後台降低更新頻率」則維持前景間隔。
    pub fn update_interval_ms(&self) -> u64 {
        match self.mode() {
            PowerMode::Background if self.low_update_in_background.load(Ordering::Relaxed) => 1000,
            _ => 100,
        }
    }

    /// 背景時是否可以畫頻譜：預設不可（除非使用者明確開啟）。
    pub fn spectrum_allowed(&self) -> bool {
        match self.mode() {
            PowerMode::Background => self.spectrum_in_background.load(Ordering::Relaxed),
            PowerMode::Foreground => true,
        }
    }

    /// Discord 補送間隔參考值。切歌 / 暫停 / 續播即時送出，
    /// 唔受背景模式節流（前端隱藏時即刻送，唔等計時器）。
    pub fn discord_throttle_secs(&self) -> u64 {
        match self.mode() {
            PowerMode::Background => 15,
            PowerMode::Foreground => 5,
        }
    }

    pub fn record_discord_sent(&self, now: u64) {
        self.last_discord_sent.store(now, Ordering::Relaxed);
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ResourceUsage {
    /// 本進程 CPU 使用率（%），sysinfo 取樣值。
    pub cpu_percent: f32,
    /// 本進程記憶體（MB）。
    pub memory_mb: f64,
    /// 系統總記憶體（MB）與已用（MB），供前端顯示。
    pub system_total_mb: u64,
    pub system_used_mb: u64,
    pub mode: PowerMode,
    /// 背景時活躍計時器數量（應為 1 個低頻計時器）。
    pub active_timers: u32,
}

impl PerfState {
    pub fn resource_usage(&self) -> ResourceUsage {
        let mut sys = self.sys.lock().unwrap_or_else(|e| e.into_inner());
        let pid = sysinfo::get_current_pid().unwrap_or(sysinfo::Pid::from_u32(0));
        // v1.0.22 效能 1：淨刷新本進程，唔再 refresh_cpu_all +
        // 全系統記憶體——讀數淨係顯示本程式 CPU / 記憶體，
        // 全系統刷新係白做。系統總記憶體啟動時已讀，唔會變。
        sys.refresh_memory();
        sys.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[pid]),
            true,
            ProcessRefreshKind::new().with_cpu().with_memory(),
        );
        let (cpu, mem_mb) = sys
            .process(pid)
            .map(|p| (p.cpu_usage(), p.memory() as f64 / 1024.0 / 1024.0))
            .unwrap_or((0.0, 0.0));
        ResourceUsage {
            cpu_percent: cpu,
            memory_mb: mem_mb,
            system_total_mb: sys.total_memory() / 1024 / 1024,
            system_used_mb: sys.used_memory() / 1024 / 1024,
            mode: self.mode(),
            active_timers: match self.mode() {
                PowerMode::Background => 1,
                PowerMode::Foreground => 3,
            },
        }
    }
}
