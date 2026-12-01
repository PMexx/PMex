//! Host memory for the textures the title fills, and for their staging
//! buffers, cut from blocks made once.
//!
//! Each such texture had an allocation of its own and its staging buffer
//! another. On an RX 7900 XTX an allocation takes about 310 microseconds
//! whatever its size, on one thread (`texture::allocation_costs`), and a
//! texture cut from a block 6: the pass that makes the textures shaders
//! pick by index (`draw.rs` `heap_textures`) got through 350-500 of the
//! 24,000 queued when the world loads in each of its 250 ms turns, some
//! forty seconds of a world without its textures.
//! `VICTORY_TEXTURE_POOL=0` makes every one an allocation of its own again.
//!
//! A piece given back is used again only two seconds later (nothing the card
//! was told before that is still running: Windows resets a card that takes
//! that long over one submission), and by then no list names it (the owners' rule, as for allocations of their own): a
//! texture's piece comes back when the last reference to the host texture
//! goes (an object of ours the texture holds says so), a staging buffer's
//! when the last list that recorded its copy is reset.

use std::collections::{BTreeMap, VecDeque};
use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::{GUID, HRESULT, IUnknown, Interface};

/// Bytes of a block; pieces of more than half of one are not pooled (with
/// blocks made ahead, [`ahead`]: of more than one).
const BLOCK: u64 = 64 << 20;
/// Blocks with nothing in them that are kept.
const SPARE: usize = 2;
/// The same while the card has room ([`room`]): 4 GiB of them.
const SPARE_KEPT: usize = 64;
/// The same of blocks of staging buffers, which are the PC's memory: run
/// crash-1 held 5.2 GB of them.
const STAGING_KEPT: usize = 8;
/// How many are kept now.
static SPARES: AtomicUsize = AtomicUsize::new(SPARE);

fn tex_spare_limit(
    limit: usize,
    vram_tier: crate::residency::ResidencyTier,
    commit_tier: crate::residency::ResidencyTier,
    emergency: bool,
) -> usize {
    use crate::residency::ResidencyTier;
    if vram_tier >= ResidencyTier::Orange || commit_tier >= ResidencyTier::Orange || emergency {
        0
    } else if vram_tier >= ResidencyTier::Yellow || commit_tier >= ResidencyTier::Yellow {
        limit.min(1)
    } else {
        limit
    }
}

/// Sets how many empty blocks stay, driven by the unified [`crate::residency`]
/// tier state machine. Reclaims completed tiles and returns empty 64 MiB tile
/// heap bytes released to DXGI. Adapted from Whiplash-NVIDIA (GPL-3.0-or-later).
pub(crate) fn room_for_tier(
    memory: Option<[u64; 4]>,
    vram_tier: crate::residency::ResidencyTier,
    commit_tier: crate::residency::ResidencyTier,
    emergency: bool,
) -> u64 {
    use crate::residency::ResidencyTier;
    let pressure = commit_tier >= ResidencyTier::Yellow;
    let vram_high = vram_tier >= ResidencyTier::Orange;
    let commit_high = commit_tier >= ResidencyTier::Orange || emergency;
    let limit = spares(memory, crate::host::keep_freed() && !pressure && !vram_high);
    let tex_limit = tex_spare_limit(limit, vram_tier, commit_tier, emergency);
    SPARES.store(tex_limit, Ordering::Relaxed);
    let tick = now();
    if let Ok(mut pool) = TEXTURES.try_lock() {
        pool.reclaim(tick, tex_limit, true);
    }
    let tile_heaps_freed = if vram_high || commit_high {
        crate::tiles::reclaim_aggressive()
    } else {
        crate::tiles::reclaim()
    };
    let sparse_heaps_freed = if vram_high || commit_high {
        crate::sparse_buf::reclaim_aggressive()
    } else {
        crate::sparse_buf::reclaim()
    };
    if let Ok(mut pool) = STAGING.try_lock() {
        let staging_limit = if emergency {
            0
        } else if commit_tier >= ResidencyTier::Orange || pressure {
            1
        } else if crate::residency::limited_host_ram() {
            limit.min(4)
        } else {
            limit
        };
        pool.reclaim(tick, staging_limit, true);
    }
    if let Ok(mut pool) = CARD_UAV.try_lock() {
        let uav_limit = if emergency { 0 } else if vram_high || commit_high { 1 } else { limit.min(16) };
        pool.reclaim(tick, uav_limit, true);
    }
    if let Ok(mut pool) = BAR_WINDOWS.try_lock() {
        let bar_limit = if emergency || vram_high || commit_high { 0 } else if pressure { 1 } else { 4 };
        pool.reclaim(tick, bar_limit, true);
    }
    if stats_on() {
        static ASKED: AtomicU64 = AtomicU64::new(0);
        if ASKED.fetch_add(1, Ordering::Relaxed).is_multiple_of(5) {
            stats();
        }
    }
    tile_heaps_freed.saturating_add(sparse_heaps_freed)
}

/// `VICTORY_SPARES_BY_HEADROOM`: how many empty blocks are kept follows the
/// card's headroom below 85 % of its budget instead of hoarding 4 GiB.
/// Defaults ON whenever a VRAM budget cap (`VICTORY_VRAM_BUDGET_MB`) or
/// `<= 32 GiB` host RAM is active; set `=0` to disable or `=1` to force on.
fn by_headroom() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| match std::env::var("VICTORY_SPARES_BY_HEADROOM").ok().as_deref() {
        Some("0") => false,
        Some("1") => true,
        _ => crate::host::vram_budget_cap().is_some() || crate::residency::limited_host_ram(),
    })
}

fn spares(memory: Option<[u64; 4]>, keep: bool) -> usize {
    spares_of(memory, keep, by_headroom())
}

/// [`spares`], the choice made for it: [`SPARE_KEPT`] below 85 % of the
/// budget as before, or with `by_headroom` at most half of what is left
/// below it, in blocks.
fn spares_of(memory: Option<[u64; 4]>, keep: bool, by_headroom: bool) -> usize {
    let Some([budget, used, ..]) = memory else {
        return SPARE;
    };
    if !keep {
        return SPARE;
    }
    if !by_headroom {
        return if u128::from(used) * 100 < u128::from(budget) * 85 { SPARE_KEPT } else { SPARE };
    }
    let ceiling = u128::from(budget) * 85 / 100;
    let headroom = ceiling.saturating_sub(u128::from(used));
    ((headroom / 2 / u128::from(BLOCK)) as usize).clamp(SPARE, SPARE_KEPT)
}

/// Milliseconds until a piece given back is used again. (It was three
/// frames, a tenth of a second while the title shows a loading screen at 30
/// a second, with up to 18 submissions in the air.)
const REST: u64 = 2500;
/// Shorter minimum rest for staging pieces, always paired with the GPU
/// submission fence gate (`begun <= finished`) in [`Pool::reclaim`].
const STAGING_REST: u64 = 250;

/// How long a piece given back rests at least, in milliseconds
/// (`VICTORY_POOL_REST_MS`, [`REST`] unless given). Whatever it is, a piece
/// is used again only once every submission begun before it came back has
/// finished: its texture's last reference had gone, so no list recorded
/// later names it, and what the card was told of it is done.
fn rest() -> u64 {
    static MS: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *MS.get_or_init(|| {
        std::env::var("VICTORY_POOL_REST_MS")
            .ok()
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(REST)
    })
}

/// The newest submission begun, and the newest of which all before it have
/// finished.
fn submitted() -> (u64, u64) {
    crate::host::submissions()
}

fn now() -> u64 {
    crate::host::now_ms()
}

pub(crate) fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_TEXTURE_POOL").is_none_or(|v| v != "0"))
}

/// How many blocks of textures are made ahead, so that one has been there
/// for a while when its first piece is taken (`VICTORY_RIPE_BLOCKS`, 12;
/// 0: none, and new blocks are used at once, as before).
///
/// A page fault of lists already on the card, in a texture made the same
/// tenth of a second as the first piece of a block made for it, lost the
/// device in runs n08 and n11 (2026-11-25): the title gives a slot that
/// those lists read by index a new texture. Why the card does not have the
/// new block's addresses yet is not known (n11 waited for `MakeResident`;
/// `indirect::tests::new_blocks_under_readers` never loses it). A block that
/// every submission begun before its making has left behind ([`Ripe`]) has
/// no such lists: pieces are cut from those first.
fn ahead() -> usize {
    static AHEAD: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *AHEAD.get_or_init(|| std::env::var("VICTORY_RIPE_BLOCKS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(12))
}

/// Submissions begun and finished ([`crate::host::submissions`]), and how
/// many blocks to make ahead (0: every block is ripe at once).
#[derive(Clone, Copy)]
struct Ripe {
    started: u64,
    finished: u64,
    ahead: usize,
}

impl Ripe {
    const ALL: Ripe = Ripe { started: 0, finished: 0, ahead: 0 };

    fn now() -> Ripe {
        let (started, finished) = crate::host::submissions();
        // Not more than are kept ([`room`]): they would go and be made again.
        Ripe { started, finished, ahead: ahead().min(SPARES.load(Ordering::Relaxed)) }
    }

    fn is<B>(self, block: &Block<B>) -> bool {
        self.ahead == 0 || block.made <= self.finished
    }
}

/// Pieces cut from blocks that were not ripe, for want of a ripe one.
static UNRIPE: AtomicU64 = AtomicU64::new(0);

/// The free ranges of a block: start and length, never two that touch.
struct Ranges(BTreeMap<u64, u64>);

impl Ranges {
    fn new(size: u64) -> Ranges {
        Ranges(BTreeMap::from([(0, size)]))
    }

    /// The lowest place for `len` bytes at a multiple of `align`.
    fn take(&mut self, len: u64, align: u64) -> Option<u64> {
        let (start, size, at) = self.0.iter().find_map(|(&start, &size)| {
            let at = start.next_multiple_of(align);
            (at + len <= start + size).then_some((start, size, at))
        })?;
        self.0.remove(&start);
        if at > start {
            self.0.insert(start, at - start);
        }
        if at + len < start + size {
            self.0.insert(at + len, start + size - at - len);
        }
        Some(at)
    }

    fn give(&mut self, mut start: u64, mut len: u64) {
        if let Some((&before, &size)) = self.0.range(..start).next_back()
            && before + size == start
        {
            self.0.remove(&before);
            (start, len) = (before, len + size);
        }
        if let Some(size) = self.0.remove(&(start + len)) {
            len += size;
        }
        self.0.insert(start, len);
    }

    fn whole(&self, size: u64) -> bool {
        self.0.get(&0) == Some(&size)
    }
}

/// A part of a block.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Piece {
    block: usize,
    start: u64,
    len: u64,
}

struct Block<B> {
    memory: B,
    free: Ranges,
    /// The end of the highest piece ever taken: above it the memory is as
    /// it was made (zeros).
    used_to: u64,
    /// The newest submission begun when it was made ([`Ripe`]).
    made: u64,
    /// When that was (ms).
    #[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
    since: u64,
}

struct Pool<B> {
    /// `None`: a block let go, its place to be used again.
    blocks: Vec<Option<Block<B>>>,
    /// Pieces given back: when they may be used again, the newest submission
    /// begun when they came back ([`rest`]), and the piece.
    resting: VecDeque<(u64, u64, Piece)>,
    /// The empty blocks it was last told to keep, and the most it keeps.
    spare: usize,
    most: usize,
    retry_growth_at: u64,
    /// Optional fixed minimum rest (ms); `None` uses [`rest()`].
    rest: Option<u64>,
}

impl<B: Clone> Pool<B> {
    const fn new(most: usize) -> Pool<B> {
        Pool {
            blocks: Vec::new(),
            resting: VecDeque::new(),
            spare: 0,
            most,
            retry_growth_at: 0,
            rest: None,
        }
    }

    const fn with_rest(most: usize, rest_ms: u64) -> Pool<B> {
        Pool {
            blocks: Vec::new(),
            resting: VecDeque::new(),
            spare: 0,
            most,
            retry_growth_at: 0,
            rest: Some(rest_ms),
        }
    }

    /// A piece of `len` bytes and the memory it lies in, and whether that
    /// part was ever used before; `make` makes a block when none has room.
    fn take(&mut self, len: u64, align: u64, now: u64, make: impl FnMut() -> Option<B>) -> Option<(Piece, B, bool)> {
        self.take_ripe(len, align, now, Ripe::ALL, make)
    }

    /// The same from a block that is ripe, if one has room; `make` makes one
    /// ahead too, when few are empty.
    fn take_ripe(
        &mut self,
        len: u64,
        align: u64,
        now: u64,
        ripe: Ripe,
        mut make: impl FnMut() -> Option<B>,
    ) -> Option<(Piece, B, bool)> {
        // With blocks made ahead, what would be an allocation of its own (and
        // new when the card first reads it) lies in one of those too.
        if len == 0 || len > if ripe.ahead > 0 { BLOCK } else { BLOCK / 2 } {
            return None;
        }
        self.rested(now);
        let mut found = None;
        for (i, block) in self.blocks.iter_mut().enumerate() {
            if let Some(block) = block
                && ripe.is(block)
                && let Some(start) = block.free.take(len, align)
            {
                found = Some((i, start));
                break;
            }
        }
        if found.is_none() && ripe.ahead > 0 {
            // The one that has been there the longest.
            let mut unripe: Vec<(u64, usize)> =
                self.blocks.iter().enumerate().filter_map(|(i, b)| Some((b.as_ref()?.made, i))).collect();
            unripe.sort_unstable();
            found = unripe.into_iter().find_map(|(_, i)| Some((i, self.blocks[i].as_mut()?.free.take(len, align)?)));
        }
        // A failed 64 MiB block must not trigger another driver call for each
        // small texture. Existing free ranges remain usable during backoff.
        let (i, start) = match found {
            Some(found) => found,
            None => {
                let memory = self.grow(now, &mut make)?;
                let i = self.add(memory, ripe.started);
                (i, self.blocks[i].as_mut()?.free.take(len, align)?)
            }
        };
        if ripe.ahead > 0 {
            if !ripe.is(self.blocks[i].as_ref()?) {
                let n = UNRIPE.fetch_add(1, Ordering::Relaxed) + 1;
                if n.is_power_of_two() {
                    tracing::info!("textures cut from blocks made while lists ran that still run: {n}");
                }
            }
            let empty = self.blocks.iter().flatten().filter(|b| b.free.whole(BLOCK)).count();
            if empty < ripe.ahead
                && let Some(memory) = self.grow(now, &mut make)
            {
                self.add(memory, ripe.started);
            }
        }
        let block = self.blocks[i].as_mut()?;
        let again = start < block.used_to;
        block.used_to = block.used_to.max(start + len);
        Some((Piece { block: i, start, len }, block.memory.clone(), again))
    }

    /// Adapted from Whiplash-NVIDIA (GPL-3.0-or-later):
    /// Takes a piece only from an already-resident block without growing a
    /// new DXGI heap/buffer, returning `None` if no rested free slice fits.
    fn take_existing(&mut self, len: u64, align: u64, now: u64) -> Option<(Piece, B, bool)> {
        if len == 0 || len > BLOCK / 2 {
            return None;
        }
        self.rested(now);
        for (i, block) in self.blocks.iter_mut().enumerate() {
            if let Some(block) = block
                && let Some(start) = block.free.take(len, align)
            {
                let again = start < block.used_to;
                block.used_to = block.used_to.max(start + len);
                return Some((Piece { block: i, start, len }, block.memory.clone(), again));
            }
        }
        None
    }

    /// Immediately returns a piece taken from `take`/`take_existing` when
    /// resource placement failed before any GPU submission could reference it.
    fn give_ready(&mut self, piece: Piece) {
        if let Some(Some(block)) = self.blocks.get_mut(piece.block) {
            block.free.give(piece.start, piece.len);
        }
    }

    /// Free reusable bytes inside already-resident blocks after reclaiming
    /// slices whose rest period and GPU fences have elapsed.
    fn reusable_bytes(&mut self, now: u64) -> u64 {
        self.rested(now);
        self.blocks
            .iter()
            .flatten()
            .flat_map(|b| b.free.0.values().copied())
            .sum()
    }

    fn grow(&mut self, now: u64, make: &mut impl FnMut() -> Option<B>) -> Option<B> {
        if now < self.retry_growth_at {
            return None;
        }
        let block = make();
        if block.is_none() {
            self.retry_growth_at = now.saturating_add(500);
        }
        block
    }

    fn add(&mut self, memory: B, made: u64) -> usize {
        let i = match self.blocks.iter().position(Option::is_none) {
            Some(i) => i,
            None => {
                self.blocks.push(None);
                self.blocks.len() - 1
            }
        };
        self.blocks[i] = Some(Block { memory, free: Ranges::new(BLOCK), used_to: 0, made, since: crate::host::now_ms() });
        i
    }

    fn give(&mut self, piece: Piece, now: u64) {
        let rest_ms = self.rest.unwrap_or_else(rest);
        self.resting.push_back((now + rest_ms, submitted().0, piece));
    }

    /// Makes the pieces that rested long enough free, and lets go of empty
    /// blocks past [`SPARE`].
    fn rested(&mut self, now: u64) {
        self.reclaim(now, SPARES.load(Ordering::Relaxed), false);
    }

    fn reclaim(&mut self, now: u64, limit: usize, sweep: bool) {
        let mut any = false;
        let finished = submitted().1;
        while let Some(&(ready, begun, piece)) = self.resting.front()
            && ready <= now
            && begun <= finished
        {
            self.resting.pop_front();
            if let Some(block) = self.blocks[piece.block].as_mut() {
                block.free.give(piece.start, piece.len);
                any |= block.free.whole(BLOCK);
            }
        }
        // (Without a piece given back too, once there is less room.)
        let most = limit.min(self.most);
        let previous = std::mem::replace(&mut self.spare, most);
        if sweep || any || most < previous {
            let mut spare = 0;
            for block in &mut self.blocks {
                if block.as_ref().is_some_and(|b| b.free.whole(BLOCK)) {
                    spare += 1;
                    if spare > most {
                        *block = None;
                    }
                }
            }
        }
    }

    fn blocks(&self) -> usize {
        self.blocks.iter().flatten().count()
    }

    /// What the blocks hold now, for [`stats`].
    fn census(&self) -> Census {
        let mut c = Census::default();
        for block in self.blocks.iter().flatten() {
            c.blocks += 1;
            c.empty += u64::from(block.free.whole(BLOCK));
            let mut free = 0;
            for &len in block.free.0.values() {
                free += len;
                c.ranges += 1;
                c.largest = c.largest.max(len);
                if len >= 1 << 20 {
                    c.wide += len;
                }
            }
            c.free += free;
            // (Pieces that rest count as taken: they are not free yet.)
            c.full[((BLOCK - free) * 4 / BLOCK).min(3) as usize] += 1;
        }
        c.resting = self.resting.iter().map(|(_, _, piece)| piece.len).sum();
        c
    }
}

/// A pool's blocks at one moment: how many there are and how many of them
/// are empty; the bytes free in them now, in how many ranges, the largest of
/// those, and the bytes in ranges of 1 MiB and more; the bytes of pieces
/// given back that rest; and the blocks by how full they are, in quarters.
#[derive(Default)]
struct Census {
    blocks: u64,
    empty: u64,
    free: u64,
    ranges: u64,
    largest: u64,
    wide: u64,
    resting: u64,
    full: [u64; 4],
}

/// A mapped upload buffer's memory.
#[derive(Clone)]
struct Upload(ID3D12Resource, *mut u8);
// SAFETY: the mapping is written by the owners of its pieces, each its own.
unsafe impl Send for Upload {}

static TEXTURES: Mutex<Pool<ID3D12Heap>> = Mutex::new(Pool::new(SPARE_KEPT));
static CARD_UAV: Mutex<Pool<ID3D12Heap>> = Mutex::new(Pool::new(16));
static BAR_WINDOWS: Mutex<Pool<ID3D12Heap>> = Mutex::new(Pool::with_rest(4, STAGING_REST));
static BAR_HEAP_SUPPORTED: AtomicBool = AtomicBool::new(true);
static STAGING: Mutex<Pool<Upload>> = Mutex::new(Pool::with_rest(STAGING_KEPT, STAGING_REST));

const TEXTURE_KEY: GUID = GUID::from_u128(0x6f0e2f0c_5a59_4b1e_9a3f_7f4d2c9be713);
const CARD_UAV_KEY: GUID = GUID::from_u128(0x6f0e2f0c_5a59_4b1e_9a3f_7f4d2c9be714);
const BAR_WINDOW_KEY: GUID = GUID::from_u128(0x6f0e2f0c_5a59_4b1e_9a3f_7f4d2c9be715);

fn card_uav_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_CARD_UAV_POOL").is_none_or(|v| v != "0"))
}

fn bar_heap_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_BAR_HEAP_POOL").is_none_or(|v| v != "0"))
}

/// Adapted from Whiplash-NVIDIA (GPL-3.0-or-later):
/// Drops empty `GPU_UPLOAD` BAR heap blocks outside the lock (called on VRAM OOM / trim).
pub(crate) fn trim_bar_windows() {
    if let Ok(mut pool) = BAR_WINDOWS.try_lock() {
        pool.reclaim(now(), 0, true);
    }
}

/// A local-VRAM (`D3D12_HEAP_TYPE_DEFAULT`) UAV buffer placed inside a shared
/// 64 MiB `ALLOW_ONLY_BUFFERS` heap, amortizing `CreateHeap`, `MakeResident`,
/// and `MappingQueue` GPU checkpoints across up to 1,024 small title buffers or
/// indirect batch buffers. Returns `(resource, reused)`: when `reused` is
/// `false`, D3D12 guarantees the freshly committed heap slice is zeroed.
pub(crate) fn card_uav(host: &crate::host::Host, size: u64) -> Option<(ID3D12Resource, bool)> {
    const MAX_POOLED: u64 = 4 << 20;
    const ALIGN: u64 = 65536;
    if !on() || !card_uav_on() || size == 0 || size > MAX_POOLED {
        return None;
    }
    let alloc = size.next_multiple_of(ALIGN);
    let (piece, heap, again) = lock(&CARD_UAV).take(alloc, ALIGN, now(), || {
        let desc = D3D12_HEAP_DESC {
            SizeInBytes: BLOCK,
            Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
            Alignment: 0,
            Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS | crate::host::not_resident(),
        };
        let mut heap: Option<ID3D12Heap> = None;
        // SAFETY: plain heap creation.
        if let Err(e) = unsafe { host.device.CreateHeap(&desc, &mut heap) } {
            crate::residency::allocation_error(&e);
            tracing::warn!(error = %e, "no block of card UAV buffer memory");
            return None;
        }
        if let Some(h) = &heap
            && let Err(e) = crate::host::resident(&host.device, h).and_then(|()| crate::host::mapped(&host.device))
        {
            crate::residency::allocation_error(&e);
            tracing::warn!(error = %e, "a block of card UAV buffer memory is not resident");
            return None;
        }
        heap
    })?;
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Alignment: ALIGN,
        Width: size.max(1),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: `piece` is uniquely owned and `heap` stays alive until `Reclaim::release`.
    let result = unsafe {
        host.device
            .CreatePlacedResource(&heap, piece.start, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut made)
    };
    match (result, made) {
        (Ok(()), Some(made)) => {
            give_back_with(&made, &CARD_UAV_KEY, &CARD_UAV, piece, 0);
            if tracing::enabled!(tracing::Level::INFO) {
                static SLICES: AtomicU64 = AtomicU64::new(0);
                let slices = SLICES.fetch_add(1, Ordering::Relaxed) + 1;
                if slices.is_power_of_two() {
                    tracing::info!(
                        slices,
                        blocks = lock(&CARD_UAV).blocks(),
                        "card UAV buffers using pooled local-VRAM heaps"
                    );
                }
            }
            Some((made, again))
        }
        _ => {
            lock(&CARD_UAV).give_ready(piece);
            None
        }
    }
}

/// Free reusable bytes inside already-resident `BAR_WINDOWS` heaps.
pub(crate) fn bar_window_room() -> u64 {
    lock(&BAR_WINDOWS).reusable_bytes(now())
}

fn place_bar_window(
    host: &crate::host::Host,
    piece: Piece,
    heap: ID3D12Heap,
    again: bool,
    size: u64,
) -> Option<(ID3D12Resource, *mut u8)> {
    const ALIGN: u64 = 65536;
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Alignment: ALIGN,
        Width: size.max(1),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    let mut data = std::ptr::null_mut();
    // SAFETY: `piece` is uniquely owned and `heap` stays alive until `Reclaim::release`.
    let result = unsafe {
        host.device
            .CreatePlacedResource(&heap, piece.start, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut made)
            .and_then(|()| {
                let b = made.as_ref().ok_or_else(windows::core::Error::empty)?;
                b.Map(0, None, Some(&mut data))
            })
    };
    match (result, made) {
        (Ok(()), Some(made)) => {
            let ptr = data.cast::<u8>();
            if again {
                // SAFETY: `piece` rested past all prior GPU submissions and is uniquely owned.
                unsafe { std::ptr::write_bytes(ptr, 0, size as usize) };
            }
            give_back_with(&made, &BAR_WINDOW_KEY, &BAR_WINDOWS, piece, 0);
            if tracing::enabled!(tracing::Level::INFO) {
                static SLICES: AtomicU64 = AtomicU64::new(0);
                let slices = SLICES.fetch_add(1, Ordering::Relaxed) + 1;
                if slices.is_power_of_two() {
                    tracing::info!(
                        slices,
                        blocks = lock(&BAR_WINDOWS).blocks(),
                        "BAR windows using pooled GPU_UPLOAD heaps"
                    );
                }
            }
            Some((made, ptr))
        }
        _ => {
            lock(&BAR_WINDOWS).give_ready(piece);
            None
        }
    }
}

/// Places a BAR window inside an already-resident `GPU_UPLOAD` heap block
/// without allocating any new DXGI VRAM. Returns `None` if no existing block
/// has a rested free slice of `size` bytes.
pub(crate) fn bar_window_reuse(host: &crate::host::Host, size: u64) -> Option<(ID3D12Resource, *mut u8)> {
    const MAX_POOLED: u64 = 32 << 20;
    const ALIGN: u64 = 65536;
    if !on()
        || !bar_heap_on()
        || !host.mapped_card_memory()
        || !BAR_HEAP_SUPPORTED.load(Ordering::Relaxed)
        || size == 0
        || size > MAX_POOLED
    {
        return None;
    }
    let alloc = size.next_multiple_of(ALIGN);
    let (piece, heap, again) = lock(&BAR_WINDOWS).take_existing(alloc, ALIGN, now())?;
    place_bar_window(host, piece, heap, again, size)
}

/// A CPU-mapped local-VRAM (`D3D12_HEAP_TYPE_GPU_UPLOAD`) UAV buffer placed
/// inside a shared 64 MiB `ALLOW_ONLY_BUFFERS` heap (16 x 4 MiB BAR windows
/// per `CreateHeap` + `MakeResident` + GPU mapping checkpoint). Zeroes reused
/// slices before returning and falls back cleanly if the driver rejects
/// `GPU_UPLOAD` heaps.
pub(crate) fn bar_window(host: &crate::host::Host, size: u64) -> Option<(ID3D12Resource, *mut u8)> {
    const MAX_POOLED: u64 = 32 << 20;
    const ALIGN: u64 = 65536;
    if !on()
        || !bar_heap_on()
        || !host.mapped_card_memory()
        || !BAR_HEAP_SUPPORTED.load(Ordering::Relaxed)
        || size == 0
        || size > MAX_POOLED
    {
        return None;
    }
    let alloc = size.next_multiple_of(ALIGN);
    let (piece, heap, again) = lock(&BAR_WINDOWS).take(alloc, ALIGN, now(), || {
        let desc = D3D12_HEAP_DESC {
            SizeInBytes: BLOCK,
            Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_GPU_UPLOAD, ..Default::default() },
            Alignment: 0,
            Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS | crate::host::not_resident(),
        };
        let mut heap: Option<ID3D12Heap> = None;
        // SAFETY: plain heap creation.
        if let Err(e) = unsafe { host.device.CreateHeap(&desc, &mut heap) } {
            const E_OUTOFMEMORY: i32 = 0x8007_000E_u32 as i32;
            if e.code().0 != E_OUTOFMEMORY {
                BAR_HEAP_SUPPORTED.store(false, Ordering::Relaxed);
                tracing::info!(error = %e, "GPU_UPLOAD placed heap unavailable; falling back to committed BAR windows");
            } else {
                crate::residency::allocation_error(&e);
                tracing::warn!(error = %e, "no block of GPU_UPLOAD BAR memory");
            }
            return None;
        }
        if let Some(h) = &heap
            && let Err(e) = crate::host::resident(&host.device, h).and_then(|()| crate::host::mapped(&host.device))
        {
            crate::residency::allocation_error(&e);
            tracing::warn!(error = %e, "a block of GPU_UPLOAD BAR memory is not resident");
            return None;
        }
        heap
    })?;
    place_bar_window(host, piece, heap, again, size)
}

fn lock<T>(m: &'static Mutex<T>) -> std::sync::MutexGuard<'static, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Bytes of the pieces textures hold now.
static HELD: AtomicU64 = AtomicU64::new(0);

/// Bytes of the texture blocks no texture holds: the card's memory in use
/// by us that new textures take first.
pub(crate) fn texture_room() -> u64 {
    (lock(&TEXTURES).blocks() as u64 * BLOCK).saturating_sub(HELD.load(Ordering::Relaxed))
}

/// For memory telemetry: blocks of textures and of staging buffers, in MiB.
pub(crate) fn memory() -> [u64; 2] {
    [lock(&TEXTURES).blocks() as u64 * (BLOCK >> 20), lock(&STAGING).blocks() as u64 * (BLOCK >> 20)]
}

/// Whether the texture blocks are counted in the log every five seconds
/// (`VICTORY_POOL_STATS=1`; off by default): how full the blocks are, how
/// their free bytes lie, the textures by the size of their pieces, and what
/// the small ones would hold at multiples of 4 KiB ([`small_placement`]),
/// which costs one more question of the host for each texture made.
///
/// What it showed on an RTX 4070 Laptop (8 GiB), Series S profile,
/// 2026-11-27, five minutes into a run with `VICTORY_POOL_SMALL=0`: 57
/// blocks (3,648 MB) for 2,387 MB of textures, 1,260 MB of them free in 1,655
/// ranges, 25 blocks less than half full and none empty; 13,363 of 15,836
/// textures in pieces of 64 KiB, and 13,748 that would hold 222 MB at
/// multiples of 4 KiB where they held 907 MB.
fn stats_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_POOL_STATS").is_some_and(|v| v == "1"))
}

/// The live textures by their piece's bytes (64 KiB and less, to 256 KiB, to
/// 1 MiB, to 4 MiB, more): how many, and the bytes.
static LIVE: [[AtomicU64; 2]; 5] = [const { [const { AtomicU64::new(0) }; 2] }; 5];
/// The live textures that could lie at multiples of 4 KiB and do not: how
/// many, the bytes their pieces hold, and the bytes they would hold there.
static SMALLER: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

fn class(len: u64) -> usize {
    match len {
        0..=0x1_0000 => 0,
        0x1_0001..=0x4_0000 => 1,
        0x4_0001..=0x10_0000 => 2,
        0x10_0001..=0x40_0000 => 3,
        _ => 4,
    }
}

/// A texture took `piece` (`made`) or gave it back; `small`: the bytes it
/// would hold at multiples of 4 KiB, 0 if it could not lie there or was not
/// asked ([`stats_on`]).
fn counted(piece: Piece, small: u64, made: bool) {
    let step = |counter: &AtomicU64, by: u64| {
        if made {
            counter.fetch_add(by, Ordering::Relaxed);
        } else {
            counter.fetch_sub(by, Ordering::Relaxed);
        }
    };
    let live = &LIVE[class(piece.len)];
    step(&live[0], 1);
    step(&live[1], piece.len);
    if small != 0 {
        step(&SMALLER[0], 1);
        step(&SMALLER[1], piece.len);
        step(&SMALLER[2], small);
    }
}

/// The log's line of [`stats_on`].
fn stats() {
    let c = lock(&TEXTURES).census();
    let live: [[u64; 2]; 5] = std::array::from_fn(|i| std::array::from_fn(|j| LIVE[i][j].load(Ordering::Relaxed)));
    let smaller: [u64; 3] = std::array::from_fn(|i| SMALLER[i].load(Ordering::Relaxed));
    let mb = |bytes: u64| bytes >> 20;
    tracing::info!(
        "texture blocks (VICTORY_POOL_STATS=1): {} of them ({} MB), {} MB held by {} textures, {} MB free now in {} ranges (the largest \
         {} KB; {} MB of it in ranges of 1 MiB and more), {} MB resting, {} blocks empty; blocks by how full: {} under a quarter, {} \
         under a half, {} under three quarters, {} above; textures by their piece: {} of 64 KiB ({} MB), {} to 256 KiB ({} MB), {} to \
         1 MiB ({} MB), {} to 4 MiB ({} MB), {} larger ({} MB); {} of them could lie at multiples of 4 KiB and would hold {} MB where \
         they hold {} MB",
        c.blocks,
        mb(c.blocks * BLOCK),
        mb(HELD.load(Ordering::Relaxed)),
        live.iter().map(|l| l[0]).sum::<u64>(),
        mb(c.free),
        c.ranges,
        c.largest >> 10,
        mb(c.wide),
        mb(c.resting),
        c.empty,
        c.full[0],
        c.full[1],
        c.full[2],
        c.full[3],
        live[0][0],
        mb(live[0][1]),
        live[1][0],
        mb(live[1][1]),
        live[2][0],
        mb(live[2][1]),
        live[3][0],
        mb(live[3][1]),
        live[4][0],
        mb(live[4][1]),
        smaller[0],
        mb(smaller[2]),
        mb(smaller[1]),
    );
}

/// Part of a block of mapped upload memory, back in the pool when dropped.
pub(crate) struct StagingPiece(Piece);

impl Drop for StagingPiece {
    fn drop(&mut self) {
        lock(&STAGING).give(self.0, now());
    }
}

/// `bytes` of upload memory, all zeros: the buffer it lies in, where in
/// that buffer, and its mapping. `None`: not pooled.
pub(crate) fn staging(host: &crate::host::Host, bytes: u64) -> Option<(StagingPiece, ID3D12Resource, u64, *mut u8)> {
    if !on() {
        return None;
    }
    // Copies from a buffer begin at multiples of 512.
    let bytes = bytes.next_multiple_of(512);
    let (piece, memory, again) = lock(&STAGING).take(bytes, 512, now(), || {
        // Only gate speculative bindless prefetch on staging-pool growth
        // headroom; table-bound textures and decoration bakes are sampled
        // immediately and would otherwise read uninitialized/reused VRAM.
        let speculative = crate::texture::PICKING.get().is_some() && !crate::texture::BAKING.get();
        if speculative && !crate::residency::allow_staging_growth(false) {
            return None;
        }
        let (buffer, data) = host.upload_buffer(BLOCK)?;
        crate::host::name(&buffer, || "staging of textures (a block)".into());
        Some(Upload(buffer, data))
    })?;
    let owned = StagingPiece(piece);
    // SAFETY: the piece lies in the block's mapping.
    let data = unsafe { memory.1.add(piece.start as usize) };
    if again {
        // What is not detiled into it (an unmapped texture) uploads zeros,
        // as from a buffer of its own.
        // SAFETY: the piece is ours alone.
        unsafe { std::ptr::write_bytes(data, 0, bytes as usize) };
    }
    Some((owned, memory.0, piece.start, data))
}

/// An object the host texture holds and releases when it goes: its piece
/// is free then.
#[repr(C)]
struct Reclaim {
    methods: &'static [*const (); 3],
    references: AtomicU32,
    piece: Piece,
    /// What [`counted`] was told of it.
    small: u64,
    pool: &'static Mutex<Pool<ID3D12Heap>>,
}

struct Methods([*const (); 3]);
// SAFETY: function addresses only.
unsafe impl Sync for Methods {}

static RECLAIM: Methods = Methods([query as *const (), add_ref as *const (), release as *const ()]);

unsafe extern "system" fn query(this: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    const E_NOINTERFACE: HRESULT = HRESULT(0x8000_4002_u32 as i32);
    // SAFETY: COM's arguments.
    unsafe {
        if out.is_null() {
            return HRESULT(0x8000_4003_u32 as i32);
        }
        if iid.as_ref().is_some_and(|iid| *iid == IUnknown::IID) {
            add_ref(this);
            *out = this;
            return HRESULT(0);
        }
        *out = std::ptr::null_mut();
    }
    E_NOINTERFACE
}

unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
    // SAFETY: one of ours, alive while a reference to it is.
    unsafe { (*this.cast::<Reclaim>()).references.fetch_add(1, Ordering::Relaxed) + 1 }
}

unsafe extern "system" fn release(this: *mut c_void) -> u32 {
    // SAFETY: as above; the last reference frees the box it was made as.
    unsafe {
        let left = (*this.cast::<Reclaim>()).references.fetch_sub(1, Ordering::AcqRel) - 1;
        if left == 0 {
            let gone = Box::from_raw(this.cast::<Reclaim>());
            if std::ptr::eq(gone.pool, &TEXTURES) {
                HELD.fetch_sub(gone.piece.len, Ordering::Relaxed);
                counted(gone.piece, gone.small, false);
            }
            lock(gone.pool).give(gone.piece, now());
        }
        left
    }
}

/// Whether textures of 64 KiB and less are placed at multiples of 4 KiB in
/// their block, where the host allows it (as before; `VICTORY_POOL_SMALL=0`:
/// at multiples of 64 KiB, as every other texture).
///
/// Ported from Belobug/VIctory-Belobug-AMD c278f0d, where 64 KiB multiples
/// are the default: the two device losses of the night of 2026-11-25 with
/// the pool in that fork's report (runs steps-ab2 and start-3) faulted in
/// the same kind of texture: 256x256, block-compressed, 7 levels, placed at
/// a 4 KiB multiple that is no 64 KiB one (offsets 0x406000 and 0x3fe6000 of
/// their blocks), never used before, read by the card the moment its slot
/// was made; the descriptor's base of both lies 0xa000 into the piece, on a
/// 64 KiB multiple, and its first level of 32 KiB from there ends 0x2000
/// past the piece. Why the card faulted there is not proven; textures at
/// 64 KiB multiples have none of that, for some memory (at most 60 KiB a
/// small texture).
fn small_placement() -> bool {
    #[cfg(feature = "diagnostics")]
    if let Some(on) = crate::ab::pick("VICTORY_POOL_SMALL") {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_POOL_SMALL").is_none_or(|v| v != "0"))
}

/// Diagnostics: whether the card reads a pooled texture inside the piece it
/// was placed in. A block's address is taken as the lowest of its textures'
/// descriptor bases less their pieces' starts (a texture's first level may
/// lie past its piece's start, never before it); a texture whose first level
/// the card would read from past its piece's end is said loudly. (Ported
/// from Belobug/VIctory-Belobug-AMD c278f0d.)
#[cfg(feature = "diagnostics")]
fn where_the_card_reads(heap: &ID3D12Heap, texture: &ID3D12Resource, piece: Piece) {
    static BLOCKS: Mutex<Vec<(usize, u64)>> = Mutex::new(Vec::new());
    static SAID: AtomicU64 = AtomicU64::new(0);
    let Some(base) = crate::book::address(texture) else { return };
    let Some(seen) = base.checked_sub(piece.start) else { return };
    let raw = heap.as_raw() as usize;
    let block = {
        let mut blocks = BLOCKS.lock().unwrap_or_else(|e| e.into_inner());
        match blocks.iter_mut().find(|b| b.0 == raw) {
            Some(b) => {
                b.1 = b.1.min(seen);
                b.1
            }
            None => {
                if blocks.len() >= 4096 {
                    blocks.remove(0);
                }
                blocks.push((raw, seen));
                seen
            }
        }
    };
    let into = base - block - piece.start;
    // SAFETY: a live texture.
    let desc = unsafe { texture.GetDesc() };
    // The first level's bytes, as a copy would have them.
    let mut level = 0u64;
    if let Some(host) = crate::host::made_host() {
        // SAFETY: plain query of a valid description.
        unsafe { host.device.GetCopyableFootprints(&desc, 0, 1, 0, None, None, None, Some(&raw mut level)) };
    }
    if into + level > piece.len {
        let n = SAID.fetch_add(1, Ordering::Relaxed) + 1;
        if n <= 50 || n.is_power_of_two() {
            tracing::error!(
                times = n,
                base = format_args!("{base:#x}"),
                piece_start = format_args!("{:#x}", piece.start),
                piece_len = format_args!("{:#x}", piece.len),
                into = format_args!("{into:#x}"),
                first_level_bytes = format_args!("{level:#x}"),
                width = desc.Width,
                height = desc.Height,
                levels = desc.MipLevels,
                format = desc.Format.0,
                "POOL: the card reads a pooled texture's first level past the end of the piece it was placed in"
            );
        }
    }
    // Every placement offset and where the first level lies, a few of them.
    static SHOWN: AtomicU64 = AtomicU64::new(0);
    if into > 0 && SHOWN.fetch_add(1, Ordering::Relaxed) < 40 {
        tracing::info!(
            into = format_args!("{into:#x}"),
            piece_start = format_args!("{:#x}", piece.start),
            piece_len = format_args!("{:#x}", piece.len),
            width = desc.Width,
            height = desc.Height,
            levels = desc.MipLevels,
            format = desc.Format.0,
            alignment = desc.Alignment,
            "pool: a texture's first level lies past its piece's start"
        );
    }
}

/// Textures made in the last second ([`fresh`]), and when.
static RECENT: Mutex<VecDeque<(usize, u64)>> = Mutex::new(VecDeque::new());

/// Whether `texture` was made in a block in the last second.
pub(crate) fn fresh(texture: &ID3D12Resource) -> bool {
    let raw = texture.as_raw() as usize;
    let since = now().saturating_sub(1000);
    RECENT.lock().unwrap_or_else(|e| e.into_inner()).iter().rev().take_while(|r| r.1 >= since).any(|r| r.0 == raw)
}

fn made_now(texture: &ID3D12Resource) {
    let now = now();
    let raw = texture.as_raw() as usize;
    {
        let mut recent = RECENT.lock().unwrap_or_else(|e| e.into_inner());
        while recent.front().is_some_and(|r| r.1 + 1000 < now) {
            recent.pop_front();
        }
        recent.push_back((raw, now));
    }
    if !crate::descriptor::host::show_new_later() {
        return;
    }
    let begun = crate::host::submissions().0;
    NEWEST_BEGUN.fetch_max(begun, Ordering::Relaxed);
    let mut unseen = UNSEEN.lock().unwrap_or_else(|e| e.into_inner());
    let finished = crate::host::submissions().1;
    // Those every submission begun before them has left behind are no
    // one's concern any more (and a raw pointer may come again).
    unseen.retain(|_, b| *b > finished);
    unseen.insert(raw, begun);
}

/// Pooled textures made while submissions begun before them may still run:
/// the submissions begun when each was made (with
/// `crate::descriptor::host::show_new_later` only). Ported from
/// Belobug/VIctory-Belobug-AMD 4cd2d13.
static UNSEEN: std::sync::LazyLock<Mutex<std::collections::HashMap<usize, u64>>> = std::sync::LazyLock::new(Default::default);
/// The newest of those numbers (nothing to look up once it has finished).
static NEWEST_BEGUN: AtomicU64 = AtomicU64::new(0);

/// Whether a texture was made in a block while a submission begun before
/// it may still run ([`begun_before`]).
fn any_unseen() -> bool {
    NEWEST_BEGUN.load(Ordering::Relaxed) > crate::host::submissions().1
}

/// The submissions begun when `texture` was made in a block, if one of
/// those may still be on the card: lists already sent then must not find it
/// in a slot they read by index (`crate::descriptor::host::show_new_later`).
/// Every device loss with the pool in the report of
/// Belobug/VIctory-Belobug-AMD (runs n08, n11, n15, steps-ab2, start-3 and a
/// user's play-1125-2107) was a page fault at the first byte of a texture
/// made that very millisecond, its title slot changed "at once" while lists
/// sent before it read that slot by index.
pub(crate) fn begun_before(texture: &ID3D12Resource) -> Option<u64> {
    if !any_unseen() {
        return None;
    }
    let finished = crate::host::submissions().1;
    let raw = texture.as_raw() as usize;
    let unseen = UNSEEN.lock().unwrap_or_else(|e| e.into_inner());
    unseen.get(&raw).copied().filter(|&begun| begun > finished)
}

/// Makes `resource` give `piece` back to `pool` when the last reference to it goes.
fn give_back_with(
    resource: &ID3D12Resource,
    key: &GUID,
    pool: &'static Mutex<Pool<ID3D12Heap>>,
    piece: Piece,
    small: u64,
) {
    let made = Box::into_raw(Box::new(Reclaim {
        methods: &RECLAIM.0,
        references: AtomicU32::new(1),
        piece,
        small,
        pool,
    }));
    // SAFETY: a COM object of ours with one reference, which this takes and
    // drops at the end; the resource takes its own.
    unsafe {
        let object = IUnknown::from_raw(made.cast());
        if resource.SetPrivateDataInterface(key, &object).is_err() {
            // Never given back: the piece stays taken, nothing is reused
            // under a resource that may be alive.
            std::mem::forget(object);
        }
    }
}

/// A texture of `desc` (no target, depth or unordered access) in a block;
/// `None`: not pooled, or the host refused.
///
/// # Safety
/// `desc` is a valid description.
pub(crate) unsafe fn texture(
    device: &ID3D12Device,
    desc: *const D3D12_RESOURCE_DESC,
    state: D3D12_RESOURCE_STATES,
) -> Option<ID3D12Resource> {
    if !on() {
        return None;
    }
    // Small textures lie at multiples of 4 KiB where the host allows it
    // (the top mip is 64 KiB at most) and [`small_placement`] says so: 64 KiB
    // each otherwise.
    // SAFETY: the caller's description.
    let mut d = unsafe { *desc };
    d.Alignment = if small_placement() { u64::from(D3D12_SMALL_RESOURCE_PLACEMENT_ALIGNMENT) } else { 0 };
    // SAFETY: plain queries.
    let mut info = unsafe { device.GetResourceAllocationInfo(0, &[d]) };
    if info.SizeInBytes == u64::MAX || info.Alignment != d.Alignment {
        d.Alignment = 0;
        info = unsafe { device.GetResourceAllocationInfo(0, &[d]) };
    }
    if info.SizeInBytes == u64::MAX {
        return None;
    }
    // For the census ([`stats_on`]): what its piece would be at multiples of
    // 4 KiB, if it does not lie at those and the host would have it there.
    let small = if stats_on() && info.Alignment > u64::from(D3D12_SMALL_RESOURCE_PLACEMENT_ALIGNMENT) {
        // SAFETY: the caller's description.
        let mut at = unsafe { *desc };
        at.Alignment = u64::from(D3D12_SMALL_RESOURCE_PLACEMENT_ALIGNMENT);
        // SAFETY: a plain query.
        let there = unsafe { device.GetResourceAllocationInfo(0, &[at]) };
        if there.SizeInBytes != u64::MAX && there.Alignment == at.Alignment { there.SizeInBytes } else { 0 }
    } else {
        0
    };
    #[cfg_attr(not(feature = "diagnostics"), allow(unused_variables))]
    let (piece, heap, again) = lock(&TEXTURES).take_ripe(info.SizeInBytes, info.Alignment.max(1), now(), Ripe::now(), || {
        let desc = D3D12_HEAP_DESC {
            SizeInBytes: BLOCK,
            Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
            Alignment: 0,
            Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES | crate::host::not_resident(),
        };
        let mut heap: Option<ID3D12Heap> = None;
        // SAFETY: plain creation.
        if let Err(e) = unsafe { device.CreateHeap(&desc, &mut heap) } {
            crate::residency::allocation_error(&e);
            tracing::warn!(error = %e, "no block of texture memory");
        }
        if let Some(h) = &heap
            && let Err(e) = crate::host::resident(device, h).and_then(|()| crate::host::mapped(device))
        {
            crate::residency::allocation_error(&e);
            tracing::warn!(error = %e, "a block of texture memory is not resident");
            return None;
        }
        heap
    })?;
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: the piece is no one else's; the heap lives while a piece of
    // it is taken.
    let result = unsafe { device.CreatePlacedResource(&heap, piece.start, &d, state, None, &mut made) };
    match (result, made) {
        (Ok(()), Some(made)) => {
            HELD.fetch_add(piece.len, Ordering::Relaxed);
            counted(piece, small, true);
            give_back_with(&made, &TEXTURE_KEY, &TEXTURES, piece, small);
            made_now(&made);
            #[cfg(feature = "diagnostics")]
            {
                crate::book::made(&made, || "a texture in a block".into());
                where_the_card_reads(&heap, &made, piece);
                crate::book::block(&heap, &made, piece.start, BLOCK);
                crate::book::note(made.as_raw() as usize, || {
                    let block = lock(&TEXTURES).blocks.get(piece.block).and_then(Option::as_ref).map(|b| (b.made, b.since));
                    let (submission, since) = block.unwrap_or_default();
                    format!(
                        "; piece {:#x}+{:#x} of block {} {:#x} made {:.1} s before it at submission {submission}, used before: {again}, made at submissions {:?}",
                        piece.start,
                        piece.len,
                        piece.block,
                        heap.as_raw() as usize,
                        now().saturating_sub(since) as f64 / 1e3,
                        crate::host::submissions()
                    )
                });
            }
            Some(made)
        }
        _ => {
            lock(&TEXTURES).give(piece, now());
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_are_cut_aligned_and_join_again() {
        let mut r = Ranges::new(1024);
        assert_eq!(r.take(100, 64), Some(0));
        assert_eq!(r.take(100, 64), Some(128));
        assert_eq!(r.take(28, 4), Some(100));
        assert_eq!(r.take(2000, 4), None);
        r.give(128, 100);
        r.give(0, 100);
        assert!(!r.whole(1024));
        r.give(100, 28);
        assert!(r.whole(1024));
    }

    #[test]
    fn the_census_counts_what_is_free_resting_and_how_full_blocks_are() {
        let mut pool: Pool<u32> = Pool::new(2);
        let (kept, ..) = pool.take(BLOCK / 2, 64 << 10, 0, || Some(1)).unwrap();
        let (given, ..) = pool.take(1 << 20, 64 << 10, 0, || Some(1)).unwrap();
        assert_eq!((kept.start, given.start), (0, BLOCK / 2));
        let c = pool.census();
        assert_eq!((c.blocks, c.empty, c.ranges, c.resting), (1, 0, 1, 0));
        assert_eq!(c.free, BLOCK / 2 - (1 << 20));
        assert_eq!(c.full, [0, 0, 1, 0]);
        // A piece given back rests: neither held nor free.
        pool.give(given, 0);
        let c = pool.census();
        assert_eq!((c.resting, c.free, c.full), (1 << 20, BLOCK / 2 - (1 << 20), [0, 0, 1, 0]));
        pool.reclaim(REST, 2, false);
        let c = pool.census();
        assert_eq!((c.resting, c.free, c.ranges, c.largest, c.wide), (0, BLOCK / 2, 1, BLOCK / 2, BLOCK / 2));
        assert_eq!(c.full, [0, 0, 1, 0]);
    }

    #[test]
    fn textures_are_counted_by_their_piece() {
        assert_eq!([0x1_0000, 0x1_0001, 0x4_0000, 0x10_0000, 0x40_0000, 0x40_0001].map(class), [0, 1, 1, 2, 3, 4]);
    }

    #[test]
    fn empty_blocks_stay_while_the_card_has_room() {
        assert_eq!(spares_of(Some([100, 84, 0, 0]), true, false), SPARE_KEPT);
        assert_eq!(spares_of(Some([100, 85, 0, 0]), true, false), SPARE);
        assert_eq!(spares_of(Some([100, 10, 0, 0]), false, false), SPARE);
        assert_eq!(spares_of(None, true, false), SPARE);
    }

    #[test]
    fn staging_pool_reuses_piece_after_staging_rest() {
        let mut pool = Pool::with_rest(STAGING_KEPT, STAGING_REST);
        let (first, _, again) = pool.take(4096, 512, 100, || Some(1)).unwrap();
        assert!(!again);
        pool.give(first, 100);
        let (other, _, _) = pool.take(4096, 512, 100 + STAGING_REST - 1, || Some(2)).unwrap();
        assert_ne!(other.start, first.start);
        let (reused, _, again) = pool.take(4096, 512, 100 + STAGING_REST, || Some(3)).unwrap();
        assert_eq!((reused.block, reused.start, again), (first.block, first.start, true));
    }

    #[test]
    fn spares_follow_the_cards_headroom_when_asked() {
        const GIB: u64 = 1 << 30;
        let budget_of = |gib: u64| gib * GIB;
        assert_eq!(spares_of(Some([budget_of(24), budget_of(10), 0, 0]), true, true), SPARE_KEPT);
        assert_eq!(spares_of(Some([budget_of(16), budget_of(12), 0, 0]), true, true), 12);
        assert_eq!(spares_of(Some([budget_of(16), budget_of(15), 0, 0]), true, true), SPARE);
        assert_eq!(spares_of(Some([budget_of(16), budget_of(12), 0, 0]), false, true), SPARE);
        assert_eq!(spares_of(None, true, true), SPARE);
        assert_eq!(spares_of(Some([budget_of(16), budget_of(12), 0, 0]), true, false), SPARE_KEPT);
        assert_eq!(spares_of(Some([budget_of(16), budget_of(15), 0, 0]), true, false), SPARE);
    }

    #[test]
    fn tex_spare_limit_drops_to_zero_under_commit_pressure() {
        use crate::residency::ResidencyTier::*;
        assert_eq!(tex_spare_limit(8, Green, Green, false), 8);
        assert_eq!(tex_spare_limit(8, Green, Yellow, false), 1);
        assert_eq!(tex_spare_limit(8, Green, Orange, false), 0);
        assert_eq!(tex_spare_limit(8, Green, Red, false), 0);
        assert_eq!(tex_spare_limit(8, Green, Green, true), 0);
        assert_eq!(tex_spare_limit(8, Yellow, Green, false), 1);
        assert_eq!(tex_spare_limit(8, Orange, Green, false), 0);
    }

    #[test]
    fn a_failed_block_is_not_retried_for_each_small_upload() {
        let mut pool: Pool<u32> = Pool::new(2);
        let calls = std::cell::Cell::new(0);
        let refuse = || { calls.set(calls.get() + 1); None };
        for size in [704008, 179720, 179720, 24080, 48648, 524288, 89616, 351760] {
            assert!(pool.take(size, 512, 12, refuse).is_none());
        }
        assert_eq!(calls.get(), 1);
        assert!(pool.take(24080, 512, 1012, || Some(1)).is_some());
    }

    #[test]
    fn budget_tick_reclaims_idle_blocks_without_reusing_live_or_resting_pieces() {
        let mut pool = Pool::new(STAGING_KEPT);
        let (held, _, _) = pool.take(BLOCK / 2, 1, 0, || Some(1)).unwrap();
        let (resting, _, _) = pool.take(BLOCK / 2, 1, 0, || Some(2)).unwrap();
        pool.give(resting, 0);
        for i in 0..12 {
            pool.add(i, 0);
        }
        pool.reclaim(0, SPARE_KEPT, true);
        assert_eq!(pool.blocks(), STAGING_KEPT + 1);
        pool.reclaim(REST - 1, SPARE, true);
        assert_eq!(pool.blocks(), SPARE + 1);
        assert_eq!(pool.resting.len(), 1);
        pool.reclaim(REST, 0, true);
        assert_eq!(pool.blocks(), 1);
        assert!(pool.resting.is_empty());
        pool.give(held, REST);
        pool.reclaim(2 * REST, 0, true);
        assert_eq!(pool.blocks(), 0);
    }

    #[test]
    fn pieces_never_overlap_and_rest_before_they_are_used_again() {
        let mut pool: Pool<u32> = Pool::new(SPARE);
        let made = std::cell::Cell::new(0);
        let make = || {
            made.set(made.get() + 1);
            Some(made.get())
        };
        let mut taken: Vec<Piece> = Vec::new();
        for i in 0..500u64 {
            let (p, _, again) = pool.take(65536 * (1 + i % 7), 65536, 0, make).unwrap();
            assert!(!again);
            assert!(taken.iter().all(|q| q.block != p.block || p.start + p.len <= q.start || q.start + q.len <= p.start));
            taken.push(p);
        }
        let blocks = pool.blocks();
        assert!(blocks >= 2);
        // Given back at 10: not used again before 10 + REST.
        let first = taken[0];
        pool.give(first, 10);
        let (p, _, _) = pool.take(first.len, 65536, 10 + REST - 1, make).unwrap();
        assert_ne!((p.block, p.start), (first.block, first.start));
        let (q, _, again) = pool.take(first.len, 65536, 10 + REST, make).unwrap();
        assert_eq!((q.block, q.start, again), (first.block, first.start, true));
        // Everything back: the empty blocks past the spare ones go.
        for p in taken.drain(1..).chain([p, q]) {
            pool.give(p, 20);
        }
        pool.rested(20 + REST);
        assert_eq!(pool.blocks(), blocks.min(SPARE));
        // Too big for a block, and a block that cannot be made.
        assert!(pool.take(BLOCK, 65536, 30, make).is_none());
        let mut none: Pool<u32> = Pool::new(SPARE);
        assert!(none.take(65536, 65536, 0, || None).is_none());
    }

    #[test]
    fn pieces_come_from_blocks_older_than_the_lists_that_run() {
        let mut pool: Pool<u64> = Pool::new(SPARE_KEPT);
        let made = std::cell::Cell::new(0);
        let make = || {
            made.set(made.get() + 1);
            Some(made.get())
        };
        let at = |started, finished| Ripe { started, finished, ahead: 2 };
        let take = |pool: &mut Pool<u64>, ripe| pool.take_ripe(BLOCK / 2, 65536, 0, ripe, make).unwrap().1;
        // Nothing runs: at once, and two are made ahead, one a time.
        assert_eq!(take(&mut pool, at(0, 0)), 1);
        assert_eq!(made.get(), 2);
        assert_eq!(take(&mut pool, at(0, 0)), 1);
        assert_eq!(made.get(), 3);
        // 4 is made while submission 5 runs.
        assert_eq!(take(&mut pool, at(5, 4)), 2);
        assert_eq!(made.get(), 4);
        assert_eq!(take(&mut pool, at(5, 4)), 2);
        assert_eq!(take(&mut pool, at(6, 4)), 3);
        assert_eq!(take(&mut pool, at(6, 4)), 3);
        // None is ripe: the oldest; it is ripe once 5 has finished.
        assert_eq!(take(&mut pool, at(7, 4)), 4);
        assert_eq!(take(&mut pool, at(7, 5)), 4);
        // A whole block's worth too.
        assert_eq!(pool.take_ripe(BLOCK, 65536, 0, at(8, 7), make).unwrap().1, 5);
        // Off: the first with room, whatever its age, none ahead.
        let n = made.get();
        assert_eq!(pool.take(BLOCK / 2, 65536, 0, make).unwrap().1, 6);
        assert_eq!(made.get(), n);
        assert!(pool.take(BLOCK, 65536, 0, make).is_none());
    }

    /// A pooled texture's piece comes back when its last reference goes, not
    /// before; its staging piece begins as zeros.
    #[test]
    fn a_texture_gives_its_piece_back_when_it_goes() {
        let Some(host) = crate::host::host() else { return };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 256,
            Height: 256,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            ..Default::default()
        };
        // SAFETY: a valid description.
        let Some(t) = (unsafe { texture(&host.device, &desc, D3D12_RESOURCE_STATE_COMMON) }) else { return };
        assert_eq!(crate::host::references(&t), 1, "what the texture holds is no reference to it");
        let resting = || lock(&TEXTURES).resting.len();
        let before = resting();
        let other = t.clone();
        drop(t);
        assert_eq!(resting(), before);
        drop(other);
        assert_eq!(resting(), before + 1);
        // SAFETY: the piece's mapping, 4096 bytes of it ours.
        unsafe {
            let (piece, _, at, data) = staging(host, 4096).unwrap();
            assert!(at.is_multiple_of(512));
            std::ptr::write_bytes(data, 0xAB, 4096);
            drop(piece);
            lock(&STAGING).rested(u64::MAX);
            let (_piece, _, _, data) = staging(host, 4096).unwrap();
            assert!((0..4096).all(|i| *data.add(i) == 0));
            // SAFETY: plain query.
            assert!(host.device.GetDeviceRemovedReason().is_ok());
        }
    }

    #[test]
    fn take_existing_give_ready_and_reusable_bytes() {
        let mut pool: Pool<u64> = Pool::with_rest(2, 0);
        assert_eq!(pool.reusable_bytes(0), 0);
        assert!(pool.take_existing(65536, 65536, 0).is_none());

        let (p1, b1, again1) = pool.take(65536, 65536, 0, || Some(42)).unwrap();
        assert_eq!(b1, 42);
        assert!(!again1);
        assert_eq!(pool.reusable_bytes(0), BLOCK - 65536);

        // Failed placement returns slice immediately without waiting for rest.
        pool.give_ready(p1);
        assert_eq!(pool.reusable_bytes(0), BLOCK);

        let (_p2, b2, again2) = pool.take_existing(65536, 65536, 0).unwrap();
        assert_eq!(b2, 42);
        assert!(again2);
    }

    #[test]
    fn card_uav_and_bar_window_placed_pools_work_on_hardware() {
        let Some(host) = crate::host::host() else { return };
        let blocks_before = lock(&CARD_UAV).blocks();
        let Some((u1, _reused1)) = card_uav(host, 65536) else { return };
        let Some((u2, _reused2)) = card_uav(host, 65536) else { return };
        assert_ne!(
            unsafe { u1.GetGPUVirtualAddress() },
            unsafe { u2.GetGPUVirtualAddress() },
            "suballocated card_uav slices must have distinct GPU addresses"
        );
        assert!(lock(&CARD_UAV).blocks() <= blocks_before + 1);
        let resting_before = lock(&CARD_UAV).resting.len();
        drop(u1);
        assert_eq!(lock(&CARD_UAV).resting.len(), resting_before + 1);
        drop(u2);
        assert_eq!(lock(&CARD_UAV).resting.len(), resting_before + 2);
        lock(&CARD_UAV).rested(u64::MAX);
        let (u3, reused3) = card_uav(host, 65536).expect("card_uav reused");
        assert!(reused3, "reclaimed card_uav slot must report reused=true for GPU zeroing");
        drop(u3);
        lock(&CARD_UAV).rested(u64::MAX);
        assert!(unsafe { host.device.GetDeviceRemovedReason() }.is_ok());
    }
}
