//! Colours: sRGB channels read from hex, `rgb()`, `hsl()`, `hwb()`, `lab()`, `lch()`,
//! `oklab()`, `oklch()`, `cmyk()` and CSS names, written back in any of those forms, and
//! the operations on them (lighten, mix, contrast, …).

/// A colour: sRGB channels and alpha, each in 0–1, and the form it is shown in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Color {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub a: f64,
    pub form: Form,
}

/// How a colour is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    Hex,
    Rgb,
    Hsl,
    Hwb,
    Lab,
    Lch,
    Oklab,
    Oklch,
    Cmyk,
}

/// `#` and 3, 4, 6 or 8 hex digits (any case), without the `#`. Shown as `rgb()` when
/// written alone (echoing the hex would say nothing).
pub fn from_hex(digits: &str) -> Option<Color> {
    if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let nibble = |i: usize| u8::from_str_radix(&digits[i..=i], 16).ok().map(|n| n * 17);
    let byte = |i: usize| u8::from_str_radix(&digits[i..i + 2], 16).ok();
    let [r, g, b, a] = match digits.len() {
        3 => [nibble(0)?, nibble(1)?, nibble(2)?, 255],
        4 => [nibble(0)?, nibble(1)?, nibble(2)?, nibble(3)?],
        6 => [byte(0)?, byte(2)?, byte(4)?, 255],
        8 => [byte(0)?, byte(2)?, byte(4)?, byte(6)?],
        _ => return None,
    };
    let mut c = from_rgb(r.into(), g.into(), b.into(), f64::from(a) / 255.0);
    c.form = Form::Rgb;
    Some(c)
}

/// A CSS named colour (any case), or `transparent`.
pub fn named(name: &str) -> Option<Color> {
    if name.eq_ignore_ascii_case("transparent") {
        return Some(from_rgb(0.0, 0.0, 0.0, 0.0));
    }
    let lower = name.to_ascii_lowercase();
    let i = NAMES.binary_search_by(|(n, _)| (*n).cmp(&lower)).ok()?;
    let rgb = NAMES[i].1;
    Some(from_rgb(
        f64::from(rgb >> 16 & 0xff),
        f64::from(rgb >> 8 & 0xff),
        f64::from(rgb & 0xff),
        1.0,
    ))
}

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
fn encode(x: f64) -> f64 {
    if x <= 0.003_130_8 {
        12.92 * x
    } else {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    }
}

/// sRGB transfer: the encoded channel to linear light.
fn decode(x: f64) -> f64 {
    if x <= 0.040_45 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

/// Lightness and the a and b axes in OKLab.
fn oklab(c: &Color) -> (f64, f64, f64) {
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
fn lab(c: &Color) -> (f64, f64, f64) {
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
fn polar((l, a, b): (f64, f64, f64)) -> (f64, f64, f64) {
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
fn hwb(c: &Color) -> (f64, f64, f64) {
    let (h, _, _) = hsl(c);
    (h, c.r.min(c.g).min(c.b), 1.0 - c.r.max(c.g).max(c.b))
}

/// Naive CMYK: cyan, magenta, yellow and black (0–1).
fn cmyk(c: &Color) -> [f64; 4] {
    let k = 1.0 - c.r.max(c.g).max(c.b);
    if k >= 1.0 {
        return [0.0, 0.0, 0.0, 1.0];
    }
    let ch = |x: f64| (1.0 - x - k) / (1.0 - k);
    [ch(c.r), ch(c.g), ch(c.b), k]
}

/// The colour with `step` (a share, either sign) added to its HSL lightness, clamped.
pub fn lighten(c: &Color, step: f64) -> Color {
    let (h, s, l) = hsl(c);
    with_form(from_hsl(h, s, l + step, c.a), c.form)
}

/// The colour with `step` (a share, either sign) added to its HSL saturation, clamped.
pub fn saturate(c: &Color, step: f64) -> Color {
    let (h, s, l) = hsl(c);
    with_form(from_hsl(h, s + step, l, c.a), c.form)
}

/// Each channel taken from 1; alpha kept.
pub fn invert(c: &Color) -> Color {
    Color {
        r: 1.0 - c.r,
        g: 1.0 - c.g,
        b: 1.0 - c.b,
        ..*c
    }
}

/// The HSL hue turned half a turn.
pub fn complement(c: &Color) -> Color {
    let (h, s, l) = hsl(c);
    with_form(from_hsl(h + 180.0, s, l, c.a), c.form)
}

/// `share` (0–1, clamped) of `x` and the rest of `y`, channel by channel in gamma-encoded
/// sRGB, alpha alike; in `x`'s form. Channels and alpha blend independently (not
/// premultiplied): `mix #ff000000 and blue` is `#80008080`.
pub fn mix(x: &Color, y: &Color, share: f64) -> Color {
    let p = share.clamp(0.0, 1.0);
    let blend = |a: f64, b: f64| a * p + b * (1.0 - p);
    Color {
        r: blend(x.r, y.r),
        g: blend(x.g, y.g),
        b: blend(x.b, y.b),
        a: blend(x.a, y.a),
        form: x.form,
    }
}

/// The WCAG 2 contrast ratio (1 to 21, lighter over darker) of the colour `fg` on `bg`, as
/// they show: a translucent background over white, then a translucent foreground over that.
pub fn contrast(fg: &Color, bg: &Color) -> f64 {
    let white = from_rgb(255.0, 255.0, 255.0, 1.0);
    let bg = over(bg, &white);
    let fg = over(fg, &bg);
    let (a, b) = (luminance(&fg) + 0.05, luminance(&bg) + 0.05);
    a.max(b) / a.min(b)
}

/// `top` composited over the opaque `under`, channel by channel in gamma-encoded sRGB, as a
/// browser draws it: an opaque colour.
fn over(top: &Color, under: &Color) -> Color {
    let blend = |t: f64, u: f64| t * top.a + u * (1.0 - top.a);
    Color {
        r: blend(top.r, under.r),
        g: blend(top.g, under.g),
        b: blend(top.b, under.b),
        a: 1.0,
        form: top.form,
    }
}

/// WCAG 2 relative luminance.
fn luminance(c: &Color) -> f64 {
    0.2126 * decode(c.r) + 0.7152 * decode(c.g) + 0.0722 * decode(c.b)
}

/// A contrast ratio and its WCAG 2 grade: `4.5:1 AA`. The grade reads the exact ratio,
/// not the one shown.
pub fn format_contrast(ratio: f64) -> String {
    let grade = if ratio >= 7.0 {
        "AAA"
    } else if ratio >= 4.5 {
        "AA"
    } else if ratio >= 3.0 {
        "AA Large"
    } else {
        "Fail"
    };
    format!("{}:1 {grade}", fixed(ratio, 1))
}

fn with_form(c: Color, form: Form) -> Color {
    Color { form, ..c }
}

/// Chroma below this is a grey: its hue shows as 0 (in OKLCH; a hundredfold in LCH).
const GREY_CHROMA: f64 = 0.000_5;

/// The colour written in `form`.
pub fn format(c: &Color, form: Form) -> String {
    let [r, g, b, a8] = rgba8(c);
    // Alpha that rounds to opaque is opaque.
    let alpha = a8 < 255;
    let a = fixed(c.a, 3);
    match form {
        Form::Hex if alpha => format!("#{r:02x}{g:02x}{b:02x}{a8:02x}"),
        Form::Hex => format!("#{r:02x}{g:02x}{b:02x}"),
        Form::Rgb if alpha => format!("rgba({r}, {g}, {b}, {a})"),
        Form::Rgb => format!("rgb({r}, {g}, {b})"),
        Form::Hsl => {
            let (h, s, l) = hsl(c);
            let (h, s, l) = (fixed(hue(h), 1), fixed(s * 100.0, 1), fixed(l * 100.0, 1));
            if alpha {
                format!("hsla({h}, {s}%, {l}%, {a})")
            } else {
                format!("hsl({h}, {s}%, {l}%)")
            }
        }
        Form::Hwb => {
            let (h, w, b) = hwb(c);
            let (h, w, b) = (fixed(hue(h), 1), fixed(w * 100.0, 1), fixed(b * 100.0, 1));
            slashed("hwb", format!("{h} {w}% {b}%"), alpha.then_some(a))
        }
        Form::Lab => {
            let (l, la, lb) = lab(c);
            let body = format!("{} {} {}", fixed(l, 2), fixed(la, 2), fixed(lb, 2));
            slashed("lab", body, alpha.then_some(a))
        }
        Form::Lch => {
            let (l, ch, h) = polar(lab(c));
            let h = if ch < GREY_CHROMA * 100.0 {
                0.0
            } else {
                hue(h)
            };
            let body = format!("{} {} {}", fixed(l, 2), fixed(ch, 2), fixed(h, 1));
            slashed("lch", body, alpha.then_some(a))
        }
        Form::Oklab => {
            let (l, la, lb) = oklab(c);
            let body = format!("{} {} {}", fixed(l, 3), fixed(la, 3), fixed(lb, 3));
            slashed("oklab", body, alpha.then_some(a))
        }
        Form::Oklch => {
            let (l, ch, h) = polar(oklab(c));
            let h = if ch < GREY_CHROMA { 0.0 } else { hue(h) };
            let body = format!("{} {} {}", fixed(l, 3), fixed(ch, 3), fixed(h, 1));
            slashed("oklch", body, alpha.then_some(a))
        }
        Form::Cmyk => {
            let [cy, m, y, k] = cmyk(c).map(|x| fixed(x * 100.0, 0));
            let body = format!("{cy}%, {m}%, {y}%, {k}%");
            if alpha {
                format!("cmyk({body}, {a})")
            } else {
                format!("cmyk({body})")
            }
        }
    }
}

/// `name(body)`, or `name(body / alpha)`: CSS Color 4's space-separated syntax.
fn slashed(name: &str, body: String, alpha: Option<String>) -> String {
    match alpha {
        Some(a) => format!("{name}({body} / {a})"),
        None => format!("{name}({body})"),
    }
}

/// A hue rounded to the 1 decimal it is shown with, where 360 is 0.
fn hue(h: f64) -> f64 {
    ((h * 10.0).round() / 10.0).rem_euclid(360.0)
}

/// `x` with at most `decimals` decimals, trailing zeros and point trimmed; never `-0`.
fn fixed(x: f64, decimals: usize) -> String {
    let text = format!("{x:.decimals$}");
    let text = if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.')
    } else {
        &text
    };
    if text == "-0" {
        "0".into()
    } else {
        text.into()
    }
}

/// The CSS name of an opaque colour that is exactly a named one.
pub fn name_of(c: &Color) -> Option<&'static str> {
    let [r, g, b, a] = rgba8(c);
    if [r, g, b, a] == [0; 4] {
        return Some("transparent");
    }
    if a != 255 {
        return None;
    }
    let rgb = u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b);
    NAMES.iter().find(|(_, v)| *v == rgb).map(|(n, _)| *n)
}

/// The channels and alpha as bytes.
pub fn rgba8(c: &Color) -> [u8; 4] {
    let byte = |x: f64| (x * 255.0).round() as u8;
    [byte(c.r), byte(c.g), byte(c.b), byte(c.a)]
}

/// The colour as a swatch: `#rrggbb`, or `#rrggbbaa` when it is not opaque.
pub fn swatch_hex(c: &Color) -> String {
    format(c, Form::Hex)
}

/// The CSS named colours (CSS Color Module Level 4), sorted by name, as `0xrrggbb`.
const NAMES: &[(&str, u32)] = &[
    ("aliceblue", 0xf0f8ff),
    ("antiquewhite", 0xfaebd7),
    ("aqua", 0x00ffff),
    ("aquamarine", 0x7fffd4),
    ("azure", 0xf0ffff),
    ("beige", 0xf5f5dc),
    ("bisque", 0xffe4c4),
    ("black", 0x000000),
    ("blanchedalmond", 0xffebcd),
    ("blue", 0x0000ff),
    ("blueviolet", 0x8a2be2),
    ("brown", 0xa52a2a),
    ("burlywood", 0xdeb887),
    ("cadetblue", 0x5f9ea0),
    ("chartreuse", 0x7fff00),
    ("chocolate", 0xd2691e),
    ("coral", 0xff7f50),
    ("cornflowerblue", 0x6495ed),
    ("cornsilk", 0xfff8dc),
    ("crimson", 0xdc143c),
    ("cyan", 0x00ffff),
    ("darkblue", 0x00008b),
    ("darkcyan", 0x008b8b),
    ("darkgoldenrod", 0xb8860b),
    ("darkgray", 0xa9a9a9),
    ("darkgreen", 0x006400),
    ("darkgrey", 0xa9a9a9),
    ("darkkhaki", 0xbdb76b),
    ("darkmagenta", 0x8b008b),
    ("darkolivegreen", 0x556b2f),
    ("darkorange", 0xff8c00),
    ("darkorchid", 0x9932cc),
    ("darkred", 0x8b0000),
    ("darksalmon", 0xe9967a),
    ("darkseagreen", 0x8fbc8f),
    ("darkslateblue", 0x483d8b),
    ("darkslategray", 0x2f4f4f),
    ("darkslategrey", 0x2f4f4f),
    ("darkturquoise", 0x00ced1),
    ("darkviolet", 0x9400d3),
    ("deeppink", 0xff1493),
    ("deepskyblue", 0x00bfff),
    ("dimgray", 0x696969),
    ("dimgrey", 0x696969),
    ("dodgerblue", 0x1e90ff),
    ("firebrick", 0xb22222),
    ("floralwhite", 0xfffaf0),
    ("forestgreen", 0x228b22),
    ("fuchsia", 0xff00ff),
    ("gainsboro", 0xdcdcdc),
    ("ghostwhite", 0xf8f8ff),
    ("gold", 0xffd700),
    ("goldenrod", 0xdaa520),
    ("gray", 0x808080),
    ("green", 0x008000),
    ("greenyellow", 0xadff2f),
    ("grey", 0x808080),
    ("honeydew", 0xf0fff0),
    ("hotpink", 0xff69b4),
    ("indianred", 0xcd5c5c),
    ("indigo", 0x4b0082),
    ("ivory", 0xfffff0),
    ("khaki", 0xf0e68c),
    ("lavender", 0xe6e6fa),
    ("lavenderblush", 0xfff0f5),
    ("lawngreen", 0x7cfc00),
    ("lemonchiffon", 0xfffacd),
    ("lightblue", 0xadd8e6),
    ("lightcoral", 0xf08080),
    ("lightcyan", 0xe0ffff),
    ("lightgoldenrodyellow", 0xfafad2),
    ("lightgray", 0xd3d3d3),
    ("lightgreen", 0x90ee90),
    ("lightgrey", 0xd3d3d3),
    ("lightpink", 0xffb6c1),
    ("lightsalmon", 0xffa07a),
    ("lightseagreen", 0x20b2aa),
    ("lightskyblue", 0x87cefa),
    ("lightslategray", 0x778899),
    ("lightslategrey", 0x778899),
    ("lightsteelblue", 0xb0c4de),
    ("lightyellow", 0xffffe0),
    ("lime", 0x00ff00),
    ("limegreen", 0x32cd32),
    ("linen", 0xfaf0e6),
    ("magenta", 0xff00ff),
    ("maroon", 0x800000),
    ("mediumaquamarine", 0x66cdaa),
    ("mediumblue", 0x0000cd),
    ("mediumorchid", 0xba55d3),
    ("mediumpurple", 0x9370db),
    ("mediumseagreen", 0x3cb371),
    ("mediumslateblue", 0x7b68ee),
    ("mediumspringgreen", 0x00fa9a),
    ("mediumturquoise", 0x48d1cc),
    ("mediumvioletred", 0xc71585),
    ("midnightblue", 0x191970),
    ("mintcream", 0xf5fffa),
    ("mistyrose", 0xffe4e1),
    ("moccasin", 0xffe4b5),
    ("navajowhite", 0xffdead),
    ("navy", 0x000080),
    ("oldlace", 0xfdf5e6),
    ("olive", 0x808000),
    ("olivedrab", 0x6b8e23),
    ("orange", 0xffa500),
    ("orangered", 0xff4500),
    ("orchid", 0xda70d6),
    ("palegoldenrod", 0xeee8aa),
    ("palegreen", 0x98fb98),
    ("paleturquoise", 0xafeeee),
    ("palevioletred", 0xdb7093),
    ("papayawhip", 0xffefd5),
    ("peachpuff", 0xffdab9),
    ("peru", 0xcd853f),
    ("pink", 0xffc0cb),
    ("plum", 0xdda0dd),
    ("powderblue", 0xb0e0e6),
    ("purple", 0x800080),
    ("rebeccapurple", 0x663399),
    ("red", 0xff0000),
    ("rosybrown", 0xbc8f8f),
    ("royalblue", 0x4169e1),
    ("saddlebrown", 0x8b4513),
    ("salmon", 0xfa8072),
    ("sandybrown", 0xf4a460),
    ("seagreen", 0x2e8b57),
    ("seashell", 0xfff5ee),
    ("sienna", 0xa0522d),
    ("silver", 0xc0c0c0),
    ("skyblue", 0x87ceeb),
    ("slateblue", 0x6a5acd),
    ("slategray", 0x708090),
    ("slategrey", 0x708090),
    ("snow", 0xfffafa),
    ("springgreen", 0x00ff7f),
    ("steelblue", 0x4682b4),
    ("tan", 0xd2b48c),
    ("teal", 0x008080),
    ("thistle", 0xd8bfd8),
    ("tomato", 0xff6347),
    ("turquoise", 0x40e0d0),
    ("violet", 0xee82ee),
    ("wheat", 0xf5deb3),
    ("white", 0xffffff),
    ("whitesmoke", 0xf5f5f5),
    ("yellow", 0xffff00),
    ("yellowgreen", 0x9acd32),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(d: &str) -> Color {
        from_hex(d).unwrap()
    }

    #[test]
    fn hex_digits() {
        assert_eq!(rgba8(&hex("f80")), rgba8(&hex("FF8800")));
        assert_eq!(hex("ff880080").a, 128.0 / 255.0);
        assert_eq!(format(&hex("ff88"), Form::Hex), "#ffff8888");
        assert_eq!(hex("f80").form, Form::Rgb);
        for bad in ["ff", "ff8800f", "", "ggg", "ff88001"] {
            assert!(from_hex(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn every_form() {
        let c = hex("ff8800");
        assert_eq!(format(&c, Form::Hex), "#ff8800");
        assert_eq!(format(&c, Form::Rgb), "rgb(255, 136, 0)");
        assert_eq!(format(&c, Form::Hsl), "hsl(32, 100%, 50%)");
        assert_eq!(format(&c, Form::Oklch), "oklch(0.744 0.181 56.5)");
        assert_eq!(
            format(&hex("ff0000"), Form::Oklch),
            "oklch(0.628 0.258 29.2)"
        );
        assert_eq!(format(&hex("ffffff"), Form::Oklch), "oklch(1 0 0)");
        assert_eq!(format(&hex("000000"), Form::Oklch), "oklch(0 0 0)");
        assert_eq!(
            format(&hex("008000"), Form::Oklch),
            "oklch(0.52 0.177 142.5)"
        );
        assert_eq!(format(&hex("808080"), Form::Hsl), "hsl(0, 0%, 50.2%)");
    }

    #[test]
    fn alpha_forms() {
        let c = hex("ff880080");
        assert_eq!(format(&c, Form::Hex), "#ff880080");
        assert_eq!(format(&c, Form::Rgb), "rgba(255, 136, 0, 0.502)");
        assert_eq!(format(&c, Form::Hsl), "hsla(32, 100%, 50%, 0.502)");
        assert_eq!(format(&c, Form::Oklch), "oklch(0.744 0.181 56.5 / 0.502)");
        assert_eq!(swatch_hex(&c), "#ff880080");
        assert_eq!(swatch_hex(&hex("ff8800")), "#ff8800");
    }

    #[test]
    fn names() {
        let orange = named("Orange").unwrap();
        assert_eq!(format(&orange, Form::Hex), "#ffa500");
        assert_eq!(orange.form, Form::Hex);
        assert_eq!(
            format(&named("transparent").unwrap(), Form::Hex),
            "#00000000"
        );
        assert!(named("nope").is_none());
        assert_eq!(NAMES.len(), 148);
        assert!(NAMES.windows(2).all(|w| w[0].0 < w[1].0), "sorted");
        assert_eq!(name_of(&orange), Some("orange"));
        assert_eq!(name_of(&hex("ff8801")), None);
        assert_eq!(name_of(&hex("ffa50080")), None);
        // Grey has two spellings; either is a name.
        assert!(matches!(name_of(&hex("808080")), Some("gray" | "grey")));
    }

    #[test]
    fn round_trips() {
        assert_eq!(format(&from_hsl(32.0, 1.0, 0.5, 1.0), Form::Hex), "#ff8800");
        assert_eq!(
            format(&from_hsl(180.0, 1.0, 0.5, 1.0), Form::Hex),
            "#00ffff"
        );
        assert_eq!(
            format(&from_hsl(-180.0, 1.0, 0.5, 1.0), Form::Hex),
            "#00ffff"
        );
        assert_eq!(
            format(&from_hsl(392.0, 1.0, 0.5, 1.0), Form::Hex),
            "#ff8800"
        );
        let back = from_oklch(0.744, 0.181, 56.5, 1.0);
        assert_eq!(format(&back, Form::Hex), "#ff8800");
        assert_eq!(
            format(&from_oklch(0.628, 0.258, 29.2, 1.0), Form::Hex),
            "#ff0000"
        );
        let wild = from_oklch(0.9, 0.4, 150.0, 1.0);
        for ch in [wild.r, wild.g, wild.b] {
            assert!((0.0..=1.0).contains(&ch), "{wild:?}");
        }
        // Precision survives a chain of forms.
        let c = hex("123456");
        let hsl = format(&c, Form::Hsl);
        assert_eq!(hsl, "hsl(210, 65.4%, 20.4%)");
        assert_eq!(
            format(&from_rgb(300.0, -5.0, 0.0, 1.0), Form::Hex),
            "#ff0000"
        );
        assert_eq!(
            format(&from_rgb(255.0, 136.0, 0.0, 2.0), Form::Hex),
            "#ff8800"
        );
    }

    #[test]
    fn cie_and_cmyk_forms() {
        // CSS Color 4's values for red (D50, Bradford); white is L 100 with no chroma.
        assert_eq!(format(&hex("ff0000"), Form::Lab), "lab(54.29 80.8 69.89)");
        assert_eq!(format(&hex("ffffff"), Form::Lab), "lab(100 0 0)");
        assert_eq!(format(&hex("000000"), Form::Lch), "lch(0 0 0)");
        assert_eq!(
            format(&hex("ff0000"), Form::Oklab),
            "oklab(0.628 0.225 0.126)"
        );
        assert_eq!(format(&hex("ff8800"), Form::Hwb), "hwb(32 0% 0%)");
        assert_eq!(
            format(&hex("ff8800"), Form::Cmyk),
            "cmyk(0%, 47%, 100%, 0%)"
        );
        for c in ["ff8800", "123456", "663399", "0a0b0c"] {
            let c = hex(c);
            let (l, a, b) = lab(&c);
            assert_eq!(rgba8(&from_lab(l, a, b, 1.0)), rgba8(&c));
            let (l, a, b) = oklab(&c);
            assert_eq!(rgba8(&from_oklab(l, a, b, 1.0)), rgba8(&c));
            let (h, w, b) = hwb(&c);
            assert_eq!(rgba8(&from_hwb(h, w, b, 1.0)), rgba8(&c));
            let [cy, m, y, k] = cmyk(&c);
            assert_eq!(rgba8(&from_cmyk(cy, m, y, k, 1.0)), rgba8(&c));
        }
    }

    #[test]
    fn review_minors() {
        // Alpha that rounds to opaque prints as opaque.
        let nearly = from_rgb(255.0, 136.0, 0.0, 0.999);
        assert_eq!(format(&nearly, Form::Hex), "#ff8800");
        assert_eq!(
            format(&from_rgb(255.0, 136.0, 0.0, 0.9999), Form::Rgb),
            "rgb(255, 136, 0)"
        );
        // `transparent` has its name.
        assert_eq!(name_of(&named("transparent").unwrap()), Some("transparent"));
        // A hue that rounds to 360 is 0.
        assert_eq!(
            format(&from_hsl(359.97, 1.0, 0.5, 1.0), Form::Hsl),
            "hsl(0, 100%, 50%)"
        );
    }
}
