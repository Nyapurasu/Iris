//! Recycle Bin (Iris's own page, opened from the sidebar in place of the pane).
//!
//! Lists the recycle bins of all drives: name, original location, deletion date, size. Restore or
//! permanently delete the selection, restore all, or empty. Permanent delete always asks first
//! (Iris's own dialog) and then runs as Iris's own operation, with no Windows dialogs: progress and
//! Cancel in a toast, listed in the operation center, items that fail named in an error toast while
//! the rest go. Name conflicts on restore are left to Windows. Listing, restore and delete run in
//! the background.
//!
//! A big bin (tens of thousands of items) is listed a batch at a time (#660): the first items show
//! as soon as they are read, and the rest are sorted in as they come, a few times a second. Only
//! Restore all and Empty wait for the whole list, since they act on all of it. A listing that
//! fails or dies ends the loading with what went wrong, never leaving "Loading" up.
//!
//! The search box in the page's title row filters the list by name and by original location
//! (#559), through the interface every page's box goes through (`page_filter.rs`). Restore all and
//! Empty still act on the whole bin, as their confirmations say.

mod clipboard;
mod marquee;
mod search;
pub(crate) use clipboard::{can_paste_cut_items, take_cut_items};
pub(crate) use search::{RecycleCatalog, recycled_matches};

use std::cell::Cell;
use std::collections::BTreeSet;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use parking_lot::Mutex;

use gpui::{
    AnimationExt, AnyElement, App, Bounds, ClickEvent, Context, Entity, EventEmitter, FocusHandle,
    Focusable, KeyBinding, MouseButton, MouseDownEvent, Pixels, Point, ScrollStrategy,
    SharedString, Subscription, UniformListScrollHandle, Window, actions, anchored, canvas,
    deferred, div, point, prelude::*, px, svg, uniform_list,
};
use rust_i18n::t;

use iris_core::filetype::{FileKind, kind_for_extension};
use iris_core::filter::FieldMatch;
use iris_core::format::{format_count, format_size};
use iris_core::fs::{Fs, WatchEvent};

use crate::a11y::A11yExt as _;
use crate::assets::Icon;
use crate::explorer::{
    DragPreview, DraggedFiles, Explorer, IconSize, MenuConfirm, MenuDismiss, MenuDown, MenuEnd,
    MenuHome, MenuLeft, MenuRight, MenuUp, RecycledDrag, ViewDetails, ViewIcons,
    ViewIconsExtraLarge, ViewIconsMedium, ViewIconsSmall, ViewMode, ZoomTarget, kind_icon,
    spawn_thread,
};
use crate::op_center::OpCenter;
use crate::page_filter::{FilterItems, FilterPage, FilterTarget, ItemFilter, SearchBox};
use crate::scrollbar::ScrollbarDrag;
use crate::shell::WindowRef;
use crate::shell::{OpOutcome, OpProgress, RecycledItem, Shell, ShellError};
use crate::theme::{self, UiFont as _};

pub(crate) fn kind_of(item: &RecycledItem) -> FileKind {
    if item.is_dir {
        return FileKind::Folder;
    }
    let ext = item
        .name
        .rsplit_once('.')
        .map_or("", |(_, ext)| ext)
        .to_lowercase();
    kind_for_extension(&ext)
}

/// Permanent delete's name in the operation center and its toast (locale key).
pub(crate) const PURGE_VERB: &str = "op.delete_permanently";

actions!(
    recycle_bin,
    [
        RecycleClose,
        RecycleSelectAll,
        RecycleReload,
        RecycleLeft,
        RecycleRight,
        RecycleUp,
        RecycleDown,
        RecycleConfirm,
        RecycleMenu,
        /// Enter or Space on the error message's Close: closes it.
        RecycleToastPress,
        /// Escape on the error message's Close: back to the items; the message stays.
        RecycleToastLeave
    ]
);

const CONTEXT: &str = "RecycleBin";
/// The key context of the error message while the keyboard is on its Close (#795).
const TOAST_CONTEXT: &str = "RecycleToast";
/// The narrowest the Name column is left when the other columns are shown (#1948).
fn name_min() -> gpui::Pixels {
    crate::theme::scaled_px(200.)
}

fn rows_fixed() -> gpui::Pixels {
    theme::s_8() * 2.
        + theme::s_12() * 6.
        + theme::icon()
        + crate::prefs::modified_width()
        + crate::prefs::size_width()
        + theme::col_location()
}

pub(crate) fn bind_keys(cx: &mut App) {
    let platform_bindings: Vec<KeyBinding> = [
        (
            "ctrl-shift-6",
            Box::new(ViewDetails) as Box<dyn gpui::Action>,
        ),
        ("ctrl-shift-1", Box::new(ViewIconsExtraLarge)),
        ("ctrl-shift-2", Box::new(ViewIcons)),
        ("ctrl-shift-3", Box::new(ViewIconsMedium)),
        ("ctrl-shift-4", Box::new(ViewIconsSmall)),
    ]
    .into_iter()
    .filter_map(|(keys, action)| {
        let context = gpui::KeyBindingContextPredicate::parse(CONTEXT)
            .ok()
            .map(std::rc::Rc::new);
        KeyBinding::load(keys, action, context, false, None, cx).ok()
    })
    .collect();
    cx.bind_keys(platform_bindings);

    cx.bind_keys([
        KeyBinding::new("escape", RecycleClose, Some(CONTEXT)),
        KeyBinding::new("ctrl-a", RecycleSelectAll, Some(CONTEXT)),
        KeyBinding::new("delete", crate::explorer::ops::DeleteFiles, Some(CONTEXT)),
        KeyBinding::new("ctrl-d", crate::explorer::ops::DeleteFiles, Some(CONTEXT)),
        KeyBinding::new(
            "shift-delete",
            crate::explorer::ops::DeletePermanently,
            Some(CONTEXT),
        ),
        KeyBinding::new("f5", RecycleReload, Some(CONTEXT)),
        KeyBinding::new("left", RecycleLeft, Some(CONTEXT)),
        KeyBinding::new("right", RecycleRight, Some(CONTEXT)),
        KeyBinding::new("up", RecycleUp, Some(CONTEXT)),
        KeyBinding::new("down", RecycleDown, Some(CONTEXT)),
        KeyBinding::new("enter", RecycleConfirm, Some(CONTEXT)),
        // The item's menu from the keyboard, as in the file list (#795).
        KeyBinding::new("shift-f10", RecycleMenu, Some(CONTEXT)),
        KeyBinding::new("menu", RecycleMenu, Some(CONTEXT)),
        KeyBinding::new("shift-menu", RecycleMenu, Some(CONTEXT)),
        KeyBinding::new("enter", RecycleToastPress, Some(TOAST_CONTEXT)),
        KeyBinding::new("space", RecycleToastPress, Some(TOAST_CONTEXT)),
        KeyBinding::new("escape", RecycleToastLeave, Some(TOAST_CONTEXT)),
    ]);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RecycleEvent {
    /// Leave this page
    Close,
    /// Open this folder (an item's original location)
    OpenFolder(PathBuf),
    Properties(RecycledItem),
    /// Restore or permanent delete finished (drive capacity changed)
    Changed,
    Purged {
        paths: Vec<PathBuf>,
        removed: bool,
    },
}

/// A row of the context menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MenuPick {
    Restore,
    /// Open the original location (one item selected)
    Origin,
    Cut,
    Properties,
    Purge,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Column {
    Name,
    From,
    Deleted,
    Size,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Job {
    Restore,
    Purge,
}

/// Pending confirmation.
struct Ask {
    job: Job,
    items: Vec<RecycledItem>,
    /// The whole recycle bin (different wording)
    all: bool,
}

impl Ask {
    /// Dialog title, message and confirm button label.
    fn text(&self) -> (String, String, String) {
        let n = self.items.len();
        let count = format_count(n);
        let (title, body, ok) = match (self.job, self.all) {
            (Job::Purge, true) => (
                t!("recycle.confirm_empty_title"),
                tn!("recycle.confirm_empty", n),
                t!("recycle.empty_bin"),
            ),
            (Job::Purge, false) => (
                t!("recycle.confirm_purge_title"),
                if let [one] = self.items.as_slice() {
                    t!("recycle.confirm_purge_one", name = one.name)
                } else {
                    t!("recycle.confirm_purge_many", count = count)
                },
                t!("recycle.purge"),
            ),
            (Job::Restore, _) => (
                t!("recycle.confirm_restore_all_title"),
                tn!("recycle.confirm_restore_all", n),
                t!("recycle.restore_all"),
            ),
        };
        (title.into_owned(), body.into_owned(), ok.into_owned())
    }
}

/// The focus handles of the Recycle Bin's confirmation.
struct AskKeys {
    /// The dialog's own, which keeps Tab inside.
    scope: FocusHandle,
    ok: FocusHandle,
    cancel: FocusHandle,
    /// Whether the open confirmation has taken the keyboard yet.
    taken: bool,
}

/// The error message's Close for the keyboard, and whether a restore or delete just failed, so
/// the message takes the keyboard from the items when next drawn, as File Explorer's error dialog
/// would (#795).
struct FailureKeys {
    close: FocusHandle,
    take: bool,
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "independent options may be active together"
)]
pub(crate) struct RecycleBin {
    /// How the page hears of changes to the bins that others made; `None` for a page that only
    /// asks.
    outside: Option<Outside>,
    /// What `outside` had heard when the latest listing began: a change heard since then may be
    /// one that listing missed.
    read_at: u64,

    runner: Option<gpui::WeakEntity<Explorer>>,
    shell: Arc<dyn Shell>,
    focus: FocusHandle,
    pub(crate) list_ime: crate::explorer::list_ime::ListIme,
    typeahead: iris_core::TypeAhead,
    owner: Option<WindowRef>,
    items: Arc<Vec<RecycledItem>>,
    shown_bytes: u64,
    pending_sort: Option<PendingSort>,
    /// A listing has finished (don't say "empty" before that)
    loaded: bool,
    /// `items` is a whole listing, not the first part of one still coming in or cut short.
    complete: bool,
    /// Records the last whole listing couldn't read: items in the bin that the page can't show.
    unreadable: usize,
    /// The listing running now, if any.
    listing: Option<Listing>,
    /// Why the bin couldn't be listed, shown in place of the list while it has no items.
    error: Option<SharedString>,
    selected: BTreeSet<usize>,
    selected_bytes: std::cell::OnceCell<u64>,
    marquee: Option<crate::explorer::marquee::Marquee<usize>>,
    list_bounds: crate::explorer::marquee::ListBounds,
    /// Last clicked row: anchor for Shift ranges and arrow keys
    cursor: Option<usize>,
    selection_anchor: Option<usize>,
    location_width: Option<Pixels>,
    location_drag: Option<(Pixels, Pixels)>,
    show_checks: bool,
    sort: (Column, bool),
    view: ViewMode,
    icon_size: IconSize,
    columns: usize,
    wheel: f32,
    view_menu: bool,
    scroll: UniformListScrollHandle,
    scrollbar_drag: ScrollbarDrag,
    ask: crate::components::DialogSlot<Ask>,
    /// The confirmation's keys: it takes the keyboard when it opens, on its OK button, keeps Tab
    /// inside and gives the keyboard back to the list once it closes (#795).
    ask_keys: AskKeys,
    /// The open context menu: where it was opened, and the window it is drawn in (`popup.rs`).
    menu: Option<(Point<Pixels>, crate::popup::Single)>,
    /// The menu's keys: its element in this window takes the keyboard while the menu is open,
    /// so the arrows, Enter and Esc work in it and a screen reader is in it (#795). The menu's
    /// own window never takes the focus (`popup.rs`).
    menu_focus: FocusHandle,
    /// Whether the open menu has taken the keyboard yet.
    menu_keys: bool,
    /// The menu row the arrow keys are on.
    menu_row: Option<usize>,
    /// Where the cursor's row was last drawn, for the menu opened from the keyboard.
    cursor_at: Rc<Cell<Option<Bounds<Pixels>>>>,
    notice: Option<SharedString>,
    /// Why the last restore or permanent delete failed (some items or all), or why a listing
    /// stopped partway, until closed
    failure: Option<SharedString>,
    /// The keyboard's way to the error message (#795).
    failure_keys: FailureKeys,
    /// Listing request counter; what an older listing still sends is dropped
    serial: u32,
    /// The search box in the page's title row, and the filter it drives (#559).
    search: Entity<SearchBox>,
    search_open: bool,
    reveal: Option<String>,
    filter: ItemFilter,
    /// The rows the filter shows: indexes into `items`, ascending. `None` shows every item.
    shown: Option<Arc<[usize]>>,
    /// Changes with `items` (a new listing or order), so the filter matches the new list.
    revision: u64,
    /// Redraws the progress toast as the operation center polls the job, and follows a restore or
    /// permanent delete starting and ending (also one started by an earlier page); the search box.
    _subscriptions: [Subscription; 3],
    /// Redraws when the Modified and Size columns' widths, the dates or the size units change.
    _redraw: Vec<Subscription>,
}

/// The restore or permanent delete running now, with its progress. Kept by the operation rather
/// than the page, so closing and reopening the page while the bin empties can't start emptying the
/// same items again.
#[derive(Default)]
struct Running(Option<(Job, Arc<OpProgress>)>);

impl gpui::Global for Running {}

pub(crate) fn notify_changed(cx: &mut App) {
    if cx
        .try_global::<Running>()
        .is_none_or(|current| current.0.is_none())
    {
        cx.set_global(Running(None));
    }
}

/// While one sort runs, collect only the new rows. A change of column is
/// applied to the merged result before it is shown.
struct PendingSort {
    queued: Vec<RecycledItem>,
    _task: gpui::Task<()>,
}

/// A listing of the bin running in the background.
struct Listing {
    serial: u32,
    /// Tells the listing thread to stop reading (a newer listing replaced it, or the page closed).
    stop: Arc<AtomicBool>,
    /// `None`: the items go into the list as they come, since it showed none. Otherwise they are
    /// gathered here and replace the list once all are in, so a reload never shows half a list.
    pending: Option<Vec<RecycledItem>>,
}

/// What the listing thread sends the page.
enum Listed {
    Items(Vec<RecycledItem>),
    /// The listing ended: whole, with the number of records it couldn't read, or with why not.
    Done(Result<usize, String>),
}

/// The batches a listing sends the page are at least this far apart (but the first), so a big
/// bin is sorted into the list a few times a second rather than for every few items read.
const BATCH_EVERY: Duration = Duration::from_millis(150);

/// Gathers what the listing thread reads into the batches it sends: the first at once, then at
/// most one per [`BATCH_EVERY`], and what is left at the end.
#[derive(Default)]
struct Batcher {
    held: Vec<RecycledItem>,
    /// When the last batch went.
    sent: Option<Instant>,
}

impl Batcher {
    /// Adds what was just read; returns the batch to send now, if one is due.
    fn add(&mut self, items: Vec<RecycledItem>, now: Instant) -> Option<Vec<RecycledItem>> {
        self.held.extend(items);
        let due = self
            .sent
            .is_none_or(|at| now.saturating_duration_since(at) >= BATCH_EVERY);
        if !due || self.held.is_empty() {
            return None;
        }
        self.sent = Some(now);
        Some(std::mem::take(&mut self.held))
    }

    /// What is left to send once the listing ended.
    fn rest(self) -> Option<Vec<RecycledItem>> {
        (!self.held.is_empty()).then_some(self.held)
    }
}

/// What the listing sent since the page last looked: the items, and its end if that came too. A
/// listing thread that went away without saying how it ended (it died) ended with an empty
/// error.
fn gather(
    first: Result<Listed, flume::RecvError>,
    rx: &flume::Receiver<Listed>,
) -> (Vec<RecycledItem>, Option<Result<usize, String>>) {
    let mut items = Vec::new();
    let mut next = first.ok();
    loop {
        match next {
            Some(Listed::Items(more)) if items.is_empty() => items = more,
            Some(Listed::Items(more)) => items.extend(more),
            Some(Listed::Done(result)) => return (items, Some(result)),
            None => return (items, Some(Err(String::new()))),
        }
        next = match rx.try_recv() {
            Ok(listed) => Some(listed),
            Err(flume::TryRecvError::Empty) => return (items, None),
            Err(flume::TryRecvError::Disconnected) => None,
        };
    }
}

impl EventEmitter<RecycleEvent> for RecycleBin {}

impl Drop for RecycleBin {
    /// A listing still running stops reading once the page is gone.
    fn drop(&mut self) {
        if let Some(listing) = &self.listing {
            listing.stop.store(true, Ordering::Relaxed);
        }
    }
}

impl Focusable for RecycleBin {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

type BinWatch = (PathBuf, Box<dyn Send>);

impl RecycleBin {
    /// The page, listing the bin now. With `fs`, it follows the bins' folders for what others
    /// put in or take out ([`Outside`]).
    pub(crate) fn new(
        shell: Arc<dyn Shell>,
        fs: Option<Arc<dyn Fs>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let outside = fs.map(|fs| {
            let (wake, notifications) = flume::bounded::<()>(1);
            // Ends with the page: its `Outside` holds the only sender the page has, and the
            // watches (which hold the others) go with it.
            cx.spawn(async move |this, cx| {
                while notifications.recv_async().await.is_ok() {
                    if this.update(cx, Self::outside_changed).is_err() {
                        break;
                    }
                }
            })
            .detach();
            Outside {
                fs,
                watches: Arc::default(),
                heard: Arc::default(),
                wake,
            }
        });
        window.focus(&focus, cx);
        let ops = cx.observe_global::<OpCenter>(|_: &mut Self, cx| {
            if Self::busy(cx).is_some() {
                cx.notify();
            }
        });
        let running = cx.observe_global::<Running>(|this: &mut Self, cx| {
            // Finished: show what is left.
            if Self::busy(cx).is_none() {
                this.reload(cx);
            }
            cx.notify();
        });
        let page = cx.weak_entity();
        RecycleCatalog::page_opened(page.clone(), cx);
        let search = cx.new(|cx| SearchBox::new(page, window, cx));
        let searched = cx.subscribe_in(&search, window, ItemFilter::on_box_event::<Self>);
        let mut this = Self {
            shell,
            runner: None,
            focus,
            list_ime: crate::explorer::list_ime::ListIme::default(),
            typeahead: iris_core::TypeAhead::default(),
            owner: Explorer::owner_from(window),
            items: Arc::default(),
            shown_bytes: 0,
            pending_sort: None,
            loaded: false,
            complete: false,
            unreadable: 0,
            listing: None,
            error: None,
            selected: BTreeSet::new(),
            selected_bytes: std::cell::OnceCell::new(),
            marquee: None,
            list_bounds: Rc::default(),
            cursor: None,
            selection_anchor: None,
            // Most recently deleted first: usually what you're looking for.
            location_width: None,
            location_drag: None,
            show_checks: false,
            sort: (Column::Deleted, false),
            view: ViewMode::Details,
            icon_size: Self::initial_icon_size(cx),
            columns: 1,
            wheel: 0.,
            view_menu: false,
            scroll: UniformListScrollHandle::new(),
            scrollbar_drag: ScrollbarDrag::default(),
            ask: crate::components::DialogSlot::new(),
            ask_keys: AskKeys {
                scope: cx.focus_handle(),
                ok: cx.focus_handle(),
                cancel: cx.focus_handle(),
                taken: false,
            },
            menu: None,
            menu_focus: cx.focus_handle(),
            menu_keys: false,
            menu_row: None,
            cursor_at: Rc::default(),
            notice: None,
            failure: None,
            failure_keys: FailureKeys {
                close: cx.focus_handle(),
                take: false,
            },
            serial: 0,
            search,
            search_open: false,
            reveal: None,
            filter: ItemFilter::default(),
            shown: None,
            revision: 0,
            _subscriptions: [ops, running, searched],
            _redraw: crate::redraw::follow(crate::redraw::Stores::PREFS, cx),
            outside,
            read_at: 0,
        };
        this.reload(cx);
        this
    }

    pub(crate) fn accepts_file_drop(&self, cx: &App) -> bool {
        !self.ask.is_open() && Self::busy(cx).is_none()
    }

    /// The restore or permanent delete running now, from this page or an earlier one.
    fn busy(cx: &App) -> Option<Job> {
        cx.try_global::<Running>()?.0.as_ref().map(|(job, _)| *job)
    }

    /// Progress of the permanent delete running now (drawn as a toast, with Cancel).
    fn progress(cx: &App) -> Option<Arc<OpProgress>> {
        match &cx.try_global::<Running>()?.0 {
            Some((Job::Purge, progress)) => Some(Arc::clone(progress)),
            _ => None,
        }
    }

    /// Lists the bin again unless a listing is running already (window activation: another
    /// program may have changed the bin). The running one is recent enough; starting over on every
    /// activation kept a big bin from ever being shown (#660).
    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.listing.is_none() {
            self.reload(cx);
        }
    }

    /// The bins' folders changed without the page (File Explorer, another program, another Iris
    /// window put items in or took them out): lists the bin again, unless a listing is running,
    /// which looks again when it ends if it began before the change ([`Self::listed`]). A change
    /// the last listing began after (Iris's own delete lists the bin itself, and the watch
    /// hears it later) is not listed for again.
    fn outside_changed(&mut self, cx: &mut Context<Self>) {
        let heard = self
            .outside
            .as_ref()
            .is_some_and(|o| o.heard.load(Ordering::Relaxed) != self.read_at);
        if heard && self.listing.is_none() {
            self.reload(cx);
        }
    }

    /// Lists the bin in the background, in place of a listing still running (F5, after a restore
    /// or permanent delete). The items come a batch at a time: into the list at once while it
    /// shows none, otherwise gathered and swapped in whole. Selection is kept by item.
    pub(crate) fn reload(&mut self, cx: &mut Context<Self>) {
        self.pending_sort = None;
        if let Some(old) = self.listing.take() {
            old.stop.store(true, Ordering::Relaxed);
        }
        self.serial = self.serial.wrapping_add(1);
        let serial = self.serial;
        let stop = Arc::new(AtomicBool::new(false));
        let into_view = self.items.is_empty();
        if into_view {
            self.complete = false;
        }
        self.listing = Some(Listing {
            serial,
            stop: Arc::clone(&stop),
            pending: (!into_view).then(Vec::new),
        });
        let shell = Arc::clone(&self.shell);
        // What is heard from here on, the listing may have missed (it reads the bins after this).
        self.read_at = self
            .outside
            .as_ref()
            .map_or(0, |o| o.heard.load(Ordering::Relaxed));
        let outside = self.outside.clone();
        let (tx, rx) = flume::unbounded();
        spawn_thread("recycle-list", move || {
            // Watching first, so nothing that changes during the listing is missed.
            if let Some(outside) = &outside {
                follow_bins(&*shell, outside, &stop);
            }
            let mut batcher = Batcher::default();
            let result = shell.recycle_bin(&mut |items| {
                if stop.load(Ordering::Relaxed) {
                    return false;
                }
                match batcher.add(items, Instant::now()) {
                    // A page that is gone stops the reading.
                    Some(batch) => tx.send(Listed::Items(batch)).is_ok(),
                    None => true,
                }
            });
            if let Some(rest) = batcher.rest() {
                let _ = tx.send(Listed::Items(rest));
            }
            let _ = tx.send(Listed::Done(result.map_err(|e| e.to_string())));
        });
        cx.spawn(async move |this, cx| {
            loop {
                let first = rx.recv_async().await;
                let (items, done) = gather(first, &rx);
                let more = this
                    .update(cx, |this, cx| this.listed(serial, items, done, cx))
                    .unwrap_or(false);
                if !more {
                    break;
                }
            }
        })
        .detach();
    }

    /// Takes what listing `serial` sent: `items`, and how it ended if it did. Returns whether
    /// more is to come.
    fn listed(
        &mut self,
        serial: u32,
        items: Vec<RecycledItem>,
        done: Option<Result<usize, String>>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(listing) = self.listing.as_mut().filter(|l| l.serial == serial) else {
            // Replaced by a newer listing: what this one sends is dropped.
            return false;
        };
        let into_view = match &mut listing.pending {
            Some(pending) => {
                pending.extend(items);
                None
            }
            None => Some(items),
        };
        if let Some(items) = into_view.filter(|items| !items.is_empty()) {
            // Items to show: an earlier listing's error no longer stands in for them.
            self.error = None;
            self.relist(Some(items), false, cx);
        }
        self.select_pending_result();
        let Some(result) = done else {
            cx.notify();
            return true;
        };
        let pending = self.listing.take().and_then(|listing| listing.pending);
        // A change heard since this listing began may be one it missed (an item put in as it read
        // that bin): list again once more, not at every change meanwhile.
        let missed = self
            .outside
            .as_ref()
            .is_some_and(|o| o.heard.load(Ordering::Relaxed) != self.read_at);
        self.loaded = true;
        match result {
            Ok(unreadable) => {
                self.error = None;
                self.unreadable = unreadable;
                if let Some(items) = pending {
                    self.relist(Some(items), true, cx);
                }
                self.complete = true;
                if self.pending_sort.is_none() {
                    RecycleCatalog::use_listing(&self.items, cx);
                }
            }
            Err(why) => {
                // No reply (the thread died) is an error without text.
                let why: SharedString = if why.is_empty() {
                    t!("ops.crashed").into_owned().into()
                } else {
                    why.into()
                };
                // What was listed stays, with the error in a toast; with nothing to show, the
                // error shows in its place.
                if self.items.is_empty() {
                    self.error = Some(why);
                } else {
                    self.failure = Some(why);
                }
            }
        }
        self.select_pending_result();
        cx.notify();
        if missed {
            self.reload(cx);
        }
        false
    }

    /// The page shows "Loading": the first listing hasn't ended, and has shown nothing yet. A
    /// listing after that (window activation) keeps "empty" or the error up until it has more to
    /// show, rather than flashing "Loading".
    fn shows_loading(&self) -> bool {
        self.items.is_empty() && self.error.is_none() && !self.loaded
    }

    /// Restore all and Empty are offered: nothing else runs, and the list is the whole bin (they
    /// act on all of it, as their confirmations say).
    fn whole_bin_offered(&self, cx: &App) -> bool {
        Self::busy(cx).is_none()
            && self.complete
            && self.pending_sort.is_none()
            && !self.items.is_empty()
    }

    fn relist(&mut self, batch: Option<Vec<RecycledItem>>, replace: bool, cx: &mut Context<Self>) {
        if replace {
            self.pending_sort = None;
        } else if let Some(work) = &mut self.pending_sort {
            if let Some(items) = batch {
                work.queued.extend(items);
            }
            return;
        }
        let append = batch.is_some() && !replace;
        let base = if replace {
            Arc::default()
        } else {
            Arc::clone(&self.items)
        };
        self.order_rows(base, batch.unwrap_or_default(), append, cx);
    }

    fn order_rows(
        &mut self,
        base: Arc<Vec<RecycledItem>>,
        mut added: Vec<RecycledItem>,
        append: bool,
        cx: &mut Context<Self>,
    ) {
        let sort = self.sort;
        let count = base.len() + added.len();
        let order = move || {
            if append && !base.is_empty() {
                Self::sort_items(&mut added, sort);
                return Arc::new(Self::merge_rows(&base, added, sort));
            }
            let mut items = if base.is_empty() {
                added
            } else {
                let mut items = Arc::unwrap_or_clone(base);
                items.append(&mut added);
                items
            };
            Self::sort_items(&mut items, sort);
            Arc::new(items)
        };
        if count < 1024 {
            self.publish_items(order(), cx);
            return;
        }
        let serial = self.serial;
        let task = cx.spawn(async move |page, cx| {
            let sorted = cx.background_executor().spawn(async move { order() }).await;
            let _ = page.update(cx, |page, cx| {
                if page.serial != serial {
                    return;
                }
                let Some(work) = page.pending_sort.take() else {
                    return;
                };
                if sort != page.sort {
                    page.order_rows(sorted, work.queued, false, cx);
                    return;
                }
                page.publish_items(sorted, cx);
                page.select_pending_result();
                if !work.queued.is_empty() {
                    page.relist(Some(work.queued), false, cx);
                }
                if page.complete && page.pending_sort.is_none() && page.listing.is_none() {
                    RecycleCatalog::use_listing(&page.items, cx);
                }
                cx.notify();
            });
        });
        self.pending_sort = Some(PendingSort {
            queued: Vec::new(),
            _task: task,
        });
    }

    fn publish_items(&mut self, items: Arc<Vec<RecycledItem>>, cx: &mut Context<Self>) {
        self.marquee = None;
        let chosen: BTreeSet<String> = self
            .selected
            .iter()
            .filter_map(|&ix| self.items.get(ix).map(|item| item.now.clone()))
            .collect();
        let cursor = self
            .cursor
            .and_then(|ix| self.items.get(ix).map(|item| item.now.clone()));
        let shown: Option<std::collections::HashSet<String>> = self.shown.as_ref().map(|rows| {
            rows.iter()
                .filter_map(|&ix| self.items.get(ix).map(|item| item.now.clone()))
                .collect()
        });
        let anchor = self
            .selection_anchor
            .and_then(|ix| self.items.get(ix))
            .map(|item| &item.now);
        self.selection_anchor =
            anchor.and_then(|now| items.iter().position(|item| &item.now == now));
        self.items = items;
        self.revision = self.revision.wrapping_add(1);
        self.selected_bytes.take();
        self.selected.clear();
        if !chosen.is_empty() {
            self.selected = self
                .items
                .iter()
                .enumerate()
                .filter(|(_, item)| chosen.contains(&item.now))
                .map(|(ix, _)| ix)
                .collect();
        }
        self.cursor = cursor.and_then(|now| self.items.iter().position(|item| item.now == now));
        self.shown = shown.map(|shown| {
            self.items
                .iter()
                .enumerate()
                .filter(|(_, item)| shown.contains(&item.now))
                .map(|(ix, _)| ix)
                .collect()
        });
        self.update_shown_bytes();
        if self.filter.is_active() {
            ItemFilter::refilter(self, cx);
        }
    }

    /// Rows in the list: every item, or the ones the filter shows.
    fn update_shown_bytes(&mut self) {
        self.shown_bytes = self
            .shown_items()
            .fold(0u64, |total, ix| total.saturating_add(self.items[ix].size));
    }

    fn row_count(&self) -> usize {
        match &self.shown {
            Some(rows) => rows.len(),
            None => self.items.len(),
        }
    }

    /// The item shown at `row`.
    fn item_at(&self, row: usize) -> Option<usize> {
        match &self.shown {
            Some(rows) => rows.get(row).copied(),
            None => (row < self.items.len()).then_some(row),
        }
    }

    /// The row item `ix` is shown at (`None`: filtered out).
    fn row_of(&self, ix: usize) -> Option<usize> {
        match &self.shown {
            Some(rows) => rows.binary_search(&ix).ok(),
            None => (ix < self.items.len()).then_some(ix),
        }
    }

    /// The items shown, in order.
    fn shown_items(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.row_count()).filter_map(|row| self.item_at(row))
    }

    /// Both runs are sorted. Compare each name's lowercase form at most once
    /// per side of the merge; for equal keys the older batch stays first.
    fn merge_rows(
        base: &[RecycledItem],
        added: Vec<RecycledItem>,
        sort: (Column, bool),
    ) -> Vec<RecycledItem> {
        let mut rows = Vec::with_capacity(base.len() + added.len());
        let name_key =
            |item: &RecycledItem| (sort.0 == Column::Name).then(|| item.name.to_lowercase());
        let mut old = base.iter().map(|item| (item, name_key(item))).peekable();
        for item in added {
            let key = name_key(&item);
            while let Some((row, _)) = old.next_if(|(row, previous)| {
                let order = if sort.0 == Column::Name {
                    let cmp = previous.cmp(&key);
                    let cmp = if sort.1 { cmp } else { cmp.reverse() };
                    cmp.then_with(|| row.name.cmp(&item.name))
                } else {
                    Self::compare_items(row, &item, sort)
                };
                !order.is_gt()
            }) {
                rows.push(row.clone());
            }
            rows.push(item);
        }
        rows.extend(old.map(|(item, _)| item.clone()));
        rows
    }

    fn sort_items(items: &mut [RecycledItem], (column, ascending): (Column, bool)) {
        if column == Column::Name {
            if ascending {
                items.sort_by_cached_key(|item| (item.name.to_lowercase(), item.name.clone()));
            } else {
                items.sort_by_cached_key(|item| {
                    (
                        std::cmp::Reverse(item.name.to_lowercase()),
                        item.name.clone(),
                    )
                });
            }
            return;
        }
        items.sort_by(|a, b| Self::compare_items(a, b, (column, ascending)));
    }

    fn compare_items(
        a: &RecycledItem,
        b: &RecycledItem,
        (column, ascending): (Column, bool),
    ) -> std::cmp::Ordering {
        let order = match column {
            Column::Name => unreachable!(),
            Column::From => a.from.cmp(&b.from),
            Column::Deleted => a.deleted.cmp(&b.deleted),
            Column::Size => a.size.cmp(&b.size),
        };
        let order = if ascending { order } else { order.reverse() };
        order.then_with(|| a.name.cmp(&b.name))
    }

    fn set_sort(&mut self, column: Column, cx: &mut Context<Self>) {
        let ascending = if self.sort.0 == column {
            !self.sort.1
        } else {
            // Name and location ascending; date and size newest/largest first.
            matches!(column, Column::Name | Column::From)
        };
        self.sort = (column, ascending);
        // Keep the same items selected after re-sorting.
        self.relist(None, false, cx);
        cx.notify();
    }

    fn click_row(&mut self, ix: usize, event: &ClickEvent, cx: &mut Context<Self>) {
        self.selected_bytes.take();
        if self
            .marquee
            .as_ref()
            .is_some_and(|marquee| marquee.dragging)
        {
            return;
        }
        let m = event.modifiers();
        if !m.shift {
            self.selection_anchor = Some(ix);
        }
        if m.shift {
            // Over the rows shown: items filtered out between the two stay out.
            let to = self.row_of(ix).unwrap_or(0);
            let from = self
                .selection_anchor
                .or(self.cursor)
                .and_then(|c| self.row_of(c))
                .unwrap_or(to);
            let (lo, hi) = (from.min(to), from.max(to));
            if !m.control {
                self.selected.clear();
            }
            let range: Vec<usize> = (lo..=hi).filter_map(|row| self.item_at(row)).collect();
            self.selection_anchor
                .get_or_insert_with(|| self.cursor.unwrap_or(ix));
            self.selected.extend(range);
            self.cursor = Some(ix);
        } else if m.control {
            if !self.selected.remove(&ix) {
                self.selected.insert(ix);
            }
            self.cursor = Some(ix);
        } else {
            self.selected = BTreeSet::from([ix]);
            self.cursor = Some(ix);
        }
        self.notice = None;
        cx.notify();
    }

    fn open_menu(&mut self, ix: usize, position: Point<Pixels>, cx: &mut Context<Self>) {
        if Self::busy(cx).is_some() {
            return;
        }
        // Right-click on an unselected row selects only it (like the file list).
        if !self.selected.contains(&ix) {
            self.selected_bytes.take();
            self.selected = BTreeSet::from([ix]);
            self.selection_anchor = Some(ix);
            self.cursor = Some(ix);
        }
        self.menu = Some((position, crate::popup::Single::new()));
        self.menu_row = None;
        self.notice = None;
        cx.notify();
    }

    /// Shift+F10 or the menu key: the menu of the item the cursor is on (it alone, unless it is
    /// selected with others), next to its row, as a right-click on it opens it (#795).
    fn menu_from_keys(&mut self, cx: &mut Context<Self>) {
        if self.ask.is_open() {
            return;
        }
        let Some(ix) = self
            .cursor
            .or_else(|| self.selected.first().copied())
            .filter(|&ix| self.row_of(ix).is_some())
        else {
            return;
        };
        let at = self
            .cursor_at
            .get()
            .filter(|_| self.cursor == Some(ix))
            .map_or_else(
                || point(px(48.), px(96.)),
                |row| point(row.left() + px(24.), row.bottom()),
            );
        self.open_menu(ix, at, cx);
    }

    /// The menu's rows, top to bottom (`menu_panel` draws them).
    fn menu_picks(&self) -> Vec<(MenuPick, SharedString)> {
        let mut picks = vec![(MenuPick::Restore, t!("recycle.restore").into_owned().into())];
        if self.selected.len() == 1 {
            picks.push((
                MenuPick::Origin,
                t!("recycle.open_from").into_owned().into(),
            ));
        }
        picks.push((MenuPick::Cut, t!("menu.cut").into_owned().into()));
        if self.selected.len() == 1 {
            picks.push((
                MenuPick::Properties,
                t!("menu.properties").into_owned().into(),
            ));
        }
        picks.push((MenuPick::Purge, t!("recycle.purge").into_owned().into()));
        picks
    }

    fn run_pick(&mut self, pick: MenuPick, cx: &mut Context<Self>) {
        match pick {
            MenuPick::Restore => self.restore_chosen(cx),
            MenuPick::Origin => self.open_origin(cx),
            MenuPick::Cut => self.cut_chosen(cx),
            MenuPick::Properties => {
                self.menu = None;
                if let Some(item) = self.chosen().into_iter().next() {
                    cx.emit(RecycleEvent::Properties(item));
                }
                cx.notify();
            }
            MenuPick::Purge => self.ask_purge_chosen(cx),
        }
    }

    /// The open menu takes the keyboard the first time it is drawn, and gives it back to the list
    /// once it closes (unless what it ran put it elsewhere).
    /// The open confirmation takes the keyboard the first time it is drawn; once it closes the
    /// list has it again, unless what ran put it somewhere else.
    fn sync_ask_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let keys = &mut self.ask_keys;
        if self.ask.is_open() {
            if !keys.taken {
                keys.taken = true;
                window.focus(&keys.ok, cx);
            }
        } else if std::mem::take(&mut keys.taken)
            && (keys.scope.contains_focused(window, cx) || window.focused(cx).is_none())
        {
            window.focus(&self.focus, cx);
        }
    }

    fn sync_menu_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu.is_some() {
            if !self.menu_keys {
                self.menu_keys = true;
                window.focus(&self.menu_focus, cx);
            }
        } else if std::mem::take(&mut self.menu_keys) {
            self.menu_row = None;
            if self.menu_focus.is_focused(window) {
                window.focus(&self.focus, cx);
            }
        }
    }

    /// Up and Down in the menu: the row before or after, round the ends.
    fn menu_step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let count = self.menu_picks().len();
        self.menu_row = Some(match (self.menu_row, forward) {
            (None, true) => 0,
            (None, false) => count - 1,
            (Some(row), true) => (row + 1) % count,
            (Some(row), false) => (row + count - 1) % count,
        });
        cx.notify();
    }

    /// Enter in the menu: the highlighted row, as its click.
    fn menu_confirm(&mut self, cx: &mut Context<Self>) {
        let pick = self
            .menu_row
            .and_then(|row| self.menu_picks().get(row).map(|(pick, _)| *pick));
        if let Some(pick) = pick {
            self.run_pick(pick, cx);
        }
        cx.notify();
    }

    /// While the menu is open, what has its keys in this window: the rows as a screen reader is
    /// told them, the highlighted one read as focused.
    fn render_menu_keys(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.menu.as_ref()?;
        let active = crate::a11y::active();
        let told: Vec<AnyElement> = if active {
            self.menu_picks()
                .into_iter()
                .enumerate()
                .map(|(row, (_, label))| {
                    div()
                        .id(("recycle-menu-a11y", row))
                        .a11y_menu_item(label, true, false, self.menu_row == Some(row))
                        .into_any_element()
                })
                .collect()
        } else {
            Vec::new()
        };
        Some(
            div()
                .id("recycle-menu-keys")
                .role(gpui::Role::Menu)
                .when(active, |d| d.aria_label(t!("a11y.context_menu").into_owned()))
                .children(told)
                .absolute()
                .size_0()
                // The same keys as the file list's menu (`explorer/menu.rs`).
                .key_context("ContextMenu")
                .track_focus(&self.menu_focus)
                .on_action(cx.listener(|this, _: &MenuUp, _, cx| this.menu_step(false, cx)))
                .on_action(cx.listener(|this, _: &MenuDown, _, cx| this.menu_step(true, cx)))
                .on_action(cx.listener(|this, _: &MenuHome, _, cx| {
                    this.menu_row = Some(0);
                    cx.notify();
                }))
                .on_action(cx.listener(|this, _: &MenuEnd, _, cx| {
                    this.menu_row = Some(this.menu_picks().len() - 1);
                    cx.notify();
                }))
                // No submenus: Left and Right do nothing.
                .on_action(|_: &MenuLeft, _, _| {})
                .on_action(|_: &MenuRight, _, _| {})
                .on_action(cx.listener(|this, _: &MenuConfirm, _, cx| this.menu_confirm(cx)))
                .on_action(cx.listener(|this, _: &MenuDismiss, _, cx| {
                    this.menu = None;
                    cx.notify();
                }))
                .into_any_element(),
        )
    }

    fn chosen(&self) -> Vec<RecycledItem> {
        self.selected
            .iter()
            .filter_map(|&ix| self.items.get(ix).cloned())
            .collect()
    }

    pub(crate) fn look_position(&self) -> Option<(usize, std::ops::Range<usize>)> {
        if self.ask.is_open() || self.menu.is_some() {
            return None;
        }
        let row = self.row_of(self.cursor.or_else(|| self.selected.first().copied())?)?;
        Some((row, 0..self.row_count()))
    }

    pub(crate) fn look_target(&self, row: usize) -> Option<(PathBuf, iris_core::Entry)> {
        let item = self.items.get(self.item_at(row)?)?;
        let kind = if item.is_dir {
            iris_core::EntryKind::Dir
        } else {
            iris_core::EntryKind::File
        };
        Some((
            PathBuf::from(&item.now),
            iris_core::Entry::new(&*item.name, kind, item.size, None, 0),
        ))
    }

    pub(crate) fn preview_len(&self) -> usize {
        self.row_count()
    }

    pub(crate) fn preview_purge_pending(&self, cx: &App) -> bool {
        self.purge_confirmation_open() || Self::busy(cx) == Some(Job::Purge)
    }

    pub(crate) fn purge_confirmation_open(&self) -> bool {
        self.ask.is_open()
    }

    pub(crate) fn takes_composed_text(&self) -> bool {
        !self.ask.is_open() && self.menu.is_none() && !self.view_menu
    }

    pub(crate) fn type_name(&mut self, text: &str, cx: &mut Context<Self>) {
        let current = self.cursor.and_then(|ix| self.row_of(ix));
        let shown = &self.shown;
        let items = &self.items;
        let count = self.row_count();
        let found = self
            .typeahead
            .input_names(text, Instant::now(), current, count, |row| {
                let ix = shown.as_ref().map_or(row, |rows| rows[row]);
                &items[ix].name
            });
        if let Some(row) = found
            && let Some(ix) = self.item_at(row)
        {
            self.cursor = Some(ix);
            self.selection_anchor = Some(ix);
            self.selected = BTreeSet::from([ix]);
            self.selected_bytes.take();
            self.reveal_cursor();
            cx.notify();
        }
    }

    fn modified_navigation(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let m = event.keystroke.modifiers;
        if !self.focus.is_focused(window)
            || !self.takes_composed_text()
            || m.alt
            || m.platform
            || !(m.shift || m.control)
        {
            return;
        }
        match event.keystroke.key.as_str() {
            "up" => self.move_cursor(false, self.columns, m, cx),
            "down" => self.move_cursor(true, self.columns, m, cx),
            "left" => self.move_cursor(false, 1, m, cx),
            "right" => self.move_cursor(true, 1, m, cx),
            "+" | "add" if m.control && self.view == ViewMode::Details => {
                self.fit_location(window, cx);
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    fn move_cursor(
        &mut self,
        down: bool,
        step: usize,
        modifiers: gpui::Modifiers,
        cx: &mut Context<Self>,
    ) {
        let rows = self.row_count();
        if rows == 0 || self.ask.is_open() {
            return;
        }
        let last = rows - 1;
        let next = match (self.cursor.and_then(|ix| self.row_of(ix)), down) {
            (None, _) => 0,
            (Some(row), true) => (row + step).min(last),
            (Some(row), false) => row.saturating_sub(step),
        };
        let Some(ix) = self.item_at(next) else {
            return;
        };
        if modifiers.shift {
            let anchor = *self
                .selection_anchor
                .get_or_insert_with(|| self.cursor.unwrap_or(ix));
            let from = self.row_of(anchor).unwrap_or(next);
            let range = from.min(next)..=from.max(next);
            self.selected = range.filter_map(|row| self.item_at(row)).collect();
        } else {
            self.selection_anchor = Some(ix);
            if !modifiers.control {
                self.selected = BTreeSet::from([ix]);
            }
        }
        self.cursor = Some(ix);
        self.selected_bytes.take();
        self.scroll
            .scroll_to_item(next / self.columns, ScrollStrategy::Nearest);
        cx.notify();
    }

    /// Ctrl+A: every item shown.
    fn select_all(&mut self, cx: &mut Context<Self>) {
        self.selected = self.shown_items().collect();
        self.selected_bytes = std::cell::OnceCell::from(self.shown_bytes);
        cx.notify();
    }

    /// Esc unwinds one level at a time (dialog -> menu -> selection -> filter -> leave the page).
    fn close(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.view_menu) {
            cx.notify();
            return;
        }
        if self.ask.is_open() {
            self.dismiss_ask(cx);
        } else if self.menu.take().is_some() {
            cx.notify();
        } else if !self.selected.is_empty() {
            self.selected.clear();
            self.selection_anchor = None;
            self.selected_bytes.take();
            cx.notify();
        } else if self.search_open || self.filter.is_active() {
            self.search_open = false;
            self.search.update(cx, SearchBox::clear);
            cx.notify();
        } else {
            cx.emit(RecycleEvent::Close);
        }
    }

    fn restore_chosen(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        let items = self.chosen();
        self.run(Job::Restore, items, None, cx);
    }

    fn ask_purge_chosen(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        let items = self.chosen();
        self.ask(Job::Purge, items, false, cx);
    }

    pub(crate) fn ask_purge_preview(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(item) = self
            .items
            .iter()
            .find(|item| Path::new(&item.now) == path)
            .cloned()
        {
            self.ask(Job::Purge, vec![item], false, cx);
            if self.ask.is_open() {
                self.ask_keys.taken = true;
                window.focus(&self.ask_keys.ok, cx);
            }
        }
    }

    fn ask(&mut self, job: Job, items: Vec<RecycledItem>, all: bool, cx: &mut Context<Self>) {
        if items.is_empty() || Self::busy(cx).is_some() {
            cx.notify();
            return;
        }
        self.ask.show(Ask { job, items, all });
        cx.notify();
    }

    /// Enter confirms a pending question or opens the selected item’s action menu.
    fn confirm(&mut self, cx: &mut Context<Self>) {
        if let Some(ask) = self.ask.take() {
            self.run(ask.job, ask.items, None, cx);
        } else if self.menu.is_none() {
            self.menu_from_keys(cx);
        }
    }

    fn open_origin(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        if let Some(item) = self.chosen().into_iter().next() {
            cx.emit(RecycleEvent::OpenFolder(item.from));
        }
        cx.notify();
    }

    /// Restore or permanently delete in the background, then reload and report the count in the
    /// command bar. A permanent delete is Iris's own (no Windows dialogs): it is listed in the
    /// operation center and shows a progress toast with Cancel; failures stay in an error toast.
    pub(crate) fn restore_to(
        &mut self,
        items: Vec<RecycledItem>,
        dest: PathBuf,
        cx: &mut Context<Self>,
    ) {
        self.menu = None;
        self.run(Job::Restore, items, Some(dest), cx);
    }

    /// What a drag that starts on item `ix` carries: the selection if the item is in it, else the
    /// item alone, as in the file list.
    pub(crate) fn drag_items(&self, ix: usize) -> Vec<RecycledItem> {
        if self.selected.contains(&ix) {
            self.chosen()
        } else {
            self.items.get(ix).cloned().into_iter().collect()
        }
    }

    /// Tells the page which tab it is in, whose list hears the drops of what is dragged out of it.
    pub(crate) fn set_runner(&mut self, runner: gpui::WeakEntity<Explorer>) {
        self.runner = Some(runner);
    }

    fn run(
        &mut self,
        job: Job,
        items: Vec<RecycledItem>,
        to: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        if items.is_empty() || Self::busy(cx).is_some() {
            return;
        }
        self.notice = None;
        self.failure = None;
        let shell = Arc::clone(&self.shell);
        let owner = self.owner;
        let count = items.len();
        let purge_paths = (job == Job::Purge)
            .then(|| items.iter().map(|item| PathBuf::from(&item.now)).collect());
        let catalog_shell = std::sync::Arc::clone(&self.shell);
        let (center_job, progress) = if job == Job::Purge {
            let subject = items.first().map(|item| (item.name.clone(), count));
            let (id, progress) = OpCenter::begin(cx, PURGE_VERB, subject);
            (Some(id), progress)
        } else {
            (None, Arc::new(OpProgress::default()))
        };
        cx.set_global(Running(Some((job, Arc::clone(&progress)))));
        cx.notify();
        let (tx, rx) = flume::bounded(1);
        spawn_thread("recycle-op", move || {
            let result = match job {
                Job::Restore => match to {
                    Some(dest) => shell.recycle_restore_to(&items, &dest, owner),
                    None => shell.recycle_restore(&items, owner),
                },
                Job::Purge => shell.recycle_purge(&items, &progress),
            };
            let _ = tx.send(result);
        });
        cx.spawn(async move |this, cx| {
            let result = rx.recv_async().await;
            // Cancelled after some items failed or with one half deleted: both are said.
            let stopped = matches!(result, Ok(Err(ShellError::Stopped { .. })));
            let result = match result {
                Ok(result) => result.map_err(|e| e.to_string()),
                // The thread died without an answer.
                Err(_) => Err(t!("ops.crashed").into_owned()),
            };
            // Recorded even if the page was closed meanwhile.
            cx.update(|cx| {
                cx.set_global(Running(None));
                RecycleCatalog::refresh_if_present(catalog_shell, cx);
                if let Some(id) = center_job {
                    OpCenter::finish(cx, id, PURGE_VERB, &result);
                }
            });
            let _ = this.update(cx, |this, cx| {
                if let Some(paths) = purge_paths {
                    cx.emit(RecycleEvent::Purged {
                        paths,
                        removed: matches!(&result, Ok(OpOutcome::Done)),
                    });
                }
                this.notice = match &result {
                    Ok(OpOutcome::Done) => Some(
                        match job {
                            Job::Restore => tn!("recycle.restored", count),
                            Job::Purge => tn!("recycle.purged", count),
                        }
                        .into_owned()
                        .into(),
                    ),
                    Ok(OpOutcome::Cancelled) => match job {
                        Job::Purge => {
                            Some(t!("ops.cancelled", op = t!(PURGE_VERB)).into_owned().into())
                        }
                        // The user canceled in the Windows dialog; no need to say it again.
                        Job::Restore => None,
                    },
                    Err(_) if stopped => {
                        Some(t!("ops.cancelled", op = t!(PURGE_VERB)).into_owned().into())
                    }
                    Err(_) => None,
                };
                this.failure_keys.take = result.is_err();
                this.failure = result.err().map(|why| {
                    if stopped {
                        return why.into();
                    }
                    let op = match job {
                        Job::Restore => t!("recycle.restore"),
                        Job::Purge => t!(PURGE_VERB),
                    };
                    t!("ops.failed", op = op, error = why).into_owned().into()
                });
                this.selected.clear();
                this.selected_bytes.take();
                this.selection_anchor = None;
                this.cursor = None;
                // The Running observer reloads every open page once.
                cx.emit(RecycleEvent::Changed);
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for RecycleBin {
    #[expect(
        clippy::too_many_lines,
        reason = "keep the view modes together in the same GPUI element tree"
    )]
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::redraw::drawing(cx.entity_id());
        self.sync_menu_keys(window, cx);
        self.sync_ask_keys(window, cx);
        self.sync_failure_keys(window, cx);
        self.show_checks = crate::settings::SettingsStore::global(cx)
            .read(cx)
            .settings
            .item_checkboxes();
        let footer = crate::settings::SettingsStore::global(cx)
            .read(cx)
            .settings
            .status_chip;
        let columns = self.column_count(self.list_bounds.get().size.width);
        if columns != self.columns {
            self.columns = columns;
            self.reveal_cursor();
        }
        // The original location column shows while the list leaves Name its minimum beside it,
        // however wide the window is: a sidebar or a dragged column takes room too (#1948).
        let wide = self.location_room() >= theme::scaled_px(88.);
        let body = if let Some(error) = self.error.clone().filter(|_| self.items.is_empty()) {
            message(Icon::Trash, error, None)
        } else if self.shows_loading() {
            message(Icon::Trash, t!("recycle.loading").into_owned().into(), None)
        } else if self.items.is_empty() {
            message(
                Icon::Trash,
                t!("recycle.empty").into_owned().into(),
                Some(t!("recycle.empty_hint").into_owned().into()),
            )
        } else if self.row_count() == 0 {
            message(Icon::Search, t!("list.no_match").into_owned().into(), None)
        } else {
            let list = uniform_list(
                "recycle-rows",
                self.row_count().div_ceil(self.columns),
                cx.processor(move |this, range: Range<usize>, window, cx| {
                    this.render_rows(range, wide, window, cx)
                }),
            )
            .track_scroll(&self.scroll)
            .pt(theme::s_4())
            .flex_1();
            div()
                .relative()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .debug_selector(|| "recycle-list".to_owned())
                .on_mouse_down(MouseButton::Left, cx.listener(Self::start_marquee))
                .child(self.track_marquee(cx))
                .child(list)
                .children(self.marquee_outline())
                .child(crate::scrollbar::scrollbar(
                    self.scroll.0.borrow().base_handle.clone(),
                    Rc::clone(&self.scrollbar_drag),
                ))
                .into_any_element()
        };
        let focused = self.focus.is_focused(window) && self.takes_composed_text();
        if !focused {
            self.list_ime.clear();
            self.typeahead.reset();
        }
        div()
            .id("recycle-bin")
            .a11y_list(|| t!("recycle.title").into_owned(), self.row_count())
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .children(self.list_ime.render(focused, &self.focus, cx))
            .on_key_down(cx.listener(Self::modified_navigation))
            .on_action(cx.listener(|this, _: &RecycleClose, _, cx| this.close(cx)))
            .on_action(cx.listener(|this, _: &RecycleSelectAll, _, cx| this.select_all(cx)))
            .on_action(
                cx.listener(|this, _: &crate::explorer::ops::DeleteFiles, _, cx| {
                    this.ask_purge_chosen(cx);
                }),
            )
            .on_action(
                cx.listener(|this, _: &crate::explorer::ops::DeletePermanently, _, cx| {
                    this.ask_purge_chosen(cx);
                }),
            )
            .on_action(cx.listener(|this, _: &RecycleReload, _, cx| this.reload(cx)))
            .on_action(cx.listener(|this, _: &RecycleUp, window, cx| {
                this.move_cursor(false, this.columns, window.modifiers(), cx);
            }))
            .on_action(cx.listener(|this, _: &RecycleDown, window, cx| {
                this.move_cursor(true, this.columns, window.modifiers(), cx);
            }))
            .on_action(cx.listener(|this, _: &RecycleLeft, window, cx| {
                this.move_cursor(false, 1, window.modifiers(), cx);
            }))
            .on_action(cx.listener(|this, _: &RecycleRight, window, cx| {
                this.move_cursor(true, 1, window.modifiers(), cx);
            }))
            .on_action(cx.listener(|this, _: &ViewDetails, _, cx| {
                this.set_mode(ViewMode::Details, None, cx);
            }))
            .on_action(cx.listener(|this, _: &ViewIconsExtraLarge, _, cx| {
                this.set_mode(ViewMode::Icons, Some(IconSize::EXTRA_LARGE), cx);
            }))
            .on_action(cx.listener(|this, _: &ViewIcons, _, cx| {
                this.set_mode(ViewMode::Icons, Some(IconSize::LARGE), cx);
            }))
            .on_action(cx.listener(|this, _: &ViewIconsMedium, _, cx| {
                this.set_mode(ViewMode::Icons, Some(IconSize::MEDIUM), cx);
            }))
            .on_action(cx.listener(|this, _: &ViewIconsSmall, _, cx| {
                this.set_mode(ViewMode::Icons, Some(IconSize::SMALL), cx);
            }))
            .on_scroll(cx.listener(Self::zoom))
            .on_action(cx.listener(|this, _: &RecycleConfirm, _, cx| this.confirm(cx)))
            .on_action(cx.listener(|this, _: &RecycleMenu, _, cx| this.menu_from_keys(cx)))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .child(self.render_commands(footer, cx))
            .when(
                self.view == ViewMode::Details && !self.items.is_empty(),
                |d| d.child(self.render_header(wide, cx)),
            )
            .child(
                if self.view == ViewMode::Columns && !self.items.is_empty() {
                    div()
                        .flex()
                        .flex_1()
                        .min_h_0()
                        .child(body)
                        .child(self.preview_column(window, cx))
                        .into_any_element()
                } else {
                    body
                },
            )
            .when(footer, |d| d.child(self.status_controls(true, cx)))
            .children(self.render_toasts(cx))
            .children(self.render_menu(window, cx))
            .children(self.render_menu_keys(cx))
            .children(self.render_ask(cx))
    }
}

impl RecycleBin {
    /// What's running or just finished, otherwise item count and size.
    fn status(&self, cx: &App) -> SharedString {
        match (Self::busy(cx), &self.notice) {
            (Some(Job::Restore), _) => t!("recycle.restoring").into_owned().into(),
            (Some(Job::Purge), _) => t!("recycle.purging").into_owned().into(),
            (None, Some(notice)) => notice.clone(),
            (None, None) if self.unreadable > 0 => tn!("recycle.unreadable", self.unreadable)
                .into_owned()
                .into(),
            (None, None) if self.items.is_empty() => SharedString::default(),
            (None, None) if !self.selected.is_empty() => t!(
                "recycle.selected",
                count = format_count(self.selected.len()),
                size = format_size(*self.selected_bytes.get_or_init(|| {
                    self.selected
                        .iter()
                        .filter_map(|&ix| self.items.get(ix))
                        .fold(0u64, |sum, item| sum.saturating_add(item.size))
                }))
            )
            .into_owned()
            .into(),
            // The first items of a big bin show while the rest is read.
            (None, None) if self.listing.as_ref().is_some_and(|l| l.pending.is_none()) => {
                tn!("recycle.listing", self.items.len()).into_owned().into()
            }
            (None, None) => tn!(
                "recycle.summary",
                self.row_count(),
                size = format_size(self.shown_bytes)
            )
            .into_owned()
            .into(),
        }
    }

    /// Closes the error message; the keyboard on its Close goes back to the items.
    fn close_failure(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.failure = None;
        if self.failure_keys.close.is_focused(window) {
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    /// Each frame: a failed restore or delete puts the keyboard on the message's Close when it
    /// was on the items, and a Close that is gone gives it back (#795).
    fn sync_failure_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let take = std::mem::take(&mut self.failure_keys.take);
        if self.failure.is_none() {
            if self.failure_keys.close.is_focused(window) {
                window.focus(&self.focus, cx);
            }
            return;
        }
        if take && self.focus.is_focused(window) {
            window.focus(&self.failure_keys.close, cx);
        }
    }

    /// Bottom right, like the file list's: the running permanent delete (progress, Cancel) and
    /// what failed (Close).
    fn render_toasts(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let mut toasts: Vec<AnyElement> = Vec::new();
        if let Some(progress) = &Self::progress(cx) {
            // Like the file list: a short delete is only in the operation center.
            crate::op_center::ToastDelays::track(cx, "purge", true);
            let view = cx.entity_id();
            if crate::op_center::ToastDelays::shown(cx, view, "purge") {
                toasts.push(Explorer::op_toast(progress, PURGE_VERB, cx));
            }
        } else {
            crate::op_center::ToastDelays::track(cx, "purge", false);
        }
        if let Some(failure) = &self.failure {
            toasts.push(
                div()
                    .key_context(TOAST_CONTEXT)
                    .on_action(cx.listener(|this, _: &RecycleToastPress, window, cx| {
                        this.close_failure(window, cx);
                    }))
                    .on_action(cx.listener(|this, _: &RecycleToastLeave, window, cx| {
                        window.focus(&this.focus, cx);
                        cx.notify();
                    }))
                    .child(crate::explorer::error_toast_keyed(
                        "recycle-error",
                        failure.to_string(),
                        cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.close_failure(window, cx);
                        }),
                        &self.failure_keys.close,
                    ))
                    .into_any_element(),
            );
        }
        if toasts.is_empty() {
            return None;
        }
        // Keep the alerts and their buttons within the page's accessibility tree.
        Some(
            div()
                .absolute()
                .bottom(theme::h_ctl() + theme::s_16())
                .left(theme::s_16())
                .right(theme::s_16())
                .flex()
                .justify_end()
                .child(
                    div()
                        .w(theme::scaled_px(360.))
                        .max_w_full()
                        .flex()
                        .flex_col()
                        .gap(theme::s_8())
                        .children(toasts),
                )
                .into_any_element(),
        )
    }

    fn column_count(&self, width: Pixels) -> usize {
        if self.view != ViewMode::Icons {
            return 1;
        }
        (((width - theme::s_8() * 2.) / self.icon_size.tile().w).floor() as usize).max(1)
    }

    fn initial_icon_size(cx: &mut App) -> IconSize {
        crate::settings::SettingsStore::global(cx)
            .read(cx)
            .settings
            .default_icon_size
    }

    fn picture_size(&self) -> Pixels {
        match self.view {
            ViewMode::Details | ViewMode::Columns => theme::icon(),
            ViewMode::Icons => self.icon_size.tile().image,
        }
    }

    fn reveal_cursor(&self) {
        let row = self
            .cursor
            .and_then(|ix| self.row_of(ix))
            .unwrap_or_default();
        self.scroll
            .scroll_to_item(row / self.columns, ScrollStrategy::Nearest);
    }

    fn set_mode(&mut self, mode: ViewMode, size: Option<IconSize>, cx: &mut Context<Self>) {
        if self.ask.is_open() {
            return;
        }
        self.view_menu = false;
        self.marquee = None;
        self.view = mode;
        if let Some(size) = size {
            self.icon_size = size;
        }
        self.columns = self.column_count(self.list_bounds.get().size.width);
        self.reveal_cursor();
        cx.notify();
    }

    fn zoom(&mut self, event: &gpui::ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !event.modifiers.control || self.view == ViewMode::Columns {
            return;
        }
        cx.stop_propagation();
        let notches =
            crate::explorer::wheel_notches(event.delta, crate::explorer::lines_per_notch());
        let steps = crate::explorer::take_steps(&mut self.wheel, notches);

        match crate::explorer::icon_zoom(self.view, self.icon_size, steps) {
            Some(ZoomTarget::Details) => self.set_mode(ViewMode::Details, None, cx),
            Some(ZoomTarget::Icons(size)) => self.set_mode(ViewMode::Icons, Some(size), cx),
            None => {}
        }
    }

    fn toggle_view_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.view_menu = !self.view_menu;
        cx.notify();
    }

    fn view_picker(&self, footer: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let button = Explorer::view_options_button(self.view_menu)
            .a11y_open_close(
                self.view_menu,
                cx.entity().downgrade(),
                Self::toggle_view_menu,
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.toggle_view_menu(window, cx);
                }),
            );
        let options = div()
            .relative()
            .flex_none()
            .child(button)
            .when(self.view_menu, |d| {
                let menu = self.view_menu_panel(cx);
                if footer {
                    d.child(Explorer::view_options_above(menu))
                } else {
                    d.child(Explorer::view_options_flyout(menu))
                }
            });
        Explorer::layout_switcher(self.view, cx, |this, mode, window, cx| {
            window.focus(&this.focus, cx);
            this.set_mode(mode, None, cx);
        })
        .child(options)
    }

    fn view_menu_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let options = [
            (
                ViewMode::Details,
                None,
                Icon::ViewList,
                t!("menu.view_details").into_owned(),
            ),
            (
                ViewMode::Icons,
                Some(IconSize::SMALL),
                Icon::ViewGrid,
                IconSize::SMALL.label().into_owned(),
            ),
            (
                ViewMode::Icons,
                Some(IconSize::MEDIUM),
                Icon::ViewGrid,
                IconSize::MEDIUM.label().into_owned(),
            ),
            (
                ViewMode::Icons,
                Some(IconSize::LARGE),
                Icon::ViewGrid,
                IconSize::LARGE.label().into_owned(),
            ),
            (
                ViewMode::Icons,
                Some(IconSize::EXTRA_LARGE),
                Icon::ViewGrid,
                IconSize::EXTRA_LARGE.label().into_owned(),
            ),
            (
                ViewMode::Columns,
                None,
                Icon::ViewColumns,
                t!("settings.view_columns").into_owned(),
            ),
        ];
        div()
            .id("recycle-view-menu")
            .flex()
            .flex_col()
            .occlude()
            .p(theme::s_4())
            .bg(theme::surface())
            .rounded(theme::r_8())
            .shadow(theme::elev_2())
            .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, _, cx| {
                this.view_menu = false;
                cx.notify();
            }))
            .children(
                options
                    .into_iter()
                    .enumerate()
                    .map(|(i, (mode, size, icon, label))| {
                        let active =
                            mode == self.view && size.is_none_or(|size| size == self.icon_size);
                        div()
                            .id(("recycle-mode", i))
                            .debug_selector(move || format!("recycle-mode-{i}"))
                            .flex()
                            .items_center()
                            .gap(theme::s_8())
                            .cursor_pointer()
                            .rounded(theme::r_8())
                            .px(theme::s_12())
                            .h(theme::h_row())
                            .whitespace_nowrap()
                            .when(active, |d| d.bg(theme::selection()))
                            .hover(|s| s.bg(theme::wash()))
                            .child(svg().path(icon.path()).size(theme::icon()))
                            .child(label)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.set_mode(mode, size, cx);
                            }))
                    }),
            )
            .when(self.view != ViewMode::Details, |d| {
                let sort_columns = [
                    (Column::Name, t!("col.name")),
                    (Column::From, t!("recycle.col_from")),
                    (Column::Deleted, t!("recycle.col_deleted")),
                    (Column::Size, t!("col.size")),
                ];
                d.child(div().h(px(1.)).bg(theme::line()))
                    .children(sort_columns.into_iter().map(|(column, label)| {
                        div()
                            .flex()
                            .px(theme::s_12())
                            .h(theme::h_row())
                            .child(self.header_cell(label, column, None, cx))
                    }))
            })
            .into_any_element()
    }

    fn preview_column(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let selected = self
            .cursor
            .and_then(|ix| self.row_of(ix).map(|row| (row, ix)));
        div()
            .w(gpui::relative(0.42))
            .min_w_0()
            .border_l_1()
            .border_color(theme::line())
            .p(theme::s_12())
            .flex()
            .flex_col()
            .items_center()
            .gap(theme::s_12())
            .overflow_hidden()
            .when_some(selected, |d, (row, ix)| {
                let item = &self.items[ix];
                let size = IconSize::EXTRA_LARGE.tile().image;
                let image = self
                    .row_icons(row..row + 1, size, window, cx)
                    .pop()
                    .flatten();
                d.child(image.map_or_else(
                    || kind_icon(kind_of(item), size),
                    |image| crate::media::icon_element(image, size),
                ))
                .child(
                    div()
                        .w_full()
                        .text_center()
                        .truncate()
                        .child(item.name.clone()),
                )
                .child(
                    div()
                        .w_full()
                        .text_color(theme::text_muted())
                        .child(item.from.display().to_string()),
                )
                .child(format_size(item.size))
                .children(item.deleted.map(|date| {
                    self.shell
                        .format_time_with(date, crate::prefs::date_format())
                }))
            })
            .into_any_element()
    }

    fn status_controls(&self, footer: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let status = self.status(cx);
        div()
            .flex()
            .items_center()
            .gap(theme::s_4())
            .min_w_0()
            .when(footer, |d| {
                d.debug_selector(|| "status-row".to_owned())
                    .flex_none()
                    .h(theme::h_ctl())
                    .px(theme::s_16())
                    .text_size(theme::fs_12())
                    .text_color(theme::text_subtle())
            })
            .when(!footer, |d| d.flex_1().text_color(theme::text_muted()))
            .child(
                div()
                    .id("recycle-status")
                    .a11y_lazy(gpui::Role::Status, {
                        let status = status.clone();
                        move || status.to_string()
                    })
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(status),
            )
            .child(self.view_picker(footer, cx))
    }

    fn render_commands(&self, footer: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let idle = Self::busy(cx).is_none();
        let selected = !self.selected.is_empty();
        let some = idle && selected;
        let any = self.whole_bin_offered(cx);
        let can_delete = if selected { some } else { any };
        div()
            .flex_none()
            .h(theme::h_ctx())
            .px(theme::s_12())
            .flex()
            .items_center()
            .gap(theme::s_4())
            .border_b_1()
            .border_color(theme::line())
            .when(footer, |d| d.child(div().flex_1()))
            .when(!footer, |d| d.child(self.status_controls(false, cx)))
            .child(
                command(
                    "recycle-restore",
                    Icon::Restore,
                    t!("recycle.restore"),
                    some,
                    false,
                )
                .when(some, |d| {
                    d.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.restore_chosen(cx)))
                }),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(1.))
                    .h(theme::s_16())
                    .mx(theme::s_4())
                    .bg(theme::line()),
            )
            .child(
                command(
                    "recycle-restore-all",
                    Icon::Restore,
                    t!("recycle.restore_all"),
                    any,
                    false,
                )
                .when(any, |d| {
                    d.on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.ask(Job::Restore, this.items.as_ref().clone(), true, cx);
                    }))
                }),
            )
            .child(
                command(
                    if selected {
                        "recycle-purge"
                    } else {
                        "recycle-empty"
                    },
                    Icon::Trash,
                    if selected {
                        t!("recycle.purge")
                    } else {
                        t!("recycle.empty_bin")
                    },
                    can_delete,
                    true,
                )
                .when(can_delete, |d| {
                    d.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if selected {
                            this.ask_purge_chosen(cx);
                        } else if this.selected.is_empty() && this.whole_bin_offered(cx) {
                            this.ask(Job::Purge, this.items.as_ref().clone(), true, cx);
                        }
                    }))
                }),
            )
    }

    fn location_room(&self) -> Pixels {
        let checks = if self.show_checks {
            theme::icon() + theme::s_12()
        } else {
            px(0.)
        };
        self.list_bounds.get().size.width - name_min() - rows_fixed() + theme::col_location()
            - checks
    }

    fn location_width(&self) -> Pixels {
        let min = theme::scaled_px(88.);
        self.location_width
            .unwrap_or_else(theme::col_location)
            .clamp(min, self.location_room().max(min))
    }

    fn fit_location(&mut self, window: &Window, cx: &mut Context<Self>) {
        let longest = self
            .shown_items()
            .take(256)
            .map(|ix| {
                crate::explorer::text_width(
                    window,
                    &self.items[ix].from.to_string_lossy(),
                    theme::fs_14(),
                    gpui::FontWeight::NORMAL,
                )
            })
            .fold(px(0.), Pixels::max);
        self.location_width = Some((theme::s_12() + longest).min(self.location_room()));
        cx.notify();
    }

    fn render_header(&self, wide: bool, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_none()
            .items_center()
            .h(theme::h_header())
            .mx(theme::s_8())
            .px(theme::s_12())
            .gap(theme::s_12())
            .border_b_1()
            .border_color(theme::line())
            .text_size(theme::fs_12())
            .text_color(theme::text_subtle())
            .when(self.show_checks, |d| {
                d.child(div().w(theme::icon()).flex_none())
            })
            .child(div().w(theme::icon()).flex_none())
            .child(self.header_cell(t!("col.name"), Column::Name, None, cx))
            .when(wide, |d| {
                d.child(
                    self.header_cell(
                        t!("recycle.col_from"),
                        Column::From,
                        Some(self.location_width()),
                        cx,
                    )
                    .relative()
                    .child(
                        crate::splitter::Splitter::new(
                            "recycle-fit-from",
                            gpui::CursorStyle::ResizeColumn,
                        )
                        .dragging(self.location_drag.is_some())
                        .on_start(cx.listener(|this, e: &MouseDownEvent, _, cx| {
                            this.location_drag = Some((e.position.x, this.location_width()));
                            cx.notify();
                        }))
                        .on_double_click(cx.listener(|this, _, window, cx| {
                            this.location_drag = None;
                            this.fit_location(window, cx);
                        }))
                        .on_drag(cx.listener(|this, e: &gpui::MouseMoveEvent, _, cx| {
                            if let Some((x, width)) = this.location_drag {
                                this.location_width = Some(width + e.position.x - x);
                                this.location_width = Some(this.location_width());
                                cx.notify();
                            }
                        }))
                        .on_end(cx.listener(|this, _, _, cx| {
                            this.location_drag = None;
                            cx.notify();
                        }))
                        .render(
                            div()
                                .absolute()
                                .right_0()
                                .top_0()
                                .h_full()
                                .w(theme::s_8())
                                .flex()
                                .justify_center(),
                            div().w(px(1.)).h_full(),
                        )
                        .on_click(|_, _, cx| cx.stop_propagation()),
                    ),
                )
            })
            .child(self.header_cell(
                t!("recycle.col_deleted"),
                Column::Deleted,
                Some(crate::prefs::modified_width()),
                cx,
            ))
            .child(self.header_cell(
                t!("col.size"),
                Column::Size,
                Some(crate::prefs::size_width()),
                cx,
            ))
    }

    fn header_cell(
        &self,
        label: impl std::fmt::Display,
        column: Column,
        width: Option<Pixels>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let active = self.sort.0 == column;
        let arrow = active.then(|| {
            svg()
                .path(Icon::ChevronRight.path())
                .size(theme::icon_sm())
                .flex_none()
                .text_color(theme::text_muted())
                .with_transformation(gpui::Transformation::rotate(gpui::radians(
                    if self.sort.1 {
                        -std::f32::consts::FRAC_PI_2
                    } else {
                        std::f32::consts::FRAC_PI_2
                    },
                )))
        });
        let label: SharedString = label.to_string().into();
        let cell = div()
            .id(SharedString::from(format!("recycle-header-{column:?}")))
            .debug_selector(move || format!("recycle-header-{column:?}"))
            .a11y_column_header(label.clone(), active.then_some(self.sort.1))
            .flex()
            .h_full()
            .items_center()
            .gap(theme::s_4())
            .cursor_pointer()
            .hover(|s| s.text_color(theme::text()))
            .when(active, |d| {
                d.text_color(theme::text_muted())
                    .font_weight(theme::FW_STRONG)
            })
            .child(label)
            .children(arrow)
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.set_sort(column, cx);
            }));
        match width {
            Some(w) if column == Column::Size => cell.w(w).flex_none().justify_end(),
            Some(w) => cell.w(w).flex_none(),
            None => cell.flex_1().min_w_0(),
        }
    }

    fn row_icons(
        &self,
        range: Range<usize>,
        picture_size: Pixels,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<Option<Arc<gpui::RenderImage>>> {
        crate::media::MediaStore::existing(cx).map_or_else(Vec::new, |media| {
            use crate::media::MediaKey;
            let size = f32::from(picture_size);
            let scale = window.scale_factor();
            let keys: Vec<_> = range
                .clone()
                .filter_map(|row| {
                    let item = self.items.get(self.item_at(row)?)?;
                    let key = if item.is_dir {
                        MediaKey::windows_folder(size, scale)
                    } else {
                        MediaKey::windows_type(
                            item.name.rsplit_once('.').map_or("", |(_, ext)| ext),
                            size,
                            scale,
                        )
                    };
                    let exact = (picture_size > theme::icon() && !item.is_dir)
                        .then(|| {
                            let path = Path::new(&item.now);
                            let entry = iris_core::Entry::new(
                                path.file_name()?.to_str()?,
                                iris_core::EntryKind::File,
                                item.size,
                                item.deleted,
                                0,
                            );
                            MediaKey::grid_picture(
                                path.parent()?,
                                &entry,
                                (size * scale).ceil() as u32,
                                false,
                            )
                        })
                        .flatten();
                    Some((key, exact))
                })
                .collect();
            let owner = cx.entity_id();
            media.update(cx, |media, cx| {
                media.drawing(window.window_handle().window_id(), owner, cx);
                media.window_icons(owner, &keys, cx)
            })
        })
    }

    #[expect(
        clippy::too_many_lines,
        reason = "keep the view modes together in the same GPUI element tree"
    )]
    fn render_rows(
        &mut self,
        range: Range<usize>,
        wide: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let cols = self.columns;
        let grid = self.view == ViewMode::Icons;
        let tile = self.icon_size.tile();
        let range = range.start * cols..(range.end * cols).min(self.row_count());
        let date_format = crate::prefs::date_format();
        let show_extensions = crate::settings::SettingsStore::global(cx)
            .read(cx)
            .settings
            .show_extensions;
        let icons = self.row_icons(range.clone(), self.picture_size(), window, cx);
        let first = range.start;
        let cells = range.filter_map(|row| {
            let ix = self.item_at(row)?;
            let item = self.items.get(ix)?;
            let selected = self.selected.contains(&ix);
            let kind = kind_of(item);
            let drag = self
                .runner
                .clone()
                .filter(|_| self.marquee.is_none() && Self::busy(cx).is_none())
                .map(|source| {
                    DraggedFiles::from_recycled(
                        source,
                        RecycledDrag {
                            page: cx.weak_entity(),
                            ix,
                        },
                    )
                });
            let deleted = item.deleted.map_or_else(String::new, |time| {
                self.shell.format_time_with(time, date_format)
            });
            let size = if item.is_dir && item.size == 0 {
                String::new()
            } else {
                format_size(item.size)
            };
            // The outer box fills the list width with side margins; the inner one is the row
            // (columns aligned with the header).
            let label = || item_a11y_label(item, &deleted, &size);
            let row = div()
                .id(("recycle-row", ix))
                .debug_selector(move || format!("recycle-row-{row}"))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        if !event.modifiers.shift
                            && !event.modifiers.control
                            && !this.selected.contains(&ix)
                        {
                            let name = &this.items[ix].name;
                            let checks = if this.show_checks {
                                theme::icon() + theme::s_12()
                            } else {
                                px(0.)
                            };
                            let text_end = this.list_bounds.get().left()
                                + theme::s_8()
                                + theme::s_12() * 3.
                                + this.picture_size()
                                + checks
                                + crate::explorer::text_width(
                                    window,
                                    name,
                                    theme::fs_14(),
                                    gpui::FontWeight::NORMAL,
                                );
                            if grid || event.position.x <= text_end {
                                this.selected = BTreeSet::from([ix]);
                                this.selected_bytes.take();
                                this.selection_anchor = Some(ix);
                                this.cursor = Some(ix);
                                cx.notify();
                            }
                        }
                    }),
                )
                .a11y_item(row, selected, self.cursor == Some(ix), label)
                .relative()
                .when(grid, |d| {
                    d.flex_col()
                        .w(tile.w)
                        .h(tile.h)
                        .flex_none()
                        .pt(theme::s_4())
                        .px(theme::s_4())
                        .gap(theme::s_4())
                        .text_size(theme::fs_12())
                        .text_center()
                })
                .when(!grid, |d| {
                    d.w_full()
                        .h(theme::h_row())
                        .px(theme::s_12())
                        .gap(theme::s_12())
                })
                .flex()
                .items_center()
                .rounded(theme::r_8())
                .when(selected, |d| d.bg(theme::selection()))
                .when(!selected, |d| d.hover(|s| s.bg(theme::wash())))
                .children(self.cursor_probe(ix))
                .tooltip(crate::workspace::tooltip(format!(
                    "{}\n{}\n{}  {}",
                    item.name,
                    item.from.display(),
                    size,
                    deleted
                )))
                .when(self.show_checks, |d| {
                    use crate::explorer::checks::{Check, check_box};
                    d.relative().child(
                        div()
                            .id(("recycle-check", ix))
                            .w(theme::icon())
                            .flex_none()
                            .when(grid, |d| d.absolute().top_0().left_0())
                            .child(check_box(
                                if selected { Check::On } else { Check::Off },
                                true,
                            ))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                if !this.selected.remove(&ix) {
                                    this.selected.insert(ix);
                                }
                                this.selected_bytes.take();
                                this.selection_anchor = Some(ix);
                                this.cursor = Some(ix);
                                cx.notify();
                            })),
                    )
                })
                .child(icons.get(row - first).cloned().flatten().map_or_else(
                    || kind_icon(kind, self.picture_size()),
                    |image| crate::media::icon_element(image, self.picture_size()),
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .when(grid, |d| d.w_full().overflow_hidden().line_clamp(2))
                        .when(!grid, gpui::Styled::truncate)
                        .child(SharedString::from(if show_extensions || item.is_dir {
                            item.name.clone()
                        } else {
                            std::path::Path::new(&item.name)
                                .file_stem()
                                .and_then(|name| name.to_str())
                                .unwrap_or(&item.name)
                                .to_owned()
                        })),
                )
                .when(self.view == ViewMode::Details, |d| {
                    d.when(wide, |d| {
                        d.child(
                            div()
                                .w(self.location_width())
                                .flex_none()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                // Elide the start of long paths; the last folder is what matters.
                                .text_ellipsis_start()
                                .text_color(theme::text_muted())
                                .child(SharedString::from(item.from.display().to_string())),
                        )
                    })
                    .child(
                        div()
                            .w(crate::prefs::modified_width())
                            .flex_none()
                            .text_color(theme::text_muted())
                            .child(deleted),
                    )
                    .child(
                        div()
                            .w(crate::prefs::size_width())
                            .flex_none()
                            .flex()
                            .justify_end()
                            .text_color(theme::text_muted())
                            .child(size),
                    )
                })
                .when_some(drag, |d, dragged| {
                    d.on_drag(dragged, |dragged, grab, _, cx| {
                        let preview = DragPreview::start(dragged, grab, cx);
                        cx.new(|_| preview)
                    })
                })
                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                    this.click_row(ix, event, cx);
                }))
                .on_mouse_up(
                    MouseButton::Right,
                    cx.listener(move |this, event: &gpui::MouseUpEvent, _, cx| {
                        this.open_menu(ix, event.position, cx);
                    }),
                );
            Some(row.into_any_element())
        });
        let mut cells = cells.peekable();
        let mut lines = Vec::new();
        while cells.peek().is_some() {
            lines.push(
                div()
                    .w_full()
                    .flex()
                    .px(theme::s_8())
                    .children(cells.by_ref().take(cols))
                    .into_any_element(),
            );
        }
        lines
    }

    /// On the cursor's row: notes where it is drawn, for the menu the keyboard opens there.
    fn cursor_probe(&self, ix: usize) -> Option<AnyElement> {
        (self.cursor == Some(ix)).then(|| {
            let cell = Rc::clone(&self.cursor_at);
            canvas(move |bounds, _, _| cell.set(Some(bounds)), |_, (), _, _| {})
                .absolute()
                .size_full()
                .into_any_element()
        })
    }

    /// Context menu: restore, open original location (single selection), delete permanently. It
    /// is drawn in a window of its own (`popup.rs`); what stays here is the scrim that closes it.
    fn render_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (position, popup) = self.menu.as_mut()?;
        let at = crate::popup::to_screen(window, *position);
        popup.ensure(
            || crate::popup::Anchor::At(at.0, at.1),
            |this: &mut Self| this.menu.as_mut().map(|(_, popup)| popup),
            |this, _, _, cx| Some(this.menu_panel(cx)),
            |this, _, cx| {
                this.menu = None;
                cx.notify();
            },
            window,
            cx,
        );
        let viewport = window.viewport_size();
        let scrim = deferred(
            anchored().position(point(px(0.), px(0.))).child(
                div()
                    .id("recycle-menu-scrim")
                    .w(viewport.width)
                    .h(viewport.height)
                    .occlude()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.menu = None;
                            cx.notify();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, _: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.menu = None;
                            cx.notify();
                        }),
                    ),
            ),
        )
        .with_priority(1);
        Some(scrim.into_any_element())
    }

    /// The context menu's rows, drawn in its own window.
    fn menu_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        use crate::components::MenuRow;
        let one = self.selected.len() == 1;
        let picks = self.menu_picks();
        let lit = |pick: MenuPick| {
            self.menu_row
                .and_then(|row| picks.get(row))
                .is_some_and(|(p, _)| *p == pick)
        };
        // A menu like the file list's: its surface, rows and motion.
        div()
            .id("recycle-menu")
            .role(gpui::Role::Menu)
            .occlude()
            .w(theme::menu_min_w())
            .py(theme::menu_inset())
            .flex()
            .flex_col()
            .map(theme::menu_surface)
            .ui_font()
            .text_size(theme::fs_14())
            .text_color(theme::text())
            .child(
                MenuRow::new("recycle-menu-restore", t!("recycle.restore").into_owned())
                    .icon(Icon::Restore)
                    .highlighted(lit(MenuPick::Restore))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.restore_chosen(cx))),
            )
            .when(one, |d| {
                d.child(
                    MenuRow::new("recycle-menu-origin", t!("recycle.open_from").into_owned())
                        .icon(Icon::Open)
                        .highlighted(lit(MenuPick::Origin))
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.open_origin(cx))),
                )
            })
            .child(
                div()
                    .h(px(1.))
                    .mx(theme::s_12())
                    .my(theme::s_4())
                    .bg(theme::line()),
            )
            .child(
                MenuRow::new("recycle-menu-cut", t!("menu.cut").into_owned())
                    .icon(Icon::Cut)
                    .highlighted(lit(MenuPick::Cut))
                    .on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| this.run_pick(MenuPick::Cut, cx)),
                    ),
            )
            .when(one, |d| {
                d.child(
                    MenuRow::new(
                        "recycle-menu-properties",
                        t!("menu.properties").into_owned(),
                    )
                    .icon(Icon::Info)
                    .highlighted(lit(MenuPick::Properties))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.run_pick(MenuPick::Properties, cx);
                    })),
                )
            })
            .child(
                MenuRow::new("recycle-menu-purge", t!("recycle.purge").into_owned())
                    .icon(Icon::Trash)
                    .danger(true)
                    .highlighted(lit(MenuPick::Purge))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.ask_purge_chosen(cx))),
            )
            .with_animation(
                "recycle-menu-appear",
                crate::motion::menu_enter(),
                crate::motion::fade_in,
            )
            .into_any_element()
    }

    pub(crate) fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_open = true;
        self.search
            .update(cx, |search, cx| search.focus(window, cx));
        cx.notify();
    }

    pub(crate) fn computer_search_query(&self, cx: &App) -> Option<String> {
        (!self.ask.is_open() && self.menu.is_none()).then(|| self.search.read(cx).query(cx))
    }

    pub(crate) fn visible_search_box(&self) -> Option<Entity<SearchBox>> {
        self.search_open.then(|| self.search.clone())
    }

    pub(crate) fn reveal_result(&mut self, now: String, cx: &mut Context<Self>) {
        self.reveal = Some(now);
        self.search_open = false;
        self.search.update(cx, SearchBox::clear);
        self.select_pending_result();
        if self.reveal.is_some() && self.listing.is_none() {
            self.reload(cx);
        }
        cx.notify();
    }

    fn select_pending_result(&mut self) {
        let Some(now) = self.reveal.as_ref() else {
            return;
        };
        let Some(ix) = self.items.iter().position(|item| &item.now == now) else {
            return;
        };
        let Some(row) = self.row_of(ix) else {
            return;
        };
        self.reveal = None;
        self.selected = BTreeSet::from([ix]);
        self.selected_bytes.take();
        self.selection_anchor = Some(ix);
        self.cursor = Some(ix);
        self.scroll
            .scroll_to_item(row / self.columns, ScrollStrategy::Nearest);
    }

    /// Confirmation dialog over the page: Enter confirms, Esc or clicking outside cancels (and it
    /// fades out).
    fn render_ask(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        use crate::components::{Button, Dialog, DialogButtons};
        let dialog = self.ask.render(|ask, _| {
            let (title, body, ok) = ask.text();
            let danger = ask.job == Job::Purge;
            Some(
                Dialog::new("recycle-ask", title)
                    .alert(true)
                    .focus_scope(&self.ask_keys.scope)
                    .message(body)
                    .on_cancel({
                        let this = cx.weak_entity();
                        move |_, cx| {
                            let _ = this.update(cx, Self::dismiss_ask);
                        }
                    })
                    .buttons(
                        DialogButtons::new(
                            Button::new("recycle-ask-cancel", t!("confirm.cancel").into_owned())
                                .track_focus(&self.ask_keys.cancel)
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.dismiss_ask(cx);
                                })),
                            Button::new("recycle-ask-ok", ok)
                                .track_focus(&self.ask_keys.ok)
                                .on_click(
                                    cx.listener(|this, _: &ClickEvent, _, cx| this.confirm(cx)),
                                ),
                        )
                        .danger(danger),
                    ),
            )
        })?;
        Some(deferred(dialog).with_priority(3).into_any_element())
    }

    /// Cancels the open confirmation: it fades out.
    fn dismiss_ask(&mut self, cx: &mut Context<Self>) {
        crate::components::DialogSlot::dismiss(self, |this| &mut this.ask, None, cx);
    }
}

/// The search box on the Recycle Bin filters it, by name and by original location.
impl FilterPage for RecycleBin {
    fn filter_target(&self) -> Option<FilterTarget> {
        Some(FilterTarget::Items)
    }

    fn search_scope(&self) -> (Icon, SharedString) {
        (Icon::Trash, t!("recycle.title").into_owned().into())
    }

    fn search_placeholder(&self) -> SharedString {
        t!("recycle.search_placeholder").into_owned().into()
    }

    #[cfg(test)]
    fn search_box(&self) -> Option<Entity<SearchBox>> {
        Some(self.search.clone())
    }
}

impl FilterItems for RecycleBin {
    /// The name fuzzily, as a folder's names; the original location by the words typed.
    const FIELDS: &'static [FieldMatch] = search::FIELDS;

    fn item_filter(&mut self) -> &mut ItemFilter {
        &mut self.filter
    }

    fn filter_revision(&self) -> u64 {
        self.revision
    }

    fn filter_rows(&self) -> Vec<Box<[String]>> {
        self.items
            .iter()
            .map(|item| vec![item.name.clone(), item.from.display().to_string()].into_boxed_slice())
            .collect()
    }

    /// Items filtered out leave the selection and the cursor, as in a folder, so Restore and
    /// Delete only ever act on rows that show.
    fn show_filtered(
        &mut self,
        shown: Option<Arc<[usize]>>,
        new_query: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(rows) = &shown {
            self.selected.retain(|ix| rows.binary_search(ix).is_ok());
            self.selected_bytes.take();
            if self
                .cursor
                .is_some_and(|ix| rows.binary_search(&ix).is_err())
            {
                self.selection_anchor = None;
                self.cursor = None;
            }
        }
        self.marquee = None;
        self.shown = shown;
        self.update_shown_bytes();
        self.select_pending_result();
        if self.shown.is_none() && self.search.read(cx).query(cx).is_empty() {
            self.search_open = false;
        }
        if new_query {
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
        self.notice = None;
        cx.notify();
    }

    /// Enter: on to the list, like Down (there is nothing to open here).
    fn filter_confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.filter_to_list(true, window, cx);
    }

    fn filter_to_list(&mut self, select_first: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.search_open = !self.search.read(cx).query(cx).is_empty();
        window.focus(&self.focus, cx);
        if select_first
            && self.cursor.is_none()
            && let Some(first) = self.item_at(0)
        {
            self.selection_anchor = Some(first);
            self.cursor = Some(first);
            self.selected = BTreeSet::from([first]);
            self.selected_bytes.take();
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
        cx.notify();
    }
}

/// Screen reader name of a row: name, original location, date deleted and size.
fn item_a11y_label(item: &RecycledItem, deleted: &str, size: &str) -> String {
    let from = item.from.display().to_string();
    crate::a11y::item_label(&item.name, &[from.as_str(), deleted, size])
}

/// Centered message (loading, empty, unreadable).
fn message(icon: Icon, title: SharedString, hint: Option<SharedString>) -> AnyElement {
    div()
        .flex_1()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(theme::s_8())
        .child(if icon == Icon::Trash {
            crate::media::stock_recycle_bin_icon(theme::icon_empty()).map_or_else(
                || {
                    svg()
                        .path(icon.path())
                        .size(theme::icon_empty())
                        .text_color(theme::text_subtle())
                        .into_any_element()
                },
                |image| crate::media::icon_element(image, theme::icon_empty()),
            )
        } else {
            svg()
                .path(icon.path())
                .size(theme::icon_empty())
                .text_color(theme::text_subtle())
                .into_any_element()
        })
        .child(
            div()
                .id("recycle-message")
                // Read in place of the list, which has no rows to read.
                .a11y_text({
                    let title = title.clone();
                    move || title.to_string()
                })
                .text_size(theme::fs_15())
                .text_color(theme::text_muted())
                .child(title),
        )
        .children(hint.map(|hint| {
            div()
                .text_size(theme::fs_12())
                .text_color(theme::text_subtle())
                .child(hint)
        }))
        .into_any_element()
}

/// Command bar button: icon plus label, dimmed when disabled. The same look as the actions in a
/// folder's context bar: quiet, and red only under the pointer when it deletes.
fn command(
    id: &'static str,
    icon: Icon,
    label: impl std::fmt::Display,
    enabled: bool,
    danger: bool,
) -> gpui::Stateful<gpui::Div> {
    use crate::components::{Button, ButtonVariant};
    Button::new(id, label.to_string())
        .icon(icon)
        .variant(if danger {
            ButtonVariant::QuietDanger
        } else {
            ButtonVariant::Quiet
        })
        .disabled(!enabled)
        .into_div()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str) -> RecycledItem {
        RecycledItem {
            now: format!(r"C:\$Recycle.Bin\S-1\$R{name}"),
            name: name.to_owned(),
            from: PathBuf::from(r"C:\o"),
            deleted: None,
            size: 1,
            is_dir: false,
        }
    }

    #[test]
    fn merging_new_batches_preserves_every_sort_and_stable_ties() {
        let mut items = ["Z", "a", "B", "a", "A", "z", "文件"].map(item);
        for (index, entry) in items.iter_mut().enumerate() {
            entry.now.push_str(&index.to_string());
            entry.size = (index % 3) as u64;
            entry.from = PathBuf::from(format!("folder{}", index % 2));
        }
        for column in [Column::Name, Column::From, Column::Deleted, Column::Size] {
            for ascending in [true, false] {
                let sort = (column, ascending);
                let mut expected = items.to_vec();
                RecycleBin::sort_items(&mut expected, sort);
                for split in 0..=items.len() {
                    let mut base = items[..split].to_vec();
                    let mut added = items[split..].to_vec();
                    RecycleBin::sort_items(&mut base, sort);
                    RecycleBin::sort_items(&mut added, sort);
                    assert_eq!(RecycleBin::merge_rows(&base, added, sort), expected);
                }
            }
        }
    }

    /// #660: the first batch goes at once, so the page shows it; then a few a second, and what
    /// is left at the end.
    #[test]
    fn batches_go_at_once_then_a_few_times_a_second() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let sent = |batch: Option<Vec<RecycledItem>>| batch.map(|b| b.len());
        let every = BATCH_EVERY.as_millis() as u64;
        let mut batcher = Batcher::default();
        assert_eq!(
            sent(batcher.add(vec![item("a")], start)),
            Some(1),
            "at once"
        );
        assert_eq!(sent(batcher.add(vec![item("b")], at(10))), None);
        assert_eq!(sent(batcher.add(vec![item("c")], at(20))), None);
        assert_eq!(sent(batcher.add(vec![item("d")], at(every))), Some(3));
        assert_eq!(
            sent(batcher.add(Vec::new(), at(3 * every))),
            None,
            "nothing held"
        );
        assert_eq!(
            sent(batcher.add(vec![item("e")], at(3 * every + 1))),
            Some(1)
        );
        assert_eq!(sent(batcher.add(vec![item("f")], at(3 * every + 2))), None);
        assert_eq!(sent(batcher.rest()), Some(1), "the rest at the end");
        assert!(Batcher::default().rest().is_none());
    }

    /// #660: what the listing sent is taken together, and a listing thread that went away
    /// without saying how it ended ends the listing (with an error), never leaving it running.
    #[test]
    fn a_listing_ends_even_when_its_thread_dies() {
        let (tx, rx) = flume::unbounded();
        assert!(tx.send(Listed::Items(vec![item("a")])).is_ok());
        assert!(tx.send(Listed::Items(vec![item("b")])).is_ok());
        let (items, done) = gather(rx.recv(), &rx);
        assert_eq!(items, [item("a"), item("b")]);
        assert_eq!(done, None, "more to come");

        assert!(tx.send(Listed::Items(vec![item("c")])).is_ok());
        assert!(tx.send(Listed::Done(Ok(0))).is_ok());
        let (items, done) = gather(rx.recv(), &rx);
        assert_eq!(items, [item("c")]);
        assert_eq!(done, Some(Ok(0)));

        assert!(tx.send(Listed::Items(vec![item("d")])).is_ok());
        drop(tx);
        let (items, done) = gather(rx.recv(), &rx);
        assert_eq!(items, [item("d")]);
        assert_eq!(done, Some(Err(String::new())), "died after sending");
        let (items, done) = gather(rx.recv(), &rx);
        assert!(items.is_empty());
        assert_eq!(done, Some(Err(String::new())), "died before sending");
    }
}

/// What follows the bins' folders for changes the page didn't make (File Explorer, another
/// program, another Iris window): a watch on each drive's bin folder, a count of the changes the
/// watches heard, and the way to wake the page.
#[derive(Clone)]
struct Outside {
    fs: Arc<dyn Fs>,
    /// The watches by the folder they are on. Armed by the listing thread (arming one is not for
    /// the UI thread), each time the bin is listed, so a drive that got its bin since is followed
    /// too.
    watches: Arc<Mutex<Vec<BinWatch>>>,
    /// Changes heard so far. A count rather than a flag: a listing is up to date when the count
    /// is what it was when it began.
    heard: Arc<AtomicU64>,
    /// Wakes the page, which looks at `heard`.
    wake: flume::Sender<()>,
}

/// Whether a change in a watched folder is the bin's: an item (`$I` record, `$R` item) or a user's
/// folder (`S-1-5-...`) came, went or changed, or what was lost has to be listed again. What is
/// else in the folders (desktop.ini) or in a drive's root, where the bin folder is waited for,
/// doesn't count.
fn names_a_bin_change(event: &WatchEvent) -> bool {
    match event {
        WatchEvent::Changed(paths) => paths.iter().any(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with('$') || name.starts_with("S-"))
        }),
        WatchEvent::Rescan => true,
    }
}

/// Puts a watch on each drive's bin folder that has none yet, and drops those no longer wanted
/// (a drive's root once its bin folder is there). Runs on the listing thread before it lists, so a
/// change during the listing is heard.
fn follow_bins(shell: &dyn Shell, outside: &Outside, stop: &AtomicBool) {
    let (fs, heard, wake) = (&outside.fs, &outside.heard, &outside.wake);
    let watches = &outside.watches;
    let dirs = shell.recycle_bin_watch_dirs();
    let mut held = watches.lock();
    held.retain(|(dir, _)| dirs.contains(dir));
    for dir in dirs {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        if held.iter().any(|(at, _)| *at == dir) {
            continue;
        }
        let (heard, wake) = (Arc::clone(heard), wake.clone());
        let armed = fs.watch(
            &dir,
            Box::new(move |event| {
                if names_a_bin_change(&event) {
                    heard.fetch_add(1, Ordering::Relaxed);
                    let _ = wake.try_send(());
                }
            }),
        );
        match armed {
            Ok(watch) => held.push((dir, watch)),
            Err(why) => log::info!("recycle bin {} not watched: {why}", dir.display()),
        }
    }
}
