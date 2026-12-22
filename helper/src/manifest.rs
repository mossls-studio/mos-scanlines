// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 MOSSLS

//! EffectCraft API 2 manifest and parameter unpacking for `mos.scanlines`.

use crate::engine::{self, BlendMode, Params, ShiftDirection};
use serde_json::{json, Value};

pub const EFFECT_ID: &str = "mos.scanlines";

// Flat f64 parameter indices (21 f64 values total; 18 params)
pub const I_LINE_COUNT: usize = 0;
pub const I_LINE_DARKNESS: usize = 1;
pub const I_SHARPNESS: usize = 2;
pub const I_DUTY_CYCLE: usize = 3;
pub const I_ANGLE: usize = 4;

pub const I_PHASE: usize = 5;
pub const I_SCROLL_SPEED: usize = 6;

pub const I_PHOSPHOR_SHIFT: usize = 7;
pub const I_SHIFT_DIRECTION: usize = 8;
pub const I_APERTURE_GRILLE: usize = 9;
pub const I_BLOOM_BOOST: usize = 10;

pub const I_FLICKER: usize = 11;
pub const I_FLICKER_SPEED: usize = 12;

pub const I_TINT_COLOR_R: usize = 13;
pub const I_TINT_COLOR_G: usize = 14;
pub const I_TINT_COLOR_B: usize = 15;
#[allow(dead_code)]
pub const I_TINT_COLOR_A: usize = 16;
pub const I_TINT_STRENGTH: usize = 17;
pub const I_BLEND_MODE: usize = 18;
pub const I_PRESERVE_ALPHA: usize = 19;
pub const I_MIX: usize = 20;

#[inline]
fn get_f(flat: &[f64], idx: usize, default: f64) -> f64 {
    flat.get(idx)
        .copied()
        .filter(|v| v.is_finite())
        .unwrap_or(default)
}

pub fn manifest() -> Value {
    json!({
        "api": 2,
        "id": EFFECT_ID,
        "name": "mos_扫描线",
        "category": "MOS 风格化",
        "version": "1.0.0",
        "author": "MOSSLS",
        "description": "CRT/监视器扫描线与荧光微偏移风格化：抗锯齿占空比波形、任意角度与时间滚动、RGB 亚像素荧光偏移与光栅调制、亮线荧光光晕溢出、确定性闪烁与多种混合模式。",
        "params": [
            // Top-level main controls
            {"id": "line_count", "name": "扫描线数量", "type": "slider", "default": 90.0, "min": 10.0, "max": 1080.0, "sliderMin": 20.0, "sliderMax": 540.0, "decimals": 1},
            {"id": "line_darkness", "name": "暗纹深度 %", "type": "slider", "default": 60.0, "min": 0.0, "max": 100.0, "decimals": 1},
            {"id": "sharpness", "name": "锐利度 %", "type": "slider", "default": 55.0, "min": 0.0, "max": 100.0, "decimals": 1},
            {"id": "duty_cycle", "name": "占空比 %", "type": "slider", "default": 50.0, "min": 5.0, "max": 95.0, "decimals": 1},
            {"id": "angle", "name": "角度", "type": "angle", "default": 0.0},

            // Motion
            {"id": "phase", "name": "相位偏移", "type": "slider", "default": 0.0, "min": 0.0, "max": 1.0, "decimals": 3, "group": "扫描线动态"},
            {"id": "scroll_speed", "name": "滚动速度 (周/秒)", "type": "slider", "default": 0.0, "min": -30.0, "max": 30.0, "sliderMin": -5.0, "sliderMax": 5.0, "decimals": 2, "group": "扫描线动态"},

            // Phosphor & Bloom
            {"id": "phosphor_shift", "name": "荧光偏移 px", "type": "slider", "default": 0.75, "min": -20.0, "max": 20.0, "sliderMin": -5.0, "sliderMax": 5.0, "decimals": 2, "group": "荧光微偏移与光晕"},
            {"id": "shift_direction", "name": "偏移方向", "type": "popup", "options": ["沿扫描线 (光栅)", "垂直扫描线"], "default": 0, "group": "荧光微偏移与光晕"},
            {"id": "aperture_grille", "name": "孔栅纹理 %", "type": "slider", "default": 0.0, "min": 0.0, "max": 100.0, "decimals": 1, "group": "荧光微偏移与光晕"},
            {"id": "bloom_boost", "name": "荧光光晕 %", "type": "slider", "default": 25.0, "min": 0.0, "max": 200.0, "sliderMin": 0.0, "sliderMax": 150.0, "decimals": 1, "group": "荧光微偏移与光晕"},

            // Flicker
            {"id": "flicker", "name": "闪烁强度 %", "type": "slider", "default": 0.0, "min": 0.0, "max": 100.0, "decimals": 1, "group": "闪烁"},
            {"id": "flicker_speed", "name": "闪烁频率 (Hz)", "type": "slider", "default": 12.0, "min": 0.1, "max": 60.0, "sliderMin": 1.0, "sliderMax": 30.0, "decimals": 1, "group": "闪烁"},

            // Tint & Blend
            {"id": "tint_color", "name": "荧光染色", "type": "color", "default": [0.75, 0.94, 1.0, 1.0], "group": "染色与混合"},
            {"id": "tint_strength", "name": "染色强度 %", "type": "slider", "default": 0.0, "min": 0.0, "max": 100.0, "decimals": 1, "group": "染色与混合"},
            {"id": "blend_mode", "name": "混合模式", "type": "popup", "options": ["正片叠底 (Multiply)", "叠加 (Overlay)", "柔光 (Soft Light)", "滤色 (Screen)", "正常 (Normal)"], "default": 0, "group": "染色与混合"},
            {"id": "preserve_alpha", "name": "保留透明通道", "type": "checkbox", "default": true, "group": "染色与混合"},
            {"id": "mix", "name": "总体混合 %", "type": "slider", "default": 100.0, "min": 0.0, "max": 100.0, "decimals": 1, "group": "染色与混合"}
        ]
    })
}

pub fn parse_params(
    flat: &[f64],
    _texts: &[String],
    _origin: [f64; 2],
    _layer_size: [f64; 2],
    _scale: f64,
) -> Params {
    let d = Params::default();
    Params {
        line_count: (get_f(flat, I_LINE_COUNT, d.line_count as f64) as f32).clamp(10.0, 1080.0),
        line_darkness: (get_f(flat, I_LINE_DARKNESS, (d.line_darkness * 100.0) as f64) / 100.0)
            .clamp(0.0, 1.0) as f32,
        sharpness: (get_f(flat, I_SHARPNESS, (d.sharpness * 100.0) as f64) / 100.0)
            .clamp(0.0, 1.0) as f32,
        duty_cycle: (get_f(flat, I_DUTY_CYCLE, (d.duty_cycle * 100.0) as f64) / 100.0)
            .clamp(0.05, 0.95) as f32,
        angle_deg: get_f(flat, I_ANGLE, d.angle_deg as f64) as f32,
        phase: get_f(flat, I_PHASE, d.phase as f64) as f32,
        scroll_speed: (get_f(flat, I_SCROLL_SPEED, d.scroll_speed as f64) as f32)
            .clamp(-30.0, 30.0),
        phosphor_shift: (get_f(flat, I_PHOSPHOR_SHIFT, d.phosphor_shift as f64) as f32)
            .clamp(-20.0, 20.0),
        shift_direction: ShiftDirection::from_index(
            get_f(flat, I_SHIFT_DIRECTION, d.shift_direction as i32 as f64).round() as i32,
        ),
        aperture_grille: (get_f(flat, I_APERTURE_GRILLE, (d.aperture_grille * 100.0) as f64)
            / 100.0)
            .clamp(0.0, 1.0) as f32,
        bloom_boost: (get_f(flat, I_BLOOM_BOOST, (d.bloom_boost * 100.0) as f64) / 100.0)
            .clamp(0.0, 2.0) as f32,
        flicker: (get_f(flat, I_FLICKER, (d.flicker * 100.0) as f64) / 100.0).clamp(0.0, 1.0)
            as f32,
        flicker_speed: (get_f(flat, I_FLICKER_SPEED, d.flicker_speed as f64) as f32)
            .clamp(0.1, 60.0),
        tint_color: [
            get_f(flat, I_TINT_COLOR_R, d.tint_color[0] as f64).max(0.0) as f32,
            get_f(flat, I_TINT_COLOR_G, d.tint_color[1] as f64).max(0.0) as f32,
            get_f(flat, I_TINT_COLOR_B, d.tint_color[2] as f64).max(0.0) as f32,
        ],
        tint_strength: (get_f(flat, I_TINT_STRENGTH, (d.tint_strength * 100.0) as f64) / 100.0)
            .clamp(0.0, 1.0) as f32,
        blend_mode: BlendMode::from_index(
            get_f(flat, I_BLEND_MODE, d.blend_mode as i32 as f64).round() as i32,
        ),
        preserve_alpha: get_f(flat, I_PRESERVE_ALPHA, if d.preserve_alpha { 1.0 } else { 0.0 })
            >= 0.5,
        mix: (get_f(flat, I_MIX, (d.mix * 100.0) as f64) / 100.0).clamp(0.0, 1.0) as f32,
    }
}

#[allow(dead_code)]
pub fn padding_from_flat(flat: &[f64], scale: f64) -> u32 {
    let params = parse_params(flat, &[], [0.0, 0.0], [0.0, 0.0], scale);
    engine::padding(&params, scale)
}
