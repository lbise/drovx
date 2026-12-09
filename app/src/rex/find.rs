//! What a terminal keeps of its search (from rex-rune's `src/app/find.rs`); the find bar comes later.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Corner {
    #[default]
    TopRight,
    BottomRight,
    TopLeft,
    BottomLeft,
}

/// What a terminal keeps of its search between frames and after the bar closes.
#[derive(Default)]
pub struct Memory {
    /// The last text searched here, for Find next and Find previous once the bar is closed.
    pub last: String,
    /// Where the bar is.
    pub corner: Corner,
}
