//! Colour spaces: building a colour from, and reading its channels in, HSL, HWB, Lab,
//! LCH, OKLab, OKLCH and naive CMYK.

use super::{Color, Form};

/// Channels in 0–255 and alpha in 0–1, each clamped into range.
pub fn from_rgb(r: f64, g: f64, b: f64, a: f64) -> Color {
    let unit = |x: f64| x.clamp(0.0, 1.0);
    Color {
        r: unit(r / 255.0),
        g: unit(g / 255.0),
        b: unit(b / 255.0),
        a: unit(a),
        form: Form::Hex,
    }
}

/// Hue in degrees (any turn), saturation and lightness in 0–1 (clamped).
pub fn from_hsl(h: f64, s: f64, l: f64, a: f64) -> Color {
    let (s, l) = (s.clamp(0.0, 1.0), l.clamp(0.0, 1.0));
    let h = h.rem_euclid(360.0) / 60.0;
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let (r, g, b) = match h as u8 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    from_rgb((r + m) * 255.0, (g + m) * 255.0, (b + m) * 255.0, a)
}

/// HWB: hue in degrees, whiteness and blackness in 0–1 (clamped; when they sum to 1 or
/// more, a grey of their ratio).
pub fn from_hwb(h: f64, w: f64, b: f64, a: f64) -> Color {
    let (w, b) = (w.clamp(0.0, 1.0), b.clamp(0.0, 1.0));
    if w + b >= 1.0 {
        let grey = w / (w + b) * 255.0;
        return from_rgb(grey, grey, grey, a);
    }
    let pure = from_hsl(h, 1.0, 0.5, 1.0);
    let ch = |x: f64| (x * (1.0 - w - b) + w) * 255.0;
    from_rgb(ch(pure.r), ch(pure.g), ch(pure.b), a)
}

/// OKLab: lightness 0–1 and the a and b axes. A colour outside sRGB is clipped per
/// channel.
pub fn from_oklab(l: f64, oa: f64, ob: f64, a: f64) -> Color {
    let l = l.clamp(0.0, 1.0);
    let l_ = l + 0.396_337_777_4 * oa + 0.215_803_757_3 * ob;
    let m_ = l - 0.105_561_345_8 * oa - 0.063_854_172_8 * ob;
    let s_ = l - 0.089_484_177_5 * oa - 1.291_485_548 * ob;
    let (l3, m3, s3) = (l_ * l_ * l_, m_ * m_ * m_, s_ * s_ * s_);
    let r = 4.076_741_662_1 * l3 - 3.307_711_591_3 * m3 + 0.230_969_929_2 * s3;
    let g = -1.268_438_004_6 * l3 + 2.609_757_401_1 * m3 - 0.341_319_396_5 * s3;
    let b = -0.004_196_086_3 * l3 - 0.703_418_614_7 * m3 + 1.707_614_701 * s3;
    from_rgb(encode(r) * 255.0, encode(g) * 255.0, encode(b) * 255.0, a)
}

/// OKLCH: lightness 0–1, chroma, hue in degrees. A colour outside sRGB is clipped per
/// channel.
pub fn from_oklch(l: f64, c: f64, h: f64, a: f64) -> Color {
    let (sin, cos) = h.to_radians().sin_cos();
    let c = c.max(0.0);
    from_oklab(l, c * cos, c * sin, a)
}

/// CIE Lab (D50, as CSS Color 4): lightness 0–100 and the a and b axes. A colour outside
/// sRGB is clipped per channel.
pub fn from_lab(l: f64, la: f64, lb: f64, a: f64) -> Color {
    let l = l.clamp(0.0, 100.0);
    let fy = (l + 16.0) / 116.0;
    let fx = la / 500.0 + fy;
    let fz = fy - lb / 200.0;
    let inverse = |f: f64| {
        let cube = f * f * f;
        if cube > EPSILON {
            cube
        } else {
            (116.0 * f - 16.0) / KAPPA
        }
    };
    let y = if l > KAPPA * EPSILON {
        fy * fy * fy
    } else {
        l / KAPPA
    };
    let d50 = [inverse(fx) * D50[0], y * D50[1], inverse(fz) * D50[2]];
    let [r, g, b] = mul(&XYZ_TO_LINEAR_SRGB, mul(&D50_TO_D65, d50));
    from_rgb(encode(r) * 255.0, encode(g) * 255.0, encode(b) * 255.0, a)
}

/// CIE LCH (D50): lightness 0–100, chroma, hue in degrees.
pub fn from_lch(l: f64, c: f64, h: f64, a: f64) -> Color {
    let (sin, cos) = h.to_radians().sin_cos();
    let c = c.max(0.0);
    from_lab(l, c * cos, c * sin, a)
}

/// Naive CMYK: cyan, magenta, yellow and black in 0–1 (clamped).
pub fn from_cmyk(c: f64, m: f64, y: f64, k: f64, a: f64) -> Color {
    let unit = |x: f64| x.clamp(0.0, 1.0);
    let ch = |x: f64| (1.0 - unit(x)) * (1.0 - unit(k)) * 255.0;
    from_rgb(ch(c), ch(m), ch(y), a)
}

/// The CIE constants of CSS Color 4: ε = 216/24389 and κ = 24389/27.
const EPSILON: f64 = 216.0 / 24389.0;
const KAPPA: f64 = 24389.0 / 27.0;

/// The D50 white point in XYZ.
const D50: [f64; 3] = [0.3457 / 0.3585, 1.0, (1.0 - 0.3457 - 0.3585) / 0.3585];

/// Linear sRGB to XYZ (D65), and back; CSS Color 4's matrices.
const LINEAR_SRGB_TO_XYZ: [[f64; 3]; 3] = [
    [
        506_752.0 / 1_228_815.0,
        87_881.0 / 245_763.0,
        12_673.0 / 70_218.0,
    ],
    [
        87_098.0 / 409_605.0,
        175_762.0 / 245_763.0,
        12_673.0 / 175_545.0,
    ],
    [
        7_918.0 / 409_605.0,
        87_881.0 / 737_289.0,
        1_001_167.0 / 1_053_270.0,
    ],
];
const XYZ_TO_LINEAR_SRGB: [[f64; 3]; 3] = [
    [12_831.0 / 3_959.0, -329.0 / 214.0, -1_974.0 / 3_959.0],
    [
        -851_781.0 / 878_810.0,
        1_648_619.0 / 878_810.0,
        36_519.0 / 878_810.0,
    ],
    [705.0 / 12_673.0, -2_585.0 / 12_673.0, 705.0 / 667.0],
];

/// Bradford chromatic adaptation between the D65 and D50 whites; CSS Color 4's matrices.
const D65_TO_D50: [[f64; 3]; 3] = [
    [
        1.047_929_792_544_997,
        0.022_946_870_601_609_652,
        -0.050_192_266_289_205_24,
    ],
    [
        0.029_627_808_770_055_99,
        0.990_434_426_753_879_9,
        -0.017_073_799_063_418_826,
    ],
    [
        -0.009_243_040_646_204_504,
        0.015_055_191_490_298_152,
        0.751_874_281_428_137_1,
    ],
];
const D50_TO_D65: [[f64; 3]; 3] = [
    [
        0.955_473_421_488_075,
        -0.023_098_454_948_764_71,
        0.063_259_243_200_570_72,
    ],
    [
        -0.028_369_709_333_863_7,
        1.009_995_398_081_304_1,
        0.021_041_441_191_917_323,
    ],
    [
        0.012_314_014_864_481_998,
        -0.020_507_649_298_898_964,
        1.330_365_926_242_124,
    ],
];

/// A 3×3 matrix times a vector.
fn mul(m: &[[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
    m.map(|row| row[0] * v[0] + row[1] * v[1] + row[2] * v[2])
}

/// sRGB transfer: linear light to the encoded channel.
pub(super) fn encode(x: f64) -> f64 {
    if x <= 0.003_130_8 {
        12.92 * x
    } else {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    }
}

/// sRGB transfer: the encoded channel to linear light.
pub(super) fn decode(x: f64) -> f64 {
    if x <= 0.040_45 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

/// Lightness and the a and b axes in OKLab.
pub(super) fn oklab(c: &Color) -> (f64, f64, f64) {
    let (r, g, b) = (decode(c.r), decode(c.g), decode(c.b));
    let l = 0.412_221_470_8 * r + 0.536_332_536_3 * g + 0.051_445_992_9 * b;
    let m = 0.211_903_498_2 * r + 0.680_699_545_1 * g + 0.107_396_956_6 * b;
    let s = 0.088_302_461_9 * r + 0.281_718_837_6 * g + 0.629_978_700_5 * b;
    let (l, m, s) = (l.cbrt(), m.cbrt(), s.cbrt());
    let ll = 0.210_454_255_3 * l + 0.793_617_785 * m - 0.004_072_046_8 * s;
    let oa = 1.977_998_495_1 * l - 2.428_592_205 * m + 0.450_593_709_9 * s;
    let ob = 0.025_904_037_1 * l + 0.782_771_766_2 * m - 0.808_675_766 * s;
    (ll, oa, ob)
}

/// Lightness (0–100) and the a and b axes in CIE Lab (D50).
pub(super) fn lab(c: &Color) -> (f64, f64, f64) {
    let linear = [decode(c.r), decode(c.g), decode(c.b)];
    let xyz = mul(&D65_TO_D50, mul(&LINEAR_SRGB_TO_XYZ, linear));
    let f = |i: usize| {
        let x = xyz[i] / D50[i];
        if x > EPSILON {
            x.cbrt()
        } else {
            (KAPPA * x + 16.0) / 116.0
        }
    };
    let (fx, fy, fz) = (f(0), f(1), f(2));
    (116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz))
}

/// Lightness, and the chroma and hue (degrees) of the a and b axes.
pub(super) fn polar((l, a, b): (f64, f64, f64)) -> (f64, f64, f64) {
    (l, a.hypot(b), b.atan2(a).to_degrees().rem_euclid(360.0))
}

/// Hue (degrees), saturation and lightness (0–1).
pub fn hsl(c: &Color) -> (f64, f64, f64) {
    let max = c.r.max(c.g).max(c.b);
    let min = c.r.min(c.g).min(c.b);
    let l = (max + min) / 2.0;
    let d = max - min;
    if d == 0.0 {
        return (0.0, 0.0, l);
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs());
    let h = if max == c.r {
        (c.g - c.b) / d
    } else if max == c.g {
        (c.b - c.r) / d + 2.0
    } else {
        (c.r - c.g) / d + 4.0
    };
    ((h * 60.0).rem_euclid(360.0), s, l)
}

/// Hue (degrees), whiteness and blackness (0–1).
pub(super) fn hwb(c: &Color) -> (f64, f64, f64) {
    let (h, _, _) = hsl(c);
    (h, c.r.min(c.g).min(c.b), 1.0 - c.r.max(c.g).max(c.b))
}

/// Naive CMYK: cyan, magenta, yellow and black (0–1).
pub(super) fn cmyk(c: &Color) -> [f64; 4] {
    let k = 1.0 - c.r.max(c.g).max(c.b);
    if k >= 1.0 {
        return [0.0, 0.0, 0.0, 1.0];
    }
    let ch = |x: f64| (1.0 - x - k) / (1.0 - k);
    [ch(c.r), ch(c.g), ch(c.b), k]
}
