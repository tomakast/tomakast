//! Colour forms: reading hex digits and CSS names, writing a colour in any form.

use super::spaces::{cmyk, from_rgb, hsl, hwb, lab, oklab, polar};
use super::{Color, Form};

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
pub(super) fn fixed(x: f64, decimals: usize) -> String {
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
pub(super) const NAMES: &[(&str, u32)] = &[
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
