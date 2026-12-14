use super::{Host, PageTurn};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetScrollInfo, IsChild, PostMessageW, SB_CTL, SCROLLINFO, SIF_PAGE, SIF_POS,
    SIF_RANGE, WM_KEYDOWN, WM_KEYUP, WM_VSCROLL,
};
use windows::core::w;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::explorer::preview) struct Pages {
    pub current: u32,
    pub total: u32,
    pub screens: bool,
}

impl Pages {
    pub(in crate::explorer::preview) fn document(scroll: &gpui::ScrollHandle) -> Self {
        let height = f32::from(scroll.bounds().size.height);
        let span = f32::from(scroll.max_offset().y);
        let steps = if height > 0.0 && span > 0.0 {
            (span / height).ceil() as u32
        } else {
            0
        };
        let current = if steps == 0 {
            0
        } else {
            ((-f32::from(scroll.offset().y) / span * steps as f32).round() as u32).min(steps)
        };
        Self {
            current,
            total: steps + 1,
            screens: true,
        }
    }
    // Word's shell preview is continuous, not print layout. Use equal stops
    // from top to bottom with at least one viewport covering each interval.
    fn from_scroll(info: &SCROLLINFO, screens: bool) -> Option<Self> {
        let extent = u32::try_from(info.nMax.checked_sub(info.nMin)?)
            .ok()?
            .checked_add(1)?;
        let step = info.nPage;
        if step == 0 || step > extent {
            return None;
        }
        let total = extent.div_ceil(step);
        let span = extent - step;
        let pos = u32::try_from(info.nPos.checked_sub(info.nMin)?)
            .ok()?
            .min(span);
        let current = if span == 0 {
            0
        } else {
            ((u64::from(pos) * u64::from(total - 1) + u64::from(span / 2)) / u64::from(span)) as u32
        };
        Some(Self {
            current,
            total,
            screens,
        })
    }
}

impl Host {
    pub(super) fn pages(&self, turn: Option<PageTurn>) -> Option<Pages> {
        // SAFETY: queries descendant `_WwB` preview host window under this STA host.
        let word = unsafe { FindWindowExW(Some(self.0), None, w!("_WwB"), None) }.ok();
        let target = if let Some(word) = word {
            word
        } else {
            // SAFETY: queries descendant PowerPoint `childClass` window under this STA host.
            unsafe { FindWindowExW(Some(self.0), None, w!("childClass"), None) }.ok()?
        };
        // SAFETY: queries Office preview scrollbar control inside the verified descendant window.
        let bar = unsafe { FindWindowExW(Some(target), None, w!("NUIScrollbar"), None) }.ok()?;
        let mut info = SCROLLINFO {
            cbSize: std::mem::size_of::<SCROLLINFO>() as u32,
            fMask: SIF_RANGE | SIF_PAGE | SIF_POS,
            ..Default::default()
        };
        // SAFETY: `info` has valid `cbSize` and `bar` is a live descendant scrollbar handle.
        unsafe { GetScrollInfo(bar, SB_CTL, &raw mut info) }.ok()?;
        let pages = Pages::from_scroll(&info, word.is_some())?;
        // SAFETY: verifies `target` remains a child of this host before posting scroll/page input.
        let is_child = unsafe { IsChild(self.0, target) }.as_bool();
        if let Some(turn) = turn
            && let Some(next) = super::super::turned(pages.current, pages.total, turn)
            && pages.total > 1
            && next != pages.current
            && is_child
        {
            if pages.screens {
                let span = i64::from(info.nMax) - i64::from(info.nMin) + 1 - i64::from(info.nPage);
                let pos =
                    i64::from(info.nMin) + span * i64::from(next) / i64::from(pages.total - 1);
                if let Ok(pos) = u16::try_from(pos) {
                    // SAFETY: posts scroll position to verified child preview host on its STA.
                    let _ = unsafe {
                        PostMessageW(
                            Some(target),
                            WM_VSCROLL,
                            WPARAM((usize::from(pos) << 16) | 4),
                            LPARAM(bar.0 as isize),
                        )
                    };
                }
            } else {
                let key = match turn {
                    PageTurn::Next => 0x22,
                    PageTurn::Prev => 0x21,
                    PageTurn::First => 0x24,
                    PageTurn::Last => 0x23,
                };
                // SAFETY: posts page navigation keydown to verified child preview host on its STA.
                let _ = unsafe { PostMessageW(Some(target), WM_KEYDOWN, WPARAM(key), LPARAM(1)) };
                // SAFETY: balances the keydown above on the verified child preview host.
                let _ = unsafe {
                    PostMessageW(
                        Some(target),
                        WM_KEYUP,
                        WPARAM(key),
                        LPARAM(isize::try_from(0xc000_0001_u32).unwrap_or(0)),
                    )
                };
            }
        }
        Some(pages)
    }
}

#[cfg(test)]
mod tests {
    use super::{Pages, SCROLLINFO};
    #[test]
    fn slides_and_continuous_pages_use_the_actual_scroll_range() {
        let mut info = SCROLLINFO {
            nMin: 1,
            nMax: 10,
            nPage: 1,
            nPos: 4,
            ..Default::default()
        };
        assert_eq!(
            Pages::from_scroll(&info, false),
            Some(Pages {
                current: 3,
                total: 10,
                screens: false
            })
        );
        info = SCROLLINFO {
            nMin: 0,
            nMax: 49999,
            nPage: 4746,
            nPos: 45253,
            ..Default::default()
        };
        assert_eq!(
            Pages::from_scroll(&info, true),
            Some(Pages {
                current: 10,
                total: 11,
                screens: true
            })
        );
        info.nPage = 50000;
        assert_eq!(Pages::from_scroll(&info, true).unwrap().current, 0);
        info.nPage = 0;
        assert!(Pages::from_scroll(&info, true).is_none());
    }
}
