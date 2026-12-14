//! drovx's icons: Phosphor (MIT, https://phosphoricons.com), every icon in four weights:
//! `regular` (the default), `light`, `bold` and `fill`. Names are Phosphor's: `gear-six`,
//! `git-pull-request`, `warning-circle`. Shards draw them with `ui.icon(name, { size, color, weight })`.
//! The files are built by `icons/gen.py`.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use rune::Icon;

pub const WEIGHTS: [&str; 4] = ["regular", "light", "bold", "fill"];

const SOURCES: [&str; 4] = [
    include_str!("../icons/phosphor-regular.txt"),
    include_str!("../icons/phosphor-light.txt"),
    include_str!("../icons/phosphor-bold.txt"),
    include_str!("../icons/phosphor-fill.txt"),
];

/// Each weight's icons by name: their SVG bodies, borrowed from the bundled files.
fn bodies() -> &'static [HashMap<&'static str, &'static str>; 4] {
    static BODIES: OnceLock<[HashMap<&'static str, &'static str>; 4]> = OnceLock::new();
    BODIES.get_or_init(|| SOURCES.map(|text| text.lines().filter_map(|l| l.split_once('\t')).collect()))
}

/// The icon `name` in `weight` (`regular` when empty), or `None` for an unknown name or weight.
pub fn get(name: &str, weight: &str) -> Option<&'static Icon> {
    // Rune draws `&'static Icon`s: each is made once, on first use, and kept.
    static MADE: Mutex<Option<HashMap<(usize, String), &'static Icon>>> = Mutex::new(None);
    let w = if weight.is_empty() { 0 } else { WEIGHTS.iter().position(|x| *x == weight)? };
    let body = *bodies()[w].get(name)?;
    let mut made = MADE.lock().unwrap();
    let made = made.get_or_insert_with(HashMap::new);
    Some(*made.entry((w, name.to_owned())).or_insert_with(|| {
        let id: &'static str = Box::leak(format!("ph-{}-{name}", WEIGHTS[w]).into_boxed_str());
        let body: &'static str = Box::leak(format!(r#"<g fill="currentColor">{body}</g>"#).into_boxed_str());
        Box::leak(Box::new(Icon { name: id, view: 256., body }))
    }))
}

/// Up to `n` icon names close to `name` (sharing a word with it), for an unknown-icon message.
pub fn near(name: &str, n: usize) -> Vec<&'static str> {
    let words: Vec<&str> = name.split('-').filter(|w| w.len() > 2).collect();
    let mut found: Vec<&'static str> = bodies()[0].keys().copied().filter(|k| k.split('-').any(|w| words.contains(&w))).collect();
    found.sort_by_key(|k| (k.len(), *k));
    found.truncate(n);
    found
}

/// `ui.icon(name, { size?, color?, weight?, spin? })`: a Phosphor icon, `size` points square
/// (default: the body text size), in a colour name (default `muted`), turning once every `spin`
/// seconds. The turn is on the icon itself: Rune does not turn an icon whose parent box loops.
/// (`loop: "spin:1"` on a box around it leaves it still.)
pub fn node(default_size: f32) -> rune_psychoscript::HostNode {
    rune_psychoscript::HostNode::new("icon", move |a| {
        let name = a.content().map(str::to_owned).or_else(|| a.string("name").map(str::to_owned)).unwrap_or_default();
        let weight = a.string("weight").unwrap_or("").to_owned();
        if !weight.is_empty() && !WEIGHTS.contains(&weight.as_str()) {
            return Err(format!("ui.icon: weight {weight:?} is not one of {WEIGHTS:?}"));
        }
        let Some(icon) = get(&name, &weight) else {
            let near = near(&name, 6);
            let hint = if near.is_empty() { String::new() } else { format!(" (close: {})", near.join(", ")) };
            return Err(format!("ui.icon: no Phosphor icon {name:?}{hint}; names are at https://phosphoricons.com"));
        };
        let size = a.number("size").map(|s| s as f32).unwrap_or(default_size);
        let color = a.color("color").or_else(|| a.palette("muted")).unwrap_or(rune::Color::WHITE);
        let el = rune::icon(icon, size).color(color);
        Ok(match a.number("spin") {
            Some(s) if s.is_finite() && s > 0. => el.looping(rune::LoopSpec::rotation(s)),
            Some(s) => return Err(format!("ui.icon: spin must be positive seconds, got {s}")),
            None => el,
        })
    })
    .props(|p| matches!(p, "size" | "color" | "weight" | "name" | "key" | "spin"))
}
