//! Settings › Favorites: Chrome Bookmark Manager–inspired favorites organization page.
//!
//! Lets the user search across all favorites, organize them into Tiles / Pinned list / custom
//! bookmark folders (groups), reorder items, rename favorites & groups, assign Iris-only custom
//! folder colors (never touching Windows), add new favorites/groups, and import/export JSON.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, Focusable as _, SharedString, Window, div,
    prelude::*, px,
};
use iris_core::filetype::FileKind;
use rust_i18n::t;
use serde::{Deserialize, Serialize};

use super::rows::{Ui, card, choice_with, group, nested, set, text_button, wrapping_card};
use super::{Browse, Page, SettingsEvent, SettingsPanel};
use crate::a11y::A11yExt as _;
use crate::assets::Icon;
use crate::keynav::KeyStop as _;
use crate::settings::{FavoriteGroup, Settings, SettingsStore};
use crate::text_input::{InputEvent, TextInput};
use crate::theme;

/// Which bookmark scope / folder is currently selected in the Chrome-style manager.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) enum FavScope {
    #[default]
    All,
    Tiles,
    List,
    Group(String),
}

/// Target destination when moving a favorite between tiles, pinned list, and groups.
#[derive(Clone, Debug, PartialEq, Eq)]
enum FavDest {
    Tiles,
    List,
    Group(String),
}

#[derive(Clone)]
struct DraggedFavorite(PathBuf);

impl Render for DraggedFavorite {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(theme::s_8())
            .py(theme::s_4())
            .rounded(theme::R_FULL)
            .bg(theme::signal_wash())
            .text_color(theme::text())
            .child(default_folder_label(&self.0))
    }
}

fn place_favorite(st: &mut Settings, path: &Path, dest: &FavDest, target: usize) {
    move_favorite(st, path, dest);
    let Some(list) = favorite_list(st, dest) else {
        return;
    };
    if target < list.len() {
        list[target..].rotate_right(1);
    }
}

/// JSON transfer format for Chrome-style Import/Export of Iris favorites.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(super) struct FavoritesTransfer {
    #[serde(default)]
    pub(super) favorites: Vec<PathBuf>,
    #[serde(default)]
    pub(super) pinned: Vec<PathBuf>,
    #[serde(default)]
    pub(super) favorite_groups: Vec<FavoriteGroup>,
    #[serde(default)]
    pub(super) favorite_names: BTreeMap<String, String>,
}

/// Local UI state owned by [`SettingsPanel`] for the Favorites Manager page.
pub(super) struct FavoritesState {
    pub(super) scope: FavScope,
    pub(super) search_input: Entity<TextInput>,
    pub(super) add_path_input: Entity<TextInput>,
    pub(super) add_name_input: Entity<TextInput>,
    pub(super) new_group_input: Entity<TextInput>,
    pub(super) renaming_path: Option<PathBuf>,
    pub(super) rename_input: Entity<TextInput>,
    pub(super) renaming_group: Option<String>,
    pub(super) rename_group_input: Entity<TextInput>,
    pub(super) status: Option<(bool, String)>,
}

impl FavoritesState {
    pub(super) fn new(cx: &mut Context<SettingsPanel>) -> Self {
        Self {
            scope: FavScope::All,
            search_input: cx.new(|cx| {
                TextInput::new(t!("favorites_mgr.search_placeholder").into_owned(), cx).key_stop()
            }),
            add_path_input: cx.new(|cx| {
                TextInput::new(t!("favorites_mgr.path_placeholder").into_owned(), cx).key_stop()
            }),
            add_name_input: cx.new(|cx| {
                TextInput::new(t!("favorites_mgr.name_placeholder").into_owned(), cx).key_stop()
            }),
            new_group_input: cx.new(|cx| {
                TextInput::new(t!("favorites_mgr.new_group_placeholder").into_owned(), cx)
                    .key_stop()
            }),
            renaming_path: None,
            rename_input: cx.new(|cx| {
                TextInput::new(t!("favorites_mgr.name_placeholder").into_owned(), cx).key_stop()
            }),
            renaming_group: None,
            rename_group_input: cx.new(|cx| {
                TextInput::new(t!("favorites_mgr.new_group_placeholder").into_owned(), cx)
                    .key_stop()
            }),
            status: None,
        }
    }

    pub(super) fn subscribe(&self, cx: &mut Context<SettingsPanel>) -> Vec<gpui::Subscription> {
        let s1 = cx.subscribe(&self.search_input, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Changed | InputEvent::Confirm) {
                cx.notify();
            }
        });
        let s2 = cx.subscribe(&self.rename_input, |this, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Confirm)
                && let Some(path) = this.favorites.renaming_path.take()
            {
                let name = input.read(cx).text().trim().to_owned();
                let default = default_folder_label(&path);
                set(cx, move |st| {
                    st.rename_favorite(&path, &name, &default);
                });
                cx.notify();
            }
        });
        let s3 = cx.subscribe(
            &self.rename_group_input,
            |this, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Confirm)
                    && let Some(old_name) = this.favorites.renaming_group.take()
                {
                    let new_name = input.read(cx).text().trim().to_owned();
                    if !new_name.is_empty() {
                        set(cx, {
                            let old = old_name.clone();
                            let new = new_name.clone();
                            move |st| rename_group(st, &old, &new)
                        });
                        if this.favorites.scope == FavScope::Group(old_name) {
                            this.favorites.scope = FavScope::Group(new_name);
                        }
                    }
                    cx.notify();
                }
            },
        );
        vec![s1, s2, s3]
    }
}

/// Applies imported Chrome-style favorites JSON into [`Settings`].
pub(super) fn import_json_file(path: &Path, cx: &mut App) -> Result<usize, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let data: FavoritesTransfer = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    let mut added = 0usize;
    SettingsStore::global(cx).update(cx, |store, cx| {
        store.update(
            |st| {
                if !data.favorites.is_empty() {
                    let tiles = st.favorites.get_or_insert_with(Vec::new);
                    for p in data.favorites {
                        if !tiles.iter().any(|e| iris_core::path::same(e, &p)) {
                            tiles.push(p);
                            added += 1;
                        }
                    }
                }
                for p in data.pinned {
                    if !st.pinned.iter().any(|e| iris_core::path::same(e, &p)) {
                        st.pinned.push(p);
                        added += 1;
                    }
                }
                for g in data.favorite_groups {
                    if let Some(existing) = st
                        .favorite_groups
                        .iter_mut()
                        .find(|e| e.name.eq_ignore_ascii_case(&g.name))
                    {
                        if existing.color.is_none() {
                            existing.color = g.color;
                        }
                        for p in g.folders {
                            if !existing
                                .folders
                                .iter()
                                .any(|e| iris_core::path::same(e, &p))
                            {
                                existing.folders.push(p);
                                added += 1;
                            }
                        }
                    } else {
                        added += g.folders.len();
                        st.favorite_groups.push(g);
                    }
                }
                for (k, v) in data.favorite_names {
                    st.favorite_names.entry(k).or_insert(v);
                }
            },
            cx,
        );
    });
    Ok(added)
}

/// Exports current Iris favorites, groups, names, and colors to a JSON file in Downloads.
fn export_favorites_json(s: &Settings) -> Result<PathBuf, String> {
    let dir = std::env::var_os("USERPROFILE")
        .map(|home| PathBuf::from(home).join("Downloads"))
        .filter(|d| d.is_dir())
        .or_else(|| std::env::current_dir().ok())
        .ok_or_else(|| "Downloads folder unavailable".to_owned())?;
    let out = dir.join("iris-favorites.json");
    let transfer = FavoritesTransfer {
        favorites: s.favorites.clone().unwrap_or_default(),
        pinned: s.pinned.clone(),
        favorite_groups: s.favorite_groups.clone(),
        favorite_names: s.favorite_names.clone(),
    };
    let json = serde_json::to_string_pretty(&transfer).map_err(|e| e.to_string())?;
    std::fs::write(&out, json).map_err(|e| e.to_string())?;
    Ok(out)
}

struct ListedFav {
    path: PathBuf,
    label: String,
    color: Option<u32>,
    dest: FavDest,
    index_in_dest: usize,
    dest_len: usize,
}

pub(super) fn draw(p: &Page<'_>, cx: &mut Context<SettingsPanel>) -> Vec<AnyElement> {
    let Page {
        s,
        panel,
        ui,
        window,
    } = *p;
    let toolbar = draw_toolbar(s, panel, window, cx);
    let scopes = draw_scope_bar(s, panel, window, cx);
    let list = draw_favorites_list(s, panel, ui, window, cx);
    let add = draw_add_favorite_card(panel, window, cx);
    let mut sections = vec![group(
        Some(t!("favorites_mgr.group_manage")),
        vec![toolbar, scopes, list],
    )];
    sections.push(group(Some(t!("favorites_mgr.group_add")), vec![add]));
    if !panel.drive_choices.is_empty() || !s.hidden_drives.is_empty() || !s.drive_order.is_empty() {
        sections.push(drive_controls(s, &panel.drive_choices));
    }
    sections
}

fn drive_controls(s: &Settings, drives: &[crate::shell::Place]) -> AnyElement {
    let mut sorted = drives.iter().collect::<Vec<_>>();
    sorted.sort_by_key(|p| s.drive_rank(&p.path));
    let mut rows = Vec::new();
    let paths: Vec<_> = sorted.iter().map(|p| p.path.clone()).collect();
    for (ix, drive) in sorted.iter().enumerate() {
        let path = drive.path.clone();
        let mut buttons = div().flex().items_center().gap(theme::s_4());
        for (up, target, icon, label) in [
            (
                true,
                ix.saturating_sub(1),
                Icon::ArrowUp,
                t!("favorites_mgr.move_up"),
            ),
            (false, ix + 1, Icon::Sort, t!("favorites_mgr.move_down")),
        ] {
            let order = paths.clone();
            buttons = buttons.child(small_action_btn(
                (if up { "drive-up" } else { "drive-down" }, ix),
                icon,
                label.into_owned(),
                target != ix && target < paths.len(),
                move |cx| {
                    let mut order = order.clone();
                    order.swap(ix, target);
                    set(cx, move |st| {
                        for p in &st.drive_order {
                            if !order.contains(p) {
                                order.push(p.clone());
                            }
                        }
                        st.drive_order = order;
                    });
                },
            ));
        }
        let visible = !s.hidden_drives.contains(&path);
        buttons = buttons.child(super::rows::switch_action(
            format!("show-drive-{ix}"),
            visible,
            move |cx| {
                let path = path.clone();
                set(cx, move |st| {
                    if visible {
                        st.hidden_drives.push(path);
                    } else {
                        st.hidden_drives.retain(|p| *p != path);
                    }
                });
            },
        ));
        rows.push(card(
            Icon::Drive,
            Cow::Owned(drive.label.clone()),
            None,
            buttons.into_any_element(),
        ));
    }
    rows.push(text_button(
        "reset-drives",
        t!("menupref.reset"),
        |_, _, cx| {
            set(cx, |st| {
                st.drive_order.clear();
                st.hidden_drives.clear();
            });
        },
    ));
    group(Some(t!("home.drives")), rows)
}

fn draw_toolbar(
    s: &Settings,
    panel: &SettingsPanel,
    window: &Window,
    cx: &mut Context<SettingsPanel>,
) -> AnyElement {
    let search_focused = panel
        .favorites
        .search_input
        .focus_handle(cx)
        .is_focused(window);
    let snapshot = s.clone();
    let panel_export = cx.entity();
    let panel_import = cx.entity();

    let controls = div()
        .w_full()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(theme::s_8())
        .child(
            div()
                .flex_1()
                .min_w(theme::scaled_px(220.))
                .h(theme::scaled_px(28.))
                .px(theme::s_8())
                .rounded(theme::r_4())
                .bg(theme::surface())
                .border_1()
                .border_color(if search_focused {
                    theme::signal_line()
                } else {
                    theme::line_strong()
                })
                .flex()
                .items_center()
                .gap(theme::s_6())
                .child(crate::assets::tinted(
                    Icon::Search,
                    theme::icon_sm(),
                    theme::text_muted(),
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(panel.favorites.search_input.clone()),
                ),
        )
        .child(text_button(
            "fav-mgr-export",
            t!("favorites_mgr.export"),
            move |_: &ClickEvent, _, cx| {
                let res = export_favorites_json(&snapshot);
                panel_export.update(cx, |this, cx| {
                    match res {
                        Ok(path) => {
                            this.favorites.status = Some((
                                true,
                                t!("favorites_mgr.exported", path = path.display().to_string())
                                    .into_owned(),
                            ));
                            cx.emit(SettingsEvent::Reveal(path));
                        }
                        Err(e) => {
                            this.favorites.status = Some((false, e));
                        }
                    }
                    cx.notify();
                });
            },
        ))
        .child(text_button(
            "fav-mgr-import",
            t!("favorites_mgr.import"),
            move |_: &ClickEvent, _, cx| {
                panel_import.update(cx, |_, cx| {
                    cx.emit(SettingsEvent::Browse(Browse::ImportFavorites));
                });
            },
        ));

    let body = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(theme::s_8())
        .child(controls)
        .when_some(panel.favorites.status.clone(), |d, (ok, msg)| {
            d.child(
                div()
                    .text_size(theme::fs_12())
                    .text_color(if ok { theme::signal() } else { theme::danger() })
                    .child(SharedString::from(msg)),
            )
        });

    wrapping_card(
        "favorites-mgr-toolbar",
        Icon::Star,
        t!("favorites_mgr.title"),
        Some(t!("favorites_mgr.desc")),
        body.into_any_element(),
    )
}

#[expect(
    clippy::too_many_lines,
    reason = "scope bar renders scope pills and inline group management controls together"
)]
fn draw_scope_bar(
    s: &Settings,
    panel: &SettingsPanel,
    window: &Window,
    cx: &mut Context<SettingsPanel>,
) -> AnyElement {
    let tiles_count = s.favorites.as_ref().map_or(0, Vec::len);
    let pinned_count = s.pinned.len();
    let groups_total: usize = s.favorite_groups.iter().map(|g| g.folders.len()).sum();
    let all_count = tiles_count + pinned_count + groups_total;
    let panel_entity = cx.entity();

    let scope_chip =
        |id: SharedString, label: String, count: usize, dot: Option<u32>, scope: FavScope| {
            let active = panel.favorites.scope == scope;
            let p = panel_entity.clone();
            let dest = match &scope {
                FavScope::All => None,
                FavScope::List => Some(FavDest::List),
                FavScope::Tiles => Some(FavDest::Tiles),
                FavScope::Group(name) => Some(FavDest::Group(name.clone())),
            };
            div()
                .id(id)
                .when_some(dest, |d, target| {
                    d.drag_over::<DraggedFavorite>(|s, _drag, _, _| s.bg(theme::signal_wash()))
                        .on_drop(move |drag: &DraggedFavorite, _, cx| {
                            set(cx, |st| move_favorite(st, &drag.0, &target));
                        })
                })
                .key_stop()
                .h(theme::scaled_px(28.))
                .px(theme::s_12())
                .rounded(theme::R_FULL)
                .border_1()
                .cursor_pointer()
                .flex()
                .items_center()
                .gap(theme::s_6())
                .text_size(theme::fs_12())
                .when(active, |d| {
                    d.bg(theme::signal_wash())
                        .border_color(theme::signal_line())
                        .text_color(theme::text())
                })
                .when(!active, |d| {
                    d.border_color(theme::line_strong())
                        .text_color(theme::text_subtle())
                        .hover(|st| st.bg(theme::wash()))
                })
                .when_some(dot, |d, rgb| {
                    d.child(
                        div()
                            .size(theme::s_8())
                            .rounded(theme::R_FULL)
                            .bg(theme::folder_swatch(rgb)),
                    )
                })
                .child(SharedString::from(label))
                .child(
                    div()
                        .px(theme::s_4())
                        .rounded(theme::R_FULL)
                        .bg(theme::wash())
                        .text_size(theme::fs_11())
                        .text_color(theme::text_muted())
                        .child(count.to_string()),
                )
                .on_click(move |_: &ClickEvent, _, cx| {
                    let sc = scope.clone();
                    p.update(cx, |this, cx| {
                        this.favorites.scope = sc;
                        cx.notify();
                    });
                })
        };

    let mut pills = div()
        .w_full()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(theme::s_6())
        .child(scope_chip(
            "fav-scope-all".into(),
            t!("favorites_mgr.scope_all").into_owned(),
            all_count,
            None,
            FavScope::All,
        ))
        .child(scope_chip(
            "fav-scope-tiles".into(),
            t!("favorites_mgr.scope_tiles").into_owned(),
            tiles_count,
            None,
            FavScope::Tiles,
        ))
        .child(scope_chip(
            "fav-scope-list".into(),
            t!("favorites_mgr.scope_list").into_owned(),
            pinned_count,
            None,
            FavScope::List,
        ));
    for (ix, grp) in s.favorite_groups.iter().enumerate() {
        pills = pills.child(scope_chip(
            SharedString::from(format!("fav-scope-grp-{ix}")),
            grp.name.clone(),
            grp.folders.len(),
            grp.parsed_color(),
            FavScope::Group(grp.name.clone()),
        ));
    }

    let new_grp_focused = panel
        .favorites
        .new_group_input
        .focus_handle(cx)
        .is_focused(window);
    let panel_add_grp = panel_entity.clone();
    let active_group = match &panel.favorites.scope {
        FavScope::Group(name) => Some(name.clone()),
        _ => None,
    };

    let group_controls = div()
        .w_full()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(theme::s_8())
        .child(
            div()
                .w(theme::scaled_px(180.))
                .h(theme::scaled_px(28.))
                .px(theme::s_8())
                .rounded(theme::r_4())
                .bg(theme::surface())
                .border_1()
                .border_color(if new_grp_focused {
                    theme::signal_line()
                } else {
                    theme::line_strong()
                })
                .flex()
                .items_center()
                .child(panel.favorites.new_group_input.clone()),
        )
        .child(text_button(
            "fav-mgr-new-group",
            t!("bookmark.new_group"),
            move |_: &ClickEvent, _, cx| {
                let name = panel_add_grp.read_with(cx, |this, cx| {
                    this.favorites
                        .new_group_input
                        .read(cx)
                        .text()
                        .trim()
                        .to_owned()
                });
                if name.is_empty() {
                    return;
                }
                set(cx, {
                    let name = name.clone();
                    move |st| {
                        st.create_favorite_group(&name);
                    }
                });
                panel_add_grp.update(cx, |this, cx| {
                    this.favorites
                        .new_group_input
                        .update(cx, |inp, cx| inp.set_text("", cx));
                    this.favorites.scope = FavScope::Group(name);
                    cx.notify();
                });
            },
        ))
        .when_some(active_group.clone(), |d, grp_name| {
            let is_renaming = panel.favorites.renaming_group.as_deref() == Some(grp_name.as_str());
            let p_ren = panel_entity.clone();
            let p_del = panel_entity.clone();
            let grp_for_ren = grp_name.clone();
            let grp_for_del = grp_name;
            let ren_focused = panel
                .favorites
                .rename_group_input
                .focus_handle(cx)
                .is_focused(window);
            d.when(is_renaming, |d| {
                d.child(
                    div()
                        .w(theme::scaled_px(160.))
                        .h(theme::scaled_px(28.))
                        .px(theme::s_8())
                        .rounded(theme::r_4())
                        .bg(theme::surface())
                        .border_1()
                        .border_color(if ren_focused {
                            theme::signal_line()
                        } else {
                            theme::line_strong()
                        })
                        .flex()
                        .items_center()
                        .child(panel.favorites.rename_group_input.clone()),
                )
            })
            .child(text_button(
                "fav-mgr-ren-group",
                if is_renaming {
                    t!("gestures.done")
                } else {
                    t!("favorites_mgr.rename_group")
                },
                move |_: &ClickEvent, window, cx| {
                    let name = grp_for_ren.clone();
                    p_ren.update(cx, |this, cx| {
                        if this.favorites.renaming_group.as_deref() == Some(name.as_str()) {
                            let new_name = this
                                .favorites
                                .rename_group_input
                                .read(cx)
                                .text()
                                .trim()
                                .to_owned();
                            this.favorites.renaming_group = None;
                            if !new_name.is_empty() {
                                set(cx, {
                                    let old = name.clone();
                                    let new = new_name.clone();
                                    move |st| rename_group(st, &old, &new)
                                });
                                this.favorites.scope = FavScope::Group(new_name);
                            }
                        } else {
                            this.favorites.renaming_group = Some(name.clone());
                            this.favorites
                                .rename_group_input
                                .update(cx, |inp, cx| inp.set_text(&name, cx));
                            window.focus(&this.favorites.rename_group_input.focus_handle(cx), cx);
                        }
                        cx.notify();
                    });
                },
            ))
            .child(text_button(
                "fav-mgr-del-group",
                t!("home.delete_group"),
                move |_: &ClickEvent, _, cx| {
                    let name = grp_for_del.clone();
                    set(cx, move |st| st.remove_favorite_group(&name));
                    p_del.update(cx, |this, cx| {
                        this.favorites.scope = FavScope::All;
                        this.favorites.renaming_group = None;
                        cx.notify();
                    });
                },
            ))
        });

    let group_color_row = active_group.as_ref().map(|grp_name| {
        let cur = s.favorite_group_color(grp_name);
        div()
            .w_full()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(theme::s_8())
            .child(
                div()
                    .text_size(theme::fs_12())
                    .text_color(theme::text_muted())
                    .child(t!("bookmark.color").into_owned()),
            )
            .child(draw_group_color_swatches(grp_name, cur))
    });

    wrapping_card(
        "favorites-mgr-scopes",
        Icon::Folder,
        t!("favorites_mgr.folders_heading"),
        Some(t!("favorites_mgr.folders_desc")),
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(theme::s_8())
            .child(pills)
            .child(group_controls)
            .children(group_color_row)
            .into_any_element(),
    )
}

fn collect_favorites(s: &Settings, scope: &FavScope, query: &str) -> Vec<ListedFav> {
    let q = query.trim().to_lowercase();
    let mut out = Vec::new();
    let mut push_slice = |paths: &[PathBuf], dest: FavDest| {
        let total = paths.len();
        for (ix, path) in paths.iter().enumerate() {
            let label = s
                .favorite_name(path)
                .map_or_else(|| default_folder_label(path), str::to_owned);
            if !q.is_empty()
                && !label.to_lowercase().contains(&q)
                && !path.to_string_lossy().to_lowercase().contains(&q)
            {
                continue;
            }
            out.push(ListedFav {
                path: path.clone(),
                label,
                color: s.favorite_color(path),
                dest: dest.clone(),
                index_in_dest: ix,
                dest_len: total,
            });
        }
    };
    match scope {
        FavScope::All => {
            if let Some(tiles) = &s.favorites {
                push_slice(tiles, FavDest::Tiles);
            }
            push_slice(&s.pinned, FavDest::List);
            for grp in &s.favorite_groups {
                push_slice(&grp.folders, FavDest::Group(grp.name.clone()));
            }
        }
        FavScope::Tiles => {
            if let Some(tiles) = &s.favorites {
                push_slice(tiles, FavDest::Tiles);
            }
        }
        FavScope::List => push_slice(&s.pinned, FavDest::List),
        FavScope::Group(name) => {
            if let Some(grp) = s
                .favorite_groups
                .iter()
                .find(|g| g.name.eq_ignore_ascii_case(name))
            {
                push_slice(&grp.folders, FavDest::Group(grp.name.clone()));
            }
        }
    }
    out
}

fn draw_favorites_list(
    s: &Settings,
    panel: &SettingsPanel,
    ui: &Ui,
    window: &Window,
    cx: &mut Context<SettingsPanel>,
) -> AnyElement {
    let query = panel.favorites.search_input.read(cx).text().to_owned();
    let items = collect_favorites(s, &panel.favorites.scope, &query);
    let mut dest_options: Vec<(FavDest, Cow<'static, str>)> = vec![
        (FavDest::Tiles, t!("favorites_mgr.scope_tiles")),
        (FavDest::List, t!("favorites_mgr.scope_list")),
    ];
    for grp in &s.favorite_groups {
        dest_options.push((
            FavDest::Group(grp.name.clone()),
            Cow::Owned(grp.name.clone()),
        ));
    }
    let rows: Vec<AnyElement> = if items.is_empty() {
        vec![
            div()
                .w_full()
                .px(theme::s_16())
                .py(theme::s_16())
                .text_size(theme::fs_13())
                .text_color(theme::text_muted())
                .child(t!("favorites_mgr.empty").into_owned())
                .into_any_element(),
        ]
    } else {
        items
            .iter()
            .enumerate()
            .map(|(row_ix, item)| draw_fav_row(row_ix, item, &dest_options, panel, ui, window, cx))
            .collect()
    };

    nested(
        card(
            Icon::Pin,
            t!("favorites_mgr.items_heading"),
            None,
            div()
                .text_size(theme::fs_12())
                .text_color(theme::text_muted())
                .child(SharedString::from(format!("{}", items.len())))
                .into_any_element(),
        ),
        rows,
    )
}

#[expect(
    clippy::too_many_lines,
    reason = "favorite row renders name/path, destination picker, actions, and color swatches"
)]
fn draw_fav_row(
    row_ix: usize,
    item: &ListedFav,
    dest_options: &[(FavDest, Cow<'static, str>)],
    panel: &SettingsPanel,
    ui: &Ui,
    window: &Window,
    cx: &mut Context<SettingsPanel>,
) -> AnyElement {
    let custom = crate::prefs::favorite_icon(&item.path);
    let icon_el = match item.color {
        _ if custom.is_some() => crate::assets::tinted(
            custom.unwrap_or(Icon::Folder),
            theme::icon_lg(),
            theme::signal(),
        ),
        Some(rgb) => crate::explorer::colored_folder_icon(rgb, theme::icon_lg()),
        None => crate::explorer::kind_icon(FileKind::Folder, theme::icon_lg()),
    };
    let is_renaming = panel
        .favorites
        .renaming_path
        .as_ref()
        .is_some_and(|p| iris_core::path::same(p, &item.path));
    let rename_focused = panel
        .favorites
        .rename_input
        .focus_handle(cx)
        .is_focused(window);
    let panel_entity = cx.entity();

    let name_block: AnyElement = if is_renaming {
        div()
            .w(theme::scaled_px(220.))
            .h(theme::s_24())
            .px(theme::s_6())
            .rounded(theme::r_4())
            .bg(theme::surface())
            .border_1()
            .border_color(if rename_focused {
                theme::signal_line()
            } else {
                theme::line_strong()
            })
            .flex()
            .items_center()
            .child(panel.favorites.rename_input.clone())
            .into_any_element()
    } else {
        div()
            .font_weight(theme::FW_STRONG)
            .text_size(theme::fs_13())
            .text_color(theme::text())
            .truncate()
            .child(SharedString::from(item.label.clone()))
            .into_any_element()
    };

    let move_id: &'static str = match row_ix {
        0 => "fav-dest-0",
        1 => "fav-dest-1",
        2 => "fav-dest-2",
        3 => "fav-dest-3",
        4 => "fav-dest-4",
        5 => "fav-dest-5",
        6 => "fav-dest-6",
        7 => "fav-dest-7",
        8 => "fav-dest-8",
        9 => "fav-dest-9",
        10 => "fav-dest-10",
        11 => "fav-dest-11",
        12 => "fav-dest-12",
        13 => "fav-dest-13",
        14 => "fav-dest-14",
        _ => "fav-dest-more",
    };
    let move_path = item.path.clone();
    let dest_choices: Vec<(usize, Cow<'static, str>)> = dest_options
        .iter()
        .enumerate()
        .map(|(ix, (_, label))| (ix, label.clone()))
        .collect();
    let dest_targets: Vec<FavDest> = dest_options.iter().map(|(d, _)| d.clone()).collect();
    let current_dest_ix = dest_targets
        .iter()
        .position(|d| d == &item.dest)
        .unwrap_or(0);
    let dest_picker = choice_with(
        move_id,
        &dest_choices,
        current_dest_ix,
        move |target_ix, cx: &mut App| {
            if let Some(target) = dest_targets.get(target_ix).cloned() {
                let p = move_path.clone();
                set(cx, move |st| move_favorite(st, &p, &target));
            }
        },
        None,
        ui,
    );

    let can_up = item.index_in_dest > 0;
    let can_down = item.index_in_dest + 1 < item.dest_len;
    let up_dest = item.dest.clone();
    let down_dest = item.dest.clone();
    let up_ix = item.index_in_dest;
    let down_ix = item.index_in_dest;
    let open_path = item.path.clone();
    let ren_path = item.path.clone();
    let ren_label = item.label.clone();
    let del_path = item.path.clone();
    let p_open = panel_entity.clone();
    let p_ren = panel_entity;

    let actions = div()
        .flex()
        .items_center()
        .gap(theme::s_4())
        .child(dest_picker)
        .child(small_action_btn(
            ("fav-up", row_ix),
            Icon::ArrowUp,
            t!("favorites_mgr.move_up").into_owned(),
            can_up,
            move |cx| {
                let dest = up_dest.clone();
                set(cx, move |st| reorder_favorite(st, &dest, up_ix, -1));
            },
        ))
        .child(small_action_btn(
            ("fav-down", row_ix),
            Icon::Sort,
            t!("favorites_mgr.move_down").into_owned(),
            can_down,
            move |cx| {
                let dest = down_dest.clone();
                set(cx, move |st| reorder_favorite(st, &dest, down_ix, 1));
            },
        ))
        .child(small_action_btn(
            ("fav-open", row_ix),
            Icon::Open,
            t!("menu.open").into_owned(),
            true,
            move |cx| {
                let path = open_path.clone();
                p_open.update(cx, |_, cx| {
                    cx.emit(SettingsEvent::Reveal(path));
                });
            },
        ))
        .child(small_action_btn(
            ("fav-ren", row_ix),
            Icon::Rename,
            t!("menu.rename").into_owned(),
            true,
            move |cx| {
                let path = ren_path.clone();
                let label = ren_label.clone();
                p_ren.update(cx, |this, cx| {
                    if this
                        .favorites
                        .renaming_path
                        .as_ref()
                        .is_some_and(|p| iris_core::path::same(p, &path))
                    {
                        let next = this
                            .favorites
                            .rename_input
                            .read(cx)
                            .text()
                            .trim()
                            .to_owned();
                        this.favorites.renaming_path = None;
                        let default = default_folder_label(&path);
                        set(cx, move |st| st.rename_favorite(&path, &next, &default));
                    } else {
                        this.favorites.renaming_path = Some(path);
                        this.favorites
                            .rename_input
                            .update(cx, |inp, cx| inp.set_text(&label, cx));
                    }
                    cx.notify();
                });
            },
        ))
        .child(small_action_btn(
            ("fav-del", row_ix),
            Icon::Trash,
            t!("sidebar.remove_favorite").into_owned(),
            true,
            move |cx| {
                let path = del_path.clone();
                set(cx, move |st| remove_favorite_everywhere(st, &path));
            },
        ));

    let dest = item.dest.clone();
    let target = item.index_in_dest;
    div()
        .id(("favorite-place", row_ix))
        .drag_over::<DraggedFavorite>(|s, _drag, _, _| s.bg(theme::signal_wash()))
        .on_drop(move |drag: &DraggedFavorite, _, cx| {
            set(cx, |st| place_favorite(st, &drag.0, &dest, target));
        })
        .w_full()
        .px(theme::s_16())
        .py(theme::s_8())
        .flex()
        .items_center()
        .justify_between()
        .gap(theme::s_12())
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(theme::s_8())
                .child({
                    let key = crate::place_names::key(&item.path);
                    div()
                        .id(("fav-cycle-icon", row_ix))
                        .cursor_pointer()
                        .a11y_button(t!("favorites_mgr.change_icon").into_owned())
                        .key_stop()
                        .tooltip(crate::workspace::tooltip(
                            t!("favorites_mgr.change_icon").into_owned(),
                        ))
                        .child(icon_el)
                        .on_click(move |_, _, cx| {
                            let key = key.clone();
                            set(cx, move |s| {
                                let next = s
                                    .favorite_icons
                                    .get(&key)
                                    .map_or(0, |n| n.saturating_add(1));
                                if usize::from(next) < crate::prefs::FAVORITE_GLYPHS.len() {
                                    s.favorite_icons.insert(key, next);
                                } else {
                                    s.favorite_icons.remove(&key);
                                }
                            });
                        })
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .id(("fav-drag", row_ix))
                        .when(!is_renaming, |d| {
                            d.on_drag(DraggedFavorite(item.path.clone()), |drag, _, _, cx| {
                                cx.new(|_| drag.clone())
                            })
                        })
                        .child(name_block)
                        .child(
                            div()
                                .text_size(theme::fs_11())
                                .text_color(theme::text_muted())
                                .truncate()
                                .child(SharedString::from(item.path.display().to_string())),
                        ),
                ),
        )
        .child(actions)
        .into_any_element()
}

fn draw_group_color_swatches(group_name: &str, current: Option<u32>) -> AnyElement {
    let mut row = div().flex().flex_wrap().items_center().gap(theme::s_4());
    let reset_group = group_name.to_owned();
    let is_default = current.is_none();
    row = row.child(
        div()
            .id("fav-grp-col-def")
            .size(theme::scaled_px(18.))
            .rounded(theme::R_FULL)
            .border_1()
            .border_color(if is_default {
                theme::signal()
            } else {
                theme::line_strong()
            })
            .bg(theme::surface())
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .child(crate::assets::tinted(
                Icon::Folder,
                theme::scaled_px(10.),
                theme::text_muted(),
            ))
            .on_click(move |_: &ClickEvent, _, cx| {
                let g = reset_group.clone();
                set(cx, move |st| st.set_favorite_group_color(&g, None));
            }),
    );
    for (ci, &rgb) in theme::FOLDER_COLOR_PRESETS.iter().enumerate() {
        let g = group_name.to_owned();
        let active = current == Some(rgb);
        row = row.child(
            div()
                .id(SharedString::from(format!("fav-grp-col-{ci}")))
                .size(theme::scaled_px(18.))
                .rounded(theme::R_FULL)
                .bg(theme::folder_swatch(rgb))
                .border_2()
                .border_color(if active {
                    theme::text()
                } else {
                    theme::clear()
                })
                .cursor_pointer()
                .on_click(move |_: &ClickEvent, _, cx| {
                    let g = g.clone();
                    set(cx, move |st| st.set_favorite_group_color(&g, Some(rgb)));
                }),
        );
    }
    row.into_any_element()
}

#[expect(
    clippy::too_many_lines,
    reason = "add-favorite card holds path input, optional display name input, and submit handler"
)]
fn draw_add_favorite_card(
    panel: &SettingsPanel,
    window: &Window,
    cx: &mut Context<SettingsPanel>,
) -> AnyElement {
    let path_focused = panel
        .favorites
        .add_path_input
        .focus_handle(cx)
        .is_focused(window);
    let name_focused = panel
        .favorites
        .add_name_input
        .focus_handle(cx)
        .is_focused(window);
    let panel_entity = cx.entity();

    let body = div()
        .w_full()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(theme::s_8())
        .child(
            div()
                .flex_1()
                .min_w(theme::scaled_px(240.))
                .h(theme::scaled_px(28.))
                .px(theme::s_8())
                .rounded(theme::r_4())
                .bg(theme::surface())
                .border_1()
                .border_color(if path_focused {
                    theme::signal_line()
                } else {
                    theme::line_strong()
                })
                .flex()
                .items_center()
                .child(panel.favorites.add_path_input.clone()),
        )
        .child(
            div()
                .w(theme::scaled_px(160.))
                .h(theme::scaled_px(28.))
                .px(theme::s_8())
                .rounded(theme::r_4())
                .bg(theme::surface())
                .border_1()
                .border_color(if name_focused {
                    theme::signal_line()
                } else {
                    theme::line_strong()
                })
                .flex()
                .items_center()
                .child(panel.favorites.add_name_input.clone()),
        )
        .child(text_button(
            "fav-mgr-add-btn",
            t!("favorites_mgr.add_button"),
            move |_: &ClickEvent, _, cx| {
                let (raw_path, custom_name, scope) = panel_entity.read_with(cx, |this, cx| {
                    (
                        this.favorites
                            .add_path_input
                            .read(cx)
                            .text()
                            .trim()
                            .to_owned(),
                        this.favorites
                            .add_name_input
                            .read(cx)
                            .text()
                            .trim()
                            .to_owned(),
                        this.favorites.scope.clone(),
                    )
                });
                if raw_path.is_empty() {
                    return;
                }
                let path = PathBuf::from(&raw_path);
                let default_name = default_folder_label(&path);
                let target = match scope {
                    FavScope::Tiles => FavDest::Tiles,
                    FavScope::Group(name) => FavDest::Group(name),
                    FavScope::All | FavScope::List => FavDest::List,
                };
                set(cx, move |st| {
                    move_favorite(st, &path, &target);
                    if !custom_name.is_empty() {
                        st.rename_favorite(&path, &custom_name, &default_name);
                    }
                });
                panel_entity.update(cx, |this, cx| {
                    this.favorites
                        .add_path_input
                        .update(cx, |inp, cx| inp.set_text("", cx));
                    this.favorites
                        .add_name_input
                        .update(cx, |inp, cx| inp.set_text("", cx));
                    cx.notify();
                });
            },
        ));

    wrapping_card(
        "favorites-mgr-add",
        Icon::FolderPlus,
        t!("favorites_mgr.add_heading"),
        Some(t!("favorites_mgr.add_desc")),
        body.into_any_element(),
    )
}

fn small_action_btn(
    id: (&'static str, usize),
    icon: Icon,
    label: String,
    enabled: bool,
    on_click: impl Fn(&mut App) + 'static,
) -> AnyElement {
    div()
        .id(id)
        .a11y_button(label)
        .key_stop()
        .size(px(26.))
        .rounded(theme::r_4())
        .flex()
        .items_center()
        .justify_center()
        .when(enabled, |d| {
            d.cursor_pointer()
                .hover(|s| s.bg(theme::wash()))
                .on_click(move |_: &ClickEvent, _, cx| on_click(cx))
        })
        .when(!enabled, |d| d.opacity(0.35))
        .child(crate::assets::tinted(
            icon,
            theme::icon_sm(),
            theme::text_subtle(),
        ))
        .into_any_element()
}

fn default_folder_label(path: &Path) -> String {
    path.file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .map_or_else(|| path.display().to_string(), str::to_owned)
}

fn remove_favorite_everywhere(st: &mut Settings, path: &Path) {
    if let Some(tiles) = st.favorites.as_mut() {
        tiles.retain(|p| !iris_core::path::same(p, path));
    }
    st.pinned.retain(|p| !iris_core::path::same(p, path));
    for g in &mut st.favorite_groups {
        g.folders.retain(|p| !iris_core::path::same(p, path));
    }
    st.favorite_names.remove(&crate::place_names::key(path));
}

fn move_favorite(st: &mut Settings, path: &Path, dest: &FavDest) {
    if let Some(tiles) = st.favorites.as_mut() {
        tiles.retain(|p| !iris_core::path::same(p, path));
    }
    st.pinned.retain(|p| !iris_core::path::same(p, path));
    for g in &mut st.favorite_groups {
        g.folders.retain(|p| !iris_core::path::same(p, path));
    }
    match dest {
        FavDest::Tiles => {
            let tiles = st.favorites.get_or_insert_with(Vec::new);
            tiles.push(path.to_path_buf());
        }
        FavDest::List => st.pinned.push(path.to_path_buf()),
        FavDest::Group(name) => {
            if let Some(g) = st
                .favorite_groups
                .iter_mut()
                .find(|g| g.name.eq_ignore_ascii_case(name))
            {
                g.folders.push(path.to_path_buf());
            } else {
                st.favorite_groups.push(FavoriteGroup {
                    name: name.clone(),
                    folders: vec![path.to_path_buf()],
                    color: None,
                });
            }
        }
    }
}

fn favorite_list<'a>(st: &'a mut Settings, dest: &FavDest) -> Option<&'a mut Vec<PathBuf>> {
    match dest {
        FavDest::Tiles => st.favorites.as_mut(),
        FavDest::List => Some(&mut st.pinned),
        FavDest::Group(name) => st
            .favorite_groups
            .iter_mut()
            .find(|g| g.name.eq_ignore_ascii_case(name))
            .map(|g| &mut g.folders),
    }
}

fn reorder_favorite(st: &mut Settings, dest: &FavDest, ix: usize, delta: isize) {
    let Some(list) = favorite_list(st, dest) else {
        return;
    };
    let Ok(target) = usize::try_from(ix.cast_signed() + delta) else {
        return;
    };
    if ix < list.len() && target < list.len() {
        list.swap(ix, target);
    }
}

fn rename_group(st: &mut Settings, old: &str, new: &str) {
    if old.eq_ignore_ascii_case(new)
        || st
            .favorite_groups
            .iter()
            .any(|g| g.name.eq_ignore_ascii_case(new))
    {
        return;
    }
    if let Some(g) = st
        .favorite_groups
        .iter_mut()
        .find(|g| g.name.eq_ignore_ascii_case(old))
    {
        new.clone_into(&mut g.name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dragged_favorite_moves_both_ways_and_between_groups() {
        let mut st = Settings::default();
        let a = PathBuf::from(r"C:\a");
        let b = PathBuf::from(r"C:\b");
        let c = PathBuf::from(r"C:\c");
        st.pinned = vec![a.clone(), b.clone(), c.clone()];
        place_favorite(&mut st, &a, &FavDest::List, 2);
        assert_eq!(st.pinned, [b.clone(), c.clone(), a.clone()]);
        place_favorite(&mut st, &a, &FavDest::List, 0);
        assert_eq!(st.pinned, [a.clone(), b.clone(), c.clone()]);
        let group = FavDest::Group("Work".to_owned());
        place_favorite(&mut st, &a, &group, 0);
        place_favorite(&mut st, &c, &group, 0);
        assert_eq!(st.pinned, [b]);
        assert_eq!(*favorite_list(&mut st, &group).unwrap(), [c, a]);
    }
}
