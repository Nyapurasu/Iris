//! GPUI tests: searching: the live filter, subfolders, content and the whole computer.

use super::*;

/// Stands for a folder's name in a message, to find the text around it.
const HOLE: &str = "\u{1}";

pub(super) fn use_current_folder_by_default(cx: &mut VisualTestContext) {
    cx.update(|_, cx| {
        crate::settings::SettingsStore::global(cx).update(cx, |store, cx| {
            store.update(
                |settings| settings.search_default = crate::explorer::scope::Scope::Here,
                cx,
            );
        });
    });
}

pub(super) fn enable_fake_index(fs: Arc<FakeFs>, cx: &mut VisualTestContext) {
    use crate::global_search::{GlobalSearch, Roots};
    cx.update(|_, cx| {
        GlobalSearch::init(
            fs,
            Arc::new(FakeShell::default()),
            Roots::Fixed(vec![PathBuf::from(r"C:\")]),
            None,
            cx,
        );
        GlobalSearch::enable(cx);
    });
}

/// Whether `name` is one the pane's search box goes by. A screen reader names the box by its
/// placeholder, which says where it searches: this folder, its subfolders, this PC.
fn is_search_box_name(name: &str) -> bool {
    let plain = [
        t!("address.placeholder"),
        t!("filter.placeholder"),
        t!("filter.search_placeholder"),
        t!("filter.computer_placeholder"),
        t!("filter.all_placeholder"),
    ];
    if plain.iter().any(|message| message == name) {
        return true;
    }
    [
        t!("filter.placeholder_in", folder = HOLE),
        t!("filter.search_in_placeholder", name = HOLE),
    ]
    .iter()
    .filter_map(|message| message.split_once(HOLE))
    .any(|(before, after)| {
        name.len() > before.len() + after.len() && name.starts_with(before) && name.ends_with(after)
    })
}

/// Whether `node` is the pane's search box: a text box named like it, and not the Recycle Bin's
/// own box, whose name "Search Recycle Bin (Ctrl+F)" reads like "Search %{folder} (Ctrl+F)".
fn is_search_box(node: &screen::Node<'_>) -> bool {
    node.role() == "TextInput"
        && is_search_box_name(node.label())
        && node.label() != t!("recycle.search_placeholder")
}

/// Whether the keyboard is in the pane's search box, as a screen reader finds it.
pub(super) fn in_search_box(cx: &mut VisualTestContext) -> bool {
    screen::connect(cx);
    screen::Screen::read(cx)
        .focused()
        .is_some_and(|n| is_search_box(&n))
}

/// The name a screen reader reads for the pane's search box: its placeholder.
pub(super) fn search_box_name(cx: &mut VisualTestContext) -> String {
    screen::connect(cx);
    let names: Vec<String> = screen::Screen::read(cx)
        .with_role("TextInput")
        .filter(is_search_box)
        .map(|n| n.label().to_owned())
        .collect();
    assert_eq!(names.len(), 1, "one search box: {names:?}");
    names[0].clone()
}

/// Whether the keyboard is in the search panel, the control it is on there, and the open filter's
/// menu with the row it is on.
pub(super) type PanelRead = (bool, Option<String>, Option<(String, Option<usize>)>);

/// The search panel as a screen reader finds it: whether the keyboard is in it, the name of the
/// control the keyboard is on there, and the open filter's menu with the row the keyboard is on
/// (counted from 0). All empty while the panel isn't shown.
pub(super) fn panel_read(cx: &mut VisualTestContext) -> PanelRead {
    screen::connect(cx);
    let screen = screen::Screen::read(cx);
    let name = t!("search.panel");
    let Some(panel) = screen.with_role("Group").find(|n| n.label() == name) else {
        return (false, None, None);
    };
    let inside = panel.descendants();
    let focused = screen
        .focused()
        .filter(|f| f.id() == panel.id() || inside.iter().any(|n| n.id() == f.id()));
    let on = focused
        .filter(|f| f.role() != "ListBoxOption")
        .map(|f| f.label().to_owned());
    let menu = inside.iter().find(|n| n.role() == "ListBox").map(|list| {
        let rows: Vec<_> = list
            .descendants()
            .into_iter()
            .filter(|n| n.role() == "ListBoxOption")
            .collect();
        let at = focused.and_then(|f| rows.iter().position(|row| row.id() == f.id()));
        (list.label().to_owned(), at)
    });
    (focused.is_some(), on, menu)
}

/// Whether the search panel is shown.
pub(super) fn panel_shown(cx: &mut VisualTestContext) -> bool {
    screen::connect(cx);
    let name = t!("search.panel");
    screen::Screen::read(cx)
        .with_role("Group")
        .any(|n| n.label() == name)
}

/// The name a screen reader reads for `item` of the search panel.
pub(super) fn panel_name(item: crate::explorer::scope::PanelItem) -> String {
    use crate::explorer::scope::PanelItem;
    match item {
        PanelItem::Scope(scope) => scope.label().into_owned(),
        PanelItem::Filter(facet) => filter_name(facet),
        PanelItem::ClearFilters => t!("filter.clear_all").into_owned(),
        PanelItem::Contents => t!("filter.contents_tip").into_owned(),
        PanelItem::IndexService | PanelItem::IndexRebuild => {
            panic!("the index buttons aren't named here")
        }
    }
}

/// The name of `facet`'s filter: its dropdown's, and its menu's.
pub(super) fn filter_name(facet: iris_core::index_query::Facet) -> String {
    use iris_core::index_query::Facet;
    match facet {
        Facet::Type => t!("filter.type"),
        Facet::Size => t!("filter.size"),
        Facet::Date => t!("filter.date"),
        Facet::Content => t!("filter.contents"),
    }
    .into_owned()
}

fn wait_for_dropdown(cx: &mut VisualTestContext) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while cx.debug_bounds("search-match-0").is_none() {
        cx.run_until_parked();
        assert!(
            Instant::now() < deadline,
            "search dropdown never showed a match"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[gpui::test]
fn live_filter_small_and_large_directories(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(
        r"C:\f",
        vec![
            dir("docs"),
            file("alpha.txt", 1),
            file("beta.txt", 1),
            file("bravo.txt", 1),
        ],
    );
    fs.insert_many(r"C:\big", 100_000);
    let shell = Arc::new(FakeShell::default());
    let (view, cx) = setup(cx, fs, Arc::clone(&shell), r"C:\f");
    wait_until(cx, &view, "load", loaded(r"C:\f"));

    use_current_folder_by_default(cx);
    cx.dispatch_action(FocusFilter);
    cx.simulate_input("bra");
    assert_eq!(view.update(cx, |v, _| view_names(v)).len(), 4);
    wait_for_dropdown(cx);
    // Pick a result before opening it.
    cx.simulate_keystrokes("down enter");
    let deadline = Instant::now() + Duration::from_secs(20);
    while shell.opened.lock().is_empty() {
        assert!(Instant::now() < deadline, "file was not opened");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        shell.opened.lock().as_slice(),
        [PathBuf::from(r"C:\f\bravo.txt")]
    );
    // Esc clears the filter and restores the full list.
    cx.simulate_keystrokes("escape");
    assert_eq!(view.update(cx, |v, _| view_names(v)).len(), 4);

    // 100k items: filtering runs in the background and the UI returns immediately.
    view.update(cx, |v, cx| {
        v.navigate(PathBuf::from(r"C:\big"), NavKind::New, cx);
    });
    wait_until(cx, &view, "load 100k items", loaded(r"C:\big"));
    cx.dispatch_action(FocusFilter);
    let t = Instant::now();
    cx.simulate_input("099999");
    assert!(t.elapsed() < Duration::from_millis(500));
    wait_for_dropdown(cx);
    cx.simulate_keystrokes("down space");
    assert!(view.update(cx, |v, _| v.quick_look.open));
    cx.simulate_keystrokes("escape");
    // Edit to clear the dropdown selection before committing the full results.
    cx.simulate_keystrokes("backspace 9 enter");
    wait_until(cx, &view, "background filter", |v| {
        final_hits(v) == ["file_099999.txt"]
    });
}
/// The folder's filter ignores case: "Heronite" finds `heronite#2.0.0#abc.zip` (a Scoop cache).
#[gpui::test]
fn live_filter_ignores_case(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(
        r"C:\f",
        vec![file("Heronite#2.0.0#abc.zip", 1), file("other.zip", 1)],
    );
    let shell = Arc::new(FakeShell::default());
    let (view, cx) = setup(cx, fs, shell, r"C:\f");
    wait_until(cx, &view, "load", loaded(r"C:\f"));

    use_current_folder_by_default(cx);
    cx.dispatch_action(FocusFilter);
    cx.simulate_input("heronite");
    cx.simulate_keystrokes("enter");
    wait_until(cx, &view, "case-insensitive search hit", |view| {
        final_hits(view) == ["Heronite#2.0.0#abc.zip"]
    });
}

#[gpui::test]
fn search_subfolders_and_open_location(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(
        r"C:\proj",
        vec![dir("docs"), dir("src"), file("notes.txt", 1)],
    );
    fs.insert_dir(r"C:\proj\docs", vec![file("inner_report.md", 1)]);
    fs.insert_dir(r"C:\proj\src", vec![file("main.rs", 1), dir("deep")]);
    fs.insert_dir(r"C:\proj\src\deep", vec![file("report_gen.rs", 1)]);
    let (view, cx) = setup(cx, Arc::clone(&fs), Arc::default(), r"C:\proj");
    wait_until(cx, &view, "load", loaded(r"C:\proj"));
    enable_fake_index(fs, cx);

    cx.dispatch_action(FocusSearch);
    cx.simulate_input("report");
    cx.simulate_keystrokes("enter");
    wait_until(cx, &view, "search results", |v| final_hits(v).len() == 2);
    let found = view.update(cx, |v, _| final_hits(v));
    assert!(
        found.contains(&r"docs\inner_report.md".to_string()),
        "{found:?}"
    );
    assert!(
        found.contains(&r"src\deep\report_gen.rs".to_string()),
        "{found:?}"
    );

    // Changing only the query doesn't rewalk.
    cx.dispatch_action(FocusSearch);
    cx.simulate_input("report_g");
    cx.simulate_keystrokes("enter");
    wait_until(cx, &view, "narrowed query", |v| {
        final_hits(v) == [r"src\deep\report_gen.rs"]
    });

    // Shift+Enter on a selected match goes to its containing folder.
    view.update(cx, |view, cx| view.select_index(0, cx));
    cx.simulate_keystrokes("shift-enter");
    wait_until(
        cx,
        &view,
        "open containing folder",
        loaded(r"C:\proj\src\deep"),
    );
    view.update(cx, |v, _| {
        assert!(!v.search.mode, "changing folders should leave search");
        assert!(v.query.is_empty());
        assert_eq!(selected_name(v).as_deref(), Some("report_gen.rs"));
    });
}

/// A slow unindexed subtree does not block results from the current folder.
#[gpui::test]
fn a_hung_unindexed_subfolder_does_not_block_local_results(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\h", vec![dir("mnt"), file("target_here.txt", 1)]);
    fs.insert_dir(r"C:\h\mnt", vec![file("target_never.txt", 1)]);
    fs.hang(r"C:\h\mnt");
    let (view, cx) = setup(cx, Arc::clone(&fs), Arc::default(), r"C:\h");
    wait_until(cx, &view, "load", loaded(r"C:\h"));
    // Exercise recursive search explicitly, without a background index.
    cx.update(|_, cx| {
        crate::settings::SettingsStore::global(cx)
            .update(cx, |s, cx| s.update(|st| st.global_search = false, cx));
    });
    cx.dispatch_action(FocusSearch);
    cx.simulate_input("target");
    cx.simulate_keystrokes("enter");
    wait_until(
        cx,
        &view,
        "local result during a slow subtree search",
        |view| {
            view.search.results.as_ref().is_some_and(|results| {
                results.searching
                    && results
                        .hits
                        .iter()
                        .any(|hit| hit.rel.as_ref() == "target_here.txt")
            })
        },
    );
    cx.simulate_keystrokes("escape");
    view.update(cx, |v, _| {
        assert!(!v.search.mode);
        assert_eq!(view_names(v).len(), 2);
    });
    fs.release_all();
}

/// Filter chips write the box text (and read it back); "Contents" searches this folder's files in
/// the background and in subfolders through the search service, with the matching line.
#[gpui::test]
fn filter_chips_and_content_search(cx: &mut TestAppContext) {
    use iris_core::index_query::Facet;
    let fs = FakeFs::new();
    fs.insert_dir(
        r"C:\c",
        vec![
            dir("sub"),
            file("a.jpg", 1),
            file("memo.txt", 1),
            file("todo.txt", 1),
        ],
    );
    fs.insert_dir(r"C:\c\sub", vec![file("deep.md", 1)]);
    fs.set_content(r"C:\c\memo.txt", b"pay the Invoice\n".to_vec());
    fs.set_content(r"C:\c\todo.txt", b"nothing\n".to_vec());
    fs.set_content(r"C:\c\sub\deep.md", b"# notes\nold invoice 7\n".to_vec());
    let (view, cx) = setup(cx, fs, Arc::default(), r"C:\c");
    wait_until(cx, &view, "load", loaded(r"C:\c"));
    use_current_folder_by_default(cx);
    cx.dispatch_action(FocusFilter);
    let chip = |cx: &mut VisualTestContext, facet: Facet, term: Option<&str>| {
        cx.update(|window, cx| {
            view.update(cx, |v, cx| v.set_facet(facet, term, window, cx));
        });
    };
    chip(cx, Facet::Type, Some("type:image"));
    assert_eq!(
        view.update(cx, |v, _| v.editing_query().to_owned()),
        "type:image"
    );
    cx.simulate_keystrokes("enter");
    wait_until(cx, &view, "type filter", |v| final_hits(v) == ["a.jpg"]);
    chip(cx, Facet::Type, None);
    cx.simulate_keystrokes("enter");
    assert!(
        view.update(cx, |v, _| v.query.is_empty()),
        "removing the chip removes the term"
    );

    cx.dispatch_action(FocusFilter);
    cx.simulate_input("invoice");
    cx.update(|window, cx| view.update(cx, |v, cx| v.toggle_contents(window, cx)));
    cx.simulate_keystrokes("enter");
    assert_eq!(
        view.update(cx, |v, _| v.query.clone()),
        r#"content:"invoice""#
    );
    wait_until_ticking(
        cx,
        &view,
        "content matches from both directory scopes",
        |v| final_hits(v) == ["memo.txt", r"sub\deep.md"],
    );
    let lines: Vec<String> = view.update(cx, |v, _| {
        let mut lines: Vec<String> = v.search.results.as_ref().map_or_default(|r| {
            r.hits
                .iter()
                .filter_map(|h| h.snippet.as_deref().map(str::to_string))
                .collect()
        });
        lines.sort();
        lines
    });
    assert_eq!(lines, ["old invoice 7", "pay the Invoice"]);
}

/// In a network folder the content search reads several files at once: one slow file doesn't hold
/// up the others, and later matches do not reorder results already on screen.
#[gpui::test]
fn network_content_search_reads_files_at_once(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    let names = ["a.txt", "b.txt", "c.txt", "d.txt"];
    fs.insert_dir(
        r"\\nas\share",
        names.iter().map(|n| file(n, 1)).collect::<Vec<_>>(),
    );
    for name in names {
        fs.set_content(format!(r"\\nas\share\{name}"), b"the invoice\n".to_vec());
    }
    fs.hang(r"\\nas\share\a.txt");
    let (view, cx) = setup(cx, Arc::clone(&fs), Arc::default(), r"\\nas\share");
    wait_until(cx, &view, "load", loaded(r"\\nas\share"));
    use_current_folder_by_default(cx);
    cx.dispatch_action(FocusFilter);
    cx.dispatch_action(FocusFilter);
    cx.simulate_input("invoice");
    cx.update(|window, cx| view.update(cx, |v, cx| v.toggle_contents(window, cx)));
    cx.simulate_keystrokes("enter");
    wait_until_ticking(cx, &view, "the others are read past the slow one", |v| {
        v.search.results.as_ref().is_some_and(|results| {
            let mut ready: Vec<&str> = results.hits.iter().map(|hit| hit.rel.as_ref()).collect();
            ready.sort_unstable();
            results.searching && ready == ["b.txt", "c.txt", "d.txt"]
        })
    });
    assert!(view.update(cx, |v, _| {
        v.search
            .results
            .as_ref()
            .is_some_and(|results| results.searching)
    }));
    // Parallel reads finish in any order. Preserve that actual order when a.txt arrives.
    let first = view.update(cx, |v, _| {
        v.search
            .results
            .as_ref()
            .unwrap()
            .hits
            .iter()
            .map(|h| h.rel.to_string())
            .collect::<Vec<_>>()
    });
    fs.release_all();
    wait_until_ticking(cx, &view, "the slow one lands in its place", |v| {
        let mut hits = final_hits(v);
        hits.sort_unstable();
        hits == names
    });
    assert_eq!(
        view.update(cx, |v, _| final_hits(v)),
        [first, vec!["a.txt".to_owned()]].concat()
    );
}

/// Content search reads the text inside Word documents and PDFs, in this folder and subfolders.
#[gpui::test]
fn content_search_finds_text_inside_documents(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(
        r"C:\c",
        vec![
            dir("sub"),
            file("letter.docx", 1),
            file("other.docx", 1),
            file("notes.txt", 1),
        ],
    );
    fs.insert_dir(r"C:\c\sub", vec![file("scan.pdf", 1)]);
    let docx = |text: &str| {
        iris_core::office::fixtures::docx(&format!("<w:p><w:r><w:t>{text}</w:t></w:r></w:p>"))
    };
    fs.set_content(r"C:\c\letter.docx", docx("Please pay Invoice 12"));
    fs.set_content(r"C:\c\other.docx", docx("nothing to see"));
    fs.set_content(r"C:\c\notes.txt", b"nothing".to_vec());
    fs.set_content(
        r"C:\c\sub\scan.pdf",
        iris_core::pdf_text::fixtures::pdf(&[&["cover page"], &["發票 invoice 13"]], true),
    );
    let (view, cx) = setup(cx, fs, Arc::default(), r"C:\c");
    wait_until(cx, &view, "load", loaded(r"C:\c"));
    use_current_folder_by_default(cx);
    cx.dispatch_action(FocusFilter);
    cx.dispatch_action(FocusFilter);
    cx.simulate_input("invoice");
    cx.update(|window, cx| view.update(cx, |v, cx| v.toggle_contents(window, cx)));
    cx.simulate_keystrokes("enter");
    wait_until_ticking(
        cx,
        &view,
        "document matches in both directory scopes",
        |v| final_hits(v) == ["letter.docx", r"sub\scan.pdf"],
    );
    let mut found: Vec<(String, String)> = view.update(cx, |v, _| {
        v.search.results.as_ref().map_or_default(|r| {
            r.hits
                .iter()
                .map(|h| {
                    (
                        h.rel.to_string(),
                        h.snippet.as_deref().unwrap_or_default().to_string(),
                    )
                })
                .collect()
        })
    });
    found.sort();
    assert_eq!(
        found,
        [
            (
                "letter.docx".to_string(),
                "Please pay Invoice 12".to_string()
            ),
            (r"sub\scan.pdf".to_string(), "發票 invoice 13".to_string()),
        ]
    );
}

/// The search shortcuts all focus the same box and preserve the three-range query.
#[gpui::test]
fn all_search_shortcuts_keep_the_combined_query(cx: &mut TestAppContext) {
    use crate::explorer::scope::Scope;
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\t", vec![file("a.txt", 1)]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\t");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(r"C:\t"));
    cx.simulate_keystrokes("ctrl-k");
    cx.simulate_input("report");
    for key in ["ctrl-shift-f", "ctrl-k", "ctrl-f", "alt-s"] {
        cx.simulate_keystrokes(key);
        assert!(in_search_box(cx));
        view.update(cx, |view, _| {
            assert_eq!(view.scope(), Scope::All);
            assert_eq!(view.editing_query(), "report");
        });
    }
}
/// Searching file contents below a network location that "this PC" search indexes takes the files
/// from its index: the share isn't walked again, only the files that qualify are read.
#[gpui::test]
fn content_search_on_an_indexed_share_uses_the_index(cx: &mut TestAppContext) {
    search_indexed_share(cx, false);
}

#[gpui::test]
fn content_search_on_an_indexed_share_finishes_while_local_index_is_busy(cx: &mut TestAppContext) {
    search_indexed_share(cx, true);
}

fn search_indexed_share(cx: &mut TestAppContext, block_local: bool) {
    use crate::global_search::{GlobalSearch, Roots};
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\", vec![]);
    if block_local {
        fs.hang(r"C:\");
    }
    fs.insert_dir(r"\\nas\share", vec![dir("team")]);
    fs.insert_dir(
        r"\\nas\share\team",
        vec![file("memo.txt", 1), file("todo.txt", 1)],
    );
    fs.set_content(r"\\nas\share\team\memo.txt", b"pay the invoice\n".to_vec());
    fs.set_content(r"\\nas\share\team\todo.txt", b"nothing\n".to_vec());
    let shell = Arc::new(FakeShell::default());
    let (ws, cx) = setup_workspace_with(cx, Arc::clone(&fs), Arc::clone(&shell), r"\\nas\share");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(r"\\nas\share"));
    let global = cx.update(|_, cx| {
        GlobalSearch::init(
            Arc::clone(&fs) as Arc<dyn iris_core::Fs>,
            Arc::clone(&shell) as Arc<dyn crate::shell::Shell>,
            Roots::Fixed(vec![PathBuf::from(r"C:\")]),
            None,
            cx,
        )
    });
    cx.update(|_, cx| {
        crate::settings::SettingsStore::global(cx).update(cx, |s, cx| {
            s.update(
                |st| {
                    st.global_search = true;
                    st.search_network = vec![PathBuf::from(r"\\nas\share")];
                },
                cx,
            );
        });
    });
    let deadline = Instant::now() + Duration::from_secs(20);
    while !global.update(cx, |g, _| {
        // read_dir_calls counts the local drive too. Wait for both indexes
        // before measuring, except when deliberately blocking that drive.
        (block_local || g.status.count.is_some())
            && g.net
                .iter()
                .any(|n| n.status.count == Some(4) && n.status.scanning.is_none())
    }) {
        assert!(Instant::now() < deadline, "network index not built");
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
    let listed = fs.read_dir_calls();
    use_current_folder_by_default(cx);
    cx.dispatch_action(FocusFilter);
    cx.simulate_input("invoice");
    cx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.toggle_contents(window, cx);
            v.set_scope(crate::explorer::scope::Scope::Subfolders, cx);
            v.keep_filter_focus(window, cx);
        });
    });
    cx.simulate_keystrokes("enter");
    wait_until_ticking(cx, &view, "content match from the index", |v| {
        final_hits(v) == [r"team\memo.txt"]
    });
    if block_local {
        assert!(global.update(cx, |g, _| g.status.count.is_none()));
        fs.release_all();
    } else {
        assert_eq!(fs.read_dir_calls(), listed, "the share wasn't walked again");
    }
}

/// Whole-PC search: network locations added by the user have their own index, and their results
/// merge with local ones. Removing a location drops its results.
#[gpui::test]
fn whole_computer_search_includes_chosen_network_locations(cx: &mut TestAppContext) {
    use crate::explorer::scope::Scope;
    use crate::global_search::{GlobalSearch, Roots};
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\t", vec![]);
    fs.insert_dir(r"C:\docs", vec![file("report-local.txt", 1)]);
    fs.insert_dir(r"\nas\share", vec![dir("team")]);
    fs.insert_dir(r"\nas\share\team", vec![file("report-nas.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    let (ws, cx) = setup_workspace_with(cx, Arc::clone(&fs), Arc::clone(&shell), r"C:\t");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(r"C:\t"));
    let global = cx.update(|_, cx| {
        GlobalSearch::init(
            Arc::clone(&fs) as Arc<dyn iris_core::Fs>,
            Arc::clone(&shell) as Arc<dyn crate::shell::Shell>,
            Roots::Fixed(vec![PathBuf::from(r"C:\")]),
            None,
            cx,
        )
    });
    cx.update(|_, cx| {
        crate::settings::SettingsStore::global(cx).update(cx, |s, cx| {
            s.update(
                |st| {
                    st.global_search = true;
                    st.search_network = vec![PathBuf::from(r"\nas\share")];
                },
                cx,
            );
        });
    });
    cx.dispatch_action(FocusFilter);
    cx.simulate_input("report");
    cx.simulate_keystrokes("ctrl-k enter");
    view.update(cx, |v, cx| v.set_scope(Scope::Computer, cx));
    view.update(cx, |v, _| assert_eq!(v.scope(), Scope::Computer));
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        cx.run_until_parked();
        let mut hits = view.update(cx, |v, _| final_hits(v));
        hits.sort();
        if hits
            == [
                r"C:\docs\report-local.txt",
                r"\nas\share\team\report-nas.txt",
            ]
        {
            break;
        }
        let count = global.update(cx, |g, _| g.total_count());
        assert!(Instant::now() < deadline, "not found: {hits:?} {count:?}");
        std::thread::sleep(Duration::from_millis(5));
    }

    // Removed in settings: network results no longer appear.
    cx.update(|_, cx| {
        crate::settings::SettingsStore::global(cx)
            .update(cx, |s, cx| s.update(|st| st.search_network.clear(), cx));
    });
    assert!(global.update(cx, |g, _| g.net.is_empty()));
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        cx.run_until_parked();
        let hits = view.update(cx, |v, _| final_hits(v));
        if hits == [r"C:\docs\report-local.txt"] {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "network results still shown: {hits:?}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Search box scope: this folder, subfolders, whole PC (index) from the search panel, keeping the
/// query.
/// Whole-PC results open with Enter in the default app; Shift+Enter opens the containing folder
/// and selects the item. Ctrl+T lists only locations, not files.
#[gpui::test]
fn search_box_scopes_reach_the_whole_computer(cx: &mut TestAppContext) {
    use crate::explorer::scope::Scope;
    use crate::global_search::{GlobalSearch, Roots};
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\t", vec![Entry::new("one", EntryKind::Dir, 0, None, 0)]);
    fs.insert_dir(r"C:\t\one", vec![]);
    fs.insert_dir(
        r"C:\deep\reports",
        vec![
            Entry::new("quarterly-report-2026.pdf", EntryKind::File, 1, None, 0),
            Entry::new("other.txt", EntryKind::File, 1, None, 0),
        ],
    );
    let shell = Arc::new(FakeShell::default());
    let (ws, cx) = setup_workspace_with(cx, Arc::clone(&fs), Arc::clone(&shell), r"C:\t");
    cx.update(|_, cx| {
        crate::settings::SettingsStore::global(cx).update(cx, |store, cx| {
            store.update(
                |settings| {
                    settings.search_default = Scope::Here;
                    settings.global_search = false;
                },
                cx,
            );
        });
    });
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(r"C:\t"));
    let global = cx.update(|_, cx| {
        GlobalSearch::init(
            Arc::clone(&fs) as Arc<dyn iris_core::Fs>,
            Arc::clone(&shell) as Arc<dyn crate::shell::Shell>,
            Roots::Fixed(vec![PathBuf::from(r"C:\")]),
            None,
            cx,
        )
    });
    assert!(
        !global.update(cx, |g, _| g.enabled()),
        "explicitly disabled"
    );

    // This folder, subfolders, whole PC; the query stays.
    cx.dispatch_action(FocusFilter);
    cx.simulate_input("quarterly");
    view.update(cx, |v, _| {
        assert_eq!((v.scope(), v.active_scope()), (Scope::All, Scope::Here));
    });
    cx.simulate_keystrokes("ctrl-shift-f enter");
    view.update(cx, |v, cx| v.set_scope(Scope::Subfolders, cx));
    wait_until(cx, &view, "nothing found in subfolders", |v| {
        v.scope() == Scope::Subfolders && v.search.results.as_ref().is_some_and(|r| !r.searching)
    });
    view.update(cx, |v, _| assert!(final_hits(v).is_empty()));
    view.update(cx, |v, cx| v.set_scope(Scope::Computer, cx));
    view.update(cx, |v, _| {
        assert_eq!(v.scope(), Scope::Subfolders);
        assert_eq!(v.query, "quarterly");
        assert!(final_hits(v).is_empty());
    });
    assert!(!global.update(cx, |g, _| g.enabled()));
    cx.update(|_, cx| GlobalSearch::enable(cx));
    cx.run_until_parked();
    view.update(cx, |v, cx| v.set_scope(Scope::Computer, cx));
    view.update(cx, |v, _| assert_eq!(v.scope(), Scope::Computer));
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        cx.run_until_parked();
        let hits = view.update(cx, |v, _| final_hits(v));
        if hits == [r"C:\deep\reports\quarterly-report-2026.pdf"] {
            break;
        }
        let status = global.update(cx, |g, _| g.status);
        assert!(Instant::now() < deadline, "not found: {hits:?} {status:?}");
        std::thread::sleep(Duration::from_millis(5));
    }

    // Pick a match and open it with its default app.
    view.update(cx, |v, cx| v.select_index(0, cx));
    cx.simulate_keystrokes("enter");
    let file = PathBuf::from(r"C:\deep\reports\quarterly-report-2026.pdf");
    wait_shell("open file", || shell.opened.lock().contains(&file));

    // The opened match is selected on the results page.
    cx.simulate_keystrokes("shift-enter");
    wait_until(cx, &view, "file selected", |v| {
        loaded(r"C:\deep\reports")(v) && selected_names(v) == ["quarterly-report-2026.pdf"]
    });
    view.update(cx, |v, _| {
        assert_eq!(
            v.scope(),
            Scope::Here,
            "scope should reset to this folder after changing folders"
        );
        assert!(v.query.is_empty());
    });

    // Ctrl+T doesn't list files.
    cx.simulate_keystrokes("ctrl-t");
    cx.run_until_parked();
    cx.simulate_input("quarterly");
    cx.run_until_parked();
    let labels = ws.update(cx, |ws, cx| {
        ws.palette.open.as_ref().unwrap().0.read(cx).row_labels()
    });
    assert!(
        !labels.iter().any(|l| l.contains("quarterly-report-2026")),
        "{labels:?}"
    );
}

/// The search panel works from the keyboard: Tab from the box onto the scopes, arrows between
/// rows, Enter opens a filter's menu and picks, Delete removes the filter, Space switches
/// Contents (the box takes focus to type), letters go on into the box, Esc closes the panel.
#[gpui::test]
fn search_panel_keyboard(cx: &mut TestAppContext) {
    use crate::explorer::scope::PanelItem;
    use iris_core::index_query::Facet;
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\k", vec![file("a.jpg", 1), file("memo.txt", 1)]);
    let (view, cx) = setup(cx, fs, Arc::default(), r"C:\k");
    wait_until(cx, &view, "load", loaded(r"C:\k"));
    use_current_folder_by_default(cx);
    cx.dispatch_action(FocusFilter);
    cx.run_until_parked();
    let state = panel_read;
    let on = |item| (true, Some(panel_name(item)), None);
    let menu = |facet, row| Some((filter_name(facet), Some(row)));

    cx.simulate_keystrokes("alt-down");
    cx.run_until_parked();
    assert_eq!(state(cx), on(PanelItem::Filter(Facet::Type)));
    // Enter opens the menu on "Any type"; Images is three rows down.
    cx.simulate_keystrokes("enter");
    assert_eq!(state(cx).2, menu(Facet::Type, 0));
    cx.simulate_keystrokes("down down down");
    assert_eq!(state(cx).2, menu(Facet::Type, 3));
    cx.simulate_keystrokes("enter");
    assert_eq!(
        view.update(cx, |v, _| v.editing_query().to_owned()),
        "type:image"
    );
    assert_eq!(
        state(cx),
        on(PanelItem::Filter(Facet::Type)),
        "the menu closes, focus stays on its button"
    );
    assert_eq!(view.update(cx, |v, _| view_names(v)), ["a.jpg", "memo.txt"]);
    // Right to Clear filters (shown while a filter is set), Delete on a filter removes it.
    cx.simulate_keystrokes("right right right");
    assert_eq!(state(cx).1, Some(panel_name(PanelItem::ClearFilters)));
    cx.simulate_keystrokes("left left left delete");
    assert!(view.update(cx, |v, _| v.editing_query().is_empty()));

    // Down to Contents (Tab would leave the panel: it is one stop), Space: the box takes focus
    // inside the empty quotes.
    cx.simulate_keystrokes("down");
    assert_eq!(state(cx).1, Some(panel_name(PanelItem::Contents)));
    cx.simulate_keystrokes("space");
    cx.run_until_parked();
    assert_eq!(
        view.update(cx, |v, _| v.editing_query().to_owned()),
        r#"content:"""#
    );
    assert!(!state(cx).0, "focus is back in the box");
    cx.simulate_input("memo");
    assert_eq!(
        view.update(cx, |v, _| v.editing_query().to_owned()),
        r#"content:"memo""#
    );

    // Letters typed in the panel go on into the box; Esc in the panel closes it.
    cx.simulate_keystrokes("alt-down");
    assert!(state(cx).0);
    cx.simulate_keystrokes("x");
    cx.run_until_parked();
    assert_eq!(
        view.update(cx, |v, _| v.editing_query().to_owned()),
        r#"content:"memo"x"#
    );
    assert!(!state(cx).0);
    cx.simulate_keystrokes("alt-down escape");
    cx.run_until_parked();
    assert!(!state(cx).0);
    assert!(!panel_shown(cx), "Esc closes the panel");
}

/// "This PC" puts the copy the user opens first among same-name results, until the history is
/// cleared or turned off.
#[gpui::test]
fn whole_pc_results_put_what_you_open_first(cx: &mut TestAppContext) {
    use crate::explorer::scope::Scope;
    use crate::global_search::{GlobalSearch, Roots};
    use crate::search_history::SearchHistory;
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\t", vec![]);
    for dir in [r"C:\a", r"C:\b", r"C:\c\deep\er"] {
        fs.insert_dir(dir, vec![file("README.md", 1)]);
    }
    let shell = Arc::new(FakeShell::default());
    let (ws, cx) = setup_workspace_with(cx, Arc::clone(&fs), Arc::clone(&shell), r"C:\t");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(r"C:\t"));
    cx.update(|_, cx| {
        GlobalSearch::init(
            Arc::clone(&fs) as Arc<dyn iris_core::Fs>,
            Arc::clone(&shell) as Arc<dyn crate::shell::Shell>,
            Roots::Fixed(vec![PathBuf::from(r"C:\")]),
            None,
            cx,
        );
        GlobalSearch::enable(cx);
    });
    let deep = r"C:\c\deep\er\README.md";
    let search = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |v, cx| {
                v.set_scope(Scope::Computer, cx);
                v.keep_filter_focus(window, cx);
                v.run_global(cx);
            });
        });
    };
    cx.dispatch_action(FocusFilter);
    cx.simulate_input("readme");
    cx.simulate_keystrokes("ctrl-k enter");
    search(cx);
    wait_until(cx, &view, "all three found", |v| final_hits(v).len() == 3);
    assert_ne!(view.update(cx, |v, _| final_hits(v))[0], deep);

    // Opened once: first.
    cx.update(|_, cx| SearchHistory::record(Path::new(deep), false, cx));
    search(cx);
    wait_until(cx, &view, "the opened one first", |v| {
        final_hits(v).first().map(String::as_str) == Some(deep)
    });

    // Off in settings: ignored (and nothing new is recorded).
    let set_history = |cx: &mut VisualTestContext, on: bool| {
        cx.update(|_, cx| {
            crate::settings::SettingsStore::global(cx)
                .update(cx, |s, cx| s.update(|st| st.search_history = on, cx));
        });
    };
    set_history(cx, false);
    search(cx);
    wait_until(cx, &view, "history off", |v| {
        final_hits(v).len() == 3 && final_hits(v)[0] != deep
    });
    set_history(cx, true);
    search(cx);
    wait_until(cx, &view, "history back on", |v| {
        final_hits(v).first().map(String::as_str) == Some(deep)
    });

    // Cleared: back to the plain order.
    cx.update(|_, cx| SearchHistory::global(cx).update(cx, SearchHistory::clear));
    search(cx);
    wait_until(cx, &view, "history cleared", |v| {
        final_hits(v).len() == 3 && final_hits(v)[0] != deep
    });
    assert_eq!(
        cx.update(|_, cx| SearchHistory::global(cx).read(cx).len()),
        0
    );
}

/// Search streams current-folder results while the initial index is building.
#[gpui::test]
fn all_search_adds_indexed_sections_after_the_build(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\work", vec![dir("child"), file("target-here.txt", 1)]);
    fs.insert_dir(r"C:\work\child", vec![file("target-below.txt", 1)]);
    fs.insert_dir(r"C:\slow", vec![file("target-elsewhere.txt", 1)]);
    fs.hang(r"C:\slow");
    let (ws, cx) = setup_workspace(cx, Arc::clone(&fs), r"C:\work");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(r"C:\work"));
    enable_fake_index(Arc::clone(&fs), cx);
    cx.dispatch_action(FocusFilter);
    cx.simulate_input("target");
    cx.simulate_keystrokes("enter");
    wait_until(cx, &view, "directory hits during the index build", |v| {
        v.search.results.as_ref().is_some_and(|results| {
            !results.searching
                && results
                    .hits
                    .iter()
                    .map(|hit| hit.rel.as_ref())
                    .eq(["target-here.txt", r"child\target-below.txt"])
        })
    });
    assert!(cx.debug_bounds("search-part-0-title").is_some());
    assert!(
        cx.debug_bounds("search-index-footer").is_some(),
        "index progress remains visible independently of query completion"
    );
    fs.release_all();
    wait_until(
        cx,
        &view,
        "indexed partitions supplement the local hits",
        |v| final_hits(v).len() == 3,
    );
    assert!(cx.debug_bounds("search-part-2-title").is_some());
}

/// A hit below the current folder is shown without manually widening the search.
#[gpui::test]
fn no_local_hit_still_finds_subfolder_results(cx: &mut TestAppContext) {
    use crate::explorer::scope::Scope;
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\w", vec![dir("sub"), file("a.txt", 1)]);
    fs.insert_dir(r"C:\w\sub", vec![file("needle.txt", 1)]);
    let (view, cx) = setup(cx, Arc::clone(&fs), Arc::default(), r"C:\w");
    wait_until(cx, &view, "load", loaded(r"C:\w"));
    enable_fake_index(fs, cx);
    use_current_folder_by_default(cx);
    cx.dispatch_action(FocusFilter);
    cx.simulate_input("needle");
    cx.simulate_keystrokes("enter");
    wait_until(cx, &view, "found in subfolders", |v| {
        v.scope() == Scope::All && final_hits(v) == [r"sub\needle.txt"]
    });
    view.update(cx, |v, _| assert_eq!(v.query, "needle"));
}

/// A filter's menu closes on a press anywhere outside it, like any menu: blank space in the
/// panel, another filter (whose menu opens instead) or its own button.
#[gpui::test]
fn filter_menu_closes_on_a_press_outside(cx: &mut TestAppContext) {
    use gpui::{Modifiers, point, px};
    use iris_core::index_query::Facet;
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\k", vec![file("a.jpg", 1), file("memo.txt", 1)]);
    let (view, cx) = setup(cx, fs, Arc::default(), r"C:\k");
    wait_until(cx, &view, "load", loaded(r"C:\k"));
    cx.dispatch_action(FocusFilter);
    cx.run_until_parked();
    let menu = |cx: &mut VisualTestContext| panel_read(cx).2.map(|(name, _)| name);
    let geometry = |cx: &mut VisualTestContext, facet| {
        let (panel, button) = view.update(cx, |v, _| v.panel_geometry_for_test(facet));
        (panel.expect("panel drawn"), button.expect("button drawn"))
    };
    cx.simulate_keystrokes("alt-down");
    cx.run_until_parked();
    let (panel, type_button) = geometry(cx, Facet::Type);
    let (_, size_button) = geometry(cx, Facet::Size);
    let click = |cx: &mut VisualTestContext, at| {
        cx.simulate_click(at, Modifiers::none());
        cx.run_until_parked();
    };

    click(cx, type_button.center());
    assert_eq!(menu(cx), Some(filter_name(Facet::Type)));
    // Blank space at the panel's top right corner, in its padding.
    click(cx, point(panel.right() - px(24.), panel.top() + px(8.)));
    assert_eq!(menu(cx), None, "blank space in the panel");
    assert!(panel_shown(cx), "the panel stays");
    assert!(panel_read(cx).0, "it keeps the keyboard");

    click(cx, type_button.center());
    click(cx, size_button.center());
    assert_eq!(
        menu(cx),
        Some(filter_name(Facet::Size)),
        "another filter opens its menu"
    );
    click(cx, size_button.center());
    assert_eq!(menu(cx), None, "its own button closes it");
    // Also at the button's right end: the measured button is the button itself, not shifted by
    // its padding (a press there left the menu open).
    click(cx, type_button.center());
    click(
        cx,
        point(type_button.right() - px(2.), type_button.center().y),
    );
    assert_eq!(menu(cx), None, "its own button's right end closes it");
}

/// Tab passes the search panel by, as File Explorer's search box does (#795): a screen reader
/// user tabbing round reaches the files. Enter in the empty box, or
/// Alt+Down, moves into the panel instead, and Esc closes it.
#[gpui::test]
fn tab_passes_the_search_panel_by(cx: &mut TestAppContext) {
    use crate::explorer::scope::PanelItem;
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\k", vec![file("a.txt", 1), file("b.txt", 1)]);
    let (view, cx) = setup(cx, fs, Arc::default(), r"C:\k");
    wait_until(cx, &view, "load", loaded(r"C:\k"));
    let on = (
        true,
        Some(panel_name(PanelItem::Filter(
            iris_core::index_query::Facet::Type,
        ))),
        None,
    );

    cx.dispatch_action(FocusFilter);
    cx.run_until_parked();
    assert!(
        !panel_shown(cx),
        "the empty box has no automatic scope panel"
    );
    cx.simulate_keystrokes("tab");
    cx.run_until_parked();
    // On to the list is the workspace's part (`sidebar_keys.rs`); this view has none.
    assert!(!panel_read(cx).0, "Tab doesn't stop in the panel");

    cx.dispatch_action(FocusFilter);
    cx.simulate_keystrokes("alt-down");
    cx.run_until_parked();
    assert_eq!(panel_read(cx), on);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(!panel_shown(cx), "Esc closes the panel");
    cx.simulate_keystrokes("alt-down");
    cx.run_until_parked();
    assert_eq!(panel_read(cx), on, "Alt+Down goes into the panel");
}
#[gpui::test]
fn omnibox_partitions_all_three_scopes_without_duplicates(cx: &mut TestAppContext) {
    use crate::explorer::scope::Scope;
    use crate::global_search::{GlobalSearch, Roots};
    let fs = FakeFs::new();
    fs.insert_dir(
        r"C:\work",
        vec![dir("child"), file("quarterly-here.txt", 1)],
    );
    fs.insert_dir(r"C:\work\child", vec![file("quarterly-below.txt", 1)]);
    fs.insert_dir(r"C:\elsewhere", vec![file("quarterly-computer.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    let (ws, cx) = setup_workspace_with(cx, Arc::clone(&fs), Arc::clone(&shell), r"C:\work");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(r"C:\work"));
    cx.update(|_, cx| {
        GlobalSearch::init(
            fs,
            shell,
            Roots::Fixed(vec![PathBuf::from(r"C:\")]),
            None,
            cx,
        );
        crate::settings::SettingsStore::global(cx).update(cx, |store, cx| {
            store.update(
                |settings| {
                    settings.global_search = true;
                    settings.search_default = Scope::Here;
                },
                cx,
            );
        });
    });
    cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(760.)));
    cx.dispatch_action(FocusFilter);
    cx.simulate_input("quarterly");
    let deadline = Instant::now() + Duration::from_secs(20);
    while cx.debug_bounds("search-match-2").is_none() {
        cx.run_until_parked();
        assert!(
            Instant::now() < deadline,
            "dropdown never received all three ranges"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    for part in [
        "search-draft-here",
        "search-draft-below",
        "search-draft-computer",
    ] {
        assert!(cx.debug_bounds(part).is_some());
    }
    view.update(cx, |view, _| {
        assert!(view.query.is_empty());
        assert!(!view.search.mode);
    });
    cx.simulate_keystrokes("enter");
    wait_until(cx, &view, "each scope ready", |view| {
        view.active_scope() == Scope::All
            && view
                .search
                .results
                .as_ref()
                .is_some_and(|results| results.hits.len() == 3 && !results.searching)
    });
    let paths = view.update(cx, |view, _| {
        let results = view.search.results.as_ref().unwrap();
        results
            .hits
            .iter()
            .map(|hit| results.root.join(&*hit.rel))
            .collect::<Vec<_>>()
    });
    assert_eq!(
        paths,
        [
            PathBuf::from(r"C:\work\quarterly-here.txt"),
            PathBuf::from(r"C:\work\child\quarterly-below.txt"),
            PathBuf::from(r"C:\elsewhere\quarterly-computer.txt"),
        ]
    );
    for id in [
        "search-part-0-title",
        "search-part-1-title",
        "search-part-2-title",
    ] {
        assert!(cx.debug_bounds(id).is_some(), "{id} drawn");
    }
}

#[gpui::test]
fn disabling_search_cancels_preload_and_network_menu_cannot_reenable_it(cx: &mut TestAppContext) {
    use crate::global_search::{GlobalSearch, Roots, toggle_network};
    use crate::settings::SettingsStore;
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\work", vec![file("report.txt", 1)]);
    let global = cx.update(|cx| {
        GlobalSearch::init_with_delay(
            fs,
            Arc::new(FakeShell::default()),
            Roots::Fixed(vec![PathBuf::from(r"C:\work")]),
            None,
            Some(Duration::from_secs(3)),
            cx,
        )
    });
    cx.run_until_parked();
    global.update(cx, |g, _| assert!(g.enabled() && g.slots().is_empty()));
    cx.update(|cx| {
        SettingsStore::global(cx).update(cx, |s, cx| s.update(|s| s.global_search = false, cx));
    });
    cx.run_until_parked();
    cx.update(|cx| {
        toggle_network(PathBuf::from(r"\\server\share"), cx);
        GlobalSearch::ensure_query_index(cx);
        GlobalSearch::rebuild_now(cx);
        assert!(!GlobalSearch::allowed(cx));
    });
    cx.executor().advance_clock(Duration::from_secs(65));
    cx.run_until_parked();
    global.update(cx, |g, _| assert!(!g.enabled() && g.slots().is_empty()));
    cx.update(GlobalSearch::enable);
    cx.run_until_parked();
    global.update(cx, |g, _| assert!(g.enabled()));
}

#[gpui::test]
fn disabling_search_removes_pc_results_and_keeps_recursive_search(cx: &mut TestAppContext) {
    use crate::global_search::{GlobalSearch, Roots};
    use crate::settings::SettingsStore;
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\work", vec![file("sample-root.txt", 1)]);
    fs.insert_dir(r"C:\work\sub\deep", vec![file("sample-deep.txt", 1)]);
    fs.insert_dir(r"C:\other", vec![file("sample-outside.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    let (ws, cx) = setup_workspace_with(cx, Arc::clone(&fs), Arc::clone(&shell), r"C:\work");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(r"C:\work"));
    let global = cx.update(|_, cx| {
        GlobalSearch::init_with_delay(
            fs,
            shell,
            Roots::Fixed(vec![PathBuf::from(r"C:\")]),
            None,
            Some(Duration::from_secs(30)),
            cx,
        )
    });
    global.update(cx, |g, _| {
        assert!(g.enabled());
        assert!(g.slots().is_empty());
    });
    cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(760.)));
    cx.dispatch_action(FocusFilter);
    cx.simulate_input("sample");
    cx.simulate_keystrokes("enter");
    wait_until(cx, &view, "query bypasses delay", |v| {
        v.search
            .results
            .as_ref()
            .is_some_and(|r| !r.searching && r.hits.len() == 3)
    });
    cx.update(|_, cx| {
        SettingsStore::global(cx).update(cx, |s, cx| s.update(|s| s.global_search = false, cx));
    });
    wait_until(cx, &view, "only the local tree remains", |v| {
        v.search.results.as_ref().is_some_and(|r| {
            !r.searching
                && r.hits.len() == 2
                && r.hits.iter().any(|h| h.rel.ends_with("sample-deep.txt"))
                && r.hits.iter().all(|h| !h.rel.contains("outside"))
        })
    });
    assert!(cx.debug_bounds("search-part-2-title").is_none());
    cx.update(|_, cx| GlobalSearch::rebuild_now(cx));
    cx.dispatch_action(FocusFilter);
    cx.simulate_input("sample");
    let deadline = Instant::now() + Duration::from_secs(15);
    while cx.debug_bounds("search-match-1").is_none() {
        cx.run_until_parked();
        assert!(Instant::now() < deadline, "unindexed suggestions");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(cx.debug_bounds("search-draft-below").is_some());
    assert!(cx.debug_bounds("search-draft-computer").is_none());
    assert!(cx.debug_bounds("search-match-2").is_none());
    global.update(cx, |g, _| {
        assert!(!g.enabled());
        assert!(g.slots().is_empty());
        assert_eq!(g.total_count(), None);
    });
}

#[gpui::test]
fn all_search_expands_a_section_after_the_first_two_hundred_hits(cx: &mut TestAppContext) {
    use crate::explorer::scope::Scope;
    let fs = FakeFs::new();
    fs.insert_dir(
        r"C:\work",
        (0..207)
            .map(|n| file(&format!("quarterly-{n}.txt"), 1))
            .collect(),
    );
    let (ws, cx) = setup_workspace(cx, Arc::clone(&fs), r"C:\work");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(r"C:\work"));
    enable_fake_index(fs, cx);
    cx.dispatch_action(FocusFilter);
    cx.simulate_input("quarterly");
    cx.simulate_keystrokes("enter");
    wait_until(cx, &view, "mostly shown", |view| {
        view.active_scope() == Scope::All
            && view
                .search
                .results
                .as_ref()
                .is_some_and(|r| !r.searching && r.hits.len() == 200 && r.matched == 207)
    });
    assert_eq!(view.update(cx, |view, _| view.search_row_count()), 204);
    view.update(cx, |view, cx| view.scroll_search_row_for_test(201, cx));
    cx.run_until_parked();
    // A sticky heading sits in front of a live file row. Resting on it must
    // not select that file, even with point-to-select enabled.
    cx.update(|_, cx| {
        crate::settings::SettingsStore::global(cx).update(cx, |store, cx| {
            store.update(|settings| settings.single_click = true, cx);
        });
    });
    cx.run_until_parked();
    assert!(crate::prefs::point_to_select());
    let heading = cx
        .debug_bounds("sticky-search-heading")
        .expect("sticky heading");
    let before = view.update(cx, |v, _| v.search.cursor);
    cx.simulate_mouse_move(heading.center(), None, gpui::Modifiers::none());
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(2));
    cx.run_until_parked();
    assert_eq!(view.update(cx, |v, _| v.search.cursor), before);
    let more = cx
        .debug_bounds("search-part-0-more")
        .expect("visible expansion row");
    cx.simulate_click(more.center(), gpui::Modifiers::none());
    wait_until(cx, &view, "all hits exposed", |view| {
        view.search
            .results
            .as_ref()
            .is_some_and(|r| r.hits.len() == 207)
    });
    // Expanding the result limit scrolls back to the header. Scroll down
    // again to exercise the pinned copy after the virtual list has settled.
    view.update(cx, |v, cx| v.scroll_search_row_for_test(120, cx));
    for _ in 0..3 {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
    let heading = cx
        .debug_bounds("sticky-search-heading")
        .expect("still pinned");
    assert_eq!(heading, cx.debug_bounds("search-part-0-title").unwrap());
    cx.simulate_mouse_move(heading.center(), None, gpui::Modifiers::none());
    cx.simulate_click(heading.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    assert_eq!(view.update(cx, |v, _| v.search_row_count()), 3);
    let heading = cx
        .debug_bounds("search-part-0-title")
        .expect("collapsed heading");
    cx.simulate_click(heading.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    assert_eq!(view.update(cx, |v, _| v.search_row_count()), 210);
}

#[gpui::test]
fn search_headings_stay_aligned_and_push_off_continuously(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(
        r"C:\work",
        vec![dir("child"), file("quarterly-here.txt", 1)],
    );
    fs.insert_dir(
        r"C:\work\child",
        (0..55)
            .map(|n| file(&format!("quarterly-{n}.txt"), 1))
            .collect(),
    );
    let (ws, cx) = setup_workspace(cx, Arc::clone(&fs), r"C:\work");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(r"C:\work"));
    enable_fake_index(fs, cx);
    cx.dispatch_action(FocusFilter);
    cx.simulate_input("quarterly");
    cx.simulate_keystrokes("enter");
    wait_until(cx, &view, "both sections", |v| {
        v.search
            .results
            .as_ref()
            .is_some_and(|r| !r.searching && r.hits.len() == 56)
    });
    let scroll = |cx: &mut VisualTestContext, rows| {
        view.update(cx, |v, cx| v.scroll_search_by_rows_for_test(rows, cx));
        cx.run_until_parked();
    };
    let first = "search-part-0-title";
    let second = "search-part-1-title";
    scroll(cx, 0.);
    let original = cx.debug_bounds(first).unwrap();
    let paper = cx.debug_bounds("paper").unwrap();
    assert_eq!(original.left(), paper.left());
    assert_eq!(original.right(), paper.right());
    assert_eq!(
        cx.debug_bounds("row-0").unwrap().left(),
        paper.left() + crate::theme::list_inset()
    );
    let height = original.size.height;
    assert_eq!(
        cx.debug_bounds(second).unwrap().top(),
        original.top() + height * 2.
    );
    for rows in [0.5, 1., 1.5, 2., 2.5, 1.5, 0.5, 0.] {
        scroll(cx, rows);
        if (rows - 1.5).abs() < f32::EPSILON {
            let outgoing = cx.debug_bounds(first).unwrap();
            let incoming = cx.debug_bounds(second).unwrap();
            assert_eq!(outgoing.bottom(), incoming.top());
            assert_eq!(incoming.top(), original.top() + height / 2.);
            assert_eq!(outgoing.left(), incoming.left());
            assert_eq!(outgoing.right(), incoming.right());
        } else {
            let id = if rows < 2. { first } else { second };
            assert_eq!(cx.debug_bounds(id).unwrap(), original, "scroll {rows} rows");
        }
    }
}

/// The same query and item count must still refresh after a new volume snapshot.
#[gpui::test]
fn drive_search_refreshes_equal_count_and_keeps_nested_cloud_names(cx: &mut TestAppContext) {
    use crate::global_search::GlobalSearch;
    let fs = FakeFs::new();
    fs.insert_dir(
        r"C:\",
        vec![dir("iCloudDrive"), dir("other"), file("weekly-here.txt", 1)],
    );
    fs.insert_dir(r"C:\iCloudDrive", vec![dir("Study")]);
    fs.insert_dir(r"C:\iCloudDrive\Study", vec![file("weekly-old.txt", 1)]);
    fs.insert_dir(r"C:\other", vec![file("weekly-other.txt", 1)]);
    let (view, cx) = setup(cx, Arc::clone(&fs), Arc::default(), r"C:\");
    wait_until(cx, &view, "drive loaded", loaded(r"C:\"));
    enable_fake_index(Arc::clone(&fs), cx);
    cx.dispatch_action(FocusSearch);
    cx.simulate_input("weekly");
    cx.simulate_keystrokes("enter");
    let expected = |v: &Explorer, name: &str| {
        let mut hits = final_hits(v);
        hits.sort();
        hits == [
            format!(r"iCloudDrive\Study\weekly-{name}.txt"),
            r"other\weekly-other.txt".to_owned(),
            "weekly-here.txt".to_owned(),
        ]
    };
    wait_until_ticking(cx, &view, "all drive matches", |v| expected(v, "old"));
    fs.remove(Path::new(r"C:\iCloudDrive\Study"), "weekly-old.txt");
    fs.insert_dir(r"C:\iCloudDrive\Study", vec![file("weekly-new.txt", 1)]);
    cx.update(|_, cx| {
        GlobalSearch::global(cx).unwrap().read(cx).rebuild();
    });
    wait_until_ticking(cx, &view, "new matching name with unchanged count", |v| {
        expected(v, "new")
    });
    let before = fs.read_dir_calls();
    view.update(cx, |v, cx| {
        v.set_scope(crate::explorer::scope::Scope::Subfolders, cx);
    });
    wait_until_ticking(cx, &view, "indexed descendants", |v| {
        final_hits(v).len() == 2
    });
    assert_eq!(fs.read_dir_calls(), before);
}
