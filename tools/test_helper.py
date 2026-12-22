#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
# Copyright (C) 2026 MOSSLS
"""mos_扫描线 (mos.scanlines) v1.0.0 protocol, i18n, rendering & EffectCraft E2E tests.

Usage:
  python3 tools/test_helper.py [path/to/effectcraft-helper-mos-scanlines]
"""

import array
import json
import math
import os
import queue
import struct
import subprocess
import sys
import tempfile
import threading
import time
import zlib

PROTO = 1
EFFECT_ID = "mos.scanlines"
HERE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
DEFAULT_BIN = os.path.join(HERE, "dist", "effectcraft-helper-mos-scanlines")
OUT_DIR = os.path.join(HERE, "tests", "out")
EC_CLI = "/run/media/koggua/43B58C294509EAD9/ruanjian/EffectCraft/effectcraft-cli"

PARAM_INDEX = {
    "line_count": 0,
    "line_darkness": 1,
    "sharpness": 2,
    "duty_cycle": 3,
    "angle": 4,
    "phase": 5,
    "scroll_speed": 6,
    "phosphor_shift": 7,
    "shift_direction": 8,
    "aperture_grille": 9,
    "bloom_boost": 10,
    "flicker": 11,
    "flicker_speed": 12,
    "tint_color_r": 13,
    "tint_color_g": 14,
    "tint_color_b": 15,
    "tint_color_a": 16,
    "tint_strength": 17,
    "blend_mode": 18,
    "preserve_alpha": 19,
    "mix": 20,
}

DEFAULT_FLAT = [
    90.0, 60.0, 55.0, 50.0, 0.0,           # 0..4
    0.0, 0.0,                              # 5..6
    0.75, 0.0, 0.0, 25.0,                  # 7..10
    0.0, 12.0,                             # 11..12
    0.75, 0.94, 1.0, 1.0, 0.0,             # 13..17
    0.0, 1.0, 100.0,                       # 18..20
]


def make_params(**overrides):
    p = list(DEFAULT_FLAT)
    for k, v in overrides.items():
        if k == "tint_color":
            p[13], p[14], p[15], p[16] = [float(c) for c in v]
        else:
            p[PARAM_INDEX[k]] = float(v)
    return p


class Helper:
    def __init__(self, exe, env_extra=None):
        env = dict(os.environ)
        env.pop("MOS_LANG", None)
        env.pop("MOS_NAMES_LANG", None)
        env.pop("MOS_PARAMS_LANG", None)
        if env_extra:
            env.update(env_extra)
        self.proc = subprocess.Popen(
            [exe, "--effectcraft-helper"],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            bufsize=0,
            env=env,
        )
        self.q = queue.Queue()
        self.stderr_lines = []
        threading.Thread(target=self._read_out, daemon=True).start()
        threading.Thread(target=self._read_err, daemon=True).start()

    def _read_out(self):
        for raw in self.proc.stdout:
            line = raw.decode("utf-8", "replace").strip()
            if not line:
                continue
            if line.startswith("@ec-helper "):
                line = line[len("@ec-helper "):]
            try:
                self.q.put(json.loads(line))
            except ValueError:
                self.q.put({"op": "@@raw", "line": line})

    def _read_err(self):
        for raw in self.proc.stderr:
            self.stderr_lines.append(raw.decode("utf-8", "replace").rstrip())

    def send(self, obj):
        self.proc.stdin.write((json.dumps(obj) + "\n").encode("utf-8"))
        self.proc.stdin.flush()

    def recv(self, timeout=20.0):
        return self.q.get(timeout=timeout)

    def close(self):
        try:
            self.send({"op": "shutdown"})
        except OSError:
            pass
        try:
            self.proc.stdin.close()
        except OSError:
            pass
        try:
            self.proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            self.proc.kill()


def write_frame(fh, offset, floats):
    arr = array.array("f", floats)
    if sys.byteorder != "little":
        arr.byteswap()
    fh.seek(offset)
    fh.write(arr.tobytes())
    fh.flush()


def read_frame(fh, offset, n_floats):
    fh.seek(offset)
    raw = fh.read(n_floats * 4)
    arr = array.array("f")
    arr.frombytes(raw)
    if sys.byteorder != "little":
        arr.byteswap()
    return arr


def save_png(path, w, h, premul_rgba, bg=(0.08, 0.09, 0.12)):
    rows = bytearray()
    for y in range(h):
        rows.append(0)
        row_off = y * w * 4
        for x in range(w):
            o = row_off + x * 4
            r = premul_rgba[o]
            g = premul_rgba[o + 1]
            b = premul_rgba[o + 2]
            a = max(0.0, min(1.0, premul_rgba[o + 3]))
            inv = 1.0 - a
            cr = max(0.0, min(1.0, r + bg[0] * inv))
            cg = max(0.0, min(1.0, g + bg[1] * inv))
            cb = max(0.0, min(1.0, b + bg[2] * inv))
            rows.append(int(round(cr * 255)))
            rows.append(int(round(cg * 255)))
            rows.append(int(round(cb * 255)))
            rows.append(255)

    def chunk(tag, data):
        crc = zlib.crc32(tag + data) & 0xFFFFFFFF
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", crc)

    ihdr = struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0)
    png = (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", ihdr)
        + chunk(b"IDAT", zlib.compress(bytes(rows), 6))
        + chunk(b"IEND", b"")
    )
    with open(path, "wb") as f:
        f.write(png)


def make_test_plate(w, h):
    """Build a synthetic test image with color bars, gradient, bright shapes, and alpha edge."""
    buf = array.array("f", [0.0]) * (w * h * 4)
    for y in range(h):
        ny = y / max(1, h - 1)
        for x in range(w):
            nx = x / max(1, w - 1)
            # Soft diagonal background gradient
            r = 0.08 + 0.30 * nx
            g = 0.10 + 0.25 * (1.0 - ny)
            b = 0.16 + 0.45 * (0.5 + 0.5 * math.sin(nx * math.pi))
            a = 1.0

            # Bright color bars across middle-top
            if 0.16 <= ny <= 0.46 and 0.10 <= nx <= 0.90:
                band = int(((nx - 0.10) / 0.80) * 6.0)
                colors = [
                    (0.95, 0.95, 0.95),
                    (0.95, 0.85, 0.20),
                    (0.18, 0.90, 0.95),
                    (0.25, 0.92, 0.35),
                    (0.95, 0.28, 0.88),
                    (0.98, 0.25, 0.22),
                ]
                r, g, b = colors[min(5, max(0, band))]

            # Glowing white disc in lower middle
            cx, cy = 0.32, 0.72
            d = math.hypot((nx - cx) * (w / h), ny - cy)
            if d < 0.16:
                r, g, b = 1.0, 0.96, 0.90

            # Crisp neon cyan & magenta vertical stripes for phosphor shift visibility
            if 0.56 <= ny <= 0.88 and 0.58 <= nx <= 0.88:
                local = ((x // 12) % 3)
                if local == 0:
                    r, g, b = 0.98, 0.98, 0.98
                elif local == 1:
                    r, g, b = 0.05, 0.06, 0.08
                else:
                    r, g, b = 0.20, 0.85, 1.0

            # Rounded transparent margin notch on right side to test alpha preservation
            if nx > 0.93:
                a = 0.0
                r = g = b = 0.0
            elif nx > 0.90:
                a = 0.5

            o = (y * w + x) * 4
            buf[o] = r * a
            buf[o + 1] = g * a
            buf[o + 2] = b * a
            buf[o + 3] = a
    return buf


def avg_luma(buf):
    s = 0.0
    n = len(buf) // 4
    for i in range(0, len(buf), 4):
        s += 0.2126 * buf[i] + 0.7152 * buf[i + 1] + 0.0722 * buf[i + 2]
    return s / max(1, n)


def check_finite(buf, label):
    for i, v in enumerate(buf):
        if not math.isfinite(v):
            raise AssertionError(f"{label}: non-finite value {v} at index {i}")


def max_abs_diff(a, b):
    return max(abs(x - y) for x, y in zip(a, b))


def verify_manifest(exe, lang):
    with tempfile.NamedTemporaryFile(suffix=".frames", delete=False) as tf:
        frames_path = tf.name
    try:
        h = Helper(exe, {"MOS_LANG": lang})
        try:
            h.send({"op": "hello", "version": PROTO, "frames": frames_path})
            hello = h.recv()
            assert hello["op"] == "hello", hello
            assert hello["version"] == PROTO, hello
            expected_name = "mos_扫描线" if lang == "zh" else "mos_scanlines"
            expected_cat = "MOS 风格化" if lang == "zh" else "MOS Stylize"
            assert hello["name"] == expected_name, hello

            h.send({"op": "describe"})
            desc = h.recv()
            assert desc["op"] == "effects", desc
            assert len(desc["effects"]) == 1, desc
            assert desc["errors"] == [], desc
            eff = desc["effects"][0]
            assert eff["padding"] is False, f"expected padding=False, got {eff['padding']}"
            m = eff["manifest"]
            assert m["api"] == 2, m
            assert m["id"] == EFFECT_ID, m
            assert m["name"] == expected_name, m
            assert m["category"] == expected_cat, m
            assert m.get("description"), "empty description"

            ids = set()
            for p in m["params"]:
                pid = p["id"]
                assert pid not in ids, f"duplicate param id {pid}"
                ids.add(pid)
                assert p.get("name"), f"empty name on {pid}"
                ptype = p["type"]
                if ptype == "slider":
                    assert p["min"] <= p["default"] <= p["max"], f"bad default on {pid}: {p}"
                    if "sliderMin" in p and "sliderMax" in p:
                        assert p["sliderMin"] <= p["sliderMax"], f"bad slider range on {pid}: {p}"
                elif ptype == "popup":
                    opts = p["options"]
                    assert isinstance(opts, list) and len(opts) >= 2, p
                    assert isinstance(p["default"], int) and 0 <= p["default"] < len(opts), p
                elif ptype == "checkbox":
                    assert isinstance(p["default"], bool), p
                elif ptype == "color":
                    assert len(p["default"]) == 4, p

            h.send({"op": "ping"})
            pong = h.recv()
            assert pong["op"] == "pong", pong
            return m
        finally:
            h.close()
    finally:
        if os.path.exists(frames_path):
            os.remove(frames_path)


def verify_i18n(m_zh, m_en):
    assert len(m_zh["params"]) == len(m_en["params"]) == 18
    assert m_zh["name"] != m_en["name"]
    assert m_zh["category"] != m_en["category"]
    for pz, pe in zip(m_zh["params"], m_en["params"]):
        assert pz["id"] == pe["id"]
        assert pz["type"] == pe["type"]
        assert pz["name"] != pe["name"], f"untranslated param name: {pz['id']}"
        if pz.get("group") or pe.get("group"):
            assert pz.get("group") != pe.get("group"), f"untranslated group on {pz['id']}"
        if pz["type"] == "popup":
            assert len(pz["options"]) == len(pe["options"]), f"popup length mismatch on {pz['id']}"
            assert pz["options"] != pe["options"], f"untranslated popup options on {pz['id']}"


def render_case(h, fh, w, h_px, src, flat, t=0.0, scale=1.0, layer_size=None):
    if layer_size is None:
        layer_size = [w / scale, h_px / scale]
    write_frame(fh, 0, src)
    h.send({
        "op": "render",
        "effect": EFFECT_ID,
        "instance": 1,
        "time": t,
        "frame": {"offset": 0, "width": w, "height": h_px, "origin": [0.0, 0.0], "scale": scale},
        "layer_size": layer_size,
        "flat": flat,
        "texts": [],
        "frame_rate": 30.0,
        "frame_range": [0.0, 10.0],
    })
    rep = h.recv(timeout=30.0)
    assert rep["op"] == "done", f"render failed: {rep}"
    return read_frame(fh, 0, w * h_px * 4)


def run_render_tests(exe):
    os.makedirs(OUT_DIR, exist_ok=True)
    w, h_px = 640, 360
    plate = make_test_plate(w, h_px)

    with tempfile.NamedTemporaryFile(suffix=".frames", delete=False) as tf:
        frames_path = tf.name
        # Pre-allocate enough for 1920x1080 RGBA f32
        tf.truncate(1920 * 1080 * 4 * 4)

    try:
        helper = Helper(exe, {"MOS_LANG": "en"})
        try:
            helper.send({"op": "hello", "version": PROTO, "frames": frames_path})
            hello = helper.recv()
            assert hello["op"] == "hello", hello

            with open(frames_path, "r+b") as fh:
                # 1. Default render
                out_default = render_case(helper, fh, w, h_px, plate, make_params())
                check_finite(out_default, "default")
                diff_default = max_abs_diff(out_default, plate)
                assert diff_default > 0.15, f"default render barely changed pixels: {diff_default}"
                save_png(os.path.join(OUT_DIR, "01_default.png"), w, h_px, out_default)

                # 2. mix=0 exact identity
                out_mix0 = render_case(
                    helper, fh, w, h_px, plate,
                    make_params(mix=0.0, line_darkness=100.0, phosphor_shift=4.0, bloom_boost=150.0),
                )
                assert max_abs_diff(out_mix0, plate) == 0.0, "mix=0 did not produce exact identity"

                # 3. Angled crisp scanlines
                out_angled = render_case(
                    helper, fh, w, h_px, plate,
                    make_params(line_count=72.0, line_darkness=85.0, sharpness=95.0, duty_cycle=35.0, angle=22.5, bloom_boost=15.0),
                )
                check_finite(out_angled, "angled")
                save_png(os.path.join(OUT_DIR, "02_angled_sharp.png"), w, h_px, out_angled)

                # 4. Rich CRT phosphor shift + aperture grille + bloom + tint
                out_crt = render_case(
                    helper, fh, w, h_px, plate,
                    make_params(
                        line_count=90.0, line_darkness=70.0, sharpness=70.0, duty_cycle=50.0,
                        phosphor_shift=2.5, aperture_grille=75.0, bloom_boost=110.0,
                        tint_color=[0.65, 0.96, 1.0, 1.0], tint_strength=35.0,
                    ),
                )
                check_finite(out_crt, "crt")
                save_png(os.path.join(OUT_DIR, "03_crt_phosphor.png"), w, h_px, out_crt)

                # 5. Bloom boost on bright white plate
                white = array.array("f", [1.0, 1.0, 1.0, 1.0]) * (320 * 180)
                dry_b = render_case(helper, fh, 320, 180, white, make_params(line_count=20.0, line_darkness=95.0, sharpness=100.0, phosphor_shift=0.0, bloom_boost=0.0))
                wet_b = render_case(helper, fh, 320, 180, white, make_params(line_count=20.0, line_darkness=95.0, sharpness=100.0, phosphor_shift=0.0, bloom_boost=130.0))
                assert avg_luma(wet_b) > avg_luma(dry_b) + 0.05, "bloom_boost failed to lift gaps"

                # 6. Deterministic flicker & scroll speed
                fl_p = make_params(line_count=60.0, line_darkness=65.0, scroll_speed=2.5, flicker=65.0, flicker_speed=12.0, phosphor_shift=0.0, bloom_boost=0.0)
                f_t1a = render_case(helper, fh, 160, 90, make_test_plate(160, 90), fl_p, t=0.10)
                f_t1b = render_case(helper, fh, 160, 90, make_test_plate(160, 90), fl_p, t=0.10)
                f_t2 = render_case(helper, fh, 160, 90, make_test_plate(160, 90), fl_p, t=0.35)
                assert max_abs_diff(f_t1a, f_t1b) == 0.0, "render not deterministic"
                assert max_abs_diff(f_t1a, f_t2) > 0.05, "time/scroll/flicker had no effect"

                # 7. Alpha preservation vs modulation
                a_keep = render_case(helper, fh, w, h_px, plate, make_params(line_count=40.0, line_darkness=90.0, sharpness=100.0, preserve_alpha=1.0, phosphor_shift=0.0, bloom_boost=0.0))
                a_mod = render_case(helper, fh, w, h_px, plate, make_params(line_count=40.0, line_darkness=90.0, sharpness=100.0, preserve_alpha=0.0, phosphor_shift=0.0, bloom_boost=0.0))
                max_a_drift = max(abs(a_keep[i + 3] - plate[i + 3]) for i in range(0, len(plate), 4))
                assert max_a_drift < 1e-5, f"preserve_alpha drifted by {max_a_drift}"
                # On opaque center, modulated alpha must dip below 0.25
                center_alphas = [a_mod[(y * w + w // 2) * 4 + 3] for y in range(h_px)]
                assert min(center_alphas) < 0.20 and max(center_alphas) > 0.90, (min(center_alphas), max(center_alphas))
                # Transparent right strip stays transparent
                assert a_keep[(100 * w + (w - 5)) * 4 + 3] == 0.0
                assert a_mod[(100 * w + (w - 5)) * 4 + 3] == 0.0

                # 8. Preview scale consistency (scale=0.5 vs 1.0)
                solid_full = array.array("f", [0.8, 0.8, 0.8, 1.0]) * (256 * 128)
                solid_half = array.array("f", [0.8, 0.8, 0.8, 1.0]) * (128 * 64)
                sc_p = make_params(line_count=16.0, line_darkness=80.0, sharpness=70.0, phosphor_shift=0.0, bloom_boost=0.0)
                r_full = render_case(helper, fh, 256, 128, solid_full, sc_p, scale=1.0, layer_size=[256.0, 128.0])
                r_half = render_case(helper, fh, 128, 64, solid_half, sc_p, scale=0.5, layer_size=[256.0, 128.0])
                max_sc_diff = 0.0
                for hy in range(64):
                    hv = r_half[(hy * 128 + 64) * 4]
                    fv = 0.5 * (r_full[(hy * 2 * 256 + 128) * 4] + r_full[((hy * 2 + 1) * 256 + 128) * 4])
                    max_sc_diff = max(max_sc_diff, abs(hv - fv))
                assert max_sc_diff < 0.08, f"scale=0.5 spacing mismatch: {max_sc_diff}"

                # 9. All 5 blend modes
                mode_outs = []
                for idx in range(5):
                    out_m = render_case(
                        helper, fh, w, h_px, plate,
                        make_params(
                            line_count=80.0, line_darkness=75.0, blend_mode=float(idx),
                            tint_color=[0.95, 0.80, 0.55, 1.0], tint_strength=25.0 if idx in (1, 3) else 0.0,
                        ),
                    )
                    check_finite(out_m, f"blend_mode_{idx}")
                    mode_outs.append(out_m)
                save_png(os.path.join(OUT_DIR, "04_overlay_tint.png"), w, h_px, mode_outs[1])
                save_png(os.path.join(OUT_DIR, "05_screen_grille.png"), w, h_px, mode_outs[3])
                # Multiply vs Screen must differ significantly
                assert max_abs_diff(mode_outs[0], mode_outs[3]) > 0.2

                # 10. NaN / Inf resilience
                bad = array.array("f", plate[:64 * 64 * 4])
                bad[0] = float("nan")
                bad[1] = float("inf")
                bad[2] = float("-inf")
                bad[3] = 1.0
                out_bad = render_case(helper, fh, 64, 64, bad, make_params(bloom_boost=80.0, phosphor_shift=2.0, tint_strength=30.0))
                check_finite(out_bad, "nan_inf")

                # 11. 1080p performance check
                plate_1080 = make_test_plate(1920, 1080)
                t0 = time.perf_counter()
                out_1080 = render_case(helper, fh, 1920, 1080, plate_1080, make_params())
                ms_1080 = (time.perf_counter() - t0) * 1000.0
                check_finite(out_1080, "1080p")
                print(f"[perf] 1920x1080 default render (incl. shm IO): {ms_1080:.1f} ms")
        finally:
            helper.close()
    finally:
        if os.path.exists(frames_path):
            os.remove(frames_path)


def run_effectcraft_e2e(exe):
    if not os.path.isfile(EC_CLI):
        raise AssertionError(f"effectcraft-cli not found at {EC_CLI}")

    os.makedirs(OUT_DIR, exist_ok=True)
    out_png = os.path.join(OUT_DIR, "e2e_effectcraft.png")
    if os.path.exists(out_png):
        os.remove(out_png)

    env = dict(os.environ)
    env["EFFECTCRAFT_HELPERS"] = "1"
    env["EFFECTCRAFT_HELPER_PATH"] = os.path.abspath(exe)

    with tempfile.TemporaryDirectory() as tmpdir:
        proj_path = os.path.join(tmpdir, "scanlines_e2e.ecproj")
        cmds = [
            {"command": "comp.new", "params": {"name": "ScanlinesTest", "width": 640, "height": 360, "frameRate": 30, "duration": 2.0, "background": "#101420"}},
            {"command": "layer.newSolid", "params": {"name": "BG", "color": "#d86c32", "width": 640, "height": 360}},
            {"command": "layer.newShape", "params": {"kind": "ellipse", "name": "Orb", "size": [220, 220], "fill": "#f4f7ff", "position": [320, 180]}},
            {"command": "effect.apply", "params": {"effect": EFFECT_ID, "layers": ["#1", "#2"]}},
            {"command": "effect.helpers.list", "params": {}},
        ]
        res = subprocess.run(
            [EC_CLI, "--empty", "--save-as", proj_path, "run", "--commands", "-"],
            input=json.dumps(cmds),
            text=True,
            capture_output=True,
            env=env,
            timeout=60,
        )
        if res.returncode != 0:
            raise AssertionError(f"effectcraft-cli run failed ({res.returncode}):\nSTDOUT: {res.stdout}\nSTDERR: {res.stderr}")
        if EFFECT_ID not in res.stdout:
            raise AssertionError(f"effectcraft-cli did not report {EFFECT_ID} in helpers output:\n{res.stdout}")

        res_render = subprocess.run(
            [EC_CLI, "--project", proj_path, "render-frame", "--comp", "ScanlinesTest", "--time", "0.5", "--out", out_png],
            text=True,
            capture_output=True,
            env=env,
            timeout=60,
        )
        if res_render.returncode != 0:
            raise AssertionError(f"effectcraft-cli render-frame failed ({res_render.returncode}):\nSTDOUT: {res_render.stdout}\nSTDERR: {res_render.stderr}")

        assert os.path.isfile(out_png), f"E2E PNG missing: {out_png}"
        size = os.path.getsize(out_png)
        assert size > 1000, f"E2E PNG unexpectedly small: {size} bytes"
        with open(out_png, "rb") as f:
            sig = f.read(8)
        assert sig == b"\x89PNG\r\n\x1a\n", f"invalid PNG signature: {sig!r}"
        # Verify visible scanline row modulation on the rendered E2E PNG via Pillow
        from PIL import Image
        img = Image.open(out_png).convert("RGB")
        px = img.load()
        col_vals = [px[100, y][0] for y in range(100, 140)]
        row_span = max(col_vals) - min(col_vals)
        assert row_span >= 35, f"E2E PNG lacks visible scanline modulation (span={row_span}, vals={col_vals[:12]})"
        print(f"[e2e] effectcraft-cli rendered {out_png} ({size} bytes, scanline row span={row_span})")


def main():
    exe = sys.argv[1] if len(sys.argv) > 1 else DEFAULT_BIN
    if not os.path.isfile(exe):
        raise SystemExit(f"Helper binary not found: {exe}")

    m_zh = verify_manifest(exe, "zh")
    m_en = verify_manifest(exe, "en")
    verify_i18n(m_zh, m_en)
    print(f"[ok] hello + describe + ping + i18n ({len(m_zh['params'])} params, padding=False)")

    run_render_tests(exe)
    print("[ok] render modes, mix=0 identity, alpha, scale=0.5, bloom, flicker, blend modes, NaN/Inf")

    run_effectcraft_e2e(exe)
    print("[ok] all checks passed")


if __name__ == "__main__":
    main()
