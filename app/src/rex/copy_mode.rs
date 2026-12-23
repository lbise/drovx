//! Copy mode's wire input (from rex-rune's `src/app/copy_mode.rs`); copy mode's keys come later.
use rex_client::terminal::{CopyModeOp, copy_mode::CopyModeInput};

pub fn input(generation: u64, epoch: u64, revision: u64, visible_rows: Option<u16>, op: CopyModeOp) -> CopyModeInput {
    CopyModeInput { generation, epoch, revision, visible_rows, op }
}
