// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 MOSSLS

//! Pure-Rust CRT / Monitor Scanlines rendering engine for `mos.scanlines`.
//!
//! Strictly decoupled from EffectCraft protocol, JSON, I/O, and localization.

use std::f32::consts::{PI, TAU as TAU_F32};
use std::f64::consts::TAU as TAU_F64;
use std::thread;

const PARALLEL_PIXELS: usize = 16_384;
const MAX_THREADS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShiftDirection {
    /// Shift RGB subpixels parallel to the scanline tangent (aperture-grille triad).
    AlongLines = 0,
    /// Shift RGB subpixels perpendicular to the scanlines (vertical convergence fringe).
    AcrossLines = 1,
}

impl ShiftDirection {
    pub fn from_index(v: i32) -> Self {
        match v {
            1 => Self::AcrossLines,
            _ => Self::AlongLines,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlendMode {
    Multiply = 0,
    Overlay = 1,
    SoftLight = 2,
    Screen = 3,
    Normal = 4,
}

impl BlendMode {
    pub fn from_index(v: i32) -> Self {
        match v {
            1 => Self::Overlay,
            2 => Self::SoftLight,
            3 => Self::Screen,
            4 => Self::Normal,
            _ => Self::Multiply,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Params {
    /// Number of scanlines across the layer height (10..=1080).
    pub line_count: f32,
    /// Gap darkening depth (0.0..=1.0).
    pub line_darkness: f32,
    /// Waveform edge sharpness (0.0 = raised cosine, 1.0 = crisp CRT pulse).
    pub sharpness: f32,
    /// Bright pulse fraction per cycle (0.05..=0.95).
    pub duty_cycle: f32,
    /// Orientation in degrees (0 = horizontal scanlines).
    pub angle_deg: f32,
    /// Static phase offset in cycles.
    pub phase: f32,
    /// Scroll speed in cycles per second driven by `time`.
    pub scroll_speed: f32,
    /// RGB phosphor shift in layer pixels (scaled by `scale`).
    pub phosphor_shift: f32,
    /// Direction of RGB phosphor subpixel offset.
    pub shift_direction: ShiftDirection,
    /// Aperture-grille / slot-mask RGB triad modulation strength (0.0..=1.0).
    pub aperture_grille: f32,
    /// Bright-scanline phosphor halation / bloom boost (0.0..=2.0).
    pub bloom_boost: f32,
    /// Deterministic frame luminance flicker depth (0.0..=1.0).
    pub flicker: f32,
    /// Flicker oscillation rate in Hz.
    pub flicker_speed: f32,
    /// Phosphor tint RGB (0..1 range, extended allowed).
    pub tint_color: [f32; 3],
    /// Tint blend strength (0.0..=1.0).
    pub tint_strength: f32,
    /// How the scanline signal combines with the source image.
    pub blend_mode: BlendMode,
    /// Preserve original layer alpha (true) or modulate alpha with scanlines (false).
    pub preserve_alpha: bool,
    /// Dry/wet mix (0.0..=1.0).
    pub mix: f32,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            line_count: 90.0,
            line_darkness: 0.60,
            sharpness: 0.55,
            duty_cycle: 0.50,
            angle_deg: 0.0,
            phase: 0.0,
            scroll_speed: 0.0,
            phosphor_shift: 0.75,
            shift_direction: ShiftDirection::AlongLines,
            aperture_grille: 0.0,
            bloom_boost: 0.25,
            flicker: 0.0,
            flicker_speed: 12.0,
            tint_color: [0.75, 0.94, 1.0],
            tint_strength: 0.0,
            blend_mode: BlendMode::Multiply,
            preserve_alpha: true,
            mix: 1.0,
        }
    }
}

/// Scanlines do not expand layer bounds.
pub fn padding(_params: &Params, _scale: f64) -> u32 {
    0
}

#[inline]
fn sanitize(v: f32) -> f32 {
    if v.is_finite() {
        v
    } else {
        0.0
    }
}

#[inline]
fn sanitize_f64(v: f64, fallback: f64) -> f64 {
    if v.is_finite() {
        v
    } else {
        fallback
    }
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let denom = (edge1 - edge0).max(1e-6);
    let t = ((x - edge0) / denom).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn luma(r: f32, g: f32, b: f32) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// Single-point periodic scanline waveform in `[0.0, 1.0]`.
///
/// Bright pulse is centered at `u = 0.5` with width `duty`.
/// `sharp = 0.0` yields a smooth raised-cosine curve (exact cosine at `duty = 0.5`);
/// `sharp = 1.0` yields a crisp pulse wave.
#[inline]
pub fn eval_scan_point(u: f32, duty: f32, sharp: f32) -> f32 {
    let u = u.rem_euclid(1.0);
    let duty = duty.clamp(0.05, 0.95);
    let sharp = sharp.clamp(0.0, 1.0);
    let hw = 0.5 * duty;
    let dist = (u - 0.5).abs();
    let softness = 1.0 - sharp;

    let s = if dist <= hw {
        let e_in = hw * softness;
        if e_in <= 1e-5 {
            return 1.0;
        }
        let start = hw - e_in;
        if dist <= start {
            0.0
        } else {
            0.5 * (dist - start) / e_in
        }
    } else {
        let e_out = (0.5 - hw) * softness;
        if e_out <= 1e-5 {
            return 0.0;
        }
        let end = hw + e_out;
        if dist >= end {
            1.0
        } else {
            0.5 + 0.5 * (dist - hw) / e_out
        }
    };
    0.5 + 0.5 * (s * PI).cos()
}

/// Exact integral of a periodic rectangular pulse of width `duty` centered at `0.5`
/// over the interval `[a, b]` (with `b > a`).
#[inline]
fn pulse_integral(a: f32, b: f32, duty: f32) -> f32 {
    let width = b - a;
    if width <= 1e-7 {
        return eval_scan_point(a, duty, 1.0);
    }
    let hw = 0.5 * duty.clamp(0.05, 0.95);
    let p0 = 0.5 - hw;
    let p1 = 0.5 + hw;

    let k_start = a.floor() as i32;
    let k_end = b.floor() as i32;
    let mut covered = 0.0_f32;
    for k in k_start..=k_end {
        let kf = k as f32;
        let lo = a.max(kf + p0);
        let hi = b.min(kf + p1);
        if hi > lo {
            covered += hi - lo;
        }
    }
    (covered / width).clamp(0.0, 1.0)
}

/// Anti-aliased scanline waveform averaged across a pixel footprint `fw` (in cycles/px).
#[inline]
pub fn eval_scan_aa(u: f32, fw: f32, duty: f32, sharp: f32) -> f32 {
    let duty = duty.clamp(0.05, 0.95);
    let sharp = sharp.clamp(0.0, 1.0);
    let fw = fw.max(0.0);

    if fw <= 1e-5 {
        return eval_scan_point(u, duty, sharp);
    }
    if fw >= 1.0 {
        return duty;
    }

    let u_wrapped = u.rem_euclid(1.0);
    let a = u_wrapped - 0.5 * fw;
    let b = u_wrapped + 0.5 * fw;

    let filtered = if sharp >= 0.99 {
        pulse_integral(a, b, duty)
    } else if fw <= 0.08 && sharp <= 0.80 {
        // 4-tap stratified box filter for smooth sub-pixel edges
        let inv = 0.25_f32;
        let mut sum = 0.0_f32;
        for i in 0..4 {
            let t = (i as f32 + 0.5) * inv;
            sum += eval_scan_point(a + t * fw, duty, sharp);
        }
        sum * inv
    } else {
        // 8-tap stratified filter blended toward exact pulse integral at high sharpness
        let inv = 0.125_f32;
        let mut sum = 0.0_f32;
        for i in 0..8 {
            let t = (i as f32 + 0.5) * inv;
            sum += eval_scan_point(a + t * fw, duty, sharp);
        }
        let sampled = sum * inv;
        if sharp > 0.85 {
            let exact = pulse_integral(a, b, duty);
            let k = smoothstep(0.85, 0.99, sharp);
            sampled + (exact - sampled) * k
        } else {
            sampled
        }
    };

    // Smooth Nyquist rolloff to the energy-conserving DC mean (`duty`) to prevent moire
    if fw > 0.5 {
        let nyquist = smoothstep(0.5, 1.0, fw);
        filtered + (duty - filtered) * nyquist
    } else {
        filtered
    }
}

/// Anti-aliased RGB aperture-grille triad multiplier whose period average is `[1, 1, 1]`.
#[inline]
fn aperture_grille_rgb(t_phase: f32, fw_triad: f32, strength: f32) -> [f32; 3] {
    if strength <= 1e-5 {
        return [1.0, 1.0, 1.0];
    }
    // Fade smoothly to neutral before reaching Nyquist limit
    let aa_fade = 1.0 - smoothstep(0.28, 0.65, fw_triad);
    let s = (strength * aa_fade).clamp(0.0, 1.0);
    if s <= 1e-5 {
        return [1.0, 1.0, 1.0];
    }
    // Soft sinc attenuation for finite pixel footprint
    let atten = if fw_triad > 1e-3 {
        let x = PI * fw_triad;
        (x.sin() / x).clamp(0.0, 1.0)
    } else {
        1.0
    };
    let amp = 0.72 * s * atten;
    let p = t_phase.rem_euclid(1.0) * TAU_F32;
    let third = TAU_F32 / 3.0;
    [
        (1.0 + amp * p.cos()).max(0.0),
        (1.0 + amp * (p - third).cos()).max(0.0),
        (1.0 + amp * (p - 2.0 * third).cos()).max(0.0),
    ]
}

/// Deterministic quasi-periodic CRT luminance flicker multiplier.
#[inline]
pub fn flicker_factor(time: f64, flicker: f32, speed_hz: f32) -> f32 {
    let f = flicker.clamp(0.0, 1.0);
    if f <= 1e-5 {
        return 1.0;
    }
    let t = sanitize_f64(time, 0.0);
    let hz = (sanitize(speed_hz) as f64).max(0.05);
    let p1 = (t * hz * TAU_F64).sin();
    let p2 = (t * hz * 1.618_033_988_75 * TAU_F64 + 1.37).sin();
    let p3 = (t * hz * 0.371 * TAU_F64 + 2.91).cos();
    let wave = (0.55 * p1 + 0.30 * p2 + 0.15 * p3) as f32;
    (1.0 + wave * f * 0.45).max(0.0)
}

#[inline]
fn blend_channel(base: f32, wave: f32, darkness: f32, mode: BlendMode) -> f32 {
    let b = base.max(0.0);
    match mode {
        BlendMode::Multiply => {
            let factor = (1.0 - darkness * (1.0 - wave)).clamp(0.0, 1.0);
            b * factor
        }
        BlendMode::Screen => {
            let s = (wave * darkness).clamp(0.0, 1.0);
            let excess = (b - 1.0).max(0.0);
            let b01 = b.min(1.0);
            (1.0 - (1.0 - b01) * (1.0 - s)) + excess
        }
        BlendMode::Overlay => {
            let s = (0.5 + (wave - 0.5) * darkness).clamp(0.0, 1.0);
            let excess = (b - 1.0).max(0.0);
            let b01 = b.min(1.0);
            let blended = if b01 < 0.5 {
                2.0 * b01 * s
            } else {
                1.0 - 2.0 * (1.0 - b01) * (1.0 - s)
            };
            blended + excess
        }
        BlendMode::SoftLight => {
            let s = (0.5 + (wave - 0.5) * darkness).clamp(0.0, 1.0);
            let excess = (b - 1.0).max(0.0);
            let b01 = b.min(1.0);
            let blended = if s <= 0.5 {
                b01 - (1.0 - 2.0 * s) * b01 * (1.0 - b01)
            } else {
                let d = if b01 <= 0.25 {
                    ((16.0 * b01 - 12.0) * b01 + 4.0) * b01
                } else {
                    b01.sqrt()
                };
                b01 + (2.0 * s - 1.0) * (d - b01)
            };
            blended + excess
        }
        BlendMode::Normal => {
            let gap = (darkness * (1.0 - wave)).clamp(0.0, 1.0);
            b * (1.0 - gap)
        }
    }
}

/// Bilinear sample of a single premultiplied channel and alpha from source with clamp-to-edge.
#[inline]
fn sample_channel_straight(src: &[f32], w: usize, h: usize, x: f32, y: f32, ch: usize) -> f32 {
    let wf = (w - 1) as f32;
    let hf = (h - 1) as f32;
    let xc = x.clamp(0.0, wf);
    let yc = y.clamp(0.0, hf);
    let x0 = xc.floor() as usize;
    let y0 = yc.floor() as usize;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let fx = xc - x0 as f32;
    let fy = yc - y0 as f32;
    let w00 = (1.0 - fx) * (1.0 - fy);
    let w10 = fx * (1.0 - fy);
    let w01 = (1.0 - fx) * fy;
    let w11 = fx * fy;

    let i00 = (y0 * w + x0) * 4;
    let i10 = (y0 * w + x1) * 4;
    let i01 = (y1 * w + x0) * 4;
    let i11 = (y1 * w + x1) * 4;

    let c = sanitize(src[i00 + ch]) * w00
        + sanitize(src[i10 + ch]) * w10
        + sanitize(src[i01 + ch]) * w01
        + sanitize(src[i11 + ch]) * w11;
    let a = sanitize(src[i00 + 3]) * w00
        + sanitize(src[i10 + 3]) * w10
        + sanitize(src[i01 + 3]) * w01
        + sanitize(src[i11 + 3]) * w11;
    if a > 1e-6 {
        (c / a).max(0.0)
    } else {
        0.0
    }
}

fn build_gaussian_kernel(sigma: f32) -> Vec<f32> {
    let s = sigma.max(0.5);
    let radius = (s * 3.0).ceil().clamp(1.0, 24.0) as usize;
    let mut k = Vec::with_capacity(radius * 2 + 1);
    let inv_2s2 = 1.0 / (2.0 * s * s);
    let mut sum = 0.0_f32;
    for i in -(radius as isize)..=(radius as isize) {
        let x = i as f32;
        let v = (-x * x * inv_2s2).exp();
        k.push(v);
        sum += v;
    }
    let inv_sum = 1.0 / sum;
    for v in &mut k {
        *v *= inv_sum;
    }
    k
}

fn worker_count(w: usize, h: usize) -> usize {
    if h < 32 || w * h < PARALLEL_PIXELS {
        return 1;
    }
    thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .clamp(1, MAX_THREADS)
        .min(h / 16)
        .max(1)
}

/// Fast separable RGB Gaussian blur (3 floats per pixel, clamp-to-edge).
fn gaussian_blur_rgb(src: &[f32], w: usize, h: usize, sigma: f32) -> Vec<f32> {
    if w == 0 || h == 0 || sigma < 0.4 {
        return src.to_vec();
    }
    let kernel = build_gaussian_kernel(sigma);
    let radius = kernel.len() / 2;
    let mut temp = vec![0.0_f32; w * h * 3];
    let mut dst = vec![0.0_f32; w * h * 3];
    let threads = worker_count(w, h);
    let row_stride = w * 3;
    let max_x = (w - 1) as isize;
    let max_y = (h - 1) as isize;

    // Horizontal pass
    if threads == 1 {
        blur_h_band(src, &mut temp, w, 0, &kernel, radius, max_x);
    } else {
        let rows_per_band = h.div_ceil(threads);
        thread::scope(|scope| {
            for (bi, band) in temp.chunks_mut(rows_per_band * row_stride).enumerate() {
                let y_start = bi * rows_per_band;
                let k = &kernel;
                scope.spawn(move || {
                    blur_h_band(src, band, w, y_start, k, radius, max_x);
                });
            }
        });
    }

    // Vertical pass
    if threads == 1 {
        blur_v_band(&temp, &mut dst, w, 0, &kernel, radius, max_y);
    } else {
        let rows_per_band = h.div_ceil(threads);
        let temp_ref: &[f32] = &temp;
        thread::scope(|scope| {
            for (bi, band) in dst.chunks_mut(rows_per_band * row_stride).enumerate() {
                let y_start = bi * rows_per_band;
                let k = &kernel;
                scope.spawn(move || {
                    blur_v_band(temp_ref, band, w, y_start, k, radius, max_y);
                });
            }
        });
    }

    dst
}

fn blur_h_band(
    src: &[f32],
    dst_band: &mut [f32],
    w: usize,
    y_start: usize,
    kernel: &[f32],
    radius: usize,
    max_x: isize,
) {
    let row_stride = w * 3;
    let rows = dst_band.len() / row_stride;
    let r_isize = radius as isize;
    for ry in 0..rows {
        let y = y_start + ry;
        let s_row = &src[y * row_stride..(y + 1) * row_stride];
        let d_row = &mut dst_band[ry * row_stride..(ry + 1) * row_stride];
        for x in 0..w {
            let xi = x as isize;
            let mut ar = 0.0_f32;
            let mut ag = 0.0_f32;
            let mut ab = 0.0_f32;
            if xi >= r_isize && xi + r_isize <= max_x {
                let base = (x - radius) * 3;
                for (ki, &kw) in kernel.iter().enumerate() {
                    let o = base + ki * 3;
                    ar += s_row[o] * kw;
                    ag += s_row[o + 1] * kw;
                    ab += s_row[o + 2] * kw;
                }
            } else {
                for (ki, &kw) in kernel.iter().enumerate() {
                    let sx = (xi + ki as isize - r_isize).clamp(0, max_x) as usize;
                    let o = sx * 3;
                    ar += s_row[o] * kw;
                    ag += s_row[o + 1] * kw;
                    ab += s_row[o + 2] * kw;
                }
            }
            let out = x * 3;
            d_row[out] = ar;
            d_row[out + 1] = ag;
            d_row[out + 2] = ab;
        }
    }
}

fn blur_v_band(
    temp: &[f32],
    dst_band: &mut [f32],
    w: usize,
    y_start: usize,
    kernel: &[f32],
    radius: usize,
    max_y: isize,
) {
    let row_stride = w * 3;
    let rows = dst_band.len() / row_stride;
    let r_isize = radius as isize;
    for ry in 0..rows {
        let y = (y_start + ry) as isize;
        let d_row = &mut dst_band[ry * row_stride..(ry + 1) * row_stride];
        d_row.fill(0.0);
        for (ki, &kw) in kernel.iter().enumerate() {
            let sy = (y + ki as isize - r_isize).clamp(0, max_y) as usize;
            let s_row = &temp[sy * row_stride..(sy + 1) * row_stride];
            for (d, &s) in d_row.iter_mut().zip(s_row.iter()) {
                *d += s * kw;
            }
        }
    }
}

/// Downsample RGB buffer 2x using simple box averaging.
fn downsample_2x_rgb(src: &[f32], w: usize, h: usize) -> (Vec<f32>, usize, usize) {
    let dw = (w / 2).max(1);
    let dh = (h / 2).max(1);
    let mut out = vec![0.0_f32; dw * dh * 3];
    for dy in 0..dh {
        let y0 = (dy * 2).min(h - 1);
        let y1 = (dy * 2 + 1).min(h - 1);
        for dx in 0..dw {
            let x0 = (dx * 2).min(w - 1);
            let x1 = (dx * 2 + 1).min(w - 1);
            let i00 = (y0 * w + x0) * 3;
            let i10 = (y0 * w + x1) * 3;
            let i01 = (y1 * w + x0) * 3;
            let i11 = (y1 * w + x1) * 3;
            let o = (dy * dw + dx) * 3;
            out[o] = 0.25 * (src[i00] + src[i10] + src[i01] + src[i11]);
            out[o + 1] = 0.25 * (src[i00 + 1] + src[i10 + 1] + src[i01 + 1] + src[i11 + 1]);
            out[o + 2] = 0.25 * (src[i00 + 2] + src[i10 + 2] + src[i01 + 2] + src[i11 + 2]);
        }
    }
    (out, dw, dh)
}

#[inline]
fn sample_bilinear_rgb(buf: &[f32], w: usize, h: usize, x: f32, y: f32) -> [f32; 3] {
    let wf = (w - 1) as f32;
    let hf = (h - 1) as f32;
    let xc = x.clamp(0.0, wf);
    let yc = y.clamp(0.0, hf);
    let x0 = xc.floor() as usize;
    let y0 = yc.floor() as usize;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let fx = xc - x0 as f32;
    let fy = yc - y0 as f32;
    let w00 = (1.0 - fx) * (1.0 - fy);
    let w10 = fx * (1.0 - fy);
    let w01 = (1.0 - fx) * fy;
    let w11 = fx * fy;
    let i00 = (y0 * w + x0) * 3;
    let i10 = (y0 * w + x1) * 3;
    let i01 = (y1 * w + x0) * 3;
    let i11 = (y1 * w + x1) * 3;
    [
        buf[i00] * w00 + buf[i10] * w10 + buf[i01] * w01 + buf[i11] * w11,
        buf[i00 + 1] * w00 + buf[i10 + 1] * w10 + buf[i01 + 1] * w01 + buf[i11 + 1] * w11,
        buf[i00 + 2] * w00 + buf[i10 + 2] * w10 + buf[i01 + 2] * w01 + buf[i11 + 2] * w11,
    ]
}

struct RenderContext {
    w: usize,
    h: usize,
    freq_layer: f32,
    fw_scan: f32,
    triad_freq_layer: f32,
    fw_triad: f32,
    cos_t: f32,
    sin_t: f32,
    origin_x: f32,
    origin_y: f32,
    inv_scale: f32,
    half_lw: f32,
    half_lh: f32,
    phase_total: f32,
    shift_dx: f32,
    shift_dy: f32,
    do_shift: bool,
    darkness: f32,
    sharpness: f32,
    duty_cycle: f32,
    aperture_grille: f32,
    bloom_boost: f32,
    flicker_gain: f32,
    tint_rgb: [f32; 3],
    tint_strength: f32,
    blend_mode: BlendMode,
    preserve_alpha: bool,
    mix: f32,
}

impl RenderContext {
    fn from_params(
        w: usize,
        h: usize,
        origin: [f64; 2],
        layer_size: [f64; 2],
        scale: f64,
        time: f64,
        p: &Params,
    ) -> Self {
        let safe_scale = sanitize_f64(scale, 1.0).max(1e-4);
        let lw = if layer_size[0].is_finite() && layer_size[0] > 1.0 {
            layer_size[0]
        } else {
            w as f64 / safe_scale
        };
        let lh = if layer_size[1].is_finite() && layer_size[1] > 1.0 {
            layer_size[1]
        } else {
            h as f64 / safe_scale
        };

        let line_count = sanitize(p.line_count).clamp(10.0, 1080.0);
        let freq_layer = line_count / (lh as f32).max(1.0);
        let inv_scale = (1.0 / safe_scale) as f32;
        let fw_scan = freq_layer * inv_scale;

        let period_layer = 1.0 / freq_layer.max(1e-6);
        let triad_period_layer = (period_layer * 0.85).max(3.0);
        let triad_freq_layer = 1.0 / triad_period_layer;
        let fw_triad = triad_freq_layer * inv_scale;

        let rad = sanitize(p.angle_deg).to_radians();
        let (sin_t, cos_t) = rad.sin_cos();

        let t = sanitize_f64(time, 0.0);
        let phase_total =
            (sanitize(p.phase) as f64 + sanitize(p.scroll_speed) as f64 * t).rem_euclid(1.0) as f32;

        let shift_buf_px = sanitize(p.phosphor_shift).clamp(-64.0, 64.0) * safe_scale as f32;
        let (dir_x, dir_y) = match p.shift_direction {
            ShiftDirection::AlongLines => (cos_t, sin_t),
            ShiftDirection::AcrossLines => (-sin_t, cos_t),
        };
        let shift_dx = dir_x * shift_buf_px;
        let shift_dy = dir_y * shift_buf_px;
        let do_shift = shift_buf_px.abs() > 1e-4;

        let tint_rgb = [
            sanitize(p.tint_color[0]).max(0.0),
            sanitize(p.tint_color[1]).max(0.0),
            sanitize(p.tint_color[2]).max(0.0),
        ];

        Self {
            w,
            h,
            freq_layer,
            fw_scan,
            triad_freq_layer,
            fw_triad,
            cos_t,
            sin_t,
            origin_x: sanitize_f64(origin[0], 0.0) as f32,
            origin_y: sanitize_f64(origin[1], 0.0) as f32,
            inv_scale,
            half_lw: (lw * 0.5) as f32,
            half_lh: (lh * 0.5) as f32,
            phase_total,
            shift_dx,
            shift_dy,
            do_shift,
            darkness: sanitize(p.line_darkness).clamp(0.0, 1.0),
            sharpness: sanitize(p.sharpness).clamp(0.0, 1.0),
            duty_cycle: sanitize(p.duty_cycle).clamp(0.05, 0.95),
            aperture_grille: sanitize(p.aperture_grille).clamp(0.0, 1.0),
            bloom_boost: sanitize(p.bloom_boost).clamp(0.0, 2.0),
            flicker_gain: flicker_factor(time, p.flicker, p.flicker_speed),
            tint_rgb,
            tint_strength: sanitize(p.tint_strength).clamp(0.0, 1.0),
            blend_mode: p.blend_mode,
            preserve_alpha: p.preserve_alpha,
            mix: sanitize(p.mix).clamp(0.0, 1.0),
        }
    }

    #[inline]
    fn coords_at(&self, bx: usize, by: usize) -> (f32, f32) {
        let lx = (bx as f32 + 0.5 - self.origin_x) * self.inv_scale - self.half_lw;
        let ly = (by as f32 + 0.5 - self.origin_y) * self.inv_scale - self.half_lh;
        // Normal axis (across scanlines) and tangent axis (along scanlines)
        let d_across = -lx * self.sin_t + ly * self.cos_t;
        let d_along = lx * self.cos_t + ly * self.sin_t;
        let u = d_across * self.freq_layer + self.phase_total;
        let t_phase = d_along * self.triad_freq_layer;
        (u, t_phase)
    }

    #[inline]
    fn sample_source_rgb(&self, src: &[f32], bx: usize, by: usize, a_center: f32) -> [f32; 3] {
        let idx = (by * self.w + bx) * 4;
        if !self.do_shift {
            if a_center > 1e-6 {
                return [
                    (sanitize(src[idx]) / a_center).max(0.0),
                    (sanitize(src[idx + 1]) / a_center).max(0.0),
                    (sanitize(src[idx + 2]) / a_center).max(0.0),
                ];
            }
            return [0.0, 0.0, 0.0];
        }
        let xf = bx as f32;
        let yf = by as f32;
        let r = sample_channel_straight(src, self.w, self.h, xf + self.shift_dx, yf + self.shift_dy, 0);
        let g = if a_center > 1e-6 {
            (sanitize(src[idx + 1]) / a_center).max(0.0)
        } else {
            0.0
        };
        let b = sample_channel_straight(src, self.w, self.h, xf - self.shift_dx, yf - self.shift_dy, 2);
        [r, g, b]
    }
}

/// Process a premultiplied RGBA `f32` buffer in place.
///
/// - `origin`: buffer position of layer pixel `(0, 0)`.
/// - `layer_size`: layer size `[width, height]` in layer pixels.
/// - `scale`: buffer pixels per layer pixel.
/// - `time`: layer time in seconds.
pub fn render(
    pixels: &mut [f32],
    w: usize,
    h: usize,
    origin: [f64; 2],
    layer_size: [f64; 2],
    scale: f64,
    time: f64,
    params: &Params,
) -> Result<(), String> {
    if w == 0 || h == 0 {
        return Ok(());
    }
    let expected = w
        .checked_mul(h)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| "frame dimensions overflow".to_string())?;
    if pixels.len() < expected {
        return Err(format!(
            "pixel buffer too small: got {}, expected {}",
            pixels.len(),
            expected
        ));
    }
    let buf = &mut pixels[..expected];
    let ctx = RenderContext::from_params(w, h, origin, layer_size, scale, time, params);
    if ctx.mix <= 1e-6 {
        return Ok(());
    }

    // Clone source only when phosphor shift needs neighboring reads.
    let src_copy = if ctx.do_shift {
        Some(buf.to_vec())
    } else {
        None
    };

    // Optional bright-pass phosphor halation bloom buffer.
    let bloom_opt = if ctx.bloom_boost > 1e-4 {
        let src_ref: &[f32] = src_copy.as_deref().unwrap_or(buf);
        let mut emit = vec![0.0_f32; w * h * 3];
        build_bloom_emission(&ctx, src_ref, &mut emit);

        let period_buf_px = 1.0 / ctx.fw_scan.max(1e-4);
        let sigma_full = (period_buf_px * 0.55).clamp(1.2, 22.0);
        if w * h > 640 * 360 && sigma_full >= 2.2 {
            let (ds, dw, dh) = downsample_2x_rgb(&emit, w, h);
            let blurred = gaussian_blur_rgb(&ds, dw, dh, sigma_full * 0.5);
            Some((blurred, dw, dh, true))
        } else {
            let blurred = gaussian_blur_rgb(&emit, w, h, sigma_full);
            Some((blurred, w, h, false))
        }
    } else {
        None
    };

    let threads = worker_count(w, h);
    let row_floats = w * 4;

    if threads == 1 {
        let src_ref: &[f32] = src_copy.as_deref().unwrap_or(&[]);
        apply_band(&ctx, src_ref, bloom_opt.as_ref(), buf, 0);
    } else {
        let src_ref: &[f32] = src_copy.as_deref().unwrap_or(&[]);
        let bloom_ref = bloom_opt.as_ref();
        let ctx_ref = &ctx;
        let rows_per_band = h.div_ceil(threads);
        thread::scope(|scope| {
            for (bi, band) in buf.chunks_mut(rows_per_band * row_floats).enumerate() {
                let y_start = bi * rows_per_band;
                scope.spawn(move || {
                    apply_band(ctx_ref, src_ref, bloom_ref, band, y_start);
                });
            }
        });
    }

    Ok(())
}

fn build_bloom_emission(ctx: &RenderContext, src: &[f32], emit: &mut [f32]) {
    let w = ctx.w;
    let h = ctx.h;
    let threads = worker_count(w, h);
    let row_stride = w * 3;
    let rows_per_band = h.div_ceil(threads);

    let run_band = |band: &mut [f32], y_start: usize| {
        let rows = band.len() / row_stride;
        for ry in 0..rows {
            let y = y_start + ry;
            let row_out = &mut band[ry * row_stride..(ry + 1) * row_stride];
            for x in 0..w {
                let idx = (y * w + x) * 4;
                let a = sanitize(src[idx + 3]).clamp(0.0, 1.0);
                if a <= 1e-6 {
                    continue;
                }
                let rgb = ctx.sample_source_rgb(src, x, y, a);
                let l = luma(rgb[0], rgb[1], rgb[2]);
                let thresh = smoothstep(0.18, 0.72, l);
                if thresh <= 1e-5 {
                    continue;
                }
                let (u, _) = ctx.coords_at(x, y);
                let wave = eval_scan_aa(u, ctx.fw_scan, ctx.duty_cycle, ctx.sharpness);
                // Scale emission by premultiplied alpha so transparent fringes do not bloom grey.
                let gain = thresh * wave * a;
                let o = x * 3;
                row_out[o] = (rgb[0] * gain).min(8.0);
                row_out[o + 1] = (rgb[1] * gain).min(8.0);
                row_out[o + 2] = (rgb[2] * gain).min(8.0);
            }
        }
    };

    if threads == 1 {
        run_band(emit, 0);
    } else {
        thread::scope(|scope| {
            for (bi, band) in emit.chunks_mut(rows_per_band * row_stride).enumerate() {
                let y_start = bi * rows_per_band;
                scope.spawn(move || run_band(band, y_start));
            }
        });
    }
}

fn apply_band(
    ctx: &RenderContext,
    src_copy: &[f32],
    bloom_opt: Option<&(Vec<f32>, usize, usize, bool)>,
    dst_band: &mut [f32],
    y_start: usize,
) {
    let w = ctx.w;
    let row_floats = w * 4;
    let rows = dst_band.len() / row_floats;
    let has_copy = !src_copy.is_empty();
    let bloom_scale = ctx.bloom_boost * 0.85;
    let do_tint = ctx.tint_strength > 1e-5;

    for ry in 0..rows {
        let y = y_start + ry;
        let row = &mut dst_band[ry * row_floats..(ry + 1) * row_floats];
        for x in 0..w {
            let o = x * 4;
            let src_pr = sanitize(row[o]);
            let src_pg = sanitize(row[o + 1]);
            let src_pb = sanitize(row[o + 2]);
            let src_a = sanitize(row[o + 3]).clamp(0.0, 1.0);

            if src_a <= 1e-6 {
                row[o] = 0.0;
                row[o + 1] = 0.0;
                row[o + 2] = 0.0;
                row[o + 3] = 0.0;
                continue;
            }

            let rgb = if has_copy {
                ctx.sample_source_rgb(src_copy, x, y, src_a)
            } else {
                [
                    (src_pr / src_a).max(0.0),
                    (src_pg / src_a).max(0.0),
                    (src_pb / src_a).max(0.0),
                ]
            };

            let (u, t_phase) = ctx.coords_at(x, y);
            let wave = eval_scan_aa(u, ctx.fw_scan, ctx.duty_cycle, ctx.sharpness);
            let grille = aperture_grille_rgb(t_phase, ctx.fw_triad, ctx.aperture_grille);

            let mut r = blend_channel(rgb[0], wave, ctx.darkness, ctx.blend_mode) * grille[0];
            let mut g = blend_channel(rgb[1], wave, ctx.darkness, ctx.blend_mode) * grille[1];
            let mut b = blend_channel(rgb[2], wave, ctx.darkness, ctx.blend_mode) * grille[2];

            // Add phosphor halation bloom into dark scanline gaps around bright pixels.
            if let Some((b_buf, bw, bh, is_half)) = bloom_opt {
                let sample = if *is_half {
                    let fx = (x as f32 + 0.5) * (*bw as f32 / w as f32) - 0.5;
                    let fy = (y as f32 + 0.5) * (*bh as f32 / ctx.h as f32) - 0.5;
                    sample_bilinear_rgb(b_buf, *bw, *bh, fx, fy)
                } else {
                    let bi = (y * *bw + x) * 3;
                    [b_buf[bi], b_buf[bi + 1], b_buf[bi + 2]]
                };
                // Weight bloom slightly more inside gaps so bright lines visibly bleed over gap edges.
                let gap_weight = 0.45 + 0.55 * (1.0 - wave);
                let gain = bloom_scale * gap_weight / src_a;
                r += sample[0] * gain;
                g += sample[1] * gain;
                b += sample[2] * gain;
            }

            if do_tint {
                let l = luma(r, g, b);
                let wave_lift = 0.85 + 0.15 * wave;
                let tr = (l * 0.5 + r * 0.5) * ctx.tint_rgb[0] * wave_lift;
                let tg = (l * 0.5 + g * 0.5) * ctx.tint_rgb[1] * wave_lift;
                let tb = (l * 0.5 + b * 0.5) * ctx.tint_rgb[2] * wave_lift;
                r += (tr - r) * ctx.tint_strength;
                g += (tg - g) * ctx.tint_strength;
                b += (tb - b) * ctx.tint_strength;
            }

            let fl = ctx.flicker_gain;
            r = sanitize(r * fl).max(0.0);
            g = sanitize(g * fl).max(0.0);
            b = sanitize(b * fl).max(0.0);

            let wet_a = if ctx.preserve_alpha {
                src_a
            } else {
                let alpha_factor = (1.0 - ctx.darkness * (1.0 - wave)).clamp(0.0, 1.0);
                src_a * alpha_factor
            };

            let wet_pr = r * wet_a;
            let wet_pg = g * wet_a;
            let wet_pb = b * wet_a;

            let m = ctx.mix;
            row[o] = sanitize(src_pr + (wet_pr - src_pr) * m);
            row[o + 1] = sanitize(src_pg + (wet_pg - src_pg) * m);
            row[o + 2] = sanitize(src_pb + (wet_pb - src_pb) * m);
            row[o + 3] = sanitize(src_a + (wet_a - src_a) * m).clamp(0.0, 1.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_solid(w: usize, h: usize, rgba: [f32; 4]) -> Vec<f32> {
        let mut buf = vec![0.0_f32; w * h * 4];
        for px in buf.chunks_exact_mut(4) {
            px[0] = rgba[0] * rgba[3];
            px[1] = rgba[1] * rgba[3];
            px[2] = rgba[2] * rgba[3];
            px[3] = rgba[3];
        }
        buf
    }

    fn avg_luma(buf: &[f32]) -> f32 {
        let mut s = 0.0_f32;
        let n = buf.len() / 4;
        for px in buf.chunks_exact(4) {
            s += luma(px[0], px[1], px[2]);
        }
        s / n.max(1) as f32
    }

    #[test]
    fn waveform_matches_cosine_and_duty_average() {
        // At sharp=0, duty=0.5, wave should equal exact raised cosine centered at u=0.5.
        for i in 0..32 {
            let u = i as f32 / 32.0;
            let got = eval_scan_point(u, 0.5, 0.0);
            let want = 0.5 + 0.5 * (TAU_F32 * (u - 0.5)).cos();
            assert!((got - want).abs() < 1e-4, "u={u}: got {got}, want {want}");
        }
        // High sharpness pulse integral matches duty cycle on average.
        let duty = 0.35;
        let mut sum = 0.0_f32;
        for i in 0..1000 {
            sum += eval_scan_aa(i as f32 / 1000.0, 0.05, duty, 1.0);
        }
        assert!((sum / 1000.0 - duty).abs() < 0.01);
        // Above Nyquist, AA returns exact duty cycle (no moire).
        assert!((eval_scan_aa(0.123, 1.2, 0.4, 1.0) - 0.4).abs() < 1e-5);
    }

    #[test]
    fn mix_zero_is_exact_identity() {
        let w = 64;
        let h = 48;
        let orig = make_solid(w, h, [0.7, 0.4, 0.9, 0.8]);
        let mut buf = orig.clone();
        let params = Params {
            mix: 0.0,
            line_darkness: 1.0,
            phosphor_shift: 3.0,
            bloom_boost: 1.5,
            ..Params::default()
        };
        render(&mut buf, w, h, [0.0, 0.0], [w as f64, h as f64], 1.0, 0.5, &params).unwrap();
        assert_eq!(buf, orig);
    }

    #[test]
    fn preserve_alpha_vs_modulate_alpha() {
        let w = 64;
        let h = 64;
        let params_keep = Params {
            line_count: 16.0,
            line_darkness: 0.9,
            sharpness: 1.0,
            phosphor_shift: 0.0,
            bloom_boost: 0.0,
            preserve_alpha: true,
            ..Params::default()
        };
        let mut keep = make_solid(w, h, [0.8, 0.8, 0.8, 0.5]);
        render(&mut keep, w, h, [0.0, 0.0], [w as f64, h as f64], 1.0, 0.0, &params_keep).unwrap();
        for px in keep.chunks_exact(4) {
            assert!((px[3] - 0.5).abs() < 1e-5);
        }

        let params_mod = Params {
            preserve_alpha: false,
            ..params_keep
        };
        let mut mod_a = make_solid(w, h, [0.8, 0.8, 0.8, 0.5]);
        render(&mut mod_a, w, h, [0.0, 0.0], [w as f64, h as f64], 1.0, 0.0, &params_mod).unwrap();
        let min_a = mod_a.chunks_exact(4).map(|p| p[3]).fold(1.0_f32, f32::min);
        let max_a = mod_a.chunks_exact(4).map(|p| p[3]).fold(0.0_f32, f32::max);
        assert!(min_a < 0.12 && max_a > 0.45, "min_a={min_a}, max_a={max_a}");
    }

    #[test]
    fn scale_keeps_visual_line_spacing() {
        let lw = 128.0;
        let lh = 128.0;
        let params = Params {
            line_count: 16.0,
            line_darkness: 0.8,
            sharpness: 0.7,
            phosphor_shift: 0.0,
            bloom_boost: 0.0,
            ..Params::default()
        };
        let mut full = make_solid(128, 128, [1.0, 1.0, 1.0, 1.0]);
        render(&mut full, 128, 128, [0.0, 0.0], [lw, lh], 1.0, 0.0, &params).unwrap();

        let mut half = make_solid(64, 64, [1.0, 1.0, 1.0, 1.0]);
        render(&mut half, 64, 64, [0.0, 0.0], [lw, lh], 0.5, 0.0, &params).unwrap();

        // Compare row averages at corresponding layer Y coordinates.
        let mut max_diff = 0.0_f32;
        for hy in 0..64 {
            let fy = hy * 2;
            let hv = half[(hy * 64 + 32) * 4];
            let fv = 0.5 * (full[(fy * 128 + 64) * 4] + full[((fy + 1) * 128 + 64) * 4]);
            max_diff = max_diff.max((hv - fv).abs());
        }
        assert!(max_diff < 0.08, "scale mismatch max_diff={max_diff}");
    }

    #[test]
    fn phosphor_shift_creates_rgb_fringe() {
        let w = 64;
        let h = 32;
        let mut buf = vec![0.0_f32; w * h * 4];
        for y in 0..h {
            for x in 24..40 {
                let o = (y * w + x) * 4;
                buf[o] = 1.0;
                buf[o + 1] = 1.0;
                buf[o + 2] = 1.0;
                buf[o + 3] = 1.0;
            }
        }
        let params = Params {
            line_darkness: 0.0,
            bloom_boost: 0.0,
            phosphor_shift: 3.0,
            shift_direction: ShiftDirection::AlongLines,
            ..Params::default()
        };
        render(&mut buf, w, h, [0.0, 0.0], [w as f64, h as f64], 1.0, 0.0, &params).unwrap();
        // Near the left edge of the white bar (x=24), R samples inside (x=27), B samples outside (x=21).
        let o_left = (16 * w + 24) * 4;
        assert!(buf[o_left] > 0.9 && buf[o_left + 2] < 0.1, "left edge: {:?}", &buf[o_left..o_left + 4]);
        // Near the right edge (x=39), B samples inside (x=36), R samples outside (x=42).
        let o_right = (16 * w + 39) * 4;
        assert!(buf[o_right + 2] > 0.9 && buf[o_right] < 0.1, "right edge: {:?}", &buf[o_right..o_right + 4]);
    }

    #[test]
    fn bloom_lifts_dark_gaps_on_bright_plate() {
        let w = 128;
        let h = 64;
        let base_params = Params {
            line_count: 8.0,
            line_darkness: 0.95,
            sharpness: 1.0,
            phosphor_shift: 0.0,
            bloom_boost: 0.0,
            ..Params::default()
        };
        let mut dry = make_solid(w, h, [1.0, 1.0, 1.0, 1.0]);
        render(&mut dry, w, h, [0.0, 0.0], [w as f64, h as f64], 1.0, 0.0, &base_params).unwrap();

        let mut bloom = make_solid(w, h, [1.0, 1.0, 1.0, 1.0]);
        let bloom_params = Params { bloom_boost: 1.2, ..base_params };
        render(&mut bloom, w, h, [0.0, 0.0], [w as f64, h as f64], 1.0, 0.0, &bloom_params).unwrap();

        assert!(avg_luma(&bloom) > avg_luma(&dry) + 0.05);
        // Black plate stays black even with bloom_boost > 0.
        let mut black = make_solid(w, h, [0.0, 0.0, 0.0, 1.0]);
        render(&mut black, w, h, [0.0, 0.0], [w as f64, h as f64], 1.0, 0.0, &bloom_params).unwrap();
        assert!(avg_luma(&black) < 1e-6);
    }

    #[test]
    fn flicker_and_scroll_are_deterministic_and_time_varying() {
        let w = 64;
        let h = 64;
        let params = Params {
            line_count: 10.0,
            line_darkness: 0.6,
            scroll_speed: 2.0,
            flicker: 0.6,
            flicker_speed: 10.0,
            phosphor_shift: 0.0,
            bloom_boost: 0.0,
            ..Params::default()
        };
        let mut a1 = make_solid(w, h, [0.8, 0.8, 0.8, 1.0]);
        let mut a2 = a1.clone();
        let mut b = a1.clone();
        render(&mut a1, w, h, [0.0, 0.0], [w as f64, h as f64], 1.0, 0.123, &params).unwrap();
        render(&mut a2, w, h, [0.0, 0.0], [w as f64, h as f64], 1.0, 0.123, &params).unwrap();
        render(&mut b, w, h, [0.0, 0.0], [w as f64, h as f64], 1.0, 0.371, &params).unwrap();
        assert_eq!(a1, a2);
        assert_ne!(a1, b);
    }

    #[test]
    fn sanitizes_nan_and_inf_inputs_and_preserves_hdr() {
        let w = 32;
        let h = 32;
        let mut buf = make_solid(w, h, [2.5, 1.2, 0.5, 1.0]);
        buf[0] = f32::NAN;
        buf[1] = f32::INFINITY;
        buf[2] = f32::NEG_INFINITY;
        buf[3] = 1.0;

        let params = Params {
            line_darkness: 0.5,
            bloom_boost: 0.5,
            phosphor_shift: 1.0,
            tint_strength: 0.2,
            blend_mode: BlendMode::Multiply,
            ..Params::default()
        };
        render(&mut buf, w, h, [0.0, 0.0], [w as f64, h as f64], 1.0, 0.0, &params).unwrap();
        assert!(buf.iter().all(|v| v.is_finite()), "output contains non-finite value");
        let max_hdr = buf.iter().copied().fold(0.0_f32, f32::max);
        assert!(max_hdr > 1.5, "HDR peak lost: max={max_hdr}");
    }

    #[test]
    fn all_blend_modes_and_angle_work() {
        let w = 64;
        let h = 64;
        for mode in [
            BlendMode::Multiply,
            BlendMode::Overlay,
            BlendMode::SoftLight,
            BlendMode::Screen,
            BlendMode::Normal,
        ] {
            let mut buf = make_solid(w, h, [0.5, 0.6, 0.7, 1.0]);
            let params = Params {
                blend_mode: mode,
                angle_deg: 33.0,
                line_count: 16.0,
                line_darkness: 0.7,
                aperture_grille: 0.5,
                tint_strength: 0.25,
                ..Params::default()
            };
            render(&mut buf, w, h, [0.0, 0.0], [w as f64, h as f64], 1.0, 0.0, &params).unwrap();
            assert!(buf.iter().all(|v| v.is_finite()));
        }
    }

    #[test]
    fn padding_is_always_zero() {
        assert_eq!(padding(&Params::default(), 1.0), 0);
        assert_eq!(padding(&Params::default(), 2.0), 0);
    }
}
