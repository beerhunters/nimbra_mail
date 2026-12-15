//! Label colours: the ones the apps offer, and which colours Gmail takes.
//!
//! A label's colour is kept on the mail server where the server has one (Gmail's labels,
//! `mail::Label::color`), else on the device (`Settings::label_colors`). Gmail takes only
//! its own set of colours (`GMAIL`), so the ones offered (`PALETTE`) are all from it: a
//! colour picked in Nimbra shows in Gmail as it is, and one picked in Gmail shows here.

/// The colours a label can be given, in the order shown: a name (for accessibility) and
/// its `#rrggbb`.
pub const PALETTE: &[(&str, &str)] = &[
    ("Red", "#fb4c2f"),
    ("Orange", "#ffad47"),
    ("Yellow", "#fad165"),
    ("Green", "#16a766"),
    ("Mint", "#43d692"),
    ("Teal", "#2da2bb"),
    ("Blue", "#4a86e8"),
    ("Purple", "#a479e2"),
    ("Pink", "#f691b3"),
    ("Gray", "#999999"),
];

/// Every colour Gmail's API takes for a label's background and text (`LabelColor`).
const GMAIL: &[&str] = &[
    "#000000", "#434343", "#666666", "#999999", "#cccccc", "#efefef", "#f3f3f3", "#ffffff",
    "#fb4c2f", "#ffad47", "#fad165", "#16a766", "#43d692", "#4a86e8", "#a479e2", "#f691b3",
    "#f6c5be", "#ffe6c7", "#fef1d1", "#b9e4d0", "#c6f3de", "#c9daf8", "#e4d7f5", "#fcdee8",
    "#efa093", "#ffd6a2", "#fce8b3", "#89d3b2", "#a0eac9", "#a4c2f4", "#d0bcf1", "#fbc8d9",
    "#e66550", "#ffbc6b", "#fcda83", "#44b984", "#68dfa9", "#6d9eeb", "#b694e8", "#f7a7c0",
    "#cc3a21", "#eaa041", "#f2c960", "#149e60", "#3dc789", "#3c78d8", "#8e63ce", "#e07798",
    "#ac2b16", "#cf8933", "#d5ae49", "#0b804b", "#2a9c68", "#285bac", "#653e9b", "#b65775",
    "#822111", "#a46a21", "#aa8831", "#076239", "#1a764d", "#1c4587", "#41236d", "#83334c",
    "#464646", "#e7e7e7", "#0d3472", "#b6cff5", "#0d3b44", "#98d7e4", "#3d188e", "#e3d7ff",
    "#711a36", "#fbd3e0", "#8a1c0a", "#f2b2a8", "#7a2e0b", "#ffc8af", "#7a4706", "#ffdeb5",
    "#594c05", "#fbe983", "#684e07", "#fdedc1", "#0b4f30", "#b3efd3", "#04502e", "#a2dcc1",
    "#c2c2c2", "#4986e7", "#2da2bb", "#b99aff", "#994a64", "#f691b2", "#ff7537", "#ffad46",
    "#662e37", "#ebdbde", "#cca6ac", "#094228", "#42d692", "#16a765", "#757575", "#1e53b8",
    "#007286", "#7858c3", "#c2185b", "#d93025", "#54240e", "#633e04", "#521d28", "#202124",
    "#083018",
];

/// `color` as kept: `#rrggbb` in lower case, or `None` if it is not one.
pub fn normalize(color: &str) -> Option<String> {
    let hex = color.trim().strip_prefix('#')?;
    (hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| format!("#{}", hex.to_ascii_lowercase()))
}

/// Whether Gmail takes `color` (`#rrggbb`) for a label.
pub fn gmail_takes(color: &str) -> bool {
    GMAIL.contains(&color)
}

/// The text colour Gmail is given with a background: black on light ones, white on dark,
/// as Gmail's own label colours pair them.
pub fn gmail_text(background: &str) -> &'static str {
    let channel = |at: usize| {
        u8::from_str_radix(background.get(at..at + 2).unwrap_or("00"), 16).unwrap_or(0) as f32
    };
    let luma = 0.299 * channel(1) + 0.587 * channel(3) + 0.114 * channel(5);
    if luma > 160. { "#000000" } else { "#ffffff" }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_colour_offered_is_one_gmail_takes() {
        for (name, color) in PALETTE {
            assert!(gmail_takes(color), "{name}");
            assert_eq!(normalize(color).as_deref(), Some(*color));
        }
    }

    #[test]
    fn a_colour_is_kept_as_lower_case_hex() {
        assert_eq!(normalize(" #4A86E8 ").as_deref(), Some("#4a86e8"));
        assert_eq!(normalize("4a86e8"), None);
        assert_eq!(normalize("#4a86e"), None);
        assert_eq!(normalize("#zzzzzz"), None);
        assert_eq!(normalize("red"), None);
    }

    #[test]
    fn gmail_gets_dark_text_on_light_colours() {
        assert_eq!(gmail_text("#fad165"), "#000000");
        assert_eq!(gmail_text("#ffad47"), "#000000");
        assert_eq!(gmail_text("#16a766"), "#ffffff");
        assert_eq!(gmail_text("#4a86e8"), "#ffffff");
        for (_, color) in PALETTE {
            assert!(gmail_takes(gmail_text(color)));
        }
    }
}
