//! The few colour helpers and constants rex-rune's terminal pane uses (from rex-rune's
//! `src/app/theme.rs`); drovx's own theme gives the colours (`Palette`).
use rune::{Color, Spring};

pub fn rgb(value: u32) -> Color {
    let channel = |shift: u32| rune::color::srgb_decode(((value >> shift) & 0xff) as f32 / 255.);
    Color { r: channel(16), g: channel(8), b: channel(0), a: 1. }
}

pub fn mix(a: u32, b: u32, t: f32) -> u32 {
    rex_client::color::over(a, b, t)
}

/// The chrome colours the terminal area draws with (`0xrrggbb`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub card: u32,
    pub terminal_selection: u32,
    pub accent: u32,
    pub on_accent: u32,
}

/// Rex's Midnight, for previews and tests.
pub static MIDNIGHT: Palette = Palette { card: 0x001528, terminal_selection: 0x1d3b53, accent: 0x7fdbca, on_accent: 0x011627 };

pub const SEARCH_MATCH: f32 = 0.18;
pub const SEARCH_OUTLINE: f32 = 1.;
pub const SEARCH_CURRENT: f32 = 1.;
pub const SEARCH_RADIUS: f32 = 2.5;

/// No motion: the grid follows the program at once.
pub const STILL: Spring = Spring::NONE;
