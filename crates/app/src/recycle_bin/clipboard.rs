//! Recycle Bin cuts are offered to Iris folders with their original names and metadata.

use gpui::{App, ClipboardItem, Context, Global};
use std::sync::atomic::{AtomicU64, Ordering};

use super::RecycleBin;
use crate::shell::{RecycledItem, Shell};

static NEXT_CUT: AtomicU64 = AtomicU64::new(0);

struct CutItems {
    seq: u32,
    token: String,
    items: Vec<RecycledItem>,
}

impl Global for CutItems {}

impl RecycleBin {
    pub(super) fn cut_chosen(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        let items = self.chosen();
        if !items.is_empty() && Self::busy(cx).is_none() {
            let token = format!(
                "iris-recycle-cut-{}-{}",
                std::process::id(),
                NEXT_CUT.fetch_add(1, Ordering::Relaxed)
            );
            let text = items
                .iter()
                .map(|item| item.name.as_str())
                .collect::<Vec<_>>()
                .join("\r\n");
            cx.write_to_clipboard(ClipboardItem::new_string_with_metadata(text, token.clone()));
            let seq = self.shell.clipboard_seq();
            cx.set_global(CutItems { seq, token, items });
        }
        cx.notify();
    }
}

pub(crate) fn can_paste_cut_items(shell: &dyn Shell, cx: &App) -> bool {
    cx.try_global::<CutItems>()
        .is_some_and(|cut| !cut.items.is_empty() && cut.seq == shell.clipboard_seq())
}

pub(crate) fn take_cut_items(shell: &dyn Shell, cx: &mut App) -> Option<(Vec<RecycledItem>, u32)> {
    if !can_paste_cut_items(shell, cx) {
        return None;
    }
    let item = cx.read_from_clipboard()?;
    let cut = cx.global_mut::<CutItems>();
    if item.metadata() != Some(&cut.token) {
        return None;
    }
    Some((std::mem::take(&mut cut.items), cut.seq))
}
