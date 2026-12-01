//! Unified Watermarked Residency Manager and Host-Memory Admission.
//! Adapted from Whiplash-NVIDIA (GPL-3.0-or-later):
//! Replaces scattered ad-hoc VRAM and host-commit thresholds with a single
//! hysteresis-stabilized 4-tier state machine (`Green` / `Yellow` / `Orange` /
//! `Red`) and a cheapest-first reclamation cascade.
use std::sync::{Mutex, OnceLock};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

const MIB: u64 = 1 << 20;
const GIB: u64 = 1 << 30;

/// Four-tier hysteresis-stabilized residency pressure state.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ResidencyTier {
    Green = 0,
    Yellow = 1,
    Orange = 2,
    Red = 3,
}

impl ResidencyTier {
    #[inline]
    fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Green,
            1 => Self::Yellow,
            2 => Self::Orange,
            _ => Self::Red,
        }
    }

    #[inline]
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Green => "Green",
            Self::Yellow => "Yellow",
            Self::Orange => "Orange",
            Self::Red => "Red",
        }
    }
}

/// Unified once-per-tick snapshot of local VRAM, shared memory, host commit,
/// and active hysteresis tiers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ResidencySnapshot {
    pub(crate) vram_budget: u64,
    pub(crate) vram_used: u64,
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) shared_budget: u64,
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) shared_used: u64,
    pub(crate) avail_phys: u64,
    pub(crate) avail_commit: u64,
    pub(crate) vram_tier: ResidencyTier,
    pub(crate) commit_tier: ResidencyTier,
    pub(crate) tier: ResidencyTier,
    pub(crate) emergency: bool,
}

/// Pure cascade action plan derived from a [`ResidencySnapshot`] so every
/// threshold and escalation step is directly unit-testable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CascadePlan {
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) aggressive_tile_heaps: bool,
    pub(crate) trim_host_pools: bool,
    pub(crate) trim_bar_pool: bool,
    pub(crate) evict_windows_goal: u64,
    pub(crate) evict_windows_idle_ms: u64,
    pub(crate) sparse_mip_target_first: Option<u32>,
    pub(crate) sparse_mip_goal: u64,
    pub(crate) sparse_mip_idle_ms: u64,
}

static PRESSURED: AtomicBool = AtomicBool::new(false);
static HEADROOM: AtomicU64 = AtomicU64::new(u64::MAX);
static VRAM_TIER: AtomicU8 = AtomicU8::new(ResidencyTier::Green as u8);
static COMMIT_TIER: AtomicU8 = AtomicU8::new(ResidencyTier::Green as u8);
static OVERALL_TIER: AtomicU8 = AtomicU8::new(ResidencyTier::Green as u8);
static TRANSITIONS: AtomicU64 = AtomicU64::new(0);

/// Cumulative bytes reclaimed since launch per cascade stage:
/// 0: empty 64 MiB tile heaps returned to DXGI
/// 1: sparse texture top mips demoted via `NULL` tiles
/// 2: whole textures evicted (last resort)
static RECLAIMED: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
static LAST_SNAPSHOT: Mutex<Option<ResidencySnapshot>> = Mutex::new(None);

fn memory_status() -> Option<MEMORYSTATUSEX> {
    // SAFETY: the API initializes the fields of a correctly sized structure.
    let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    (unsafe { GlobalMemoryStatusEx(&mut status) } != 0).then_some(status)
}

// The texture sweep may run for seconds inside a single submitted frame.
static NEXT_COMMIT_SAMPLE: AtomicU64 = AtomicU64::new(0);
static AVAILABLE_COMMIT: AtomicU64 = AtomicU64::new(u64::MAX);
static RETRY_UPLOAD_AT: AtomicU64 = AtomicU64::new(0);

pub(crate) fn allocation_error(error: &windows::core::Error) {
    if error.code() == windows::Win32::Foundation::E_OUTOFMEMORY {
        RETRY_UPLOAD_AT.fetch_max(crate::host::coarse_ms().saturating_add(500), Ordering::Relaxed);
        OUT_OF_MEMORY.set(true);
    }
}

thread_local! {
    static STAGING_DEFERRED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static OUT_OF_MEMORY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(crate) fn take_out_of_memory() -> bool {
    OUT_OF_MEMORY.replace(false)
}

pub(crate) fn note_staging_deferred() {
    STAGING_DEFERRED.set(true);
}

pub(crate) fn take_staging_deferred() -> bool {
    STAGING_DEFERRED.replace(false)
}

pub(crate) fn upload_refused() -> bool {
    crate::host::coarse_ms() < RETRY_UPLOAD_AT.load(Ordering::Relaxed)
}

fn sample_commit(now: u64) -> u64 {
    let next = NEXT_COMMIT_SAMPLE.load(Ordering::Relaxed);
    if now >= next
        && NEXT_COMMIT_SAMPLE
            .compare_exchange(next, now.saturating_add(32), Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
        && let Some(status) = memory_status()
    {
        AVAILABLE_COMMIT.store(status.ullAvailPageFile, Ordering::Relaxed);
    }
    AVAILABLE_COMMIT.load(Ordering::Relaxed)
}

fn has_upload_reserve(commit: u64, bake: bool) -> bool {
    // Keep a protective floor against Rust/game OOM aborts without starving
    // bindless world textures or one-shot ped decoration bakes when steady-state
    // commit headroom sits in the 1-4 GiB range on 32 GiB hosts.
    commit >= if bake { 256 * MIB } else { 512 * MIB }
}

fn has_growth_reserve(commit: u64, bake: bool) -> bool {
    // Growing a fresh 64 MiB upload block for speculative bindless prefetch
    // requires more headroom than reusing slices already committed inside the
    // staging pool.
    commit >= if bake { 256 * MIB } else { 1024 * MIB }
}

/// Leave commit for game allocations and submissions already in flight while
/// still letting bindless textures and one-shot material bakes upload.
pub(crate) fn admit_texture_pass(bake: bool) -> bool {
    let now = crate::host::coarse_ms();
    if now < RETRY_UPLOAD_AT.load(Ordering::Relaxed) {
        return false;
    }
    has_upload_reserve(sample_commit(now), bake)
}

/// Whether the staging allocator may commit a brand-new OS upload buffer
/// (reusing existing free ranges in already-committed pool blocks stays open
/// whenever `admit_texture_pass` is true).
pub(crate) fn allow_staging_growth(bake: bool) -> bool {
    let now = crate::host::coarse_ms();
    if now < RETRY_UPLOAD_AT.load(Ordering::Relaxed) {
        return false;
    }
    has_growth_reserve(sample_commit(now), bake)
}

pub(crate) fn limited_host_ram() -> bool {
    static LIMITED: OnceLock<bool> = OnceLock::new();
    *LIMITED.get_or_init(|| memory_status().is_some_and(|s| s.ullTotalPhys <= 32 * GIB))
}

/// Hysteresis-stabilized VRAM tier transition:
/// - Enter `Yellow >= 78%`, exit `< 74%`
/// - Enter `Orange >= 86%`, exit `< 82%`
/// - Enter `Red    >= 92%`, exit `< 88%`
pub(crate) fn next_vram_tier(was: ResidencyTier, budget: u64, used: u64) -> ResidencyTier {
    if budget == 0 {
        return ResidencyTier::Green;
    }
    let pct_x10 = (u128::from(used) * 1000 / u128::from(budget)).min(u128::from(u64::MAX)) as u64;
    let enter = if pct_x10 >= 920 {
        ResidencyTier::Red
    } else if pct_x10 >= 860 {
        ResidencyTier::Orange
    } else if pct_x10 >= 780 {
        ResidencyTier::Yellow
    } else {
        ResidencyTier::Green
    };
    if enter >= was {
        return enter;
    }
    let exit_floor = if pct_x10 >= 880 {
        ResidencyTier::Red
    } else if pct_x10 >= 820 {
        ResidencyTier::Orange
    } else if pct_x10 >= 740 {
        ResidencyTier::Yellow
    } else {
        ResidencyTier::Green
    };
    was.min(exit_floor)
}

/// Hysteresis-stabilized host physical + commit tier transition:
/// - Enter `Yellow`: `commit <= 4 GiB || physical <= 3 GiB`
///   Exit: `commit >= 6 GiB && physical >= 4.5 GiB`
/// - Enter `Orange`: `commit < 1.5 GiB || physical < 1.5 GiB`
///   Exit: `commit >= 2.25 GiB && physical >= 2.5 GiB`
/// - Enter `Red`: `commit < 512 MiB || upload_refused`, exit: `commit >= 1 GiB && !upload_refused`
pub(crate) fn next_commit_tier(
    was: ResidencyTier,
    physical: u64,
    commit: u64,
    refused: bool,
) -> ResidencyTier {
    if refused {
        return ResidencyTier::Red;
    }
    let enter = if commit < 512 * MIB {
        ResidencyTier::Red
    } else if commit < 1536 * MIB || physical < 1536 * MIB {
        ResidencyTier::Orange
    } else if commit <= 4 * GIB || physical <= 3 * GIB {
        ResidencyTier::Yellow
    } else {
        ResidencyTier::Green
    };
    if enter >= was {
        return enter;
    }
    let exit_floor = if commit < 1024 * MIB {
        ResidencyTier::Red
    } else if commit < 2304 * MIB || physical < 2560 * MIB {
        ResidencyTier::Orange
    } else if commit < 6 * GIB || physical < 4608 * MIB {
        ResidencyTier::Yellow
    } else {
        ResidencyTier::Green
    };
    was.min(exit_floor)
}

/// Computes the cheapest-first reclamation cascade plan for `snap`.
pub(crate) fn plan_cascade(snap: ResidencySnapshot) -> CascadePlan {
    let vram_high = snap.vram_tier >= ResidencyTier::Orange;
    let vram_red = snap.vram_tier == ResidencyTier::Red;
    let commit_high = snap.commit_tier >= ResidencyTier::Orange || snap.emergency;
    let commit_red = snap.commit_tier == ResidencyTier::Red || snap.emergency;

    let (vram_win_goal, vram_win_idle) = if vram_red {
        let soft = snap.vram_budget / 100 * 82;
        (snap.vram_used.saturating_sub(soft).clamp(128 * MIB, 512 * MIB), 1_000)
    } else if vram_high {
        let soft = snap.vram_budget / 100 * 84;
        (snap.vram_used.saturating_sub(soft).clamp(64 * MIB, 256 * MIB), 3_000)
    } else {
        (0, 15_000)
    };
    let (commit_win_goal, commit_win_idle) = if snap.emergency {
        ((1024 * MIB).saturating_sub(snap.avail_commit).clamp(128 * MIB, 512 * MIB), 1_000)
    } else if commit_red {
        ((1024 * MIB).saturating_sub(snap.avail_commit).clamp(128 * MIB, 512 * MIB), 2_000)
    } else if commit_high {
        let eff = snap.avail_commit.min(snap.avail_phys);
        ((2048 * MIB).saturating_sub(eff).clamp(64 * MIB, 256 * MIB), 5_000)
    } else {
        (0, 15_000)
    };
    let evict_windows_goal = vram_win_goal.max(commit_win_goal);
    let evict_windows_idle_ms = match (vram_win_goal > 0, commit_win_goal > 0) {
        (true, true) => vram_win_idle.min(commit_win_idle),
        (true, false) => vram_win_idle,
        (false, true) => commit_win_idle,
        (false, false) => 15_000,
    };

    let (vram_mip_first, vram_mip_goal, vram_mip_idle) = if vram_red {
        let soft = snap.vram_budget / 100 * 82;
        (Some(2), snap.vram_used.saturating_sub(soft).max(256 * MIB), 1_000)
    } else if vram_high {
        let soft = snap.vram_budget / 100 * 84;
        (Some(1), snap.vram_used.saturating_sub(soft).max(128 * MIB), 3_000)
    } else {
        (None, 0, 10_000)
    };
    let (commit_mip_first, commit_mip_goal, commit_mip_idle) = if snap.emergency {
        (Some(2), (1024 * MIB).saturating_sub(snap.avail_commit).max(256 * MIB), 1_500)
    } else if commit_red {
        (Some(1), (1024 * MIB).saturating_sub(snap.avail_commit).clamp(128 * MIB, 512 * MIB), 3_000)
    } else {
        (None, 0, 10_000)
    };
    let sparse_mip_target_first = vram_mip_first.max(commit_mip_first);
    let sparse_mip_goal = vram_mip_goal.max(commit_mip_goal);
    let sparse_mip_idle_ms = match (vram_mip_first.is_some(), commit_mip_first.is_some()) {
        (true, true) => vram_mip_idle.min(commit_mip_idle),
        (true, false) => vram_mip_idle,
        (false, true) => commit_mip_idle,
        (false, false) => 10_000,
    };

    CascadePlan {
        aggressive_tile_heaps: vram_high || commit_high,
        trim_host_pools: snap.commit_tier >= ResidencyTier::Yellow || snap.emergency,
        trim_bar_pool: vram_high || commit_high,
        evict_windows_goal,
        evict_windows_idle_ms,
        sparse_mip_target_first,
        sparse_mip_goal,
        sparse_mip_idle_ms,
    }
}

/// Stage 3 (last resort) whole-texture eviction budget driven by OS commit
/// pressure (`commit_tier == Red` or `emergency`) after earlier stages have
/// already reclaimed `pre_reclaimed_bytes`.
pub(crate) fn commit_whole_eviction(
    snap: ResidencySnapshot,
    pre_reclaimed_bytes: u64,
) -> Option<(u64, u64)> {
    let (idle_ms, raw_goal) = if snap.emergency {
        (1_500, (1024 * MIB).saturating_sub(snap.avail_commit).clamp(256 * MIB, 512 * MIB))
    } else if snap.commit_tier == ResidencyTier::Red && snap.avail_commit < 768 * MIB {
        (5_000, (768 * MIB).saturating_sub(snap.avail_commit).clamp(128 * MIB, 256 * MIB))
    } else {
        return None;
    };
    let remaining = raw_goal.saturating_sub(pre_reclaimed_bytes);
    (remaining > 0).then_some((idle_ms, remaining))
}

fn commit_room_ok(avail_commit: u64, refused: bool) -> bool {
    !refused && avail_commit >= 512 * MIB
}

/// Whether OS commit has enough headroom (`>= 512 MiB` and no active OOM
/// backoff) for `resource::room()` to admit new texture/tile heap growth.
pub(crate) fn commit_has_room() -> bool {
    let now = crate::host::coarse_ms();
    commit_room_ok(sample_commit(now), now < RETRY_UPLOAD_AT.load(Ordering::Relaxed))
}

/// Current hysteresis-stabilized local VRAM pressure tier.
#[inline]
pub(crate) fn vram_tier() -> ResidencyTier {
    ResidencyTier::from_u8(VRAM_TIER.load(Ordering::Relaxed))
}

/// Current hysteresis-stabilized host RAM/commit pressure tier.
#[inline]
pub(crate) fn commit_tier() -> ResidencyTier {
    ResidencyTier::from_u8(COMMIT_TIER.load(Ordering::Relaxed))
}

/// Current combined residency tier (`max(vram_tier, commit_tier)`).
#[inline]
pub(crate) fn tier() -> ResidencyTier {
    ResidencyTier::from_u8(OVERALL_TIER.load(Ordering::Relaxed))
}

/// Whether sparse `waiting` textures may retry mapping tiles without fighting
/// active `demote_sparse_mips` reclamation (which runs only at `vram >= Orange`
/// or `commit >= Red`).
#[inline]
pub(crate) fn can_retry_sparse() -> bool {
    vram_tier() < ResidencyTier::Orange && commit_tier() < ResidencyTier::Red
}

/// Updates the residency snapshot + tiers without running reclamation side effects.
pub(crate) fn sample_and_update(vram: Option<[u64; 4]>) -> ResidencySnapshot {
    let status = memory_status();
    let (avail_phys, avail_commit) = match status {
        Some(s) => {
            AVAILABLE_COMMIT.store(s.ullAvailPageFile, Ordering::Relaxed);
            HEADROOM.store(s.ullAvailPhys.min(s.ullAvailPageFile), Ordering::Relaxed);
            (s.ullAvailPhys, s.ullAvailPageFile)
        }
        None => {
            let c = AVAILABLE_COMMIT.load(Ordering::Relaxed);
            (HEADROOM.load(Ordering::Relaxed), c)
        }
    };
    let [vram_budget, vram_used, shared_budget, shared_used] = vram.unwrap_or([0; 4]);
    let refused = upload_refused();
    let emergency = refused || avail_commit <= 128 * MIB;

    let prev_vram = vram_tier();
    let prev_commit = commit_tier();
    let prev_overall = ResidencyTier::from_u8(OVERALL_TIER.load(Ordering::Relaxed));

    let next_vram = next_vram_tier(prev_vram, vram_budget, vram_used);
    let next_commit = next_commit_tier(prev_commit, avail_phys, avail_commit, refused);
    let next_overall = next_vram.max(next_commit);

    VRAM_TIER.store(next_vram as u8, Ordering::Relaxed);
    COMMIT_TIER.store(next_commit as u8, Ordering::Relaxed);
    OVERALL_TIER.store(next_overall as u8, Ordering::Relaxed);

    let was_pressured = PRESSURED.swap(next_commit >= ResidencyTier::Yellow, Ordering::Relaxed);
    let now_pressured = next_commit >= ResidencyTier::Yellow;
    if now_pressured != was_pressured {
        if now_pressured {
            tracing::warn!(
                pid = std::process::id(),
                frame = crate::frame::current(),
                physical_free_mib = avail_phys >> 20,
                available_commit_mib = avail_commit >> 20,
                buffer_mirror_span_mib = crate::shadow::live_span_bytes() >> 20,
                texture_staging_mib = crate::texture::live_staging_bytes() >> 20,
                spare_scratch_mib = crate::host::ALIVE[4].load(Ordering::Relaxed) >> 20,
                game_filled_gpu_texture_mib = crate::resource::KINDS[1].load(Ordering::Relaxed) >> 20,
                "host memory pressure: limiting texture prefetch and idle upload storage"
            );
        } else {
            tracing::info!(
                physical_free_mib = avail_phys >> 20,
                available_commit_mib = avail_commit >> 20,
                "host memory pressure cleared"
            );
        }
    }

    if next_overall != prev_overall || next_vram != prev_vram || next_commit != prev_commit {
        TRANSITIONS.fetch_add(1, Ordering::Relaxed);
        let pct = if vram_budget > 0 {
            vram_used as f64 * 100.0 / vram_budget as f64
        } else {
            0.0
        };
        let escalated = next_overall > prev_overall
            || (next_overall == prev_overall && (next_vram > prev_vram || next_commit > prev_commit));
        if escalated {
            tracing::warn!(
                frame = crate::frame::current(),
                from = prev_overall.as_str(),
                to = next_overall.as_str(),
                vram_tier = next_vram.as_str(),
                vram_used_mb = vram_used >> 20,
                vram_budget_mb = vram_budget >> 20,
                vram_pct = format_args!("{pct:.1}%"),
                commit_tier = next_commit.as_str(),
                commit_free_mb = avail_commit >> 20,
                "residency tier escalated"
            );
        } else {
            tracing::info!(
                frame = crate::frame::current(),
                from = prev_overall.as_str(),
                to = next_overall.as_str(),
                vram_tier = next_vram.as_str(),
                vram_used_mb = vram_used >> 20,
                vram_budget_mb = vram_budget >> 20,
                vram_pct = format_args!("{pct:.1}%"),
                commit_tier = next_commit.as_str(),
                commit_free_mb = avail_commit >> 20,
                "residency tier recovered"
            );
        }
    }

    let snap = ResidencySnapshot {
        vram_budget,
        vram_used,
        shared_budget,
        shared_used,
        avail_phys,
        avail_commit,
        vram_tier: next_vram,
        commit_tier: next_commit,
        tier: next_overall,
        emergency,
    };
    *LAST_SNAPSHOT.lock().unwrap_or_else(|e| e.into_inner()) = Some(snap);
    snap
}

/// Unified once-per-second tick called from `host::sweep()`. Samples DXGI VRAM
/// and OS commit once, updates hysteresis tiers, and executes the 4-stage
/// cheapest-first reclamation cascade.
pub(crate) fn tick(vram: Option<[u64; 4]>) -> ResidencySnapshot {
    let snap = sample_and_update(vram);
    let plan = plan_cascade(snap);

    // Stage 0 (0 visual cost): reclaim completed tiles & trim empty pool slabs.
    let heaps_freed = crate::pool::room_for_tier(vram, snap.vram_tier, snap.commit_tier, snap.emergency);
    if heaps_freed > 0 {
        RECLAIMED[0].fetch_add(heaps_freed, Ordering::Relaxed);
    }
    crate::shadow::flush_sparse_retries();

    // Stage 1 (0 visual cost): trim host pools and idle shadows/staging/pipelines.
    if plan.trim_host_pools {
        crate::host::trim_host_pools(snap.commit_tier, snap.emergency);
    }
    if plan.trim_bar_pool {
        crate::pool::trim_bar_windows();
    }
    let mut sparse_evicted = 0u64;
    if plan.evict_windows_goal > 0 {
        let bar_evicted = crate::shadow::evict_cold_bar_windows_with_idle(plan.evict_windows_goal, plan.evict_windows_idle_ms);
        let remaining_goal = plan.evict_windows_goal.saturating_sub(bar_evicted);
        if remaining_goal > 0 {
            sparse_evicted = crate::shadow::evict_cold_sparse_windows_with_idle(remaining_goal, plan.evict_windows_idle_ms);
            if sparse_evicted > 0 {
                RECLAIMED[0].fetch_add(sparse_evicted, Ordering::Relaxed);
            }
        }
    }
    crate::pipeline::trim_library();
    crate::shadow::let_go_idle();
    crate::texture::let_go_idle();
    if snap.emergency {
        let _ = crate::resource::evict_idle_pc_textures(1_500, 512 * MIB);
    } else if snap.commit_tier >= ResidencyTier::Red {
        let _ = crate::resource::evict_idle_pc_textures(2_000, 512 * MIB);
    } else if snap.commit_tier >= ResidencyTier::Orange {
        let _ = crate::resource::evict_idle_pc_textures(5_000, 256 * MIB);
    }

    // Stage 2 (near-0 visual cost): Active Sparse Texture Mip-Demotion (`NULL` tiles).
    let mut stage2_demoted = 0u64;
    if let Some(target_first) = plan.sparse_mip_target_first {
        let goal = plan.sparse_mip_goal.saturating_sub(heaps_freed);
        if goal > 0 {
            stage2_demoted = crate::resource::demote_sparse_mips(target_first, goal, plan.sparse_mip_idle_ms);
            if stage2_demoted > 0 {
                RECLAIMED[1].fetch_add(stage2_demoted, Ordering::Relaxed);
            }
        }
    }

    // Stage 3 (last resort): Whole-texture eviction only for remaining over-target bytes.
    let pre_reclaimed = heaps_freed.saturating_add(sparse_evicted).saturating_add(stage2_demoted);
    let commit_whole = commit_whole_eviction(snap, pre_reclaimed);
    let whole_evicted = crate::resource::evict_idle_whole(vram, pre_reclaimed, commit_whole);
    if whole_evicted > 0 {
        RECLAIMED[2].fetch_add(whole_evicted, Ordering::Relaxed);
    }

    snap
}

/// Unified 5-second `residency:` telemetry line logged alongside `vram budget:`.
pub(crate) fn report(vram: Option<[u64; 4]>) {
    let snap = *LAST_SNAPSHOT.lock().unwrap_or_else(|e| e.into_inner());
    let [budget, used, _, _] = vram.unwrap_or_else(|| {
        snap.map_or([0; 4], |s| [s.vram_budget, s.vram_used, s.shared_budget, s.shared_used])
    });
    let pct = if budget > 0 { used as f64 * 100.0 / budget as f64 } else { 0.0 };
    let phys_free_mb = snap.map_or(0, |s| s.avail_phys >> 20);
    let commit_free_mb = snap.map_or_else(
        || AVAILABLE_COMMIT.load(Ordering::Relaxed) >> 20,
        |s| s.avail_commit >> 20,
    );
    let [heaps, sparse_mip, whole_tex] =
        [0, 1, 2].map(|i| RECLAIMED[i].load(Ordering::Relaxed) >> 20);
    let transitions = TRANSITIONS.load(Ordering::Relaxed);
    tracing::info!(
        "residency: tier={} (vram={} {:.1}% [{} / {} MB], phys={} MB free, commit={} {} MB free, transitions={}); \
         dxgi-heaps-freed={} MB; evicted/demoted since start: sparse-mip={} MB, whole-tex={} MB",
        tier().as_str(),
        vram_tier().as_str(),
        pct,
        used >> 20,
        budget >> 20,
        phys_free_mb,
        commit_tier().as_str(),
        commit_free_mb,
        transitions,
        heaps,
        sparse_mip,
        whole_tex,
    );
}

pub(crate) fn headroom() -> Option<u64> {
    let bytes = HEADROOM.load(Ordering::Relaxed);
    (bytes != u64::MAX).then_some(bytes)
}

pub(crate) fn pressured() -> bool {
    PRESSURED.load(Ordering::Relaxed)
}

/// True when OS commit headroom is critically low (< 1.5 GiB) or an allocation
/// just failed with `E_OUTOFMEMORY`, requiring emergency throttling.
pub(crate) fn critical_commit() -> bool {
    let now = crate::host::coarse_ms();
    now < RETRY_UPLOAD_AT.load(Ordering::Relaxed) || sample_commit(now) < 1536 * MIB
}

/// True when OS commit headroom is below 512 MiB or an allocation recently
/// failed with `E_OUTOFMEMORY`.
pub(crate) fn very_low_commit() -> bool {
    let now = crate::host::coarse_ms();
    now < RETRY_UPLOAD_AT.load(Ordering::Relaxed) || sample_commit(now) < 512 * MIB
}

/// True when OS commit headroom has hit the emergency floor (`<= 128 MiB`) or
/// an allocation recently failed with `E_OUTOFMEMORY`.
pub(crate) fn emergency_commit() -> bool {
    let now = crate::host::coarse_ms();
    now < RETRY_UPLOAD_AT.load(Ordering::Relaxed) || sample_commit(now) <= 128 * MIB
}

/// A soft per-frame admission limit. A single texture can cross it. The
/// queue retains unserved slots so they can be retried on later frames.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn prefetch_limit(bytes: u64, pressure: bool, critical: bool, limited: bool, staging: u64) -> u64 {
    if critical {
        bytes.min(16 << 20)
    } else if pressure || (limited && staging >= GIB) {
        bytes.min(64 << 20)
    } else {
        bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bake_and_lookahead_leave_room_for_live_game_allocations() {
        for (commit, bake, lookahead, growth) in [
            (128 * MIB, false, false, false),
            (256 * MIB, true, false, false),
            (512 * MIB, true, true, false),
            (768 * MIB, true, true, false),
            (1024 * MIB, true, true, true),
        ] {
            assert_eq!(has_upload_reserve(commit, true), bake);
            assert_eq!(has_upload_reserve(commit, false), lookahead);
            assert_eq!(has_growth_reserve(commit, false), growth);
        }
    }

    #[test]
    fn vram_tier_hysteresis_escalates_and_recovers_without_oscillation() {
        use ResidencyTier::*;
        let b = 8 * GIB;
        let pct = |p: u64| (b * p).div_ceil(100);

        assert_eq!(next_vram_tier(Green, b, pct(77)), Green);
        assert_eq!(next_vram_tier(Green, b, pct(78)), Yellow);
        assert_eq!(next_vram_tier(Yellow, b, pct(76)), Yellow);
        assert_eq!(next_vram_tier(Yellow, b, pct(74)), Yellow);
        assert_eq!(next_vram_tier(Yellow, b, pct(73)), Green);

        assert_eq!(next_vram_tier(Yellow, b, pct(85)), Yellow);
        assert_eq!(next_vram_tier(Yellow, b, pct(86)), Orange);
        assert_eq!(next_vram_tier(Orange, b, pct(84)), Orange);
        assert_eq!(next_vram_tier(Orange, b, pct(82)), Orange);
        assert_eq!(next_vram_tier(Orange, b, pct(81)), Yellow);

        assert_eq!(next_vram_tier(Orange, b, pct(91)), Orange);
        assert_eq!(next_vram_tier(Orange, b, pct(92)), Red);
        assert_eq!(next_vram_tier(Red, b, pct(90)), Red);
        assert_eq!(next_vram_tier(Red, b, pct(88)), Red);
        assert_eq!(next_vram_tier(Red, b, pct(87)), Orange);

        assert_eq!(next_vram_tier(Green, b, pct(95)), Red);
        assert_eq!(next_vram_tier(Red, b, pct(70)), Green);
        assert_eq!(next_vram_tier(Red, 0, 100), Green);
    }

    #[test]
    fn commit_tier_hysteresis_covers_both_physical_and_commit_and_oom() {
        use ResidencyTier::*;
        assert_eq!(next_commit_tier(Green, 5 * GIB, 16 * GIB, false), Green);
        assert_eq!(next_commit_tier(Green, 3 * GIB, 16 * GIB, false), Yellow);
        assert_eq!(next_commit_tier(Yellow, 4 * GIB, 16 * GIB, false), Yellow);
        assert_eq!(next_commit_tier(Yellow, 4608 * MIB, 6 * GIB, false), Green);
        assert_eq!(next_commit_tier(Green, 1500 * MIB, 16 * GIB, false), Orange);
        assert_eq!(next_commit_tier(Orange, 2 * GIB, 16 * GIB, false), Orange);
        assert_eq!(next_commit_tier(Orange, 2560 * MIB, 16 * GIB, false), Yellow);
        assert_eq!(next_commit_tier(Green, 0, 10 * GIB, false), Orange);
        assert_eq!(next_commit_tier(Orange, 0, 10 * GIB, false), Orange);
        assert_eq!(next_commit_tier(Green, 12 * GIB, 4 * GIB, false), Yellow);
        assert_eq!(next_commit_tier(Yellow, 6 * GIB, 5 * GIB, false), Yellow);
        assert_eq!(next_commit_tier(Yellow, 5 * GIB, 6 * GIB, false), Green);
        assert_eq!(next_commit_tier(Green, 5 * GIB, 5 * GIB, false), Green);

        assert_eq!(next_commit_tier(Yellow, 8 * GIB, 1500 * MIB, false), Orange);
        assert_eq!(next_commit_tier(Orange, 8 * GIB, 2000 * MIB, false), Orange);
        assert_eq!(next_commit_tier(Orange, 8 * GIB, 2400 * MIB, false), Yellow);
        assert_eq!(next_commit_tier(Orange, 8 * GIB, 400 * MIB, false), Red);
        assert_eq!(next_commit_tier(Red, 8 * GIB, 800 * MIB, false), Red);
        assert_eq!(next_commit_tier(Red, 8 * GIB, 1100 * MIB, false), Orange);

        assert_eq!(next_commit_tier(Green, 32 * GIB, 32 * GIB, true), Red);
    }

    #[test]
    fn cascade_plan_escalates_cheapest_first_by_tier() {
        use ResidencyTier::*;
        let make = |vram_tier, commit_tier, used_mb: u64| ResidencySnapshot {
            vram_budget: 8192 * MIB,
            vram_used: used_mb * MIB,
            shared_budget: 16384 * MIB,
            shared_used: 2048 * MIB,
            avail_phys: 16 * GIB,
            avail_commit: 16 * GIB,
            vram_tier,
            commit_tier,
            tier: vram_tier.max(commit_tier),
            emergency: false,
        };
        let green = plan_cascade(make(Green, Green, 5000));
        assert!(!green.aggressive_tile_heaps);
        assert!(!green.trim_host_pools);
        assert!(!green.trim_bar_pool);
        assert_eq!(green.evict_windows_goal, 0);
        assert_eq!(green.sparse_mip_target_first, None);

        let orange = plan_cascade(make(Orange, Green, 7200));
        assert!(orange.aggressive_tile_heaps);
        assert!(!orange.trim_host_pools);
        assert!(orange.trim_bar_pool);
        assert!(orange.evict_windows_goal >= 64 * MIB);
        assert_eq!(orange.sparse_mip_target_first, Some(1));
        assert_eq!(orange.sparse_mip_idle_ms, 3_000);

        let red = plan_cascade(make(Red, Yellow, 7800));
        assert!(red.aggressive_tile_heaps);
        assert!(red.trim_host_pools);
        assert!(red.trim_bar_pool);
        assert!(red.evict_windows_goal >= 128 * MIB);
        assert_eq!(red.sparse_mip_target_first, Some(2));
        assert_eq!(red.sparse_mip_idle_ms, 1_000);
    }

    #[test]
    fn cascade_plan_reclaims_wddm_commit_when_vram_is_green() {
        use ResidencyTier::*;
        let make = |commit_tier, avail_commit_mb: u64, emergency: bool| ResidencySnapshot {
            vram_budget: 24576 * MIB,
            vram_used: 12000 * MIB,
            shared_budget: 16384 * MIB,
            shared_used: 4000 * MIB,
            avail_phys: 2 * GIB,
            avail_commit: avail_commit_mb * MIB,
            vram_tier: Green,
            commit_tier,
            tier: commit_tier,
            emergency,
        };

        let yellow = plan_cascade(make(Yellow, 3000, false));
        assert!(!yellow.aggressive_tile_heaps);
        assert!(yellow.trim_host_pools);
        assert!(!yellow.trim_bar_pool);
        assert_eq!(yellow.evict_windows_goal, 0);
        assert_eq!(yellow.sparse_mip_target_first, None);

        let orange = plan_cascade(make(Orange, 1200, false));
        assert!(orange.aggressive_tile_heaps);
        assert!(orange.trim_host_pools);
        assert!(orange.trim_bar_pool);
        assert!(orange.evict_windows_goal >= 64 * MIB);
        assert_eq!(orange.evict_windows_idle_ms, 5_000);
        assert_eq!(orange.sparse_mip_target_first, None);

        let red = plan_cascade(make(Red, 300, false));
        assert!(red.aggressive_tile_heaps);
        assert!(red.trim_host_pools);
        assert!(red.trim_bar_pool);
        assert!(red.evict_windows_goal >= 128 * MIB);
        assert_eq!(red.evict_windows_idle_ms, 2_000);
        assert_eq!(red.sparse_mip_target_first, Some(1));
        assert!(red.sparse_mip_goal >= 128 * MIB);
        assert_eq!(red.sparse_mip_idle_ms, 3_000);

        let emg = plan_cascade(make(Red, 64, true));
        assert!(emg.aggressive_tile_heaps);
        assert!(emg.trim_bar_pool);
        assert_eq!(emg.evict_windows_idle_ms, 1_000);
        assert_eq!(emg.sparse_mip_target_first, Some(2));
        assert!(emg.sparse_mip_goal >= 256 * MIB);
        assert_eq!(emg.sparse_mip_idle_ms, 1_500);
    }

    #[test]
    fn commit_whole_eviction_targets_only_red_and_emergency_after_pre_reclaimed() {
        use ResidencyTier::*;
        let make = |commit_tier, avail_commit_mb: u64, emergency: bool| ResidencySnapshot {
            vram_budget: 24576 * MIB,
            vram_used: 12000 * MIB,
            shared_budget: 16384 * MIB,
            shared_used: 4000 * MIB,
            avail_phys: 2 * GIB,
            avail_commit: avail_commit_mb * MIB,
            vram_tier: Green,
            commit_tier,
            tier: commit_tier,
            emergency,
        };
        assert_eq!(commit_whole_eviction(make(Green, 8192, false), 0), None);
        assert_eq!(commit_whole_eviction(make(Orange, 1000, false), 0), None);
        assert_eq!(commit_whole_eviction(make(Red, 800, false), 0), None);
        assert_eq!(commit_whole_eviction(make(Red, 300, false), 0), Some((5_000, 256 * MIB)));
        assert_eq!(
            commit_whole_eviction(make(Red, 300, false), 200 * MIB),
            Some((5_000, 56 * MIB))
        );
        assert_eq!(commit_whole_eviction(make(Red, 300, false), 256 * MIB), None);
        assert_eq!(commit_whole_eviction(make(Red, 64, true), 0), Some((1_500, 512 * MIB)));
        assert_eq!(
            commit_whole_eviction(make(Red, 64, true), 128 * MIB),
            Some((1_500, 384 * MIB))
        );
    }

    #[test]
    fn commit_room_ok_enforces_512_mib_floor_and_oom_backoff() {
        assert!(!commit_room_ok(511 * MIB, false));
        assert!(commit_room_ok(512 * MIB, false));
        assert!(!commit_room_ok(4 * GIB, true));
    }

    #[test]
    fn prefetch_respects_existing_budgets_and_resumes_after_recovery() {
        assert_eq!(prefetch_limit(512 << 20, false, false, true, GIB), 64 << 20);
        assert_eq!(prefetch_limit(512 << 20, false, false, true, GIB - 1), 512 << 20);
        assert_eq!(prefetch_limit(512 << 20, false, false, false, 2 * GIB), 512 << 20);
        assert_eq!(prefetch_limit(0, true, true, false, 0), 0);
        assert_eq!(prefetch_limit(8 << 20, true, true, false, 0), 8 << 20);
        assert_eq!(prefetch_limit(512 << 20, true, false, false, 0), 64 << 20);
        assert_eq!(prefetch_limit(512 << 20, true, true, false, 0), 16 << 20);
        assert_eq!(prefetch_limit(192 << 20, false, false, false, 0), 192 << 20);
    }
}
