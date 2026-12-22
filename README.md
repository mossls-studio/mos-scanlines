# mos_扫描线 / mos_scanlines

EffectCraft 外部效果辅助程序（`mos.scanlines`，分类 `MOS 风格化 / MOS Stylize`）。

- 对应 AE 原插件：S_ScanLines (`S_ScanLines`)
- 状态：**v1.0.0 已实现**（纯 Rust 渲染引擎 + API 2 外部 Helper + 自动化协议与 EffectCraft E2E 测试）
- 目标：CRT/监视器扫描线与荧光微偏移风格化。

## 已实现特性

- **抗锯齿占空比波形**：支持 `line_count`（相对图层高度缩放，半分辨率预览下保持一致线距）、`sharpness`（0% 柔和余弦波 → 100% 锐利脉冲）、`duty_cycle`（5%–95%）与任意 `angle` 旋转，并内置箱式/解析积分抗锯齿与 Nyquist 平滑滚降防止摩尔纹。
- **动态相位与滚动**：`phase` 与基于 `time` 的 `scroll_speed`（周/秒）。
- **荧光亚像素偏移与孔栅纹理**：`phosphor_shift`（按 `scale` 缩放的 RGB 偏移，可选沿扫描线或垂直扫描线方向）与平均能量归一化的 `aperture_grille`（RGB 三色光栅）。
- **亮线荧光光晕溢出（Halation Bloom）**：基于亮部提取与可分离高斯模糊（大图自动 2x 降采样加速），使亮区扫描线自然渗入暗纹边缘，黑色区域保持纯净。
- **确定性闪烁**：`flicker` 与 `flicker_speed` 基于 `time` 的无状态确定性波形。
- **染色、混合模式与透明通道**：`tint_color` / `tint_strength`、`blend_mode`（Multiply / Overlay / Soft Light / Screen / Normal）、`preserve_alpha` 与 `mix`（0% 严格恒等输出）。
- **多线程与数值安全**：使用 `std::thread::scope` 并行行带渲染，安全处理预乘 RGBA `f32`、HDR 高光与 `NaN`/`Inf` 消毒。

## 参数概览（18 个参数 / 21 个 flat 槽位）

| 参数 ID | 类型 | 说明 |
|---|---|---|
| `line_count` | slider | 扫描线数量（10–1080，默认 90） |
| `line_darkness` | slider | 暗纹深度 %（0–100，默认 60） |
| `sharpness` | slider | 锐利度 %（0–100，默认 55） |
| `duty_cycle` | slider | 占空比 %（5–95，默认 50） |
| `angle` | angle | 扫描线角度（默认 0° 水平） |
| `phase` | slider | 相位偏移（0–1） |
| `scroll_speed` | slider | 滚动速度（-30–30 周/秒） |
| `phosphor_shift` | slider | 荧光偏移 px（-20–20，默认 0.75） |
| `shift_direction` | popup | 沿扫描线 (光栅) / 垂直扫描线 |
| `aperture_grille` | slider | 孔栅纹理 %（0–100，默认 0） |
| `bloom_boost` | slider | 荧光光晕 %（0–200，默认 25） |
| `flicker` | slider | 闪烁强度 %（0–100，默认 0） |
| `flicker_speed` | slider | 闪烁频率 Hz（0.1–60，默认 12） |
| `tint_color` | color | 荧光染色（默认 `[0.75, 0.94, 1.0, 1.0]`） |
| `tint_strength` | slider | 染色强度 %（0–100，默认 0） |
| `blend_mode` | popup | Multiply / Overlay / Soft Light / Screen / Normal |
| `preserve_alpha` | checkbox | 保留透明通道（默认开启） |
| `mix` | slider | 总体混合 %（0–100，默认 100） |

## 目录结构

```text
mos_扫描线/
  helper/Cargo.toml        Rust crate 配置（Apache-2.0，固定依赖）
  helper/Cargo.lock        离线构建锁文件
  helper/src/engine.rs     解耦的纯 Rust 渲染引擎与单元测试
  helper/src/manifest.rs   API 2 清单与 flat 参数解包
  helper/src/lang.rs       mos-suite.json 多路径中英本地化
  helper/src/i18n.json     完整中英翻译表
  helper/src/main.rs       Helper Protocol v1 通信壳（padding: false）
  tools/test_helper.py     协议、i18n、渲染数值、性能与 EffectCraft E2E 测试
  tests/                   测试目录（tests/out/ 不入库）
```

## 构建与测试

```bash
cargo test --manifest-path helper/Cargo.toml --offline
cargo build --release --manifest-path helper/Cargo.toml --offline
mkdir -p dist
cp helper/target/release/effectcraft-helper-mos-scanlines dist/effectcraft-helper-mos-scanlines
chmod +x dist/effectcraft-helper-mos-scanlines
python3 tools/test_helper.py dist/effectcraft-helper-mos-scanlines
```

## 许可

Apache-2.0，见 `LICENSE`。
