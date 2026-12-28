//! The folder trees under This PC, Network and the favorites list: their rows, the
//! subfolders listed on a background thread, and the tree following the current folder
//! (#241).

mod probes;
use probes::{Hint, Probes};

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{
    AnimationExt, AnyElement, App, ClickEvent, Context, MouseButton, MouseDownEvent, Pixels,
    SharedString, div, prelude::*, relative, svg,
};
use iris_core::filetype::FileKind;
use rust_i18n::t;

use super::sections::{section_id, section_rule};
use super::{FileDropTarget as _, Sidebar, SidebarAction, SidebarEvent, display_name, known_icon};
use crate::a11y::A11yExt as _;
use crate::assets::Icon;
use crate::components::{IconButton, IconButtonSize};
use crate::explorer::drop_policy::Role;
use crate::explorer::{DropPlace, kind_icon};
use crate::place_names::share_label;
use crate::settings::{SettingsStore, SidebarSection};
use crate::shell::{KnownFolder, Place, PlaceKind};
use crate::theme;
use crate::workspace::sidebar_keys::{Expand, NavRow};
use crate::workspace::{Tooltip, TooltipBelowExt as _, Workspace};

/// One tree indent level.
fn tree_indent() -> gpui::Pixels {
    crate::theme::scaled_px(16.)
}
/// Drive usage bar: thin, under the label, inside the row (the row keeps its height).
fn usage_bar_h() -> gpui::Pixels {
    crate::theme::scaled_px(3.)
}

/// Free space shown on a drive row: the text on the right and the used share for the bar.
pub(super) struct DriveSpace {
    free: String,
    used: f32,
    /// Free and total bytes, for the row's tooltip.
    bytes: (u64, u64),
}
/// Bound the number of rows materialized per expanded node, without dropping folders.
const TREE_PAGE: usize = 200;

/// Subfolders of a tree node; `None` while listing.
type TreeChildren = Option<Rc<TreeNames>>;

// Share names with the listing. Only the currently displayed page owns paths.
pub(crate) struct TreeNames {
    names: Vec<Arc<str>>,
    page: std::cell::RefCell<Option<(usize, Rc<[PathBuf]>)>>,
}
impl TreeNames {
    fn len(&self) -> usize {
        self.names.len()
    }
    fn is_empty(&self) -> bool {
        self.names.is_empty()
    }
    fn index(&self, next: &Path) -> Option<usize> {
        let name = next.file_name()?.to_str()?;
        self.names.iter().position(|n| n.as_ref() == name)
    }
    fn page(&self, dir: &Path, index: usize) -> Rc<[PathBuf]> {
        let mut slot = self.page.borrow_mut();
        if let Some((current, paths)) = &*slot
            && *current == index
        {
            return Rc::clone(paths);
        }
        let paths: Rc<[PathBuf]> = self
            .names
            .iter()
            .skip(index * TREE_PAGE)
            .take(TREE_PAGE)
            .map(|name| iris_core::remote::canonical(dir.join(&**name)))
            .collect();
        *slot = Some((index, Rc::clone(&paths)));
        paths
    }
    fn retained_bytes(&self) -> usize {
        self.names.capacity() * std::mem::size_of::<Arc<str>>()
            + self
                .names
                .iter()
                .map(|s| s.len() + 2 * std::mem::size_of::<usize>())
                .sum::<usize>()
    }
}

#[derive(Clone, Copy, Default)]
enum Reveal {
    #[default]
    Idle,
    Waiting,
    Running {
        start: std::time::Instant,
        grow: bool,
    },
}

pub(super) struct TreeParent<'a> {
    key: &'a SharedString,
    reveal: Option<(f32, bool)>,
}

/// Snapshot of the folder just collapsed so rows below it glide smoothly upward (or, if it was
/// the last row, a zero-height overlay fades out cleanly) with zero layout reflow.
struct TreeCollapsed {
    path: PathBuf,
    favorite: bool,
    serial: u64,
    removed: usize,
    tail: Vec<PathBuf>,
}

/// What the file list hides, read from the settings: the hidden attribute and dot names unless
/// "Show hidden items" is on, and protected system items unless they are shown. The tree lists
/// by the same function ([`iris_core::Entry::concealed_with`]), so it follows the setting (#1570).
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Hiding {
    show_hidden: bool,
    dot_hidden: bool,
    show_protected: bool,
}

impl Hiding {
    fn of(settings: &crate::settings::Settings) -> Self {
        Self {
            show_hidden: settings.show_hidden,
            dot_hidden: settings.hide_dotfiles,
            show_protected: settings.show_protected,
        }
    }

    fn conceals(self, entry: &iris_core::Entry) -> bool {
        entry.concealed_with(self.show_hidden, self.dot_hidden, self.show_protected)
    }
}

/// The sidebar's folder trees: which folders are open under the favorites list and under This
/// PC and Network, the subfolders listed so far, and the node just toggled. Only this module
/// reads or changes it; tests read it through its methods.
#[derive(Default)]
pub(crate) struct Tree {
    pages: std::collections::HashMap<PathBuf, usize>,
    /// Folders open under This PC and Network.
    open: HashSet<PathBuf>,
    /// The folders opened under the favorites list (#424): the same folder under This PC opens on
    /// its own, and following the current folder never touches these.
    fav_open: HashSet<PathBuf>,
    /// The node just expanded or collapsed: its chevron turns and its children animate.
    cue: (Option<PathBuf>, crate::motion::Cue),
    // Start once the children can actually be drawn, independently of the chevron.
    reveal: std::cell::Cell<Reveal>,
    /// `cue` is a row under the favorites list, not the same folder under This PC.
    cue_fav: bool,
    /// The folder most recently collapsed, for its zero-reflow upward glide animation.
    collapsed: Option<TreeCollapsed>,
    /// Index in the places list right after the collapsed folder row (recorded during render).
    collapse_after: std::cell::Cell<Option<usize>>,
    children: std::collections::HashMap<PathBuf, TreeChildren>,
    reading: std::collections::HashMap<PathBuf, Arc<AtomicBool>>,
    probes: Probes,
    /// The hiding rules the lists above were made under.
    hiding: Hiding,
}

impl Tree {
    fn rehide(&mut self, now: Hiding) -> Option<Vec<PathBuf>> {
        if self.hiding == now {
            return None;
        }
        self.hiding = now;
        for (_, cancel) in self.reading.drain() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.probes.cancel();
        self.probes.hints.clear();
        let open: Vec<PathBuf> = self.open.union(&self.fav_open).cloned().collect();
        self.children
            .retain(|path, _| self.open.contains(path) || self.fav_open.contains(path));
        Some(open)
    }

    /// `from` is named `to` now: what is open, listed or known to have no subfolders there, it and
    /// what is under it, is so under the new name.
    fn renamed(&mut self, from: &Path, to: &Path) {
        let now = |path: &Path| {
            let rest = path.strip_prefix(from).ok()?;
            Some(if rest.as_os_str().is_empty() {
                to.to_path_buf()
            } else {
                iris_core::remote::canonical(to.join(rest))
            })
        };
        if from == to {
            return;
        }
        self.probes.renamed(from, now);
        for paths in [&mut self.open, &mut self.fav_open] {
            let moved: Vec<PathBuf> = paths.iter().filter_map(|p| now(p)).collect();
            paths.retain(|p| !p.starts_with(from));
            paths.extend(moved);
        }
        let moved: Vec<(PathBuf, TreeChildren)> = self
            .children
            .iter()
            .filter_map(|(dir, listed)| {
                let dir = now(dir)?;
                let children = listed.clone();
                if let Some(list) = &children {
                    list.page.borrow_mut().take();
                }
                Some((dir, children))
            })
            .collect();
        self.children.retain(|p, _| !p.starts_with(from));
        self.children.extend(moved);
    }

    /// The folders open in the tree under the favorites list (`favorite`) or under This PC and
    /// Network (#424).
    const fn open_in(&self, favorite: bool) -> &HashSet<PathBuf> {
        if favorite { &self.fav_open } else { &self.open }
    }

    /// Whether `path` is open in the tree under the favorites list (`favorite`) or under This PC.
    pub(crate) fn is_open(&self, path: &Path, favorite: bool) -> bool {
        self.open_in(favorite).contains(path)
    }

    /// The subfolders listed for `path`: `None` if it was never listed, `Some(None)` while it is.
    pub(crate) fn children(&self, path: &Path) -> Option<&TreeChildren> {
        self.children.get(path)
    }

    /// The row's cue, if `path` in the tree under the favorites (`favorite`) or This PC was just
    /// toggled.
    fn cue_of(&self, path: &Path, favorite: bool) -> Option<&crate::motion::Cue> {
        (self.cue.0.as_deref() == Some(path) && self.cue_fav == favorite).then_some(&self.cue.1)
    }

    /// Resets per-frame collapse tracking before the sidebar draws its places list.
    pub(super) fn begin_frame(&self) {
        self.collapse_after.set(None);
    }

    /// Opens or closes `path` in the tree under the favorites (`favorite`) or This PC, and cues
    /// its row. Returns whether it is open now; then it is marked as being listed, keeping what
    /// was listed before.
    fn toggle(&mut self, path: &Path, favorite: bool) -> bool {
        self.cue.0 = Some(path.to_path_buf());
        self.cue_fav = favorite;
        self.cue.1.fire();
        self.reveal.set(Reveal::Idle);
        let open = if favorite {
            &mut self.fav_open
        } else {
            &mut self.open
        };
        if open.remove(path) {
            let tail =
                self.children
                    .get(path)
                    .and_then(Option::as_ref)
                    .map_or((1, Vec::new()), |list| {
                        let page = self.pages.get(path).copied().unwrap_or_default();
                        let paths = list.page(path, page);
                        (paths.len().max(1), paths.iter().take(4).cloned().collect())
                    });
            self.pages.retain(|dir, _| !dir.starts_with(path));
            self.probes.cancel();
            // Do not preserve expanded state of any descendant folders under the collapsed folder.
            open.retain(|p| !is_descendant_of(p, path));
            self.children.retain(|dir, children| {
                children
                    .as_ref()
                    .is_some_and(|v| v.len() <= TREE_PAGE && v.retained_bytes() <= 16 * 1024)
                    || !dir.starts_with(path)
                    || self.open.contains(dir)
                    || self.fav_open.contains(dir)
            });
            self.reading.retain(|dir, cancel| {
                let keep = !dir.starts_with(path)
                    || self.open.contains(dir)
                    || self.fav_open.contains(dir);
                if !keep {
                    cancel.store(true, Ordering::Relaxed);
                }
                keep
            });
            let (removed, tail) = tail;
            self.collapsed = Some(TreeCollapsed {
                path: path.to_path_buf(),
                favorite,
                serial: self.cue.1.serial(),
                removed,
                tail,
            });
            return false;
        }
        self.collapsed = None;
        if crate::motion::enabled() {
            self.reveal.set(Reveal::Waiting);
        }
        open.insert(path.to_path_buf());
        // Relisted on every expand since the folder may have changed; the old result shows
        // meanwhile.
        self.children.entry(path.to_path_buf()).or_insert(None);
        true
    }

    /// Opens `dir` under This PC for following the current folder; whether it was closed.
    fn follow_open(&mut self, dir: &Path) -> bool {
        self.open.insert(dir.to_path_buf())
    }

    /// Whether `dir` must be listed to show `next` under it; if so it is marked as being listed.
    /// Listed before with `next` there, nothing needs reading.
    fn wants_listing(&mut self, dir: &Path, next: &Path) -> bool {
        let at = self
            .children
            .get(dir)
            .and_then(Option::as_ref)
            .and_then(|list| list.index(next));
        if let Some(index) = at {
            self.pages.insert(dir.to_path_buf(), index / TREE_PAGE);
        }
        let listed = at.is_some();
        if !listed {
            self.children.entry(dir.to_path_buf()).or_insert(None);
        }
        !listed
    }

    /// A new listing replaces evidence from the previous contents and hiding rules.
    fn listed(&mut self, dir: PathBuf, dirs: Vec<Arc<str>>) {
        const TREE_CHILDREN_CAP: usize = 512;
        self.probes.cancel();
        if dirs.is_empty() {
            self.open.remove(&dir);
            self.fav_open.remove(&dir);
        }
        self.probes.remember(
            dir.clone(),
            if dirs.is_empty() {
                Hint::Empty
            } else {
                Hint::Branch
            },
        );
        self.probes
            .hints
            .retain(|child, _| child.parent() != Some(dir.as_path()));
        // toggle and follow insert a placeholder before the answer arrives.
        if self.children.len() >= TREE_CHILDREN_CAP {
            let open = &self.open;
            let fav_open = &self.fav_open;
            self.children
                .retain(|p, _| open.contains(p) || fav_open.contains(p));
        }
        if self.children.len() >= TREE_CHILDREN_CAP
            && !self.open.contains(&dir)
            && !self.fav_open.contains(&dir)
        {
            return;
        }
        // A background refresh must not restart either animation.
        let children = TreeNames {
            names: dirs,
            page: std::cell::RefCell::default(),
        };
        if !self.open.contains(&dir)
            && !self.fav_open.contains(&dir)
            && (children.len() > TREE_PAGE || children.retained_bytes() > 16 * 1024)
        {
            self.children.remove(&dir);
            return;
        }
        self.children.insert(dir, Some(Rc::new(children)));
    }
}

impl Sidebar {
    /// The whole `label` for the tooltip of a row that cuts it off (#1672), `None` for a name
    /// that fits. `indent`: how far the row is indented. Measured as the tiles' names are, in the
    /// width the places list had last frame, so it costs one line's measure per row, not a layout.
    fn cut_off_tip(&self, label: &str, indent: Pixels, cx: &App) -> Option<SharedString> {
        let width = if self.props.vertical {
            self.props.fusion_width
        } else {
            theme::sidebar_full_width()
        };
        let room = width - indent - theme::scaled_px(72.);
        cx.text_system()
            .line_wrapper(theme::ui_font_at(gpui::FontWeight::NORMAL), theme::fs_14())
            .should_truncate_line(label, room, "", gpui::TruncateFrom::End)
            .map(|_| SharedString::from(label.to_owned()))
    }

    /// Expands or collapses a folder of the tree under the favorites (`favorite`) or under This
    /// PC. Returns whether it opened without its subfolders listed yet.
    pub(super) fn toggle_folder(&mut self, path: &Path, favorite: bool) -> bool {
        self.tree.toggle(path, favorite)
    }

    /// Opens the tree under This PC down to `here` without closing earlier branches. `mapped` says mapped drives are listed under This PC (Network is
    /// hidden); `off` that following is off, or This PC is collapsed or hidden. Returns the
    /// folders on the way still to be listed, in order, or `None` when nothing changed: following
    /// is off, `here` was followed already with as many places, or it is a favorite shown as it
    /// is (#424).
    pub(super) fn follow(
        &mut self,
        here: PathBuf,
        places: &[Place],
        mapped: bool,
        off: bool,
    ) -> Option<Vec<PathBuf>> {
        // Followed again when This PC's places change too: they load after the first frame.
        let key = (here.clone(), this_pc_count(places, mapped));
        // Turned off (#299), the tree is the user's alone.
        if off || self.followed.as_ref() == Some(&key) {
            return None;
        }
        // A favorite that is the current folder is selected as it is: nothing opens for it
        // (#424). The folder isn't marked as followed, so unpinning it follows it.
        if self.fav_here.get() {
            return None;
        }
        self.followed = Some(key);
        if let Some(cancel) = self.follow_cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        let chain = follow_chain(places, &here, mapped);
        let mut to_list = Vec::new();
        for (ix, dir) in chain.iter().enumerate() {
            self.tree.follow_open(dir);
            let next = chain.get(ix + 1).unwrap_or(&here);
            if self.tree.wants_listing(dir, next) {
                to_list.push(dir.clone());
            }
        }
        // The sidebar scrolls to the folder's row under This PC, in a favorite or not (#424):
        // following never opens a favorite's own row, so this is where the folder is.
        self.reveal.set(to_list.is_empty());
        Some(to_list)
    }

    /// An expandable folder; renders subfolders recursively when open. `favorite`: the row is a
    /// favorite's (in the list under the tiles), so its menu and "Rename" are the favorite's.
    #[expect(
        clippy::too_many_arguments,
        clippy::too_many_lines,
        reason = "a tree row needs its place, depth and state, and draws its children"
    )]
    pub(super) fn render_tree(
        &self,
        path: &Path,
        label: String,
        space: Option<DriveSpace>,
        icon: Option<Icon>,
        depth: usize,
        parent: Option<&TreeParent<'_>>,
        current: Option<&Path>,
        favorite: bool,
        row_offset: usize,
        out: &mut Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) {
        let locked_drive = icon == Some(Icon::Lock);
        let expanded = !favorite && !locked_drive && self.tree.is_open(path, favorite);
        // Just toggled: animate the chevron and the rows that appear.
        let cue = self
            .tree
            .cue_of(path, favorite)
            .filter(|cue| cue.live_at(std::time::Instant::now()))
            .map(crate::motion::Cue::serial);
        // A favorite that is the current folder is the selected row, not its twin under This PC.
        let here = current == Some(path) && (favorite || !self.fav_here.get());
        if here {
            // Where the current folder's row is, for scrolling it into view (#241).
            self.here_row.set(Some(out.len()));
        }
        // Shared, not borrowed: the rows under it are drawn with the window's context.
        let children = self.tree.children(path).cloned();
        // Never contact a saved location or a drive merely to draw its root.
        // Under an expanded location only confirmed branches get an arrow.
        let hint = self.tree.probes.hints.get(path).copied();
        let nested = depth != 0 && !favorite && !locked_drive && !expanded;
        let check = nested && hint.is_none();
        let leaf = favorite
            || locked_drive
            || if nested {
                hint != Some(Hint::Branch)
            } else {
                !expanded && matches!(&children,Some(Some(list)) if list.is_empty())
            };
        // An expanded folder can draw hundreds of rows on every frame: the row's handlers share
        // one copy of its path, and copy it again only when they fire.
        let shared: Rc<Path> = Rc::from(path);
        let open = Rc::clone(&shared);
        let tab_path = Rc::clone(&shared);
        let menu_path = Rc::clone(&shared);
        let renaming = if favorite && depth == 0 {
            self.favorite_rename_box(path)
        } else {
            self.place_rename_box(path)
        };
        let show_path = favorite && renaming.is_none();
        // A drive: what the number on the right is, as File Explorer's navigation pane tells.
        let space_tip = space.as_ref().map(|s| s.bytes);
        let indent = tree_indent() * depth as f32;
        // A name the row cuts off shows whole on hover (#1672); a drive's row has its space there,
        // and a name being typed is covered by the box.
        let cut_tip = if !show_path && space.is_none() && renaming.is_none() {
            self.cut_off_tip(&label, indent, cx)
        } else {
            None
        };
        let side = if favorite { "f" } else { "" };
        let key = SharedString::from(format!("{side}tree-{depth}-{}", path.display()));
        if !here
            && let Some(current) = current
            && current.starts_with(path)
        {
            // F6 lands here when the current folder's own row isn't shown.
            self.keys.note_ancestor(path.components().count(), &key);
        }
        let scroll_row = row_offset + out.len();
        let place_icon = icon.unwrap_or(Icon::Folder);
        let system_icon =
            if depth == 0 || crate::media::visible_scroll_row(&self.places_scroll, scroll_row) {
                self.window_place_icon(path, place_icon, theme::icon(), cx)
            } else {
                self.cached_window_place_icon(path, place_icon, theme::icon(), cx)
            };
        let row = div()
                .id(key.clone())
                .a11y_lazy(gpui::Role::TreeItem, || label.clone())
                .debug_selector(|| format!("sidebar {label}"))
                // Nesting level, from 0 as AccessKit counts it (UI Automation gets it plus one);
                // "selected" only on the current row.
                .aria_level(depth)
                // Rows are drawn one after another; each is read as under its parent's row.
                .a11y_tree_row(expanded.then_some(&key), parent.map(|p| p.key))
                .when(here, |d| d.aria_selected(true))
                .when(!leaf, |d| d.aria_expanded(expanded))
                .relative()
                .h(if favorite { super::favorites::favorite_row_height() } else { theme::h_row_side() })
                .when_some(parent.and_then(|p| p.reveal), |d, (t, grow)| {
                    d.opacity(0.4 + 0.6 * t)
                        .when(grow, |d| d.h(theme::h_row_side() * t)
                            .mb(-theme::s_2() * (1. - t)).overflow_hidden())
                })
                .flex()
                .flex_none()
                .items_center()
                .gap(theme::s_4())
                .pl(indent + theme::s_4())
                .pr(theme::s_8())
                .rounded(theme::r_8())
                .cursor_pointer()
                // Current location: neutral wash, drawn by the row once its highlight has
                // travelled here (#605).
                .when(here, |d| {
                    let glide = &self.places_glide;
                    d.when(!glide.moving(), |d| d.bg(theme::signal_wash()))
                        .child(glide.mark(row_look()))
                })
                .when(!here, |d| d.hover(|s| s.bg(theme::sidebar_hover())))
                .when(leaf,|d|d.child(div().size(theme::s_20()).flex_none()
                    .when(check, |slot|slot.child(self.tree.probes.marker(Rc::clone(&shared),cx)))))
                .when(!leaf, |d| {
                    d.child(Self::tree_chevron(
                        Rc::clone(&shared), depth, favorite, expanded, cue, cx,
                    ))
                })
                .child(if let Some(glyph)=crate::prefs::favorite_icon(path) { crate::assets::tinted(glyph,theme::icon(),theme::signal()) }else if let Some(rgb) = crate::prefs::favorite_color(path) {
                    crate::explorer::colored_folder_icon(rgb, theme::icon())
                } else {
                    system_icon.map_or_else(
                        || match icon {
                            Some(icon) => {
                                crate::assets::tinted(icon, theme::icon(), theme::text_muted())
                            }
                            None => kind_icon(FileKind::Folder, theme::icon()),
                        },
                        |image| {
                            #[cfg(test)]
                            self.rendered_place_icons
                                .borrow_mut()
                                .insert(path.to_path_buf());
                            crate::media::icon_element(image, theme::icon())
                        },
                    )
                })
                .child(match renaming {
                    Some(input) => crate::place_names::rename_box(input),
                    None => tree_label(label, space).into_any_element(),
                })
                // A favorite's own row takes drops where it is drawn in the list
                // (`Self::pin_list_row`), which knows its place there.
                .when(!(favorite && depth == 0), |d| {
                    let place = DropPlace::folder(
                        Rc::clone(&shared),
                        Role::Tree { children: !leaf },
                        crate::spring::Target::Workspace(self.workspace.clone()),
                    )
                    .key(key.clone())
                    .favorites_tree(favorite);
                    d.with_file_drop(place, cx)
                })
                .on_click(cx.listener(move |_, e: &ClickEvent, _, cx| {
                    // Like File Explorer's navigation pane: the first click opens the folder,
                    // a double-click also expands or collapses it (#242). The clicks after the
                    // first don't open it again (that would reload it).
                    match e.click_count() {
                        0 | 1 => cx.emit(SidebarEvent::Open {
                            path: open.to_path_buf(),
                            modifiers: e.modifiers(),
                        }),
                        2 if !leaf && !e.modifiers().control => {
                            cx.emit(SidebarEvent::ToggleFolder {
                                path: open.to_path_buf(),
                                favorite,
                            });
                        }
                        _ => {}
                    }
                }))
                .on_mouse_down(
                    MouseButton::Middle,
                    cx.listener(move |_, e: &MouseDownEvent, _, cx| {
                        cx.emit(SidebarEvent::OpenMiddle {
                            path: tab_path.to_path_buf(),
                            modifiers: e.modifiers,
                        });
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |_, e: &MouseDownEvent, _, cx| {
                        // Taken here, as opening the menu took it: the press is this row's.
                        cx.stop_propagation();
                        cx.emit(SidebarEvent::FolderMenu {
                            path: menu_path.to_path_buf(),
                            depth,
                            favorite,
                            position: e.position,
                        });
                    }),
                )
                .when(show_path, |d| {
                    d.tooltip(crate::workspace::tooltip(path.display().to_string()))
                })
                .when_some(space_tip, |d, (free, total)| {
                    d.tooltip(move |window, cx| {
                        let text = t!(
                            "home.space",
                            free = iris_core::format::format_size(free),
                            total = iris_core::format::format_size(total)
                        );
                        Tooltip::view(text.into_owned(), window, cx)
                    })
                })
                .when_some(cut_tip, |d, tip| d.tooltip(crate::workspace::tooltip(tip)));
        // Only made while the keyboard is in the sidebar or a screen reader is attached.
        let at = shared;
        let row_menu = Rc::clone(&at);
        let row = self.nav_row(
            row,
            key.clone(),
            here,
            move || {
                let open = Rc::clone(&at);
                NavRow {
                    depth: depth + 1,
                    expanded: (!leaf).then_some(expanded),
                    open: Rc::new(move |this, window, cx| {
                        this.open_clicked(
                            open.to_path_buf(),
                            gpui::Modifiers::default(),
                            window,
                            cx,
                        );
                    }),
                    expand: (!leaf).then(|| -> Expand {
                        Rc::new(move |this, want, cx| {
                            if this.sidebar.read(cx).tree.is_open(&at, favorite) != want {
                                this.toggle_expand(at.to_path_buf(), favorite, cx);
                            }
                        })
                    }),
                    menu: Some(Rc::new({
                        let path = Rc::clone(&row_menu);
                        move |this, cx| {
                            if favorite && depth == 0 {
                                this.favorite_menu(&path, cx)
                            } else {
                                this.tree_menu(&path, depth, cx)
                            }
                        }
                    })),
                }
            },
            self.workspace.clone(),
        );
        out.push(row.into_any_element());
        if !expanded {
            if self
                .tree
                .collapsed
                .as_ref()
                .is_some_and(|c| c.path.as_path() == path && c.favorite == favorite)
            {
                self.tree.collapse_after.set(Some(out.len()));
            }
            return;
        }
        let toggled = self.tree.cue_of(path, favorite);
        match children {
            Some(Some(list)) => {
                let parent = TreeParent {
                    key: &key,
                    reveal: toggled.and_then(|_| self.tree_reveal(list.len(), cx)),
                };
                let final_page = list.len().saturating_sub(1) / TREE_PAGE;
                let page = self
                    .tree
                    .pages
                    .get(path)
                    .copied()
                    .unwrap_or(0)
                    .min(final_page);
                let page_row = |at: usize, forward: bool, cx: &mut Context<Self>| {
                    let parent_path = path.to_path_buf();
                    let label = if forward {
                        t!("preview.next_page")
                    } else {
                        t!("preview.prev_page")
                    };
                    let target = if forward {
                        at + 1
                    } else {
                        at.saturating_sub(1)
                    };
                    div()
                        .id(gpui::SharedString::from(format!(
                            "tree-page-{favorite}-{forward}-{}",
                            path.display()
                        )))
                        .h(theme::h_row_side())
                        .pl(indent + tree_indent())
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .text_color(theme::text_subtle())
                        .child(format!("{label}  {}/{}", target + 1, final_page + 1))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.tree.pages.insert(parent_path.clone(), target);
                            cx.notify();
                        }))
                        .into_any_element()
                };
                if page > 0 {
                    out.push(page_row(page, false, cx));
                }
                for child in list.page(path, page).iter() {
                    self.render_tree(
                        child,
                        display_name(child),
                        None,
                        None,
                        depth + 1,
                        Some(&parent),
                        current,
                        favorite,
                        row_offset,
                        out,
                        cx,
                    );
                }
                if page < final_page {
                    out.push(page_row(page, true, cx));
                }
            }
            // Fast local listings finish during the reveal. Reserve a loading
            // row only for slower listings so it never flashes between frames.
            _ if toggled.and_then(crate::motion::Cue::progress).is_some() => {
                self.frame_wanted.set(true);
            }
            _ => out.push(loading_row(indent + tree_indent() + theme::s_32())),
        }
    }

    fn tree_reveal(&self, count: usize, cx: &App) -> Option<(f32, bool)> {
        let now = cx.background_executor().now();
        let (start, grow) = match self.tree.reveal.get() {
            Reveal::Idle => return None,
            Reveal::Waiting => {
                // Decide once. The vertical sidebar itself may grow during the
                // reveal. Switching from fade to resize halfway would snap it shut.
                let grow = (theme::h_row_side() + theme::s_2()) * count as f32
                    <= self.places_scroll.bounds().size.height;
                self.tree.reveal.set(Reveal::Running { start: now, grow });
                (now, grow)
            }
            Reveal::Running { start, grow } => (start, grow),
        };
        let elapsed = now.saturating_duration_since(start);
        let t = crate::motion::progress(elapsed, std::time::Duration::from_millis(180));
        if t >= 1. || count == 0 || cx.has_active_drag() {
            self.tree.reveal.set(Reveal::Idle);
            return None;
        }
        self.frame_wanted.set(true);
        Some((crate::motion::ease_out_soft(t), grow))
    }

    /// Smooth zero-reflow collapse motion for the folder just collapsed:
    /// - When rows follow it, they glide smoothly upward into place via one `with_animation`
    ///   wrapper (zero layout height change, zero double scroll-clamp jump at any scroll offset).
    /// - When it is the very last row, a zero-height overlay fades out its top few children.
    pub(super) fn apply_tree_collapse_motion(&self, items: &mut Vec<AnyElement>) {
        if !crate::motion::enabled() {
            return;
        }
        let Some(after_ix) = self.tree.collapse_after.get() else {
            return;
        };
        let Some(collapsed) = self.tree.collapsed.as_ref() else {
            return;
        };
        if after_ix < items.len() {
            let shift = (collapsed.removed as f32 * 8.).clamp(8., 28.);
            let below: Vec<AnyElement> = items.drain(after_ix..).collect();
            items.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(theme::s_2())
                    .children(below)
                    .with_animation(
                        ("tree-collapse-shift", collapsed.serial),
                        crate::motion::enter(),
                        move |el, t| el.top(gpui::px(shift * (1. - t))),
                    )
                    .into_any_element(),
            );
        } else if !collapsed.tail.is_empty() {
            let indent = tree_indent();
            let ghost_rows = collapsed.tail.iter().map(|child| {
                div()
                    .h(theme::h_row_side())
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(theme::s_4())
                    .pl(indent + theme::s_4())
                    .pr(theme::s_8())
                    .text_color(theme::text_muted())
                    .child(div().size(theme::s_20()).flex_none())
                    .child(kind_icon(FileKind::Folder, theme::icon()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .pl(theme::s_4())
                            .child(display_name(child)),
                    )
            });
            let ghost = div().flex().flex_col().children(ghost_rows).with_animation(
                ("tree-collapse-tail", collapsed.serial),
                crate::motion::exit(),
                |el, t| crate::motion::slide_out(el, t, 0., -crate::motion::NUDGE),
            );
            items.push(
                div()
                    .relative()
                    .h_0()
                    .w_full()
                    .child(div().absolute().top_0().left_0().right_0().child(ghost))
                    .into_any_element(),
            );
        }
    }

    /// Expand chevron: right when collapsed, down when expanded. `cue`: just toggled, so it turns.
    /// `path` is the row's own copy, shared with its other handlers.
    fn tree_chevron(
        path: Rc<Path>,
        depth: usize,
        favorite: bool,
        expanded: bool,
        cue: Option<u64>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let turn = move |t: f32| {
            gpui::Transformation::rotate(gpui::percentage(if expanded {
                0.25 * t
            } else {
                0.25 * (1. - t)
            }))
        };
        let glyph = svg()
            .path(Icon::ChevronRight.path())
            .size(theme::icon_sm())
            .text_color(theme::text_subtle());
        let glyph = match cue {
            Some(serial) => glyph
                .with_animation(
                    ("chev-turn", serial),
                    // A control changing state in place.
                    crate::motion::fast(),
                    move |s, t| s.with_transformation(turn(t)),
                )
                .into_any_element(),
            None => glyph.with_transformation(turn(1.)).into_any_element(),
        };
        let id = format!(
            "{}chev-{depth}-{}",
            if favorite { "f" } else { "" },
            path.display()
        );
        div()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id)
            .size(theme::s_20())
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .rounded(theme::r_4())
            .hover(|s| s.bg(theme::wash_strong()))
            .child(glyph)
            .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                cx.emit(SidebarEvent::ToggleFolder {
                    path: path.to_path_buf(),
                    favorite,
                });
            }))
    }

    /// This PC: user folders and all drives, all expandable (network drives go under Network).
    /// Drawn straight into the places, so the current folder's row knows its index there.
    pub(super) fn render_this_pc(
        &self,
        places: &[Place],
        current: Option<&Path>,
        mapped: bool,
        items: &mut Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) {
        self.here_row.set(None);
        let places = SettingsStore::global(cx)
            .read(cx)
            .settings
            .sidebar_places(places);
        for place in places.iter().filter(|p| in_this_pc(p.kind, mapped)) {
            self.render_device(place, current, items, cx);
        }
        // The tree just opened to the current folder: scroll its row into view if needed.
        if self.reveal.replace(false)
            && let Some(ix) = self.here_row.get()
        {
            self.places_scroll.scroll_to_item(ix);
            // Once it has scrolled: not leaving the tiles cut in half at the top.
            self.frame_wanted.set(true);
        }
    }

    /// Network section: header (with map drive button), network drives, and recently opened shares.
    /// Shares are not contacted until clicked.
    pub(super) fn render_network(
        &self,
        places: &[Place],
        current: Option<&Path>,
        collapsed: bool,
        out: &mut Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) {
        if !out.is_empty() {
            out.push(section_rule(section_id(SidebarSection::Network).0));
        }
        out.push(
            self.section_header(
                SidebarSection::Network,
                collapsed,
                vec![map_drive_button(cx).into_any_element()],
                cx,
            )
            .into_any_element(),
        );
        // Collapsed to its heading; adding a location stays one click away.
        if collapsed {
            return;
        }
        let start = out.len();
        for place in SettingsStore::global(cx)
            .read(cx)
            .settings
            .sidebar_places(places)
            .iter()
            .filter(|p| matches!(p.kind, PlaceKind::Drive { remote: true, .. }))
        {
            self.render_device(place, current, out, cx);
        }
        // Named first, with the names borrowed rather than copied on every frame: drawing the rows
        // needs `cx` to itself.
        let (shares, remotes) = {
            let settings = &SettingsStore::global(cx).read(cx).settings;
            let names = &settings.place_names;
            // Stored newest first (for eviction) but listed by name, so rows don't jump around as
            // shares are visited.
            let mut shares = settings.net_places.clone();
            shares.sort_by_cached_key(|s| iris_core::sort::NameKey::new(&s.to_string_lossy()));
            let shares: Vec<(PathBuf, String)> = shares
                .into_iter()
                .map(|share| {
                    let label = crate::place_names::shown_name(names, &share)
                        .unwrap_or_else(|| share_label(&share));
                    (share, label)
                })
                .collect();
            // Saved SFTP and WebDAV locations; not contacted until expanded or opened.
            let remotes: Vec<(PathBuf, String)> = settings
                .remote_places
                .iter()
                .map(|p| {
                    let label = crate::place_names::shown_name(names, &p.url)
                        .unwrap_or_else(|| remote_label(&p.url));
                    (p.url.clone(), label)
                })
                .collect();
            (shares, remotes)
        };
        for (share, label) in shares {
            self.render_tree(
                &share,
                label,
                None,
                Some(Icon::NetDrive),
                0,
                None,
                current,
                false,
                0,
                out,
                cx,
            );
        }
        for (url, label) in remotes {
            self.render_tree(
                &url,
                label,
                None,
                Some(Icon::NetDrive),
                0,
                None,
                current,
                false,
                0,
                out,
                cx,
            );
        }
        self.drop_in(SidebarSection::Network, out, start);
    }

    fn render_device(
        &self,
        place: &Place,
        current: Option<&Path>,
        out: &mut Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) {
        let (icon, space) = match place.kind {
            PlaceKind::Drive { space, .. } => (super::place_icon(place.kind), space),
            PlaceKind::Folder(kf) => (known_icon(kf), None),
            PlaceKind::Wsl => (Icon::Terminal, None),
            PlaceKind::Phone => (Icon::Phone, None),
            PlaceKind::Cloud => (Icon::Cloud, None),
        };
        // Drives get free space on the right and a thin usage bar under the label.
        let space = space.filter(|&(_, total)| total > 0).map(|(free, total)| {
            let used = 1. - free as f32 / total as f32;
            DriveSpace {
                free: iris_core::format::format_size(free),
                used: used.clamp(0., 1.),
                bytes: (free, total),
            }
        });
        let label = crate::place_names::place_label(
            &SettingsStore::global(cx).read(cx).settings.place_names,
            place,
        );
        self.render_tree(
            &place.path,
            label,
            space,
            Some(icon),
            0,
            None,
            current,
            false,
            0,
            out,
            cx,
        );
    }
}

fn snapshot_folders(
    entries: &[iris_core::Entry],
    ordered: bool,
    hiding: Hiding,
    cancel: &AtomicBool,
) -> Option<Vec<Arc<str>>> {
    let mut names = Vec::with_capacity(TREE_PAGE);
    let mut heap = std::collections::BinaryHeap::new();
    for entry in entries {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        if !entry.is_dir_like() || hiding.conceals(entry) {
            continue;
        }
        if ordered {
            names.push(Arc::clone(&entry.name));
        } else {
            keep_folder(&mut heap, entry);
        }
    }
    names.extend(heap.into_sorted_vec().into_iter().map(|(_, name)| name));
    Some(names)
}

fn keep_folder(
    names: &mut std::collections::BinaryHeap<(iris_core::sort::NameKey, Arc<str>)>,
    e: &iris_core::Entry,
) {
    let item = (
        iris_core::sort::NameKey::new(&e.shown_key()),
        Arc::clone(&e.name),
    );
    names.push(item);
}

/// Stream one level and sort on the existing keys. Visible rows are checked after layout.
fn list_subfolders(
    fs: &dyn iris_core::Fs,
    dir: &Path,
    hiding: Hiding,
    cancel: &AtomicBool,
) -> Option<Vec<Arc<str>>> {
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    // Keep only names and sort keys during enumeration. Rendering is paged.
    let mut names = std::collections::BinaryHeap::with_capacity(TREE_PAGE);
    let result = fs.scan_folders(dir, &mut |folder| {
        if let Some(e) = folder
            && !hiding.conceals(&e)
        {
            keep_folder(&mut names, &e);
        }
        !cancel.load(Ordering::Relaxed)
    });
    if cancel.load(Ordering::Relaxed) || result.is_err() {
        return None;
    }
    let dirs: Vec<_> = names
        .into_sorted_vec()
        .into_iter()
        .map(|(_, name)| name)
        .collect();
    Some(dirs)
}

/// The places listed under This PC. Network drives go under Network, unless Network is hidden
/// (`mapped`): then they stay in reach under This PC, as File Explorer lists them (#387).
const fn in_this_pc(kind: PlaceKind, mapped: bool) -> bool {
    match kind {
        PlaceKind::Drive { remote: true, .. } => mapped,
        _ => matches!(
            kind,
            PlaceKind::Folder(KnownFolder::Profile)
                | PlaceKind::Cloud
                | PlaceKind::Drive { remote: false, .. }
                | PlaceKind::Wsl
                | PlaceKind::Phone
        ),
    }
}

/// How many places This PC lists.
fn this_pc_count(places: &[Place], mapped: bool) -> usize {
    places.iter().filter(|p| in_this_pc(p.kind, mapped)).count()
}

/// The folders the tree opens to show `here` (#241): from the This PC root that holds it (the
/// innermost one, so the user folder wins over its drive) down to its parent. Empty when `here`
/// is a root itself or isn't under This PC.
fn follow_chain(places: &[Place], here: &Path, mapped: bool) -> Vec<PathBuf> {
    let Some(root) = places
        .iter()
        .filter(|p| in_this_pc(p.kind, mapped) && here.starts_with(&p.path))
        .map(|p| p.path.as_path())
        .max_by_key(|root| root.components().count())
    else {
        return Vec::new();
    };
    let mut chain: Vec<PathBuf> = here
        .ancestors()
        .skip(1)
        .take_while(|dir| dir.starts_with(root))
        .map(Path::to_path_buf)
        .collect();
    chain.reverse();
    chain
}

/// Sidebar label of a saved remote location: the folder and its server, or just the server.
fn remote_label(url: &Path) -> String {
    let Some(url) = iris_core::remote::RemoteUrl::from_path(url) else {
        return url.display().to_string();
    };
    match url.name() {
        Some(name) => t!(
            "sidebar.share_label",
            share = name,
            server = url.host_port()
        )
        .into_owned(),
        None => url.host_port(),
    }
}

/// What a place that can be renamed is called without a custom name: a mapped drive (its name
/// without the letter), a recently opened share or a saved remote location. `None` for the rest.
pub(in crate::workspace) fn place_default_name(
    settings: &crate::settings::Settings,
    places: &[Place],
    path: &Path,
) -> Option<String> {
    use crate::place_names::{drive_default_name, key};
    let same = |other: &Path| key(other) == key(path);
    if let Some(drive) = places
        .iter()
        .find(|p| matches!(p.kind, PlaceKind::Drive { remote: true, .. }) && same(&p.path))
    {
        return Some(drive_default_name(drive));
    }
    if settings.net_places.iter().any(|p| same(p)) {
        return Some(share_label(path));
    }
    settings
        .remote_places
        .iter()
        .any(|p| same(&p.url))
        .then(|| remote_label(path))
}

/// Button next to the Network header: opens Iris's "Add network location" dialog.
fn map_drive_button(cx: &mut Context<Sidebar>) -> impl IntoElement + use<> {
    IconButton::new(
        "map-network-drive",
        Icon::Plus,
        t!("sidebar.add_location").into_owned(),
    )
    .size(IconButtonSize::Compact)
    .icon_color(theme::text_subtle())
    .into_div()
    .on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
        cx.emit(SidebarEvent::Action(SidebarAction::MapDrive));
    }))
    .tooltip_below(t!("sidebar.add_location"))
}

/// Placeholder row while a tree node is listing its children.
fn loading_row(indent: Pixels) -> AnyElement {
    div()
        .flex_none()
        .h(theme::h_row_side())
        .flex()
        .items_center()
        .pl(indent)
        .text_size(theme::fs_12())
        .text_color(theme::text_subtle())
        .child(t!("info.loading").to_string())
        .into_any_element()
}

impl Workspace {
    /// The folder the sidebar marks as the current location. None while a page (Home, Settings...)
    /// covers the active tab: the folder under it isn't where the user is (#98).
    fn sidebar_here(&self, cx: &App) -> Option<PathBuf> {
        if self.page_shown() {
            return None;
        }
        self.active_view()
            .read(cx)
            .display_path()
            .map(Path::to_path_buf)
    }

    /// A drag rested on the tree row of `path` (`spring.rs`): it expands. Returns whether it was
    /// closed.
    pub(crate) fn spring_expand(
        &mut self,
        path: &Path,
        favorite: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.sidebar.read(cx).tree.is_open(path, favorite) {
            return false;
        }
        self.toggle_expand(path.to_path_buf(), favorite, cx);
        true
    }

    /// The drag that expanded the row of `path` ended without a drop: it closes again.
    pub(crate) fn spring_collapse(&mut self, path: &Path, favorite: bool, cx: &mut Context<Self>) {
        if self.sidebar.read(cx).tree.is_open(path, favorite) {
            self.toggle_expand(path.to_path_buf(), favorite, cx);
        }
    }

    /// Expands or collapses a folder of the tree under the favorites (`favorite`) or under This
    /// PC. Expanding lists subfolders on a background thread. Either way the folder is the user's
    /// now: following the current folder (#241) no longer closes it. The two trees open and
    /// close on their own, also for the same folder (#424).
    pub(super) fn toggle_expand(&mut self, path: PathBuf, favorite: bool, cx: &mut Context<Self>) {
        if !self
            .sidebar
            .update(cx, |s, _| s.toggle_folder(&path, favorite))
        {
            cx.notify();
            return;
        }
        self.list_tree_folder(path, true, cx);
    }

    pub(in crate::workspace) fn tree_folder_renamed(
        &mut self,
        from: &Path,
        to: &Path,
        cx: &mut Context<Self>,
    ) {
        self.sidebar.update(cx, |s, _| s.tree.renamed(from, to));
        if let Some(dir) = from.parent() {
            self.refresh_tree_folder(dir, cx);
        }
        if to.parent() != from.parent()
            && let Some(dir) = to.parent()
        {
            self.refresh_tree_folder(dir, cx);
        }
    }

    pub(in crate::workspace) fn refresh_tree_folder(&mut self, dir: &Path, cx: &mut Context<Self>) {
        let known = self.sidebar.update(cx, |s, cx| {
            s.tree.probes.cancel();
            if s.tree.probes.hints.remove(dir).is_some() {
                cx.notify();
            }
            s.tree.children.contains_key(dir)
        });
        if known {
            self.list_tree_folder(dir.to_owned(), false, cx);
        }
    }

    fn list_tree_folder(&mut self, path: PathBuf, reuse: bool, cx: &mut Context<Self>) {
        let fs = Arc::clone(&self.services.fs);
        let hiding = Hiding::of(&SettingsStore::global(cx).read(cx).settings);
        let (tx, rx) = flume::bounded(1);
        // Refreshes from operations may precede the watcher. Never serve those from a snapshot.
        if reuse && self.sidebar.read(cx).tree.reading.contains_key(&path) {
            return;
        }
        let snapshot = reuse
            .then(|| {
                self.active_view()
                    .read(cx)
                    .tree_snapshot(&path, hiding.show_hidden)
                    .map(|m| {
                        (
                            Arc::clone(&m.entries),
                            m.sorted_by == iris_core::SortSpec::default(),
                        )
                    })
            })
            .flatten();
        let dir = path.clone();
        let token = Arc::new(AtomicBool::new(false));
        let cancel = Arc::clone(&token);
        let spawned = std::thread::Builder::new()
            .name("tree".into())
            .spawn(move || {
                if !cancel.load(Ordering::Relaxed) {
                    let result = if let Some((entries, ordered)) = snapshot {
                        snapshot_folders(&entries, ordered, hiding, &cancel)
                    } else {
                        list_subfolders(fs.as_ref(), &dir, hiding, &cancel)
                    };
                    let _ = tx.send(result);
                }
            });
        if spawned.is_err() {
            return;
        }
        self.sidebar.update(cx, |s, _| {
            if let Some(previous) = s.tree.reading.insert(path.clone(), Arc::clone(&token)) {
                previous.store(true, Ordering::Relaxed);
            }
        });
        cx.spawn(async move |this, cx| {
            if let Ok(listing) = rx.recv_async().await {
                let _ = this.update(cx, |this, cx| {
                    if token.load(Ordering::Relaxed) {
                        return;
                    }
                    this.sidebar.update(cx, |s, _| s.tree.reading.remove(&path));
                    if let Some(dirs) = listing {
                        this.tree_listed(path, dirs, hiding, cx);
                    }
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::workspace) fn tree_rehide(&mut self, cx: &mut Context<Self>) {
        let hiding = Hiding::of(&SettingsStore::global(cx).read(cx).settings);
        let Some(open) = self.sidebar.update(cx, |s, _| s.tree.rehide(hiding)) else {
            return;
        };
        for dir in open {
            self.list_tree_folder(dir, false, cx);
        }
        cx.notify();
    }

    /// A folder's subfolders arrived from the background.
    fn tree_listed(
        &mut self,
        dir: PathBuf,
        dirs: Vec<Arc<str>>,
        hiding: Hiding,
        cx: &mut Context<Self>,
    ) {
        if Hiding::of(&SettingsStore::global(cx).read(cx).settings) != hiding {
            return;
        }
        self.sidebar.update(cx, |s, _| {
            if let Some((here, _)) = &s.followed
                && here.starts_with(&dir)
                && let Some(ix) = here
                    .strip_prefix(&dir)
                    .ok()
                    .and_then(|rel| rel.components().next())
                    .and_then(|c| c.as_os_str().to_str())
                    .and_then(|leaf| dirs.iter().position(|name| name.as_ref() == leaf))
            {
                s.tree.pages.insert(dir.clone(), ix / TREE_PAGE);
            }
            s.tree.listed(dir, dirs);
        });
        cx.notify();
    }

    /// Opens the tree under This PC down to `here`, the active pane's folder, and marks it there
    /// (#241). Folders opened for an earlier folder close again unless the new one needs them;
    /// folders the user opened stay. Only the folders on the way are listed, one after another on
    /// a background thread, and a newer folder stops an older listing.
    fn follow_tree(&mut self, here: Option<PathBuf>, cx: &mut Context<Self>) {
        let Some(here) = here else {
            // A page covers the folder: the tree stays as it is.
            return;
        };
        let places = Arc::clone(&self.active_view().read(cx).places);
        let settings = &SettingsStore::global(cx).read(cx).settings;
        let mapped = settings.is_hidden(SidebarSection::Network);
        let off = settings.is_collapsed(SidebarSection::ThisPc)
            || settings.is_hidden(SidebarSection::ThisPc)
            || !settings.sidebar_follow;
        let Some(to_list) = self
            .sidebar
            .update(cx, |s, _| s.follow(here, &places, mapped, off))
        else {
            return;
        };
        cx.notify();
        if to_list.is_empty() {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.sidebar
            .update(cx, |s, _| s.follow_cancel = Some(Arc::clone(&cancel)));
        let fs = Arc::clone(&self.services.fs);
        let hiding = Hiding::of(&SettingsStore::global(cx).read(cx).settings);
        let active = Arc::clone(&cancel);
        let (tx, rx) = flume::bounded::<(PathBuf, Vec<Arc<str>>)>(1);
        let spawned = std::thread::Builder::new()
            .name("tree-follow".into())
            .spawn(move || {
                for dir in to_list {
                    if cancel.load(Ordering::Relaxed) {
                        return;
                    }
                    let Some(dirs) = list_subfolders(fs.as_ref(), &dir, hiding, &cancel) else {
                        continue;
                    };
                    if cancel.load(Ordering::Relaxed) {
                        return;
                    }
                    if tx.send((dir, dirs)).is_err() {
                        return;
                    }
                }
            });
        if spawned.is_err() {
            return;
        }
        cx.spawn(async move |this, cx| {
            while let Ok((dir, dirs)) = rx.recv_async().await {
                if active.load(Ordering::Relaxed) {
                    return;
                }
                if this
                    .update(cx, |this, cx| {
                        this.tree_listed(dir, dirs, hiding, cx);
                    })
                    .is_err()
                {
                    return;
                }
            }
            // Every folder on the way is listed: the current folder's row is drawn now.
            let _ = this.update(cx, |this, cx| {
                if active.load(Ordering::Relaxed) {
                    return;
                }
                this.sidebar.read(cx).reveal.set(true);
                cx.notify();
            });
        })
        .detach();
    }

    /// Turns the tree's following of the current folder on or off (#416). Turned on, the tree
    /// opens to the folder at once; turned off, it stays as it is.
    pub(super) fn set_follow(&mut self, on: bool, cx: &mut Context<Self>) {
        SettingsStore::global(cx).update(cx, |s, cx| {
            s.update(|st| st.sidebar_follow = on, cx);
        });
        if on {
            // The folder was followed before: forget it, so the tree opens to it again.
            self.sidebar.update(cx, |s, _| s.followed = None);
            let here = self.sidebar_here(cx);
            self.follow_tree(here, cx);
        }
        cx.notify();
    }
}

impl Sidebar {
    /// The tree follows the folder (#241). Drawing can't change the tree, so following runs right
    /// after this frame, once per change of folder (or of This PC's places, which load later).
    pub(super) fn schedule_follow(
        &self,
        current: Option<&PathBuf>,
        places: &[Place],
        cx: &mut Context<Self>,
    ) {
        // A favorite that is the current folder is selected as it is, nothing is to follow (#424).
        let Some(here) = current.filter(|_| !self.fav_here.get()) else {
            return;
        };
        let mapped = SettingsStore::global(cx)
            .read(cx)
            .settings
            .is_hidden(SidebarSection::Network);
        let count = this_pc_count(places, mapped);
        let followed = self
            .followed
            .as_ref()
            .is_some_and(|(path, n)| path == here && *n == count);
        if followed || self.follow_pending.replace(true) {
            return;
        }
        #[cfg(test)]
        self.follows_scheduled.set(self.follows_scheduled.get() + 1);
        let workspace = self.workspace.clone();
        cx.defer(move |cx| {
            let _ = workspace.update(cx, |this, cx| {
                this.sidebar.read(cx).follow_pending.set(false);
                let here = this.sidebar_here(cx);
                this.follow_tree(here, cx);
            });
        });
    }
}

/// Tree row label. Drives add their free space on the right and a usage bar under both, which
/// starts at the label's left edge and fits inside the row (its height matches the other rows):
/// a compact row is too short for a full line, the gap and the bar, so its line is tighter, or
/// the bar of the last drive hung out of the places and was cut off (#673).
fn tree_label(label: String, space: Option<DriveSpace>) -> impl IntoElement {
    let Some(space) = space else {
        // Most rows are folders: one text box, as before. A drive keeps its letter in view.
        if crate::place_names::letter_suffix(&label).is_none() {
            return div()
                .flex_1()
                .min_w_0()
                .truncate()
                .pl(theme::s_4())
                .child(label);
        }
        return div()
            .flex_1()
            .min_w_0()
            .pl(theme::s_4())
            .flex()
            .child(crate::place_names::drive_name(label));
    };
    div()
        .flex_1()
        .min_w_0()
        .pl(theme::s_4())
        .flex()
        .flex_col()
        .gap(theme::s_2())
        .when(theme::h_row_side() < theme::s_32(), |d| {
            d.line_height(gpui::relative(theme::LH_TIGHT))
        })
        .child(
            div()
                .flex()
                .items_center()
                .gap(theme::s_8())
                .child(crate::place_names::drive_name(label).flex_1())
                .child(
                    div()
                        .flex_none()
                        .text_size(theme::fs_12())
                        .text_color(theme::text_subtle())
                        .child(space.free),
                ),
        )
        .child(
            div()
                .debug_selector(|| "drive usage bar".to_owned())
                .h(usage_bar_h())
                .rounded(theme::R_FULL)
                .bg(theme::line())
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .w(relative(space.used))
                        .rounded(theme::R_FULL)
                        .bg(theme::usage_fill(space.used)),
                ),
        )
}

/// How the current folder's row looks in the tree: the neutral selection.
fn row_look() -> crate::motion::Look {
    crate::motion::Look {
        fill: theme::signal_wash(),
        line: None,
        radius: theme::r_8(),
    }
}

/// Whether `path` is `ancestor` itself or strictly inside it (component-wise and case-insensitive
/// on Windows).
fn is_descendant_of(path: &Path, ancestor: &Path) -> bool {
    path.ancestors().any(|a| iris_core::path::same(a, ancestor))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(path: &str, kind: PlaceKind) -> Place {
        Place {
            label: path.to_owned(),
            path: PathBuf::from(path),
            kind,
        }
    }

    fn drive(path: &str, remote: bool) -> Place {
        place(
            path,
            PlaceKind::Drive {
                remote,
                locked: false,
                space: None,
            },
        )
    }

    #[test]
    fn renamed_subtree_keeps_expansion_and_children() {
        let mut tree = Tree::default();
        let old = PathBuf::from("old");
        let new = PathBuf::from("new");
        tree.open.insert(old.clone());
        tree.fav_open.insert(old.clone());
        tree.listed(old.clone(), vec![Arc::from("sub")]);
        tree.probes.remember(old.join("sub"), Hint::Empty);
        tree.renamed(&old, &new);
        assert!(tree.is_open(&new, false) && tree.is_open(&new, true));
        assert!(!tree.is_open(&old, false) && !tree.is_open(&old, true));
        assert!(tree.probes.hints.get(&new.join("sub")) == Some(&Hint::Empty));
        assert_eq!(
            tree.children(&new)
                .unwrap()
                .as_ref()
                .unwrap()
                .page(&new, 0)
                .as_ref(),
            [new.join("sub")]
        );
        assert!(tree.children(&old).is_none());
    }

    #[test]
    fn the_tree_opens_from_the_innermost_root_down_to_the_parent() {
        let places = [
            drive(r"C:\", false),
            place(r"C:\Users\me", PlaceKind::Folder(KnownFolder::Profile)),
            place(
                r"C:\Users\me\Desktop",
                PlaceKind::Folder(KnownFolder::Desktop),
            ),
            drive(r"Z:\", true),
        ];
        let paths = |chain: Vec<PathBuf>| -> Vec<String> {
            chain.iter().map(|p| p.display().to_string()).collect()
        };
        assert_eq!(
            paths(follow_chain(
                &places,
                Path::new(r"C:\work\reports\2026"),
                false
            )),
            [r"C:\", r"C:\work", r"C:\work\reports"]
        );
        // The user folder is under This PC as well, and nearer.
        assert_eq!(
            paths(follow_chain(
                &places,
                Path::new(r"C:\Users\me\Desktop\a"),
                false
            )),
            [r"C:\Users\me", r"C:\Users\me\Desktop"]
        );
        assert!(
            follow_chain(&places, Path::new(r"C:\"), false).is_empty(),
            "a root"
        );
        assert!(
            follow_chain(&places, Path::new(r"Z:\docs"), false).is_empty(),
            "network drives are under Network"
        );
        // With Network hidden they are listed under This PC, and the tree opens to them (#387).
        assert_eq!(
            paths(follow_chain(&places, Path::new(r"Z:\docs\a"), true)),
            [r"Z:\", r"Z:\docs"]
        );
        assert!(follow_chain(&places, Path::new(r"\nas\docs\a"), false).is_empty());
    }

    #[test]
    fn a_first_listing_does_not_restart_the_expansion() {
        let mut tree = Tree::default();
        let root = Path::new(r"C:\work");
        crate::motion::force_for_test(true);
        assert!(tree.toggle(root, false));
        let serial = tree.cue_of(root, false).unwrap().serial();
        tree.listed(root.to_owned(), vec![Arc::from("reports")]);
        crate::motion::force_for_test(false);
        assert_ne!(serial, 0);
        assert_eq!(tree.cue_of(root, false).unwrap().serial(), serial);
    }

    #[test]
    fn collapsing_a_folder_clears_descendant_open_states() {
        let mut tree = Tree::default();
        let root = Path::new(r"C:\work");
        let child = Path::new(r"C:\work\sub");
        let grand = Path::new(r"C:\work\sub\deep");
        let sibling = Path::new(r"C:\workspace");
        for favorite in [false, true] {
            assert!(tree.toggle(root, favorite));
            assert!(tree.toggle(child, favorite));
            assert!(tree.toggle(grand, favorite));
            assert!(tree.toggle(sibling, favorite));
            // Collapse `root`: `child` and `grand` are closed too; `sibling` stays open.
            assert!(!tree.toggle(root, favorite));
            assert!(!tree.is_open(root, favorite));
            assert!(!tree.is_open(child, favorite));
            assert!(!tree.is_open(grand, favorite));
            assert!(tree.is_open(sibling, favorite));
        }
    }
}

#[test]
fn collapsed_branches_do_not_accumulate() {
    let mut tree = Tree::default();
    for i in 0..1024 {
        let p = PathBuf::from(format!(r"C:\dirs\{i}"));
        tree.toggle(&p, false);
        tree.listed(p.clone(), vec![Arc::from("sub")]);
        tree.toggle(&p, false);
    }

    assert!(tree.children.len() <= 512);
}
#[test]
fn expanding_a_large_folder_reads_only_one_level() {
    let fs = iris_core::fake::FakeFs::new();
    let root = Path::new(r"C:\collection");
    fs.insert_dir(
        root,
        (0..550)
            .rev()
            .map(|i| {
                iris_core::Entry::new(format!("dir{i}"), iris_core::EntryKind::Dir, 0, None, 0x10)
            })
            .collect(),
    );
    for i in 0..550 {
        fs.insert_dir(root.join(format!("dir{i}")), vec![]);
    }
    let dirs = list_subfolders(
        fs.as_ref(),
        root,
        Hiding::default(),
        &AtomicBool::new(false),
    )
    .unwrap();

    assert_eq!(dirs.len(), 550);
    let listing = TreeNames {
        names: dirs.clone(),
        page: std::cell::RefCell::default(),
    };
    let first = listing.page(root, 0);
    assert_eq!(first.len(), TREE_PAGE);
    assert!(Arc::ptr_eq(&listing.names[0], &dirs[0]));
    assert_eq!(listing.page(root, 2).last(), Some(&root.join("dir549")));
    assert_eq!(Rc::strong_count(&first), 1);
    assert_eq!(dirs.first().map(AsRef::as_ref), Some("dir0"));
    assert_eq!(dirs.last().map(AsRef::as_ref), Some("dir549"));
    assert!(
        list_subfolders(fs.as_ref(), root, Hiding::default(), &AtomicBool::new(true)).is_none()
    );
    assert_eq!(fs.read_dir_calls(), 1);
    let mut entries: Vec<_> = (0..550)
        .rev()
        .map(|i| iris_core::Entry::new(format!("dir{i}"), iris_core::EntryKind::Dir, 0, None, 0x10))
        .collect();
    let cancel = AtomicBool::new(false);
    assert_eq!(
        snapshot_folders(&entries, false, Hiding::default(), &cancel).unwrap(),
        dirs
    );
    iris_core::SortSpec::default().sort(&mut entries);
    assert_eq!(
        snapshot_folders(&entries, true, Hiding::default(), &cancel).unwrap(),
        dirs
    );
    assert_eq!(fs.read_dir_calls(), 1);
}
