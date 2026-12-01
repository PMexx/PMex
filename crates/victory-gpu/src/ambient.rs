//! Stand-in indirect light and native Screen-Space Ray-Traced GI (`PMex SSRTGI`).
//!
//! With the console BVH builder off (`crate::pipeline::builder_runs`), the
//! title's hardware rays miss. Right after `CS_ScreenProbes_TemporalResolve_*`,
//! `CS_CacheScreenSpaceRadiance`, `CS_AccumulateLocalLightInscatteringVolume`
//! and `CS_RayMiss_*`, this module injects indirect diffuse illumination,
//! Ground-Truth Horizon Ambient Occlusion (GTAO), bent-normal steering,
//! near/mid-field color bleeding, and ray-marched reflection fallbacks directly
//! into the title's own lighting buffers (under albedo, volumetrics, DLSS,
//! Frame Generation, and HUD).
//!
//! `VICTORY_RTGI`:
//! - `0` / `off`: Classic 64x36 spherical-harmonics stand-in (`foxhound` default).
//! - `1` / `high`: `PMex SSRTGI` High (320x180 horizon-based ray marching, 6 slices x 6 steps,
//!   GTAO + bent normals + color bleeding + 5x5 bilateral/temporal denoiser + reflection rays).
//! - `2` / `ultra`: `PMex SSRTGI` Ultra (320x180 horizon-based ray marching, 12 slices x 10 steps,
//!   deep multi-meter bounce + enhanced color bleeding + reflection rays).
//!
//! Live-toggleable at runtime (`F1` -> `PMEX RTGI`).

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering as AtomicOrdering};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::s;

use crate::host::{HostList, host};

/// Programs of the title the stand-in follows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Role {
    /// Resolves the diffuse light.
    Resolve,
    /// Keeps the light visible surfaces send out.
    Radiance,
    /// Adds the lamps' light to what the air scatters.
    Air,
    /// Gives the reflection rays that found nothing the sky's light.
    Miss,
}

/// The program's part in this, by its name in the container.
pub(crate) fn role(container: &[u8]) -> Option<Role> {
    let has = |name: &[u8]| container.windows(name.len()).any(|w| w == name);
    if has(b"CS_ScreenProbes_TemporalResolve") {
        Some(Role::Resolve)
    } else if has(b"CS_CacheScreenSpaceRadiance") {
        Some(Role::Radiance)
    } else if has(b"CS_AccumulateLocalLightInscatteringVolume") {
        Some(Role::Air)
    } else if is_miss(container) {
        Some(Role::Miss)
    } else {
        None
    }
}

/// `CS_RayMiss_` and the eight hex digits of a variant's hash.
fn is_miss(container: &[u8]) -> bool {
    const NAME: &[u8] = b"CS_RayMiss_";
    container.windows(NAME.len() + 9).any(|w| {
        w.starts_with(NAME) && w[NAME.len()..NAME.len() + 8].iter().all(u8::is_ascii_hexdigit) && w[NAME.len() + 8] == b'_'
    })
}

pub(crate) const LIGHT: (u8, u32) = (1, 176);
pub(crate) const DEPTH: (u8, u32) = (0, 464);
pub(crate) const RADIANCE: (u8, u32) = (1, 16);
pub(crate) const AIR: (u8, u32) = (1, 32);
pub(crate) const MISS_LIGHT: (u8, u32) = (1, 104);
pub(crate) const MISS_DEPTH: (u8, u32) = (0, 1000);
pub(crate) const MISS_OPAQUE: u32 = 0;
pub(crate) const MISS_ALPHA: u32 = 1;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Set {
    Off,
    Estimate(f32),
    Constant(f32),
}

fn parse(set: &str) -> Set {
    let set = set.trim();
    let number = |t: &str| t.trim().parse::<f32>().ok().filter(|v| v.is_finite() && *v > 0.0);
    match set.strip_prefix("constant:") {
        Some(level) => number(level).map_or(Set::Off, Set::Constant),
        None => number(set).map_or(Set::Off, Set::Estimate),
    }
}

fn set() -> Set {
    static SET: OnceLock<Set> = OnceLock::new();
    *SET.get_or_init(|| parse(&std::env::var("VICTORY_AMBIENT").unwrap_or_default()))
}

fn parse_rtgi(val: &str) -> u32 {
    match val.trim().to_ascii_lowercase().as_str() {
        "0" | "off" | "standard" | "standart" => 0,
        "2" | "ultra" => 2,
        "1" | "high" | "on" => 1,
        "" => 1,
        other => other.parse::<u32>().map_or(1, |n| n.min(2)),
    }
}

fn rtgi_cell() -> &'static AtomicU32 {
    static MODE: OnceLock<AtomicU32> = OnceLock::new();
    MODE.get_or_init(|| {
        let m = std::env::var("VICTORY_RTGI").map_or(1, |v| parse_rtgi(&v));
        AtomicU32::new(m)
    })
}

pub(crate) fn rtgi_mode() -> u32 {
    rtgi_cell().load(AtomicOrdering::Relaxed)
}

pub(crate) fn set_rtgi_mode(val: &str) {
    let m = parse_rtgi(val);
    rtgi_cell().store(m, AtomicOrdering::Relaxed);
    tracing::info!(mode = m, "PMex SSRTGI mode updated live");
}

/// Whether a stand-in is on (for the diffuse light or for reflections).
pub(crate) fn on() -> bool {
    (set() != Set::Off || specular().is_some()) && !crate::pipeline::builder_runs()
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct Specular {
    share: f32,
    sky: f32,
}

fn parse_specular(set: &str) -> Option<Specular> {
    let mut parts = set.split(',').map(|t| t.trim().parse::<f32>().ok().filter(|v| v.is_finite()));
    let share = parts.next().flatten().filter(|v| *v > 0.0)?;
    let sky = parts.next().flatten().map_or(0.0, |v| v.clamp(0.0, 1.0));
    Some(Specular { share, sky })
}

fn specular() -> Option<Specular> {
    static SET: OnceLock<Option<Specular>> = OnceLock::new();
    *SET.get_or_init(|| parse_specular(&std::env::var("VICTORY_AMBIENT_SPECULAR").unwrap_or_default()))
}

fn once() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_AMBIENT_ONCE").is_some_and(|v| v == "1"))
}

fn air() -> f32 {
    static SET: OnceLock<f32> = OnceLock::new();
    *SET.get_or_init(|| {
        let set = std::env::var("VICTORY_AMBIENT_AIR").unwrap_or_default();
        set.trim().parse().ok().filter(|v: &f32| v.is_finite() && *v > 0.0).unwrap_or(0.0)
    })
}

fn shade() -> [f32; 2] {
    static SET: OnceLock<[f32; 2]> = OnceLock::new();
    *SET.get_or_init(|| {
        let mut shade = [1.0, 0.6];
        let set = std::env::var("VICTORY_AMBIENT_SHADE").unwrap_or_default();
        for (to, v) in shade.iter_mut().zip(set.split(',')) {
            if let Ok(v) = v.trim().parse() {
                *to = v;
            }
        }
        shade
    })
}

const SOURCE: &str = r#"
#define RS "RootConstants(num32BitConstants=16, b0), DescriptorTable(SRV(t0)), DescriptorTable(UAV(u0)), UAV(u1), UAV(u2), UAV(u3), UAV(u4), UAV(u5)"
#define CX 64
#define CY 36
#define CELLS (CX * CY)
#define PX 160
#define PY 90
#define RX 320
#define RY 180
#define RPIX (RX * RY)
#define SHARES (2 * CELLS + 1)

cbuffer Set : register(b0) {
    float level; float constant; float strength; float radius;
    float near; float tan_y; uint width; uint height;
    float follow; float most; float air; float once;
    uint rtgi; uint frame_idx; float rtgi_bounce; float rtgi_ao;
};

Texture2D<float> depth : register(t0);
RWStructuredBuffer<float4> cells : register(u1);
RWStructuredBuffer<float4> points : register(u2);
RWStructuredBuffer<float4> r_rad : register(u3);
RWStructuredBuffer<float4> r_geo : register(u4);
RWStructuredBuffer<float4> r_gi  : register(u5);

static const float3 LUMA = float3(0.2126, 0.7152, 0.0722);

// View-space 3D point in metres from the eye (x right, y up, z away).
float3 seen(int2 p, float2 size) {
    float d = depth.Load(int3(clamp(p, int2(0, 0), int2(size) - 1), 0));
    float z = min(near / max(d, 1e-7), 1000.0);
    float2 ndc = (float2(p) + 0.5) / size * 2.0 - 1.0;
    return float3(ndc.x * tan_y * size.x / size.y * z, -ndc.y * tan_y * z, z);
}

// Reconstructs view-space normal pointing towards camera (dot(n, c) <= 0).
float3 surface_normal(int2 p, float3 c, float2 size) {
    float3 lf = seen(p + int2(-1, 0), size), rt = seen(p + int2(1, 0), size);
    float3 up = seen(p + int2(0, -1), size), dn = seen(p + int2(0, 1), size);
    float3 dx = abs(lf.z - c.z) < abs(rt.z - c.z) ? c - lf : rt - c;
    float3 dy = abs(up.z - c.z) < abs(dn.z - c.z) ? c - up : dn - c;
    float3 n = normalize(cross(dy, dx) + float3(0, 0, -1e-9));
    if (dot(n, c) > 0.0) n = -n;
    return n;
}

#ifdef KEEP
RWTexture2D<float3> radiance : register(u0);
[RootSignature(RS)]
[numthreads(8, 4, 1)]
void keep(uint3 at : SV_DispatchThreadID) {
    uint w, h;
    radiance.GetDimensions(w, h);
    float3 sum = 0;
    for (uint y = 0; y < 5; y++) for (uint x = 0; x < 5; x++) {
        uint2 p = uint2((float2(at.xy) + (float2(x, y) + 0.5) / 5.0) * float2(w, h) / float2(CX, CY));
        float3 c = max(radiance[p], 0.0);
        c = any(isnan(c)) || any(isinf(c)) ? 0.0 : c;
        c /= max(1.0, dot(c, LUMA) / 20.0);
        float4 share = cells[SHARES + (at.y * CX + at.x) * 25 + y * 5 + x];
        sum += once > 0.0 && share.y > 0.0 ? c * saturate(share.x) : c;
    }
    cells[at.y * CX + at.x] = float4(sum / 25.0, 1.0);
}

[RootSignature(RS)]
[numthreads(8, 8, 1)]
void keep_rtgi(uint3 at : SV_DispatchThreadID) {
    if (at.x >= RX || at.y >= RY) return;
    uint w, h;
    radiance.GetDimensions(w, h);
    float3 sum = 0;
    for (uint sy = 0; sy < 2; sy++) for (uint sx = 0; sx < 2; sx++) {
        uint2 p = min(uint2((float2(at.xy) + float2(sx + 0.5, sy + 0.5) * 0.5) * float2(w, h) / float2(RX, RY)), uint2(w - 1, h - 1));
        float3 c = max(radiance[p], 0.0);
        c = any(isnan(c)) || any(isinf(c)) ? 0.0 : c;
        // Firefly suppression while preserving chromatic bounce saturation for color bleeding
        float lum = dot(c, LUMA);
        c /= max(1.0, lum / 24.0);
        float3 gray = lum.xxx;
        c = max(lerp(gray, c, 1.18), 0.0);
        sum += c;
    }
    uint2 cell = min(uint2((float2(at.xy) + 0.5) * float2(CX, CY) / float2(RX, RY)), uint2(CX - 1, CY - 1));
    float4 sh = cells[SHARES + (cell.y * CX + cell.x) * 25 + 12];
    float3 avg = sum * 0.25;
    if (once > 0.0 && sh.y > 0.0) avg *= saturate(sh.x);
    r_rad[at.y * RX + at.x] = float4(avg, 1.0);
}

[RootSignature(RS)]
[numthreads(1, 1, 1)]
void mean() {
    float3 sum = 0;
    for (uint i = 0; i < CELLS; i++) sum += cells[i].rgb;
    float4 was = cells[CELLS];
    float3 now = sum / CELLS;
    cells[CELLS] = float4(was.a > 0.0 ? lerp(was.rgb, now, follow) : now, 1.0);
}
#endif

#ifdef PLACE
[RootSignature(RS)]
[numthreads(8, 4, 1)]
void place(uint3 at : SV_DispatchThreadID) {
    float2 size = float2(width, height);
    float3 p = seen(int2((float2(at.xy) + 0.5) * size / float2(CX, CY)), size);
    cells[CELLS + 1 + at.y * CX + at.x] = float4(p, p.z * p.z);
}

[RootSignature(RS)]
[numthreads(8, 8, 1)]
void place_rtgi(uint3 at : SV_DispatchThreadID) {
    if (at.x >= RX || at.y >= RY) return;
    float2 size = float2(width, height);
    int2 p = int2((float2(at.xy) + 0.5) * size / float2(RX, RY));
    float3 c = seen(p, size);
    uint idx = at.y * RX + at.x;
    if (c.z >= 990.0) {
        r_geo[idx] = float4(c, 0.0);
        r_geo[RPIX + idx] = float4(0.0, 0.0, -1.0, 0.0);
        return;
    }
    float3 n = surface_normal(p, c, size);
    r_geo[idx] = float4(c, 1.0);
    r_geo[RPIX + idx] = float4(n, 0.0);
}
#endif

#ifdef GATHER
[RootSignature(RS)]
[numthreads(8, 2, 1)]
void gather(uint3 at : SV_DispatchThreadID) {
    float2 size = float2(width, height);
    float3 p = seen(int2((float2(at.xy) + 0.5) * size / float2(PX, PY)), size);
    float r2 = 0.25 + 0.0025 * p.z * p.z;
    float whole = 0;
    float3 toward = 0, light = 0, red = 0, green = 0, blue = 0;
    for (uint i = 0; i < CELLS; i++) {
        float4 c = cells[CELLS + 1 + i];
        float3 L = cells[i].rgb;
        float3 d = c.xyz - p;
        float dd = dot(d, d);
        float w = c.w / (dd + r2);
        float3 dir = d / sqrt(dd + 0.25 * r2);
        whole += w;
        toward += w * dir;
        light += w * L;
        red += w * L.r * dir;
        green += w * L.g * dir;
        blue += w * L.b * dir;
    }
    whole = max(whole, 1e-6);
    light /= whole;
    toward /= whole;
    uint at0 = (at.y * PX + at.x) * 3;
    points[at0] = float4(red / whole - light.r * toward, light.r);
    points[at0 + 1] = float4(green / whole - light.g * toward, light.g);
    points[at0 + 2] = float4(blue / whole - light.b * toward, light.b);
}
#endif

#ifdef RTGI_TRACE
// Horizon-Based Screen-Space Ray-Marched Global Illumination + GTAO + Bent Normals
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void trace_rtgi(uint3 at : SV_DispatchThreadID) {
    if (at.x >= RX || at.y >= RY) return;
    uint idx = at.y * RX + at.x;
    float4 P = r_geo[idx];
    if (P.w <= 0.0 || P.z >= 990.0) {
        r_gi[idx] = float4(0.0, 0.0, 0.0, 1.0);
        r_gi[RPIX + idx] = float4(0.0, 0.0, -1.0, P.z);
        return;
    }
    float3 N = r_geo[RPIX + idx].xyz;
    uint dirs = (rtgi >= 2u) ? 12u : 6u;
    uint steps = (rtgi >= 2u) ? 10u : 6u;
    float max_meters = (rtgi >= 2u) ? 14.0 : 9.0;
    float max_px = clamp(max_meters * float(RY) / (2.0 * tan_y * P.z), 3.0, (rtgi >= 2u) ? 56.0 : 38.0);
    float inv_thick = 1.0 / max(0.45 + 0.07 * P.z, 0.45);

    float2 seed_p = float2(at.xy) + float(frame_idx % 64u) * float2(2.0, 3.0);
    float ign = frac(52.9829189 * frac(dot(seed_p, float2(0.06711056, 0.00583715))));
    float step_jit = frac(ign * 7.13 + float(frame_idx % 8u) * 0.381966);

    float3 bounce_acc = 0.0;
    float vis_acc = 0.0;
    float3 bent_acc = 0.0;

    [loop]
    for (uint d_idx = 0; d_idx < dirs; d_idx++) {
        float phi = (float(d_idx) + ign) * (6.2831853 / float(dirs));
        float2 dir2d = float2(cos(phi), sin(phi));
        float max_h = 0.0;
        float prev_dist = 0.0;

        [loop]
        for (uint s_idx = 1; s_idx <= steps; s_idx++) {
            float frac_s = (float(s_idx) - 1.0 + step_jit) / float(steps);
            float r_px = max(1.0, pow(frac_s, 1.42) * max_px);
            int2 q = int2(round(float2(at.xy) + dir2d * r_px));
            if (q.x < 0 || q.y < 0 || q.x >= RX || q.y >= RY) break;

            uint q_idx = uint(q.y) * RX + uint(q.x);
            float4 Pq = r_geo[q_idx];
            if (Pq.w <= 0.0) continue;

            float3 delta = Pq.xyz - P.xyz;
            float dist2 = dot(delta, delta);
            float dist = sqrt(dist2 + 1e-6);
            float3 omega = delta / dist;

            // Relax horizon slowly over distance so thin poles/railings don't block whole rooms behind them
            max_h *= saturate(1.0 - max(dist - prev_dist, 0.0) * 0.06);
            prev_dist = dist;

            float elev = dot(omega, N) - 0.025;
            float fg_gap = max(P.z - Pq.z - (1.1 + 0.14 * P.z), 0.0);
            float thick_w = saturate(1.0 - fg_gap * inv_thick);
            float h_eff = elev * thick_w;

            if (h_eff > max_h) {
                float wedge = h_eff - max_h;
                float3 Nq = r_geo[RPIX + q_idx].xyz;
                float3 Lq = r_rad[q_idx].rgb;
                float emit_face = saturate(dot(Nq, -omega) * 0.75 + 0.35);
                float atten = 1.0 / (1.0 + 0.055 * dist2);
                bounce_acc += Lq * (wedge * emit_face * atten);
                max_h = h_eff;
            }
        }

        float slice_vis = saturate(1.0 - max_h * rtgi_ao);
        vis_acc += slice_vis;
        float3 slice_dir_vs = float3(dir2d.x, -dir2d.y, 0.0);
        bent_acc += N * slice_vis - slice_dir_vs * (max_h * 0.45);
    }

    float3 bounce = (bounce_acc / float(dirs)) * 3.4 * rtgi_bounce;
    bounce = any(isnan(bounce)) || any(isinf(bounce)) ? 0.0 : max(bounce, 0.0);
    float gtao = clamp(vis_acc / float(dirs), 0.14, 1.0);
    float3 bent_n = normalize(bent_acc + N * 0.35 + float3(0, 0, -1e-6));

    r_gi[idx] = float4(bounce, gtao);
    r_gi[RPIX + idx] = float4(bent_n, P.z);
}

// Edge-Stopping Cross-Bilateral Spatial + Depth/Normal-Validated Temporal Denoiser
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void denoise_rtgi(uint3 at : SV_DispatchThreadID) {
    if (at.x >= RX || at.y >= RY) return;
    uint idx = at.y * RX + at.x;
    float4 center_bn = r_gi[RPIX + idx];
    float cz = center_bn.w;
    if (cz >= 990.0 || cz <= 0.0) {
        r_gi[2 * RPIX + idx] = float4(0.0, 0.0, 0.0, 1.0);
        return;
    }
    float3 cn = r_geo[RPIX + idx].xyz;
    float4 sum_gi = 0.0;
    float sum_w = 0.0;

    for (int dy = -2; dy <= 2; dy++) {
        for (int dx = -2; dx <= 2; dx++) {
            int2 q = clamp(int2(at.xy) + int2(dx, dy), int2(0, 0), int2(RX - 1, RY - 1));
            uint q_idx = uint(q.y) * RX + uint(q.x);
            float qz = r_gi[RPIX + q_idx].w;
            if (qz >= 990.0 || qz <= 0.0) continue;
            float3 qn = r_geo[RPIX + q_idx].xyz;

            float dz = abs(cz - qz) / max(0.035 * cz, 0.02);
            float w_z = exp(-dz * dz);
            float ndot = saturate(dot(cn, qn));
            float w_n = ndot * ndot * ndot * ndot;
            float w_k = exp(-float(dx * dx + dy * dy) * 0.35);
            float w = w_z * w_n * w_k + 1e-5;

            sum_gi += r_gi[q_idx] * w;
            sum_w += w;
        }
    }

    float4 spatial = sum_gi / max(sum_w, 1e-5);

    // Depth + normal validated temporal accumulation (eliminates ray-marching grain with zero ghosting)
    float4 hist_val = r_gi[3 * RPIX + idx];
    float4 hist_geo = r_gi[4 * RPIX + idx];
    float hist_z = hist_geo.w;
    if (hist_z > 0.0 && abs(cz - hist_z) < (0.045 * cz + 0.04) && dot(cn, hist_geo.xyz) > 0.85) {
        spatial = lerp(hist_val, spatial, 0.24);
    }

    r_gi[2 * RPIX + idx] = spatial;
    r_gi[3 * RPIX + idx] = spatial;
    r_gi[4 * RPIX + idx] = float4(cn, cz);
}
#endif

#ifdef AIR
RWTexture3D<float3> scattered : register(u0);
[RootSignature(RS)]
[numthreads(8, 8, 2)]
void clear_air(uint3 at : SV_DispatchThreadID) {
    uint w, h, d;
    scattered.GetDimensions(w, h, d);
    if (at.x >= w || at.y >= h || at.z >= d) return;
    uint2 q = min(uint2((float2(at.xy) + 0.5) / float2(w, h) * float2(PX, PY)), uint2(PX - 1, PY - 1));
    uint at0 = (q.y * PX + q.x) * 3;
    float3 seen_there = float3(points[at0].w, points[at0 + 1].w, points[at0 + 2].w);
    float far = float(at.z) / float(d);
    float cap = air * lerp(dot(cells[CELLS].rgb, LUMA), dot(seen_there, LUMA), far);
    float3 c = scattered[at];
    float has = dot(c, LUMA);
    if (has > cap) scattered[at] = c * (cap / has);
}
#endif

#ifdef REFLECT
RWTexture2D<float3> reflected : register(u0);
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void reflect_light(uint3 at : SV_DispatchThreadID) {
    uint w, h;
    reflected.GetDimensions(w, h);
    if (at.x >= w || at.y >= h) return;
    float2 size = float2(width, height);
    int2 p = int2((float2(at.xy) + 0.5) * size / float2(w, h));
    float3 c = seen(p, size);
    if (c.z >= 999.0) return;
    float3 n = surface_normal(p, c, size);
    float3 v = normalize(c);
    float3 ray = v - 2.0 * dot(v, n) * n;

    float2 g = (float2(p) + 0.5) / size * float2(PX, PY) - 0.5;
    int2 g0 = int2(floor(g));
    float2 f = g - float2(g0);
    float4 sr = 0, sg = 0, sb = 0;
    float sum = 0;
    for (int k = 0; k < 4; k++) {
        int2 q = clamp(g0 + int2(k & 1, k >> 1), int2(0, 0), int2(PX, PY) - 1);
        float z = seen(int2((float2(q) + 0.5) * size / float2(PX, PY)), size).z;
        float2 b = float2(k & 1 ? f.x : 1 - f.x, k >> 1 ? f.y : 1 - f.y);
        float wgt = (b.x * b.y + 1e-3) / (0.02 + abs(z - c.z) / c.z);
        uint at0 = (q.y * PX + q.x) * 3;
        sr += wgt * points[at0];
        sg += wgt * points[at0 + 1];
        sb += wgt * points[at0 + 2];
        sum += wgt;
    }
    float3 all = float3(sr.w, sg.w, sb.w) / sum;
    float3 found = all + 2.0 * float3(dot(sr.xyz, ray), dot(sg.xyz, ray), dot(sb.xyz, ray)) / sum;
    found = clamp(found, 0.1 * all, 3.0 * all);
    found = lerp(found, cells[CELLS].rgb, 0.2) * level;

    // PMex SSRTGI: Screen-Space Ray-Marched Reflection hit against 320x180 radiance/depth field
    if (rtgi > 0u) {
        float aspect = size.x / max(size.y, 1.0);
        uint r_steps = (rtgi >= 2u) ? 12u : 8u;
        [loop]
        for (uint rs = 1; rs <= r_steps; rs++) {
            float t_m = 0.35 * pow(1.38, float(rs) - 1.0);
            float3 Q = c + ray * t_m;
            if (Q.z <= 0.15 || Q.z >= 950.0) break;
            float2 ndc = float2(Q.x / (tan_y * aspect * Q.z), -Q.y / (tan_y * Q.z));
            float2 uv = ndc * 0.5 + 0.5;
            if (uv.x < 0.01 || uv.x > 0.99 || uv.y < 0.01 || uv.y > 0.99) break;
            int2 rq = clamp(int2(uv * float2(RX, RY)), int2(0, 0), int2(RX - 1, RY - 1));
            uint rq_idx = uint(rq.y) * RX + uint(rq.x);
            float4 S = r_geo[rq_idx];
            if (S.w > 0.0 && Q.z >= S.z - 0.06 && Q.z <= S.z + (0.45 + 0.09 * S.z)) {
                float2 edge = smoothstep(0.0, 0.12, min(uv, 1.0 - uv));
                float fade = edge.x * edge.y * saturate(1.0 - float(rs) / float(r_steps + 2u));
                float3 hit_l = r_rad[rq_idx].rgb * level;
                found = lerp(found, hit_l, fade * 0.78);
                break;
            }
        }
    }

    found = any(isnan(found)) || any(isinf(found)) ? 0.0 : max(found, 0.0);
    float3 was = reflected[at.xy];
    was = any(isnan(was)) || any(isinf(was)) ? 0.0 : max(was, 0.0);
    float has = dot(was, LUMA);
    was *= min(1.0, dot(found, LUMA) / max(has, 1e-6));
    reflected[at.xy] = lerp(found, was, constant);
}
#endif

#ifdef RAISE
RWTexture2D<uint> light : register(u0);
float3 unpack(uint v) {
    return float3(v & 511, (v >> 9) & 511, (v >> 18) & 511) * exp2(float(v >> 27) - 24.0);
}
uint pack(float3 c) {
    c = clamp(c, 0.0, 65408.0);
    float top = max(c.r, max(c.g, c.b));
    int e = clamp(int(floor(log2(max(top, 1e-9)))) + 16, 0, 31);
    float scale = exp2(float(24 - e));
    if (top * scale >= 511.5) { e = min(e + 1, 31); scale = exp2(float(24 - e)); }
    uint3 m = min(uint3(c * scale + 0.5), 511u);
    return m.r | (m.g << 9) | (m.b << 18) | (uint(e) << 27);
}
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void raise(uint3 at : SV_DispatchThreadID) {
    float2 size = float2(width, height);
    if (at.x >= width || at.y >= height) return;
    int2 p = int2(at.xy);
    float3 c = seen(p, size);
    float3 n = surface_normal(p, c, size);

    // Full-resolution micro-crease AO (fine pixel-scale contact shadows)
    float open = 1.0;
    float eff_radius = (rtgi > 0u) ? (radius * 0.55) : radius;
    float px = min(eff_radius * size.y / (2.0 * tan_y * c.z), 96.0);
    float noise = frac(52.9829189 * frac(dot(float2(p), float2(0.06711056, 0.00583715))));
    if (strength > 0.0 && px >= 1.5 && c.z < 400.0) {
        float sum = 0.0;
        const int N = 8;
        for (int i = 0; i < N; i++) {
            float a = i * 2.399963 + noise * 6.2831853;
            float2 o = float2(cos(a), sin(a)) * (sqrt((i + 0.5) / N) * px);
            float3 v = seen(p + int2(round(o)), size) - c;
            float vv = dot(v, v);
            float over = dot(v, n) - 0.004 * c.z - 0.005;
            sum += max(over, 0.0) / sqrt(vv + 1e-6) * saturate(1.0 - vv / (eff_radius * eff_radius));
        }
        open = saturate(1.0 - strength * 1.8 * sum / N);
    }

    float3 found;
    if (constant > 0.0) {
        found = float3(1.0, 0.98, 0.94) * constant * open;
        light[p] = pack(found);
        return;
    }

    // Bilateral upsample of PMex SSRTGI (320x180 denoised bounce + GTAO + bent normal)
    float3 sample_n = n;
    float3 rtgi_near = 0.0;
    float rtgi_vis = 1.0;
    if (rtgi > 0u && c.z < 990.0) {
        float2 rg = (float2(p) + 0.5) / size * float2(RX, RY) - 0.5;
        int2 rg0 = int2(floor(rg));
        float2 rf = rg - float2(rg0);
        float4 gi_acc = 0.0;
        float3 bn_acc = 0.0;
        float rw_sum = 0.0;
        for (int rk = 0; rk < 4; rk++) {
            int2 rq = clamp(rg0 + int2(rk & 1, rk >> 1), int2(0, 0), int2(RX - 1, RY - 1));
            uint rq_idx = uint(rq.y) * RX + uint(rq.x);
            float4 bnz = r_gi[RPIX + rq_idx];
            float3 qn = r_geo[RPIX + rq_idx].xyz;
            float2 bf = float2(rk & 1 ? rf.x : 1.0 - rf.x, rk >> 1 ? rf.y : 1.0 - rf.y);
            float wz = 1.0 / (0.015 + abs(bnz.w - c.z) / max(c.z, 0.1));
            float wn = pow(saturate(dot(n, qn)), 4.0) + 0.05;
            float rw = (bf.x * bf.y + 1e-3) * wz * wn;
            gi_acc += r_gi[2 * RPIX + rq_idx] * rw;
            bn_acc += bnz.xyz * rw;
            rw_sum += rw;
        }
        if (rw_sum > 0.0) {
            float4 gi_up = gi_acc / rw_sum;
            rtgi_near = gi_up.rgb;
            rtgi_vis = gi_up.w;
            sample_n = normalize(bn_acc / rw_sum + n * 0.25);
        }
    }

    float2 g = (float2(p) + 0.5) / size * float2(PX, PY) - 0.5 + (noise - 0.5) * 0.5;
    int2 g0 = int2(floor(g));
    float2 f = g - float2(g0);
    float4 sr = 0, sg = 0, sb = 0;
    float sum = 0;
    for (int k = 0; k < 4; k++) {
        int2 q = clamp(g0 + int2(k & 1, k >> 1), int2(0, 0), int2(PX, PY) - 1);
        float z = seen(int2((float2(q) + 0.5) * size / float2(PX, PY)), size).z;
        float2 b = float2(k & 1 ? f.x : 1 - f.x, k >> 1 ? f.y : 1 - f.y);
        float w = (b.x * b.y + 1e-3) / (0.02 + abs(z - c.z) / c.z);
        uint at0 = (q.y * PX + q.x) * 3;
        sr += w * points[at0];
        sg += w * points[at0 + 1];
        sb += w * points[at0 + 2];
        sum += w;
    }
    float3 all = float3(sr.w, sg.w, sb.w) / sum;
    found = all + 1.35 * float3(dot(sr.xyz, sample_n), dot(sg.xyz, sample_n), dot(sb.xyz, sample_n)) / sum;
    found = clamp(found, 0.18 * all, 2.6 * all);
    found = lerp(found, cells[CELLS].rgb, 0.18) * level * open * rtgi_vis + rtgi_near * level * open;

    float3 was = unpack(light[p]);
    if (was.g < 0.5 * min(was.r, was.b) && max(was.r, was.b) > 0.02) was = 0.0;
    if (was.b > 2.5 * was.g && was.b > was.r && was.b > 0.02) was = 0.0;
    float top = max(dot(found, LUMA) * most, 1e-6);
    float has = dot(was, LUMA);
    was *= min(1.0, top / max(has, 1e-6));
    // With SSRTGI active, modulate existing sky probe residue in occluded indoor corners by GTAO visibility
    if (rtgi > 0u) {
        was *= lerp(1.0, rtgi_vis, 0.45);
    }
    float3 now = max(was, found);
    light[p] = pack(now);
    if (once > 0.0) {
        float2 gc = (float2(p) + 0.5) / size * float2(CX, CY);
        uint2 cell = min(uint2(gc), uint2(CX - 1, CY - 1));
        uint2 k = min(uint2((gc - float2(cell)) * 5.0), uint2(4, 4));
        uint2 q = uint2((float2(cell) + (float2(k) + 0.5) / 5.0) * size / float2(CX, CY));
        if (q.x == uint(p.x) && q.y == uint(p.y)) {
            float share = dot(was, LUMA) / max(dot(now, LUMA), 1e-6);
            cells[SHARES + (cell.y * CX + cell.x) * 25 + k.y * 5 + k.x] = float4(share, 1.0, 0.0, 0.0);
        }
    }
}
#endif
"#;

const CELLS: u64 = 64 * 36;
const CELL_BYTES: u64 = (2 * CELLS + 1 + 25 * CELLS) * 16;
const POINT_BYTES: u64 = 160 * 90 * 48;
const RPIX: u64 = 320 * 180;
const RTGI_RAD_BYTES: u64 = RPIX * 16;
const RTGI_GEO_BYTES: u64 = 2 * RPIX * 16;
const RTGI_GI_BYTES: u64 = 5 * RPIX * 16;

struct Pass {
    root: ID3D12RootSignature,
    keep: ID3D12PipelineState,
    keep_rtgi: ID3D12PipelineState,
    mean: ID3D12PipelineState,
    place: ID3D12PipelineState,
    place_rtgi: ID3D12PipelineState,
    gather: ID3D12PipelineState,
    trace_rtgi: ID3D12PipelineState,
    denoise_rtgi: ID3D12PipelineState,
    raise: ID3D12PipelineState,
    air: ID3D12PipelineState,
    reflect: ID3D12PipelineState,
    cells: ID3D12Resource,
    points: ID3D12Resource,
    rtgi_rad: ID3D12Resource,
    rtgi_geo: ID3D12Resource,
    rtgi_gi: ID3D12Resource,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Pass {}
// SAFETY: as above.
unsafe impl Sync for Pass {}

fn make(device: &ID3D12Device, buffer: impl Fn(u64) -> Option<ID3D12Resource>) -> windows::core::Result<Pass> {
    let mut root: Option<ID3D12RootSignature> = None;
    let mut pipeline = |part: &str, entry| -> windows::core::Result<ID3D12PipelineState> {
        let code = crate::host::compile(&format!("#define {part}\n{SOURCE}"), entry, s!("cs_5_1"))?;
        // SAFETY: the root signature is inside the shader; plain creations.
        unsafe {
            if root.is_none() {
                root = Some(device.CreateRootSignature(0, &code)?);
            }
            let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
                ..Default::default()
            };
            device.CreateComputePipelineState(&desc)
        }
    };
    let keep = pipeline("KEEP", s!("keep"))?;
    let keep_rtgi = pipeline("KEEP", s!("keep_rtgi"))?;
    let mean = pipeline("KEEP", s!("mean"))?;
    let place = pipeline("PLACE", s!("place"))?;
    let place_rtgi = pipeline("PLACE", s!("place_rtgi"))?;
    let gather = pipeline("GATHER", s!("gather"))?;
    let trace_rtgi = pipeline("RTGI_TRACE", s!("trace_rtgi"))?;
    let denoise_rtgi = pipeline("RTGI_TRACE", s!("denoise_rtgi"))?;
    let raise = pipeline("RAISE", s!("raise"))?;
    let air = pipeline("AIR", s!("clear_air"))?;
    let reflect = pipeline("REFLECT", s!("reflect_light"))?;
    let made = |bytes| buffer(bytes).ok_or_else(windows::core::Error::empty);
    Ok(Pass {
        root: root.ok_or_else(windows::core::Error::empty)?,
        keep,
        keep_rtgi,
        mean,
        place,
        place_rtgi,
        gather,
        trace_rtgi,
        denoise_rtgi,
        raise,
        air,
        reflect,
        cells: made(CELL_BYTES)?,
        points: made(POINT_BYTES)?,
        rtgi_rad: made(RTGI_RAD_BYTES)?,
        rtgi_geo: made(RTGI_GEO_BYTES)?,
        rtgi_gi: made(RTGI_GI_BYTES)?,
    })
}

fn pass() -> Option<&'static Pass> {
    static PASS: OnceLock<Option<Pass>> = OnceLock::new();
    PASS.get_or_init(|| {
        let host = host()?;
        make(&host.device, |bytes| host.uav_buffer(bytes))
            .inspect_err(|e| tracing::warn!(error = %e, "no stand-in for the indirect light"))
            .ok()
    })
    .as_ref()
}

fn uav_barrier(list: &ID3D12GraphicsCommandList) {
    let barrier = D3D12_RESOURCE_BARRIER { Type: D3D12_RESOURCE_BARRIER_TYPE_UAV, ..Default::default() };
    // SAFETY: an open list; the barrier names no resource.
    unsafe { list.ResourceBarrier(&[barrier]) };
}

static KEPT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) struct Views {
    pub(crate) image: D3D12_GPU_DESCRIPTOR_HANDLE,
    pub(crate) depth: D3D12_GPU_DESCRIPTOR_HANDLE,
    pub(crate) size: [u32; 2],
    pub(crate) slices: u32,
    pub(crate) depth_size: [u32; 2],
}

struct Said {
    ran: AtomicU64,
    frames: AtomicU64,
    water: AtomicU64,
    not_ready: AtomicU64,
    last_frame: AtomicU64,
    layers: AtomicU64,
}

static SAID_MISS: Said = Said {
    ran: AtomicU64::new(0),
    frames: AtomicU64::new(0),
    water: AtomicU64::new(0),
    not_ready: AtomicU64::new(0),
    last_frame: AtomicU64::new(u64::MAX),
    layers: AtomicU64::new(0),
};

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum MissNote {
    Ran(u32),
    Water,
    NotReady,
}

pub(crate) fn note_miss(note: MissNote) {
    use AtomicOrdering::Relaxed;
    if specular().is_none() {
        return;
    }
    let s = &SAID_MISS;
    match note {
        MissNote::Ran(layer) => {
            s.ran.fetch_add(1, Relaxed);
            s.layers.fetch_or(1 << layer.min(3), Relaxed);
            let frame = crate::frame::current();
            if s.last_frame.swap(frame, Relaxed) != frame {
                s.frames.fetch_add(1, Relaxed);
            }
        }
        MissNote::Water => {
            s.water.fetch_add(1, Relaxed);
        }
        MissNote::NotReady => {
            s.not_ready.fetch_add(1, Relaxed);
        }
    }
    static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let now = std::time::Instant::now();
    let Some(since) = *last else {
        *last = Some(now);
        return;
    };
    if now.duration_since(since).as_secs_f32() < 10.0 {
        return;
    }
    *last = Some(now);
    let layers = s.layers.swap(0, Relaxed);
    let named: Vec<&str> = [(1, "opaque"), (2, "alpha"), (4, "water"), (8, "other")]
        .iter()
        .filter(|(bit, _)| layers & bit != 0)
        .map(|(_, name)| *name)
        .collect();
    let Specular { share, sky } = specular().unwrap_or(Specular { share: 0.0, sky: 0.0 });
    tracing::info!(
        "a stand-in for reflections (VICTORY_AMBIENT_SPECULAR={share},{sky}, RTGI={}) in the last {:.0} s: \
         {} frames, {} dispatches of CS_RayMiss followed (surfaces: {}), {} of water or alpha, {} before ready",
        rtgi_mode(),
        now.duration_since(since).as_secs_f32(),
        s.frames.swap(0, Relaxed),
        s.ran.swap(0, Relaxed),
        if named.is_empty() { "none".to_owned() } else { named.join(", ") },
        s.water.swap(0, Relaxed),
        s.not_ready.swap(0, Relaxed),
    );
}

pub(crate) fn after(list: &HostList, role: Role, views: &Views) -> bool {
    use std::sync::atomic::Ordering;
    let Some(pass) = pass() else {
        return false;
    };
    let (level, constant) = match (role, set(), specular()) {
        (Role::Miss, _, Some(s)) => (s.share, s.sky),
        (Role::Miss, _, None) => return false,
        (Role::Radiance, Set::Off, Some(_)) => (0.0, 0.0),
        (_, Set::Off, _) => return false,
        (_, Set::Estimate(level), _) => (level, 0.0f32),
        (_, Set::Constant(level), _) => (0.0, level),
    };
    let estimate = role == Role::Miss || constant == 0.0;
    if role != Role::Radiance && estimate && !KEPT.load(Ordering::Relaxed) {
        if role == Role::Miss {
            note_miss(MissNote::NotReady);
        }
        return false;
    }
    if role == Role::Air && (constant > 0.0 || air() == 0.0) {
        return false;
    }
    let rtgi = rtgi_mode();
    static SAID: Mutex<u32> = Mutex::new(0);
    {
        let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
        if *said < 5 {
            *said += 1;
            tracing::info!(?role, size = ?views.size, level, constant, rtgi, "PMex indirect light / SSRTGI active");
        }
    }
    list.keep(&pass.cells);
    list.keep(&pass.points);
    list.keep(&pass.rtgi_rad);
    list.keep(&pass.rtgi_geo);
    list.keep(&pass.rtgi_gi);

    let [strength, radius] = shade();
    let floats = [level, constant, strength, radius, 0.1, 0.45];
    let mut words = [0u32; 16];
    for (to, v) in words.iter_mut().zip(floats) {
        *to = v.to_bits();
    }
    words[6] = views.depth_size[0];
    words[7] = views.depth_size[1];
    words[8] = 0.04f32.to_bits();
    words[9] = 4.0f32.to_bits();
    words[10] = air().to_bits();
    words[11] = if once() { 1.0f32 } else { 0.0 }.to_bits();
    words[12] = rtgi;
    words[13] = crate::frame::current() as u32;
    words[14] = (if rtgi >= 2 { 1.45f32 } else { 1.15f32 }).to_bits();
    words[15] = (if rtgi >= 2 { 1.15f32 } else { 0.95f32 }).to_bits();

    let l = &list.list;
    // SAFETY: open list with views' heap set; buffers retained by `list.keep`.
    unsafe {
        uav_barrier(l);
        l.SetComputeRootSignature(&pass.root);
        l.SetComputeRoot32BitConstants(0, 16, words.as_ptr().cast(), 0);
        l.SetComputeRootDescriptorTable(1, views.depth);
        l.SetComputeRootDescriptorTable(2, views.image);
        l.SetComputeRootUnorderedAccessView(3, pass.cells.GetGPUVirtualAddress());
        l.SetComputeRootUnorderedAccessView(4, pass.points.GetGPUVirtualAddress());
        l.SetComputeRootUnorderedAccessView(5, pass.rtgi_rad.GetGPUVirtualAddress());
        l.SetComputeRootUnorderedAccessView(6, pass.rtgi_geo.GetGPUVirtualAddress());
        l.SetComputeRootUnorderedAccessView(7, pass.rtgi_gi.GetGPUVirtualAddress());
        let run = |pso: &ID3D12PipelineState, x, y, z| {
            l.SetPipelineState(pso);
            l.Dispatch(x, y, z);
            uav_barrier(l);
        };
        match role {
            Role::Radiance => {
                run(&pass.keep, 8, 9, 1);
                run(&pass.keep_rtgi, 40, 23, 1);
                run(&pass.mean, 1, 1, 1);
                KEPT.store(true, Ordering::Relaxed);
            }
            Role::Air => run(&pass.air, views.size[0].div_ceil(8), views.size[1].div_ceil(8), views.slices.div_ceil(2)),
            Role::Resolve => {
                if constant == 0.0 {
                    run(&pass.place, 8, 9, 1);
                    run(&pass.gather, 20, 45, 1);
                    if rtgi > 0 {
                        run(&pass.place_rtgi, 40, 23, 1);
                        run(&pass.trace_rtgi, 40, 23, 1);
                        run(&pass.denoise_rtgi, 40, 23, 1);
                    }
                }
                run(&pass.raise, views.size[0].div_ceil(8), views.size[1].div_ceil(8), 1);
            }
            Role::Miss => {
                run(&pass.place, 8, 9, 1);
                run(&pass.gather, 20, 45, 1);
                if rtgi > 0 {
                    run(&pass.place_rtgi, 40, 23, 1);
                }
                run(&pass.reflect, views.size[0].div_ceil(8), views.size[1].div_ceil(8), 1);
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings() {
        assert_eq!(parse(""), Set::Off);
        assert_eq!(parse("off"), Set::Off);
        assert_eq!(parse("0"), Set::Off);
        assert_eq!(parse("0.8"), Set::Estimate(0.8));
        assert_eq!(parse("constant:0.3"), Set::Constant(0.3));
        assert_eq!(parse("constant:nan"), Set::Off);
        assert_eq!(parse_rtgi("0"), 0);
        assert_eq!(parse_rtgi("high"), 1);
        assert_eq!(parse_rtgi("ultra"), 2);
    }

    #[test]
    fn specular_settings() {
        assert_eq!(parse_specular(""), None);
        assert_eq!(parse_specular("0"), None);
        assert_eq!(parse_specular("off"), None);
        assert_eq!(parse_specular("1"), Some(Specular { share: 1.0, sky: 0.0 }));
        assert_eq!(parse_specular("0.6, 0.25"), Some(Specular { share: 0.6, sky: 0.25 }));
        assert_eq!(parse_specular("0.6,7"), Some(Specular { share: 0.6, sky: 1.0 }));
        assert_eq!(parse_specular("0.6,x"), Some(Specular { share: 0.6, sky: 0.0 }));
    }

    #[test]
    fn roles_by_name() {
        assert_eq!(role(b"..CS_ScreenProbes_TemporalResolve_a911b49c_Wrapped.."), Some(Role::Resolve));
        assert_eq!(role(b"..CS_CacheScreenSpaceRadiance_eed2fc35.."), Some(Role::Radiance));
        assert_eq!(role(b"CS_AccumulateLocalLightInscatteringVolume_7e2f5eef"), Some(Role::Air));
        assert_eq!(role(b"CS_TemporalResolve"), None);
        assert_eq!(role(b"..CS_RayMiss_de6b91a6_Wrapped.."), Some(Role::Miss));
        assert_eq!(role(b"..CS_RayMiss_Volumetrics_3c5d8c00_Wrapped.."), None);
        assert_eq!(role(b"..CS_ScreenProbe_RayMiss_80a88544_Wrapped.."), None);
    }

    fn settle(level: f32, a: f32, title: &[f32], once: bool) -> Vec<f32> {
        let mut light = title.to_vec();
        let mut share = vec![1.0f32; title.len()];
        for _ in 0..500 {
            let sent: f32 = light
                .iter()
                .zip(&share)
                .map(|(l, s)| a * l * if once { *s } else { 1.0 })
                .sum::<f32>()
                / title.len() as f32;
            for (i, t) in title.iter().enumerate() {
                light[i] = t.max(level * sent);
                share[i] = t / light[i].max(1e-6);
            }
        }
        light
    }

    #[test]
    fn once_is_one_bounce_of_the_titles_light() {
        for a in [0.6f32, 0.9] {
            let one_bounce = 0.8 * a * 1.0 / 2.0;
            let fed = settle(0.8, a, &[1.0, 0.0], false)[1];
            let once = settle(0.8, a, &[1.0, 0.0], true)[1];
            assert!(
                (fed - one_bounce / (1.0 - 0.8 * a / 2.0)).abs() < 1e-4,
                "a={a}: fed back {fed}"
            );
            assert!((once - one_bounce).abs() < 1e-4, "a={a}: once {once}");
            assert!(fed > 1.3 * once);
        }
        assert_eq!(settle(0.8, 0.6, &[1.0, 1.0], true), vec![1.0, 1.0]);
    }

    /// All 11 compute passes (including keep_rtgi, place_rtgi, trace_rtgi, denoise_rtgi)
    /// compile with the system HLSL compiler and create D3D12 pipelines on the GPU.
    #[test]
    fn the_passes_build() {
        let Some(host) = host() else {
            return;
        };
        make(&host.device, |bytes| host.uav_buffer(bytes)).expect("the passes");
    }
}
