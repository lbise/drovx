//! Platform helpers rex-rune's copied code expects (from rex-rune's `src/app/platform`), Linux only.

pub mod fonts {
    /// Points to logical pixels, as Linux terminals size fonts.
    pub const PT_TO_PX: f32 = 96. / 72.;
}

pub mod keys {
    /// What the primary shortcut modifier is called.
    pub fn primary_name() -> &'static str {
        "Ctrl"
    }

    /// Control as the platform means it (Linux: the Ctrl key).
    pub fn control(m: rune::Mods) -> bool {
        m.ctrl
    }
}
