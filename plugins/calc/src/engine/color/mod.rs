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

mod forms;
mod ops;
mod spaces;

pub use forms::{format, from_hex, name_of, named, rgba8, swatch_hex};
pub use ops::{complement, contrast, format_contrast, invert, lighten, mix, saturate};
pub use spaces::{
    from_cmyk, from_hsl, from_hwb, from_lab, from_lch, from_oklab, from_oklch, from_rgb, hsl,
};

#[cfg(test)]
mod tests {
    use super::forms::NAMES;
    use super::spaces::{cmyk, hwb, lab, oklab};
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
