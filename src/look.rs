//! Colours made from the one the user chose, and themes as a short text to share.
use crate::model::{Settings, Theme};

type Rgb = [f32; 3];

/// Offered in the settings. A new one is a line here; the test below tells whether its
/// colours can be read.
pub const PRESETS: [(&str, u32); 10] = [
    ("Hijau", 0x1d_aa61),
    ("Toska", 0x0f_9d8a),
    ("Biru", 0x2f_7de1),
    ("Nila", 0x4f_5bd5),
    ("Ungu", 0x8b_5cf6),
    ("Merah muda", 0xe0_457b),
    ("Merah", 0xd9_3636),
    ("Oranye", 0xe8_792b),
    ("Walrus", 0xf5_b81c),
    ("Abu-abu", 0x64_748b),
];

/// Wallpapers that others have too; a photo of our own is not one.
const WALLPAPERS: i32 = 5;

const WHITE: Rgb = [1.; 3];
const BLACK: Rgb = [0.04, 0.07, 0.05];
const DARK_PANEL: Rgb = [0.086, 0.09, 0.09];

pub struct Look {
    pub accent: u32,
    /// Text and marks on the accent.
    pub on: u32,
    /// The background of our own messages.
    pub mine: u32,
}

fn rgb(color: u32) -> Rgb {
    [16, 8, 0].map(|shift| (color >> shift & 0xff) as f32 / 255.)
}

fn hex(color: Rgb) -> u32 {
    let byte = |c: f32| (c * 255.).round() as u32;
    color.into_iter().fold(0, |all, c| all << 8 | byte(c))
}

fn mix(a: Rgb, b: Rgb, part: f32) -> Rgb {
    std::array::from_fn(|i| a[i] * part + b[i] * (1. - part))
}

/// As the web's accessibility rules measure it: from 1 to 21.
fn contrast(a: Rgb, b: Rgb) -> f32 {
    let light = |c: Rgb| {
        let [r, g, b] = c.map(|c| match c <= 0.040_45 {
            true => c / 12.92,
            false => ((c + 0.055) / 1.055).powf(2.4),
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b
    };
    let (a, b) = (light(a), light(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// Moves `color` towards `to` until it stands out enough from `from`.
fn until(color: Rgb, to: Rgb, from: Rgb, enough: f32) -> Rgb {
    let steps = (0..=20).map(|step| mix(to, color, step as f32 / 20.));
    steps
        .into_iter()
        .find(|c| contrast(*c, from) >= enough)
        .unwrap_or(to)
}

pub fn look(chosen: u32, dark: bool) -> Look {
    let base = rgb(chosen);
    let green = chosen == PRESETS[0].1;
    // The accent is also written on the panel, so it has to be readable there.
    let (accent, mine) = if dark {
        let accent = until(base, WHITE, DARK_PANEL, 4.5);
        let mine = until(mix(base, DARK_PANEL, 0.42), BLACK, WHITE, 9.);
        (accent, if green { rgb(0x14_4d37) } else { mine })
    } else {
        let accent = until(base, BLACK, WHITE, 4.5);
        (
            accent,
            if green {
                rgb(0xd9_fdd3)
            } else {
                mix(base, WHITE, 0.2)
            },
        )
    };
    let on = match contrast(accent, WHITE) >= 4.5 {
        true => WHITE,
        false => BLACK,
    };
    Look {
        accent: hex(accent),
        on: hex(on),
        mine: hex(mine),
    }
}

/// The looks of these settings for someone else.
pub fn code(s: &Settings) -> String {
    let wallpaper = if s.wallpaper < WALLPAPERS {
        s.wallpaper
    } else {
        0
    };
    let doodles = u8::from(s.doodles);
    format!(
        "walrust-{:06X}-{}-{wallpaper}-{doodles}",
        s.accent, s.theme as i64
    )
}

/// Takes over a theme code, or only a colour like `#1DAA61`.
pub fn apply(text: &str, s: &Settings) -> Option<Settings> {
    let text = text.trim();
    let color = |t: &str| {
        let valid = t.len() == 6 && t.bytes().all(|b| b.is_ascii_hexdigit());
        valid.then(|| u32::from_str_radix(t, 16).ok()).flatten()
    };
    if let Some(accent) = color(text.strip_prefix('#').unwrap_or(text)) {
        return Some(Settings { accent, ..*s });
    }
    let mut parts = text.split('-');
    if !parts.next()?.eq_ignore_ascii_case("walrust") {
        return None;
    }
    let accent = color(parts.next()?)?;
    let theme = parts.next()?.parse().ok().filter(|t| (0..3).contains(t))?;
    let wallpaper = parts.next()?.parse().ok();
    let wallpaper = wallpaper.filter(|w| (0..WALLPAPERS).contains(w))?;
    let doodles = match parts.next()? {
        "0" => false,
        "1" => true,
        _ => return None,
    };
    parts.next().is_none().then_some(Settings {
        accent,
        theme: Theme::from_i64(theme),
        wallpaper,
        doodles,
        ..*s
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_colour_can_be_read() {
        let odd = [0x00_0000, 0xff_ffff, 0xff_ff00, 0x00_00ff, 0x7f_7f7f];
        for color in PRESETS.iter().map(|p| p.1).chain(odd) {
            for dark in [false, true] {
                let look = look(color, dark);
                let (panel, ink) = match dark {
                    true => (DARK_PANEL, rgb(0xfa_fafa)),
                    false => (WHITE, rgb(0x14_171a)),
                };
                let accent = rgb(look.accent);
                let about = format!("{color:06x}, dark: {dark}");
                assert!(contrast(accent, rgb(look.on)) >= 4.4, "{about}: on accent");
                assert!(contrast(accent, panel) >= 4.4, "{about}: on panel");
                assert!(contrast(rgb(look.mine), ink) >= 7., "{about}: own message");
            }
        }
    }

    #[test]
    fn themes_can_be_shared() {
        let mine = Settings {
            accent: 0x8b_5cf6,
            theme: Theme::Dark,
            wallpaper: 4,
            doodles: false,
            notify: false,
            ..Settings::default()
        };
        let code = code(&mine);
        assert_eq!(code, "walrust-8B5CF6-2-4-0");
        let theirs = apply(&format!(" {code}\n"), &Settings::default()).unwrap();
        assert!(theirs.notify, "only the looks are taken over");
        assert_eq!(super::code(&theirs), code);
        assert_eq!(apply("#ff0000", &mine).unwrap().accent, 0xff_0000);
        for wrong in [
            "",
            "walrust",
            "#ff00",
            "walrust-8B5CF6-3-0-1",
            "walrust-8B5CF6-2-5-1",
            "walrust-8B5CF6-2-0-1-1",
            "+12345",
            "walrust-éé-2-0-1",
        ] {
            assert!(apply(wrong, &mine).is_none(), "{wrong}");
        }
    }
}
