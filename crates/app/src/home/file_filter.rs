//! File type selection shared by Favorites and Recent on this Home page.
use super::*;
use crate::workspace::TooltipBelowExt as _;
use iris_core::index_query::{FileFormat, SoftwareFormat, TypeFilter};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum QuickFilter {
    All,
    Word,
    Excel,
    PowerPoint,
    Images,
    Videos,
    Pdf,
}

impl QuickFilter {
    pub(crate) const ALL: [Self; 7] = [
        Self::All,
        Self::Word,
        Self::Excel,
        Self::PowerPoint,
        Self::Images,
        Self::Videos,
        Self::Pdf,
    ];

    pub(crate) fn label(self) -> String {
        use rust_i18n::t;
        match self {
            Self::All => t!("filter.all_files").into_owned(),
            Self::Word => "Word".into(),
            Self::Excel => "Excel".into(),
            Self::PowerPoint => "PowerPoint".into(),
            Self::Images => t!("filter.type_image").into_owned(),
            Self::Videos => t!("filter.type_video").into_owned(),
            Self::Pdf => "PDF".into(),
        }
    }

    fn format(self) -> Option<FileFormat> {
        Some(match self {
            Self::All => return None,
            Self::Word => FileFormat::Software(SoftwareFormat::WordProcessor),
            Self::Excel => FileFormat::Software(SoftwareFormat::Spreadsheet),
            Self::PowerPoint => FileFormat::Software(SoftwareFormat::Presentation),
            Self::Images => FileFormat::Category(TypeFilter::Image),
            Self::Videos => FileFormat::Category(TypeFilter::Video),
            Self::Pdf => FileFormat::Software(SoftwareFormat::Pdf),
        })
    }
}

/// Compute each path key once per list, even when many recent files are also favorites.
pub(super) fn file_rows<'a>(
    tab: FileTab,
    filter: QuickFilter,
    pinned: impl Iterator<Item = &'a PathBuf>,
    recent: &[RecentFile],
) -> Vec<(PathBuf, Option<SystemTime>, bool)> {
    use iris_core::path::key;
    use std::collections::HashSet;

    let format = filter.format();
    let accepts = |path: &Path| {
        format.as_ref().is_none_or(|format| {
            path.file_name()
                .is_some_and(|name| format.accepts(&name.to_string_lossy()))
        })
    };
    let mut seen = HashSet::new();
    if tab == FileTab::Favorites {
        return pinned
            .filter(|path| accepts(path) && seen.insert(key(path)))
            .map(|path| (path.clone(), None, true))
            .collect();
    }
    let favorites: HashSet<_> = pinned.map(|path| key(path)).collect();
    recent
        .iter()
        .filter_map(|file| {
            if !accepts(&file.path) || recent_excluded(&file.path) {
                return None;
            }
            let id = key(&file.path);
            let pinned = favorites.contains(&id);
            seen.insert(id)
                .then(|| (file.path.clone(), Some(file.used), pinned))
        })
        .collect()
}

impl HomePage {
    pub(crate) fn set_file_filter(&mut self, filter: QuickFilter, cx: &mut Context<Self>) {
        if self.file_filter != filter {
            self.file_filter = filter;
            self.selected_recent = None;
            self.launched_recent = None;
            cx.notify();
        }
    }

    pub(super) fn file_filter_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let label = t!("filter.quick").into_owned();
        let selected = self.file_filter;
        let active = selected != QuickFilter::All;
        let hint = format!("{label} ({})", selected.label());
        let bounds = Rc::new(Cell::new(Bounds::<Pixels>::default()));
        let anchor = Rc::clone(&bounds);
        div()
            .id("quick-filter")
            .debug_selector(|| "quick-filter".to_owned())
            .a11y(gpui::Role::Button, hint.clone())
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::s_4())
            .px(theme::s_6())
            .py(theme::s_6())
            .rounded(theme::r_8())
            .cursor_pointer()
            .text_size(theme::fs_13())
            .when(active, |d| {
                d.bg(theme::active_tab_fill()).text_color(theme::text())
            })
            .when(!active, |d| {
                d.text_color(theme::text_muted())
                    .hover(|s| s.bg(theme::wash()))
            })
            .child(
                svg()
                    .path(Icon::Filter.path())
                    .inherit_text_color()
                    .size(theme::icon())
                    .flex_none(),
            )
            .child(label)
            .child(
                canvas(move |b, _, _| anchor.set(b), |_, (), _, _| {})
                    .absolute()
                    .inset_0(),
            )
            .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                cx.emit(HomeEvent::FilterMenu {
                    control: bounds.get(),
                    selected,
                });
            }))
            .tooltip_below(hint)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filtered_favorites_and_recents_share_path_keys_and_keep_first_occurrences() {
        let a = PathBuf::from(r"C:\work\report.pdf");
        let b = PathBuf::from(r"C:\work\first.pdf");
        let other = PathBuf::from(r"C:\work\image.png");
        let favorite = [a.clone(), other.clone(), a.clone()];
        let rows = file_rows(FileTab::Favorites, QuickFilter::Pdf, favorite.iter(), &[]);
        assert_eq!(rows, [(a.clone(), None, true)]);
        let used = SystemTime::UNIX_EPOCH;
        let recent = [b.clone(), a.clone(), b.clone(), other].map(|path| RecentFile { path, used });
        let rows = file_rows(FileTab::Recent, QuickFilter::Pdf, favorite.iter(), &recent);
        assert_eq!(rows, [(b, Some(used), false), (a, Some(used), true)]);
    }
}
