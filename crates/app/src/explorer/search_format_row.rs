use gpui::{Context, Div, Stateful, Window};
use iris_core::index_query::{split_file_formats, with_file_formats};

use super::Explorer;
use crate::search_formats::{self, Action};

impl Explorer {
    pub(super) fn draft_format_row(&self, cx: &Context<Self>) -> Stateful<Div> {
        search_formats::row(
            "address-file-formats",
            &self.top_row.format_bar,
            &search_formats::recommended(cx),
            &self.top_row.address_formats,
            cx,
            Self::change_draft_formats,
        )
    }

    pub(super) fn result_format_row(&self, cx: &Context<Self>) -> Stateful<Div> {
        let (formats, _) = split_file_formats(&self.query);
        search_formats::row(
            "result-file-formats",
            &self.top_row.format_bar,
            &search_formats::recommended(cx),
            &formats,
            cx,
            Self::change_result_formats,
        )
    }

    fn change_draft_formats(
        &mut self,
        action: Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let change = self.top_row.format_bar.change(
            &search_formats::recommended(cx),
            &mut self.top_row.address_formats,
            action,
            window,
            cx,
            Self::change_draft_formats,
        );
        if change.restore_focus {
            self.keep_filter_focus(window, cx);
        }
        if change.filters {
            self.refresh_address(window, cx);
        }
        cx.notify();
    }

    fn change_result_formats(
        &mut self,
        action: Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (mut formats, text) = split_file_formats(&self.query);
        let change = self.top_row.format_bar.change(
            &search_formats::recommended(cx),
            &mut formats,
            action,
            window,
            cx,
            Self::change_result_formats,
        );
        if change.restore_focus {
            window.focus(&self.list_focus, cx);
        }
        if change.filters {
            let query = with_file_formats(&text, &formats);
            self.submit_file_query(query, self.search.parts.virtual_page, cx);
        }
        cx.notify();
    }
}
