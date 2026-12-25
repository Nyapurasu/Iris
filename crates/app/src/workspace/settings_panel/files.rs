//! Settings › Files: what the list shows, how it behaves, what is confirmed, and copying and
//! moving. The page's own state is the external programs' command lines.

use gpui::{AnyElement, ClickEvent, Context, Entity, Focusable as _, Window, div, prelude::*};
use rust_i18n::t;

use super::rows::{
    Ui, card, choice, command_field, group, needs, nested, nested_row, set, switch, text_button,
};
use super::{Page, SettingsPanel};
use crate::assets::Icon;
use crate::explorer::drop_policy::DragDefault;
use crate::settings::{NavScope, Settings};
use crate::text_input::{InputEvent, TextInput};
use crate::theme;

#[expect(
    clippy::too_many_lines,
    reason = "the page's cards, in the order shown"
)]
pub(super) fn draw(p: &Page<'_>, cx: &mut Context<SettingsPanel>) -> Vec<AnyElement> {
    let Page {
        s,
        panel: page,
        ui,
        window,
    } = *p;
    let [
        hidden,
        dotfiles,
        checkboxes,
        status_bar,
        click,
        extensions,
        status_marks,
        thumbnails,
        office_preview,
        sizes,
        recycle,
        extension_warning,
        double_click,
        preview,
        external_preview,
        navigation,
        fast_create,
        fast_recycle,
        fast_copy,
    ] = [
        nested(
            card(
                Icon::EyeOff,
                t!("settings.show_hidden"),
                None,
                switch("show-hidden", s.show_hidden, |st| {
                    st.show_hidden = !st.show_hidden;
                }),
            ),
            if s.show_hidden {
                vec![nested_row(
                    Icon::Lock,
                    t!("settings.show_protected"),
                    Some(t!("settings.show_protected_desc")),
                    switch("show-protected", s.show_protected, |st| {
                        st.show_protected = !st.show_protected;
                    }),
                )]
            } else {
                super::search::forget(&t!("settings.show_protected"));
                Vec::new()
            },
        ),
        card(
            Icon::EyeOff,
            t!("settings.hide_dotfiles"),
            Some(t!("settings.hide_dotfiles_desc")),
            switch("hide-dotfiles", s.hide_dotfiles, |st| {
                st.hide_dotfiles = !st.hide_dotfiles;
            }),
        ),
        card(
            Icon::Check,
            t!("settings.checkboxes"),
            Some(t!("settings.checkboxes_desc")),
            switch("show-checkboxes", s.item_checkboxes(), |st| {
                st.show_checkboxes = Some(!st.item_checkboxes());
            }),
        ),
        card(
            Icon::StatusBar,
            t!("settings.status_chip"),
            None,
            switch("status-chip", s.status_chip, |st| {
                st.status_chip = !st.status_chip;
            }),
        ),
        single_click_card(s),
        card(
            Icon::FileExt,
            t!("settings.show_extensions"),
            None,
            switch("show-extensions", s.show_extensions, |st| {
                st.show_extensions = !st.show_extensions;
            }),
        ),
        card(
            Icon::Check,
            t!("settings.status_marks"),
            Some(t!("settings.status_marks_desc")),
            switch("status-marks", s.status_marks, |st| {
                st.status_marks = !st.status_marks;
            }),
        ),
        nested(
            card(
                Icon::Image,
                t!("settings.show_thumbnails"),
                Some(t!("settings.show_thumbnails_desc")),
                thumbnail_controls(s, cx),
            ),
            vec![needs(
                s.show_thumbnails,
                nested_row(
                    Icon::NetDrive,
                    t!("settings.network_thumbnails"),
                    Some(t!("settings.network_thumbnails_desc")),
                    switch("network-thumbnails", s.network_thumbnails, |st| {
                        st.network_thumbnails = !st.network_thumbnails;
                    }),
                ),
            )],
        ),
        card(
            Icon::FileExt,
            t!("settings.office_preview"),
            Some(t!("settings.office_preview_desc")),
            switch("office-preview", s.use_office_preview(), |st| {
                st.office_preview = Some(!st.use_office_preview());
            }),
        ),
        card(
            Icon::Folder,
            t!("settings.folder_sizes"),
            Some(t!("settings.folder_sizes_desc")),
            folder_size_choice(s, ui),
        ),
        card(
            Icon::Trash,
            t!("settings.confirm_recycle"),
            Some(t!("settings.confirm_recycle_desc")),
            switch("confirm-recycle", s.confirm_recycle, |st| {
                st.confirm_recycle = !st.confirm_recycle;
            }),
        ),
        card(
            Icon::Rename,
            t!("settings.warn_extension"),
            None,
            switch("warn-extension", s.warn_extension_change, |st| {
                st.warn_extension_change = !st.warn_extension_change;
            }),
        ),
        card(
            Icon::ArrowUp,
            t!("settings.double_click_up"),
            None,
            switch("double-click-up", s.double_click_up, |st| {
                st.double_click_up = !st.double_click_up;
            }),
        ),
        preview_card(s),
        card(
            Icon::External,
            t!("settings.external_preview"),
            Some(t!("settings.external_preview_desc")),
            command_field((
                &page.preview_input,
                page.preview_input.focus_handle(cx).is_focused(window),
            )),
        ),
        card(
            Icon::History,
            t!("settings.nav_scope"),
            Some(t!("settings.nav_scope_desc")),
            choice(
                "nav-scope",
                &[
                    (NavScope::AcrossTabs, t!("settings.nav_scope_across")),
                    (NavScope::WithinTab, t!("settings.nav_scope_within")),
                ],
                s.nav_scope,
                |st, v| st.nav_scope = v,
                ui,
            ),
        ),
        card(
            Icon::FolderPlus,
            t!("settings.fast_create"),
            Some(t!("settings.fast_create_desc")),
            switch("fast-create", s.fast_create, |st| {
                st.fast_create = !st.fast_create;
            }),
        ),
        card(
            Icon::Trash,
            t!("settings.fast_recycle"),
            Some(t!("settings.fast_recycle_desc")),
            switch("fast-recycle", s.fast_recycle, |st| {
                st.fast_recycle = !st.fast_recycle;
            }),
        ),
        card(
            Icon::Bolt,
            t!("settings.fast_copy"),
            Some(t!("settings.fast_copy_desc")),
            switch("fast-copy", s.fast_copy, |st| {
                st.fast_copy = !st.fast_copy;
            }),
        ),
    ];
    let mut files = vec![
        group(
            Some(t!("settings.group_show")),
            vec![
                hidden,
                dotfiles,
                extensions,
                status_marks,
                thumbnails,
                sizes,
            ],
        ),
        group(
            Some(t!("settings.group_behavior")),
            vec![
                click,
                checkboxes,
                status_bar,
                double_click,
                preview,
                office_preview,
                card(
                    Icon::KfHome,
                    t!("settings.archives_as_folders"),
                    Some(t!("settings.archives_as_folders_desc")),
                    switch("archives-as-folders", s.archives_as_folders, |st| {
                        st.archives_as_folders = !st.archives_as_folders;
                    }),
                ),
                external_preview,
                card(
                    Icon::External,
                    t!("settings.external_preview_switch"),
                    Some(t!("settings.external_preview_switch_desc")),
                    command_field((
                        &page.preview_switch_input,
                        page.preview_switch_input
                            .focus_handle(cx)
                            .is_focused(window),
                    )),
                ),
            ],
        ),
        group(Some(t!("settings.group_navigation")), vec![navigation]),
        group(
            Some(t!("settings.group_confirm")),
            vec![recycle, extension_warning],
        ),
    ];
    if let Some(tags) = cx.try_global::<crate::tags::Tags>() {
        let input = page.tag_input.clone();
        let mut tag_card = div()
            .flex()
            .flex_col()
            .gap(theme::s_8())
            .p(theme::s_12())
            .rounded(theme::r_8())
            .bg(theme::card());
        for tag in &tags.list {
            tag_card = tag_card.child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::s_8())
                    .child(
                        div()
                            .size(theme::s_8())
                            .rounded(theme::r_4())
                            .bg(theme::folder_swatch(crate::tags::Tags::color(tag))),
                    )
                    .child(format!("tag:{}", tag.name)),
            );
        }
        tag_card = tag_card
            .child(crate::components::field(&input, window, cx))
            .child(
                crate::components::Button::new("create-tag", t!("tag.add").into_owned())
                    .key_stop()
                    .into_div()
                    .on_click(cx.listener(move |_, _, _, cx| {
                        let name = input.read(cx).text().to_owned();
                        cx.update_global::<crate::tags::Tags, _>(|s, _| s.add(&name));
                        input.update(cx, |field, cx| field.set_text(String::new(), cx));
                        cx.notify();
                    })),
            );
        files.push(group(
            Some(t!("tag.list")),
            vec![tag_card.into_any_element()],
        ));
    }
    let copy_focused = page.copy_input.focus_handle(cx).is_focused(window);
    files.push(group(
        Some(t!("settings.group_file_ops")),
        [fast_create, fast_recycle, fast_copy]
            .into_iter()
            .chain(file_ops_rows(s, (&page.copy_input, copy_focused), ui))
            .collect(),
    ));
    files
}

/// "Show thumbnails": the switch, with "Clear cache (size)" beside it while the cache holds
/// anything (the size is counted at startup, off the UI thread).
fn thumbnail_controls(
    s: &crate::settings::Settings,
    cx: &mut Context<SettingsPanel>,
) -> AnyElement {
    let toggle = switch("show-thumbnails", s.show_thumbnails, |st| {
        st.show_thumbnails = !st.show_thumbnails;
    });
    let Some(bytes) = crate::media::thumb_cache()
        .counted_disk_bytes()
        .filter(|&b| b > 0)
    else {
        return toggle;
    };
    let size = iris_core::format::format_size_with(bytes, s.effective_size_format());
    div()
        .flex()
        .items_center()
        .gap(theme::s_12())
        .child(text_button(
            "clear-thumbnail-cache",
            t!("settings.clear_thumbnail_cache", size = size),
            cx.listener(|_, _: &ClickEvent, _, cx| SettingsPanel::clear_thumbnail_cache(cx)),
        ))
        .child(toggle)
        .into_any_element()
}

fn folder_size_choice(s: &Settings, ui: &Ui) -> AnyElement {
    use crate::settings::SizePolicy;
    choice(
        "folder-sizes",
        &[
            (None, t!("onboarding.off")),
            (
                Some(SizePolicy::IndexOnly),
                t!("settings.folder_size_index"),
            ),
            (Some(SizePolicy::Smart), t!("settings.folder_size_smart")),
        ],
        s.folder_sizes.then_some(s.folder_size_policy),
        |st, policy| {
            st.folder_sizes = policy.is_some();
            if let Some(policy) = policy {
                st.folder_size_policy = policy;
            }
        },
        ui,
    )
}

/// Single-click opening, and nested under it while on, whether resting the pointer selects (#46).
fn single_click_card(s: &Settings) -> AnyElement {
    nested(
        card(
            Icon::Pointer,
            t!("settings.single_click"),
            Some(t!("settings.single_click_desc")),
            switch("single-click", s.single_click, |st| {
                st.single_click = !st.single_click;
            }),
        ),
        if s.single_click {
            vec![nested_row(
                Icon::Check,
                t!("settings.point_to_select"),
                None,
                switch("point-to-select", s.point_to_select, |st| {
                    st.point_to_select = !st.point_to_select;
                }),
            )]
        } else {
            super::search::forget(&t!("settings.point_to_select"));
            Vec::new()
        },
    )
}

/// What the external copy program's empty field shows: its syntax by example (`external.rs`).
pub(super) const COPY_PLACEHOLDER: &str = "program.exe {op} {sources} {dest}";
/// The same for the external preview program.
pub(super) const PREVIEW_PLACEHOLDER: &str = "program.exe {file}";

/// The preview pane switch.
fn preview_card(s: &crate::settings::Settings) -> AnyElement {
    card(
        Icon::Preview,
        t!("settings.preview"),
        Some(t!("settings.preview_desc")),
        switch("preview", s.preview_pane, |st| {
            st.preview_pane = !st.preview_pane;
        }),
    )
}

/// Copy and move: what a plain drag does, the same-drive queue, verify after copy, and the external
/// copy program.
fn file_ops_rows(
    s: &crate::settings::Settings,
    copy: (&Entity<TextInput>, bool),
    ui: &Ui,
) -> Vec<AnyElement> {
    vec![
        // The onboarding's Total / Double Commander preset sets this too; here it can be changed
        // back without redoing the setup.
        card(
            Icon::Copy,
            t!("settings.drag_default"),
            None,
            choice(
                "drag-default",
                &[
                    (DragDefault::Explorer, t!("settings.drag_default_explorer")),
                    (DragDefault::Copy, t!("settings.drag_default_copy")),
                ],
                s.drag_default,
                |st, v| st.drag_default = v,
                ui,
            ),
        ),
        card(
            Icon::Drive,
            t!("settings.queue_same_drive"),
            Some(t!("settings.queue_same_drive_desc")),
            switch("queue-same-drive", s.queue_same_drive, |st| {
                st.queue_same_drive = !st.queue_same_drive;
            }),
        ),
        card(
            Icon::Check,
            t!("settings.verify_copies"),
            Some(t!("settings.verify_copies_desc")),
            switch("verify-copies", s.verify_copies, |st| {
                st.verify_copies = !st.verify_copies;
            }),
        ),
        card(
            Icon::External,
            t!("settings.external_copy"),
            None,
            command_field(copy),
        ),
    ]
}

impl SettingsPanel {
    /// An external program's command line: saved as typed (it is only read when a copy starts or
    /// Space is pressed); Enter and Esc return to the page.
    pub(super) fn on_command_input(
        &mut self,
        input: &Entity<TextInput>,
        event: &InputEvent,
        field: fn(&mut Settings) -> &mut String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = input.read(cx).committed_text().trim().to_owned();
        set(cx, move |s| {
            let line = field(s);
            if *line != text {
                *line = text;
            }
        });
        if matches!(event, InputEvent::Confirm | InputEvent::Cancel) {
            window.focus(&self.focus, cx);
        }
    }

    pub(super) fn clear_thumbnail_cache(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let cleared = cx
                .background_spawn(async { crate::media::thumb_cache().clear() })
                .await;
            if let Err(err) = cleared {
                log::warn!("clearing the thumbnail cache: {err}");
            }
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }
}
