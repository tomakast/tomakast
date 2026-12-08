//! Operations on colours: lighten, saturate, invert, complement, mix and contrast.

use super::forms::fixed;
use super::spaces::{decode, from_hsl, from_rgb, hsl};
use super::{Color, Form};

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
