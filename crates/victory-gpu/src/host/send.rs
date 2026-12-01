//! What goes up to copies in the card's memory goes up as it was when its
//! submission was prepared (`VICTORY_SEND_OWN`, on by default; `0`: as
//! before).
//!
//! The sends were copies out of the copies' CPU sides, which the card makes
//! when it comes to the submission. By then later submissions are prepared
//! (two frames of them with `VICTORY_RELAY`), and their refreshes have
//! written the same CPU sides: the earlier submission's shaders then read a
//! later one's bytes. For what the title's CPU writes that is as on the
//! console (it does not write what the card still reads). But the title's
//! own buffer copies are commands in its lists, and those are done by us
//! when a submission is prepared: "a value to a buffer, a draw that reads
//! it" in one submission and the same with another value in the next is
//! ordinary, and both draws read the second value.
//!
//! So each submission's bytes are taken out of the CPU sides into memory of
//! the submission's own when they are taken from the dirty lists, and the
//! card copies them from there. Runs of a few words, which a refresh that
//! sends only what changed makes many of, go as pairs of offset and value,
//! stored by one dispatch per copy; the others as a copy each.

use super::*;
use crate::shadow::Shadow;

pub(super) fn own() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_SEND_OWN").is_none_or(|v| v != "0"))
}

/// Runs up to this many bytes go as pairs.
const SHORT: usize = 256;

/// Whether a run of `len` bytes at offset `at` of a copy goes as pairs.
fn short(at: usize, len: usize) -> bool {
    len <= SHORT && at.is_multiple_of(4) && len.is_multiple_of(4)
}

/// Whether a run of `len` bytes at offset `at` of a copy in the card's memory
/// is no copy command of its own, but pairs of one dispatch.
pub(crate) fn goes_as_words(at: usize, len: usize) -> bool {
    own() && short(at, len)
}

/// Whether the title's bytes that go in under flights' writes
/// (`Shadow::merge_under_writes`) go in by whole words
/// (`VICTORY_UNDER_WORDS=0`: by the bytes that changed, as before).
///
/// By bytes nearly every run (a float's three low bytes) was a copy command
/// of its own, and a submission with more than 4,096 of them stood until the
/// flights had landed: 4 to 14 ms of a steady frame (session play-1125-0203:
/// "more changed runs than a submission sends up"), for some 20 KB. Whole
/// words are pairs of one dispatch, and are not counted.
///
/// A word is taken to be the title's or the shaders', not shared: where the
/// title changed a byte of a word of which a flight's shader writes another
/// byte, that byte is as it was before the flight. The landing rests on the
/// same ([`crate::shadow::exact_back`]).
pub(crate) fn words_under() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| own() && std::env::var_os("VICTORY_UNDER_WORDS").is_none_or(|v| v != "0"))
}

const SCATTER: &str = r#"
#define RS "RootConstants(num32BitConstants=2, b0), SRV(t0), UAV(u0)"
cbuffer Part : register(b0) { uint at; uint count; };
ByteAddressBuffer pairs : register(t0);
RWByteAddressBuffer card : register(u0);
[RootSignature(RS)]
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (id.x >= count) return;
    uint2 p = pairs.Load2(at + id.x * 8u);
    card.Store(p.x, p.y);
}
"#;

struct Pass {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
}

fn pass(host: &Host) -> Option<&'static Pass> {
    static PASS: OnceLock<Option<Pass>> = OnceLock::new();
    PASS.get_or_init(|| {
        let code = compile(SCATTER, windows::core::s!("main"), windows::core::s!("cs_5_1")).ok()?;
        // SAFETY: the code lives through the calls; the root signature is
        // inside it.
        unsafe {
            let root: ID3D12RootSignature = host.device.CreateRootSignature(0, &code).ok()?;
            let pso: ID3D12PipelineState = host
                .device
                .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&root),
                    CS: D3D12_SHADER_BYTECODE {
                        pShaderBytecode: code.as_ptr().cast(),
                        BytecodeLength: code.len(),
                    },
                    ..Default::default()
                })
                .ok()?;
            name(&pso, || "victory: changed words sent to the card".into());
            Some(Pass { root, pso })
        }
    })
    .as_ref()
}

/// Memory a submission's sends come from, mapped.
pub(super) struct Memory {
    buffer: ID3D12Resource,
    data: usize,
    size: u64,
}

// SAFETY: a D3D12 object (free-threaded) and its mapping, with one owner.
unsafe impl Send for Memory {}

/// What submissions that have run gave back.
static SPARE: Mutex<Vec<Memory>> = Mutex::new(Vec::new());

/// At most this much is kept (of the card's memory, with [`on_card`]).
fn kept() -> u64 {
    if on_card() {
        256 << 20
    } else if crate::residency::limited_host_ram() {
        192 << 20
    } else {
        768 << 20
    }
}

/// Whether the memory lies in the card's memory, written by the CPU through
/// the bus (`VICTORY_SEND_BAR=1`): the copies on the card's drawing queue, which
/// nothing overlaps, then cross no bus. In a captured frame they took 5.4 ms of
/// the card's 30 (342 copies), and take 0.4 this way; but filling it takes the
/// submitting thread 8-9 ms a frame instead of 3 (73-93 MB, run card-3 against
/// card-1), so it is a loss while the card waits for that thread: off by
/// default.
fn on_card() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_SEND_BAR").is_some_and(|v| v == "1"))
}

/// Whether send staging buffers use cached `L0 WRITE_BACK` system memory
/// (`VICTORY_SEND_WB=0` falls back to `D3D12_HEAP_TYPE_UPLOAD` WC).
fn use_wb() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_SEND_WB").is_none_or(|v| v != "0"))
}

/// Rounds a submission upload buffer request: powers of two up to 16 MiB
/// (minimum 8 MiB so 1–8 MiB submissions share one reusable bucket without
/// fragmenting), then 8 MiB steps above 16 MiB so a 33 MiB frame allocates
/// 40 MiB instead of jumping to 64 MiB. Adapted from Whiplash-NVIDIA (GPL-3.0-or-later).
fn round_send_size(size: u64) -> u64 {
    const MIN: u64 = 8 << 20;
    const STEP_THRESHOLD: u64 = 16 << 20;
    const STEP: u64 = 8 << 20;
    if size <= STEP_THRESHOLD {
        size.max(MIN).next_power_of_two()
    } else {
        size.next_multiple_of(STEP)
    }
}

fn memory(host: &Host, size: u64) -> Option<Memory> {
    {
        let mut spare = SPARE.lock().unwrap_or_else(|e| e.into_inner());
        let fit = spare.iter().enumerate().filter(|(_, m)| m.size >= size).min_by_key(|(_, m)| m.size).map(|(i, _)| i);
        if let Some(i) = fit {
            return Some(spare.swap_remove(i));
        }
    }
    let started = std::time::Instant::now();
    let size = round_send_size(size);
    let mapped = if on_card() {
        host.mapped_card_buffer(size, false)
    } else if use_wb() {
        host.send_buffer(size)
    } else {
        None
    };
    let (buffer, data) = match mapped {
        Some(made) => made,
        None => host.upload_buffer(size)?,
    };
    STATS[4].fetch_add(1, Ordering::Relaxed);
    STATS[5].fetch_add(started.elapsed().as_micros() as u64, Ordering::Relaxed);
    name(&buffer, || "bytes a submission sends up".into());
    Some(Memory {
        buffer,
        data: data as usize,
        size,
    })
}

/// Returns indices (in descending order for safe `swap_remove`) to drop from a
/// spare pool of `sizes` so total kept bytes stay `<= keep` while retaining the
/// largest working-set buffers that fit within `keep`.
fn trim_drop_indices(sizes: &[u64], keep: u64) -> Vec<usize> {
    if keep == 0 {
        return (0..sizes.len()).rev().collect();
    }
    let mut order: Vec<usize> = (0..sizes.len()).collect();
    order.sort_by(|&a, &b| sizes[b].cmp(&sizes[a]).then_with(|| a.cmp(&b)));
    let mut kept_bytes = 0u64;
    let mut drop_indices = Vec::new();
    for idx in order {
        let s = sizes[idx];
        if kept_bytes + s <= keep {
            kept_bytes += s;
        } else {
            drop_indices.push(idx);
        }
    }
    drop_indices.sort_unstable_by(|a, b| b.cmp(a));
    drop_indices
}

fn trim_spare_vec(spare: &mut Vec<Memory>, keep: u64) -> Vec<Memory> {
    if keep == 0 {
        return std::mem::take(spare);
    }
    let total: u64 = spare.iter().map(|m| m.size).sum();
    if total <= keep {
        return Vec::new();
    }
    let sizes: Vec<u64> = spare.iter().map(|m| m.size).collect();
    let mut dropped = Vec::new();
    for idx in trim_drop_indices(&sizes, keep) {
        dropped.push(spare.swap_remove(idx));
    }
    dropped
}

/// The submission has run.
pub(super) fn give_back(memory: Memory) {
    let dropped = {
        let mut spare = SPARE.lock().unwrap_or_else(|e| e.into_inner());
        spare.push(memory);
        trim_spare_vec(&mut spare, kept())
    };
    drop(dropped);
}

/// Drops excess spare upload buffers until at most `keep` bytes remain,
/// retaining the largest working-set buffers that fit within `keep`.
pub(super) fn trim_to(keep: u64) {
    let dropped = {
        let mut spare = SPARE.lock().unwrap_or_else(|e| e.into_inner());
        trim_spare_vec(&mut spare, keep)
    };
    drop(dropped);
}

/// Since the last frame-rate line: `[0]` bytes copied, `[1]` runs copied,
/// `[2]` words stored, `[3]` total us, `[4]` alloc misses, `[5]` alloc us,
/// `[6]` fused pack/copy us, `[7]` planning/overhead us.
pub(super) static STATS: [std::sync::atomic::AtomicU64; 8] = [const { std::sync::atomic::AtomicU64::new(0) }; 8];

/// One copy's sends: ranges copied (offset in the copy, in the memory,
/// bytes), and its pairs (where in the memory, how many).
struct Copy {
    runs: Vec<(usize, u64, usize)>,
    pairs: (u64, u32),
}

/// Where a submission's bytes are taken to.
pub(super) struct Own {
    memory: Memory,
    copies: Vec<Copy>,
}

/// Runs whose pairs are one piece of work.
const RUNS_AT_A_TIME: usize = 4096;

/// Target byte size per bulk-copy worker slice in the fused `each_under` pass.
const COPY_SLICE_BYTES: usize = 256 << 10;

/// Takes what `dirty` sends up out of the CPU sides in one fused parallel pass.
pub(super) fn take(host: &Host, dirty: &[(std::sync::Arc<Shadow>, Vec<(usize, usize)>)]) -> Option<Own> {
    let began = std::time::Instant::now();
    pass(host)?;
    // Runs of whole words of the copy: only those are pairs. (A byte beside
    // them in a word may be the card's.)
    let short = |&(a, b): &(usize, usize)| short(a, b - a);
    let mut at = 0u64;
    let mut copies = Vec::with_capacity(dirty.len());
    let mut total_runs = 0usize;
    let mut total_bytes = 0u64;
    for (_, ranges) in dirty {
        let mut runs = Vec::new();
        let mut words = 0usize;
        for &(a, b) in ranges {
            let len = b - a;
            if short(&(a, b)) {
                words += len / 4;
            } else {
                runs.push((a, at, len));
                total_bytes += len as u64;
                at += (len as u64).next_multiple_of(16);
            }
        }
        total_runs += runs.len();
        copies.push(Copy { runs, pairs: (at, words as u32) });
        at += (words as u64 * 8).next_multiple_of(16);
    }
    if at == 0 {
        return None;
    }
    let alloc_us_before = STATS[5].load(Ordering::Relaxed);
    let memory = memory(host, at)?;
    let mut moves: Vec<(usize, usize, usize)> = Vec::with_capacity(total_runs);
    let mut scatter_work: Vec<(usize, &[(usize, usize)], usize)> = Vec::new();
    for ((shadow, ranges), copy) in dirty.iter().zip(&copies) {
        let from = shadow.card_data() as usize;
        for &(a, to, n) in &copy.runs {
            let mut off = 0usize;
            while off < n {
                let step = (n - off).min(COPY_SLICE_BYTES);
                moves.push((from + a + off, memory.data + to as usize + off, step));
                off += step;
            }
        }
        if copy.pairs.1 == 0 {
            continue;
        }
        let mut to = memory.data + copy.pairs.0 as usize;
        if ranges.len() <= RUNS_AT_A_TIME {
            scatter_work.push((from, ranges, to));
        } else {
            for chunk in ranges.chunks(RUNS_AT_A_TIME) {
                let words: usize = chunk.iter().filter(|r| short(r)).map(|r| (r.1 - r.0) / 4).sum();
                if words > 0 {
                    scatter_work.push((from, chunk, to));
                    to += words * 8;
                }
            }
        }
    }
    enum FusedItem {
        Scatter(usize),
        CopySlice(usize, usize),
    }
    let mut items: Vec<FusedItem> = Vec::with_capacity(scatter_work.len() + (total_bytes as usize / COPY_SLICE_BYTES) + 1);
    for idx in 0..scatter_work.len() {
        items.push(FusedItem::Scatter(idx));
    }
    let mut move_start = 0usize;
    let mut slice_bytes = 0usize;
    for (i, m) in moves.iter().enumerate() {
        slice_bytes += m.2;
        if slice_bytes >= COPY_SLICE_BYTES {
            items.push(FusedItem::CopySlice(move_start, i + 1));
            move_start = i + 1;
            slice_bytes = 0;
        }
    }
    if move_start < moves.len() {
        items.push(FusedItem::CopySlice(move_start, moves.len()));
    }
    let work_started = std::time::Instant::now();
    crate::land::each_under(items.len(), &|i| match items[i] {
        FusedItem::Scatter(si) => {
            let (from, ranges, to) = scatter_work[si];
            let mut out = to as *mut [u32; 2];
            let mut buf = [[0u32; 2]; 8];
            let mut bi = 0usize;
            for &(a, b) in ranges.iter().filter(|r| short(r)) {
                for offset in (a..b).step_by(4) {
                    // SAFETY: inside `from`'s mapped CPU side and `out`'s
                    // dedicated slice of `memory.buffer`.
                    unsafe {
                        let word = ((from + offset) as *const u32).read_unaligned();
                        buf[bi] = [offset as u32, word];
                        bi += 1;
                        if bi == 8 {
                            std::ptr::copy_nonoverlapping(buf.as_ptr(), out, 8);
                            out = out.add(8);
                            bi = 0;
                        }
                    }
                }
            }
            if bi > 0 {
                // SAFETY: `out` has room for all remaining `bi` pairs.
                unsafe { std::ptr::copy_nonoverlapping(buf.as_ptr(), out, bi) };
            }
        }
        FusedItem::CopySlice(lo, hi) => {
            for &(src, dst, len) in &moves[lo..hi] {
                // SAFETY: non-overlapping source (`shadow`) and destination (`memory.buffer`).
                unsafe { std::ptr::copy_nonoverlapping(src as *const u8, dst as *mut u8, len) };
            }
        }
    });
    let work_us = work_started.elapsed().as_micros() as u64;
    let total_us = began.elapsed().as_micros() as u64;
    let alloc_us_delta = STATS[5].load(Ordering::Relaxed).saturating_sub(alloc_us_before);
    STATS[0].fetch_add(total_bytes, Ordering::Relaxed);
    STATS[1].fetch_add(total_runs as u64, Ordering::Relaxed);
    STATS[2].fetch_add(copies.iter().map(|c| u64::from(c.pairs.1)).sum(), Ordering::Relaxed);
    STATS[3].fetch_add(total_us, Ordering::Relaxed);
    STATS[6].fetch_add(work_us, Ordering::Relaxed);
    STATS[7].fetch_add(total_us.saturating_sub(work_us.saturating_add(alloc_us_delta)), Ordering::Relaxed);
    Some(Own { memory, copies })
}

impl Own {
    /// Records the sends into `list`; the copies that `looked` says are in
    /// `COPY_DEST`, the others in the common state. Those with a "before" are
    /// left readable by compute shaders.
    ///
    /// # Safety
    /// An open list of ours, whose compute state is set anew behind this.
    pub(super) unsafe fn record(
        &self,
        host: &Host,
        list: &ID3D12GraphicsCommandList,
        dirty: &[(std::sync::Arc<Shadow>, Vec<(usize, usize)>)],
        looked: impl Fn(&Shadow) -> bool,
    ) {
        let read = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
        let write = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
        let dest = D3D12_RESOURCE_STATE_COPY_DEST;
        let (mut first, mut last) = (Vec::new(), Vec::new());
        for ((shadow, _), copy) in dirty.iter().zip(&self.copies) {
            for &(a, from, n) in &copy.runs {
                // SAFETY: the caller's; live buffers, ranges inside them.
                unsafe { list.CopyBufferRegion(&shadow.buffer, a as u64, &self.memory.buffer, from, n as u64) };
            }
            let mut state = (looked(shadow) || !copy.runs.is_empty()).then_some(dest);
            if copy.pairs.1 > 0 {
                if let Some(was) = state {
                    first.push(transition(&shadow.buffer, was, write));
                }
                state = Some(write);
            }
            let hashed = shadow.card_sides().is_some_and(|(_, before, _)| before.is_some());
            if let Some(was) = state
                && hashed
                && (!copy.runs.is_empty() || copy.pairs.1 > 0)
            {
                last.push(transition(&shadow.buffer, was, read));
            }
        }
        // SAFETY: the caller's; live objects.
        unsafe {
            if !first.is_empty() {
                list.ResourceBarrier(&first);
            }
            if let Some(pass) = pass(host)
                && self.copies.iter().any(|c| c.pairs.1 > 0)
            {
                list.SetComputeRootSignature(&pass.root);
                list.SetPipelineState(&pass.pso);
                list.SetComputeRootShaderResourceView(1, self.memory.buffer.GetGPUVirtualAddress());
                for ((shadow, _), copy) in dirty.iter().zip(&self.copies).filter(|(_, c)| c.pairs.1 > 0) {
                    list.SetComputeRootUnorderedAccessView(2, shadow.buffer.GetGPUVirtualAddress());
                    const MOST: u32 = 64 * D3D12_CS_DISPATCH_MAX_THREAD_GROUPS_PER_DIMENSION;
                    let (at, words) = copy.pairs;
                    let mut done = 0;
                    while done < words {
                        let n = (words - done).min(MOST);
                        let constants = [at as u32 + done * 8, n];
                        list.SetComputeRoot32BitConstants(0, 2, constants.as_ptr().cast(), 0);
                        list.Dispatch(n.div_ceil(64), 1, 1);
                        done += n;
                    }
                }
            }
            if !last.is_empty() {
                list.ResourceBarrier(&last);
            }
        }
    }

    /// The memory, to be kept until the submission has run.
    pub(super) fn memory(self) -> Memory {
        self.memory
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trim_drops_excess_while_retaining_largest_buffers() {
        let mib = 1 << 20;
        let apply = |sizes: &[u64], keep: u64| {
            let mut v = sizes.to_vec();
            for idx in trim_drop_indices(&v, keep) {
                v.swap_remove(idx);
            }
            v.sort_unstable();
            v
        };
        assert_eq!(apply(&[8 * mib, 16 * mib, 40 * mib], 48 * mib), vec![8 * mib, 40 * mib]);
        assert!(apply(&[8 * mib, 16 * mib], 0).is_empty());
    }

    #[test]
    fn send_buffer_size_rounds_by_8_mib_above_16_mib() {
        assert_eq!(round_send_size(0), 8 << 20);
        assert_eq!(round_send_size(256 << 10), 8 << 20);
        assert_eq!(round_send_size(8 << 20), 8 << 20);
        assert_eq!(round_send_size((8 << 20) + 1), 16 << 20);
        assert_eq!(round_send_size(16 << 20), 16 << 20);
        assert_eq!(round_send_size((16 << 20) + 1), 24 << 20);
        assert_eq!(round_send_size(33 << 20), 40 << 20);
        assert_eq!(round_send_size(48 << 20), 48 << 20);
    }

    #[test]
    fn send_take_and_record_copies_runs_and_scatters_to_card() {
        let Some(host) = crate::host::host() else {
            return;
        };
        const LEN: usize = 512 << 10;
        let card = host.uav_buffer(LEN as u64).expect("card buffer");
        let (staging, ptr) = host.shared_buffer_now(LEN as u64).expect("staging buffer");
        let mut expected = vec![0u8; LEN];
        // Leave unwritten regions zero; fill one long run (> 256 B) and two short dword runs (<= 256 B).
        let long_run = (4096usize, 4096usize + 65536 + 128);
        let short_run_1 = (128usize, 144usize);
        let short_run_2 = (300_000usize, 300_256usize);
        for off in long_run.0..long_run.1 {
            expected[off] = ((off * 31) ^ (off >> 7)) as u8;
        }
        for &(a, b) in &[short_run_1, short_run_2] {
            for off in a..b {
                expected[off] = ((off * 17) ^ 0xA5) as u8;
            }
        }
        // SAFETY: `ptr` maps `LEN` bytes of freshly allocated write-back staging memory.
        unsafe { std::ptr::copy_nonoverlapping(expected.as_ptr(), ptr, LEN) };

        let shadow = crate::shadow::Shadow::card_test_shadow(card, staging, ptr, 0x2000_0000, LEN as u64);
        let dirty = vec![(shadow.clone(), vec![short_run_1, long_run, short_run_2])];
        let own = take(host, &dirty).expect("send::take");
        let list = host.new_list().expect("host list");
        // SAFETY: open list, live resources, `shadow.buffer` starts in COMMON.
        unsafe { own.record(host, &list.list, &dirty, |_| false) };
        list.close();
        host.execute(&[&list]);
        give_back(own.memory());

        let mut actual = vec![0u8; LEN];
        assert!(host.readback_buffer_now(&shadow.buffer, 0, &mut actual));
        assert_eq!(&actual[long_run.0..long_run.1], &expected[long_run.0..long_run.1], "long run mismatch");
        assert_eq!(&actual[short_run_1.0..short_run_1.1], &expected[short_run_1.0..short_run_1.1], "short run 1 mismatch");
        assert_eq!(&actual[short_run_2.0..short_run_2.1], &expected[short_run_2.0..short_run_2.1], "short run 2 mismatch");
    }

    #[test]
    #[ignore]
    fn bench_send_take_paths() {
        let Some(host) = crate::host::host() else {
            eprintln!("no D3D12 host available");
            return;
        };
        const SRC_SIZE: usize = 64 << 20;
        let (_src_res, src_ptr) = host.shared_buffer_now(SRC_SIZE as u64).expect("src shared buffer");
        let src = src_ptr as usize;
        // Deterministic initialization of 64 MiB source staging buffer.
        for i in (0..SRC_SIZE).step_by(4096) {
            unsafe { ((src + i) as *mut u32).write(i as u32) };
        }

        // Build per-submission workload: 16 submissions = 1 Series X frame (~44 MiB in ~1076 runs + ~350k scatter words).
        const SUBS: usize = 16;
        const RUNS_PER_SUB: usize = 68;
        const WORDS_PER_SUB: usize = 21_880;
        let mut big_runs: Vec<(usize, usize)> = Vec::with_capacity(RUNS_PER_SUB);
        let mut x = 0x1234_5678u32;
        let mut next = || -> usize {
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            x as usize
        };
        let mut run_bytes = 0usize;
        for i in 0..RUNS_PER_SUB {
            // Mix 1 KiB..64 KiB ranges averaging ~42 KiB -> ~2.8 MiB/sub -> ~44.8 MiB/frame.
            let len = if i % 4 == 0 { 64 << 10 } else { (1 << 10) + (next() % (60 << 10)) };
            let len = len & !3;
            let off = (next() % (SRC_SIZE - (64 << 10))) & !15;
            big_runs.push((off, off + len));
            run_bytes += len;
        }
        // Short ranges (e.g., 16-64 bytes averaging 16 bytes = 4 words each -> ~5470 short ranges = 21880 words).
        let mut short_ranges: Vec<(usize, usize)> = Vec::new();
        let mut w_count = 0usize;
        while w_count < WORDS_PER_SUB {
            let words = 1 + (next() % 8);
            let len = words * 4;
            let off = (next() % (SRC_SIZE - 256)) & !3;
            short_ranges.push((off, off + len));
            w_count += words;
        }
        let mut all_ranges: Vec<(usize, usize)> = Vec::with_capacity(big_runs.len() + short_ranges.len());
        all_ranges.extend_from_slice(&big_runs);
        all_ranges.extend_from_slice(&short_ranges);
        // Interleave deterministically by offset.
        all_ranges.sort_unstable_by_key(|r| r.0);

        let is_short = |&(a, b): &(usize, usize)| short(a, b - a);
        let mut at = 0u64;
        let mut copy_runs: Vec<(usize, u64, usize)> = Vec::new();
        let mut pair_words = 0usize;
        for &(a, b) in &all_ranges {
            let len = b - a;
            if is_short(&(a, b)) {
                pair_words += len / 4;
            } else {
                copy_runs.push((a, at, len));
                at += (len as u64).next_multiple_of(16);
            }
        }
        let pairs_at = at;
        at += (pair_words as u64 * 8).next_multiple_of(16);
        let need_size = at.next_power_of_two().max(8 << 20);
        println!(
            "Workload: {SUBS} subs/frame, runs_per_sub={} ({:.2} MiB/frame), words_per_sub={pair_words} ({:.0}/frame), buf={:.1} MiB",
            copy_runs.len(),
            (run_bytes * SUBS) as f64 / (1u64 << 20) as f64,
            (pair_words * SUBS) as f64,
            need_size as f64 / (1u64 << 20) as f64
        );

        let make_wb_send = |size: u64| -> Option<(ID3D12Resource, *mut u8)> {
            let heap = D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_CUSTOM,
                CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
                MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
                ..Default::default()
            };
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: size.max(1),
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                Flags: D3D12_RESOURCE_FLAG_NONE,
                ..Default::default()
            };
            let mut buffer: Option<ID3D12Resource> = None;
            let mut ptr = std::ptr::null_mut();
            unsafe {
                host.device
                    .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_GENERIC_READ, None, &mut buffer)
                    .ok()?;
                let buffer = buffer?;
                buffer.Map(0, None, Some(&mut ptr)).ok()?;
                Some((buffer, ptr.cast()))
            }
        };

        let (_, wc_ptr) = host.upload_buffer(need_size).expect("wc buffer");
        let wb_res = make_wb_send(need_size);
        println!("L0 WRITE_BACK GENERIC_READ creation: {}", if wb_res.is_some() { "OK" } else { "FAILED" });

        // Warmup once
        let run_fused = |dst_base: usize, parallel: bool| {
            #[derive(Clone, Copy)]
            enum Task<'a> {
                Scatter(usize, &'a [(usize, usize)]),
                Copy(usize, usize, usize),
            }
            let mut tasks: Vec<Task<'_>> = Vec::new();
            let mut to = dst_base + pairs_at as usize;
            for chunk in all_ranges.chunks(4096) {
                let words: usize = chunk.iter().filter(|r| is_short(r)).map(|r| (r.1 - r.0) / 4).sum();
                if words > 0 {
                    tasks.push(Task::Scatter(to, chunk));
                    to += words * 8;
                }
            }
            const CHUNK: usize = 256 << 10;
            // Group large copies into ~256 KiB slices or execute directly
            for &(a, dst_off, len) in &copy_runs {
                let mut p = 0;
                while p < len {
                    let n = (len - p).min(CHUNK);
                    tasks.push(Task::Copy(src + a + p, dst_base + dst_off as usize + p, n));
                    p += n;
                }
            }
            let exec = |i: usize| match tasks[i] {
                Task::Scatter(to_ptr, ranges) => {
                    let mut out = to_ptr as *mut [u32; 2];
                    let mut buf = [[0u32; 2]; 8];
                    let mut bi = 0usize;
                    for &(a, b) in ranges.iter().filter(|r| is_short(r)) {
                        for off in (a..b).step_by(4) {
                            unsafe {
                                let w = ((src + off) as *const u32).read_unaligned();
                                buf[bi] = [off as u32, w];
                                bi += 1;
                                if bi == 8 {
                                    std::ptr::copy_nonoverlapping(buf.as_ptr(), out, 8);
                                    out = out.add(8);
                                    bi = 0;
                                }
                            }
                        }
                    }
                    if bi > 0 {
                        unsafe { std::ptr::copy_nonoverlapping(buf.as_ptr(), out, bi) };
                    }
                }
                Task::Copy(s, d, n) => unsafe { std::ptr::copy_nonoverlapping(s as *const u8, d as *mut u8, n) },
            };
            if parallel {
                crate::land::each_under(tasks.len(), &exec);
            } else {
                for i in 0..tasks.len() {
                    exec(i);
                }
            }
        };

        let run_orig = |dst_base: usize| {
            let mut work: Vec<(usize, &[(usize, usize)], usize)> = Vec::new();
            let mut to = dst_base + pairs_at as usize;
            for chunk in all_ranges.chunks(RUNS_AT_A_TIME) {
                let words: usize = chunk.iter().filter(|r| is_short(r)).map(|r| (r.1 - r.0) / 4).sum();
                if words > 0 {
                    work.push((src, chunk, to));
                    to += words * 8;
                }
            }
            crate::land::each_under(work.len(), &|i| {
                let (from, ranges, to) = work[i];
                let mut to = to as *mut [u32; 2];
                for &(a, b) in ranges.iter().filter(|r| is_short(r)) {
                    for offset in (a..b).step_by(4) {
                        unsafe {
                            let word = ((from + offset) as *const u32).read_unaligned();
                            to.write([offset as u32, word]);
                            to = to.add(1);
                        }
                    }
                }
            });
            let moves: Vec<(usize, usize, usize)> =
                copy_runs.iter().map(|&(a, to, n)| (src + a, dst_base + to as usize, n)).collect();
            crate::shadow::copy_all(moves);
        };

        // Warmup thread pool + buffers
        run_fused(wc_ptr as usize, true);
        if let Some((_, wb_ptr)) = &wb_res {
            run_fused(*wb_ptr as usize, true);
        }

        // (A) Fresh host.upload_buffer + fused write
        let t_a = std::time::Instant::now();
        for _ in 0..SUBS {
            let (_b, p) = host.upload_buffer(need_size).expect("fresh upload");
            run_fused(p as usize, true);
        }
        println!("(A) Fresh upload_buffer (WC) + fused: {:.2} ms/frame", t_a.elapsed().as_secs_f64() * 1000.0);

        // (B) Reused WC upload_buffer, current 2-pass RUNS_AT_A_TIME=512 + shadow::copy_all
        let t_b = std::time::Instant::now();
        for _ in 0..SUBS {
            run_orig(wc_ptr as usize);
        }
        println!("(B) Reused upload_buffer (WC) + current 2-pass: {:.2} ms/frame", t_b.elapsed().as_secs_f64() * 1000.0);

        // (C1) Reused WC upload_buffer, fused parallel
        let t_c1 = std::time::Instant::now();
        for _ in 0..SUBS {
            run_fused(wc_ptr as usize, true);
        }
        println!("(C1) Reused upload_buffer (WC) + fused parallel: {:.2} ms/frame", t_c1.elapsed().as_secs_f64() * 1000.0);

        // (C2) Reused WC upload_buffer, fused single-thread
        let t_c2 = std::time::Instant::now();
        for _ in 0..SUBS {
            run_fused(wc_ptr as usize, false);
        }
        println!("(C2) Reused upload_buffer (WC) + fused single-thread: {:.2} ms/frame", t_c2.elapsed().as_secs_f64() * 1000.0);

        if let Some((_, wb_ptr)) = wb_res {
            let t_d1 = std::time::Instant::now();
            for _ in 0..SUBS {
                run_fused(wb_ptr as usize, true);
            }
            println!("(D1) Reused L0 WRITE_BACK + fused parallel: {:.2} ms/frame", t_d1.elapsed().as_secs_f64() * 1000.0);

            let t_d2 = std::time::Instant::now();
            for _ in 0..SUBS {
                run_fused(wb_ptr as usize, false);
            }
            println!("(D2) Reused L0 WRITE_BACK + fused single-thread: {:.2} ms/frame", t_d2.elapsed().as_secs_f64() * 1000.0);
        }
    }
}
