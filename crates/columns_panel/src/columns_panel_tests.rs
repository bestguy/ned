use super::*;
use gpui::{TestAppContext, VisualTestContext};
use project::FakeFs;
use serde_json::json;
use util::{path, rel_path::rel_path};
use workspace::{AppState, MultiWorkspace};

fn init_test(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let app_state = AppState::test(cx);
        theme_settings::init(theme::LoadThemes::JustBase, cx);
        editor::init(cx);
        crate::init(cx);
        workspace::init(app_state, cx);
    });
}

fn set_max_columns(max_columns: usize, cx: &mut VisualTestContext) {
    cx.update(|_, cx| {
        cx.update_global::<SettingsStore, _>(|store, cx| {
            store.update_user_settings(cx, |settings| {
                settings.columns_panel.get_or_insert_default().max_columns = Some(max_columns);
            });
        });
    });
    cx.run_until_parked();
}

async fn build_panel(
    roots: &[&str],
    cx: &mut TestAppContext,
) -> (Entity<ColumnsPanel>, Entity<Workspace>, VisualTestContext) {
    let fs = FakeFs::new(cx.executor());
    fs.insert_tree(
        path!("/root"),
        json!({
            "a": {
                "b": {
                    "c.rs": "struct Point;\n\nimpl Point {\n    fn length(&self) {}\n}\n",
                },
                "d.txt": "d",
            },
            "e.txt": "e",
        }),
    )
    .await;
    fs.insert_tree(path!("/other"), json!({ "f.txt": "f" }))
        .await;

    let roots = roots.iter().map(|root| root.as_ref()).collect::<Vec<_>>();
    let project = Project::test(fs, roots, cx).await;
    project.read_with(cx, |project, _| {
        project.languages().add(language::rust_lang())
    });
    let window = cx.add_window(|window, cx| MultiWorkspace::test_new(project.clone(), window, cx));
    let workspace = window
        .read_with(cx, |multi_workspace, _| multi_workspace.workspace().clone())
        .unwrap();
    let mut cx = VisualTestContext::from_window(window.into(), cx);
    let panel = workspace.update_in(&mut cx, ColumnsPanel::new);
    cx.run_until_parked();
    (panel, workspace, cx)
}

/// Lists the entries of every visible column, marking highlighted entries with `*`.
fn columns(panel: &Entity<ColumnsPanel>, cx: &mut VisualTestContext) -> Vec<Vec<String>> {
    panel.read_with(cx, |panel, _| {
        panel
            .columns
            .iter()
            .map(|column| {
                column
                    .entries
                    .iter()
                    .enumerate()
                    .map(|(index, entry)| {
                        if column.highlighted == Some(index) {
                            format!("*{}", entry.name)
                        } else {
                            entry.name.to_string()
                        }
                    })
                    .collect()
            })
            .collect()
    })
}

fn outline_items(panel: &Entity<ColumnsPanel>, cx: &mut VisualTestContext) -> Option<Vec<String>> {
    panel.read_with(cx, |panel, _| {
        panel.outline.as_ref().map(|outline| {
            outline
                .items
                .iter()
                .map(|item| format!("{}{}", "  ".repeat(item.depth), item.text))
                .collect()
        })
    })
}

fn click(
    panel: &Entity<ColumnsPanel>,
    column_index: usize,
    entry_index: usize,
    cx: &mut VisualTestContext,
) {
    panel.update_in(cx, |panel, window, cx| {
        panel.click_entry(column_index, entry_index, 1, window, cx);
    });
    cx.executor().advance_clock(OUTLINE_LOAD_DEBOUNCE);
    cx.run_until_parked();
}

#[gpui::test]
async fn test_folders_open_in_the_next_column(cx: &mut TestAppContext) {
    init_test(cx);
    let (panel, _workspace, mut cx) = build_panel(&[path!("/root")], cx).await;
    let cx = &mut cx;

    assert_eq!(columns(&panel, cx), [["a", "e.txt"]]);

    click(&panel, 0, 0, cx);
    assert_eq!(
        columns(&panel, cx),
        [vec!["*a", "e.txt"], vec!["b", "d.txt"]]
    );

    click(&panel, 1, 0, cx);
    assert_eq!(columns(&panel, cx), [vec!["*b", "d.txt"], vec!["c.rs"]]);

    panel.update_in(cx, |panel, window, cx| {
        panel.select_parent(&SelectParent, window, cx);
    });
    assert_eq!(columns(&panel, cx), [vec!["*b", "d.txt"], vec!["c.rs"]]);

    panel.update_in(cx, |panel, window, cx| {
        panel.select_next(&menu::SelectNext, window, cx);
    });
    // The outline of the selected file takes the second column.
    assert_eq!(columns(&panel, cx), [["b", "*d.txt"]]);

    panel.update_in(cx, |panel, window, cx| {
        panel.select_previous(&menu::SelectPrevious, window, cx);
        panel.select_child(&SelectChild, window, cx);
    });
    assert_eq!(columns(&panel, cx), [["*c.rs"]]);

    panel.update_in(cx, |panel, window, cx| {
        panel.select_parent(&SelectParent, window, cx);
        panel.select_parent(&SelectParent, window, cx);
        panel.select_parent(&SelectParent, window, cx);
    });
    assert_eq!(
        columns(&panel, cx),
        [vec!["*a", "e.txt"], vec!["b", "d.txt"]]
    );
}

#[gpui::test]
async fn test_max_columns(cx: &mut TestAppContext) {
    init_test(cx);
    let (panel, _workspace, mut cx) = build_panel(&[path!("/root")], cx).await;
    let cx = &mut cx;

    set_max_columns(1, cx);
    click(&panel, 0, 0, cx);
    assert_eq!(columns(&panel, cx), [["b", "d.txt"]]);
    click(&panel, 0, 0, cx);
    assert_eq!(columns(&panel, cx), [["c.rs"]]);

    set_max_columns(3, cx);
    assert_eq!(
        columns(&panel, cx),
        [vec!["*a", "e.txt"], vec!["*b", "d.txt"], vec!["c.rs"]]
    );

    set_max_columns(10, cx);
    panel.read_with(cx, |panel, _| assert_eq!(panel.settings.max_columns, 3));
}

#[gpui::test]
async fn test_outline_counts_as_a_column(cx: &mut TestAppContext) {
    init_test(cx);
    let (panel, workspace, mut cx) = build_panel(&[path!("/root")], cx).await;
    let cx = &mut cx;

    click(&panel, 0, 0, cx);
    click(&panel, 1, 0, cx);
    click(&panel, 1, 0, cx);
    assert_eq!(columns(&panel, cx), [["*c.rs"]]);
    assert_eq!(
        outline_items(&panel, cx),
        Some(vec![
            "struct Point".to_string(),
            "impl Point".to_string(),
            "  fn length".to_string(),
        ])
    );
    let active_path = workspace.read_with(cx, |workspace, cx| {
        workspace
            .active_item(cx)
            .and_then(|item| item.project_path(cx))
            .map(|path| path.path)
    });
    assert_eq!(active_path.as_deref(), Some(rel_path("a/b/c.rs")));

    panel.update_in(cx, |panel, window, cx| {
        panel.select_child(&SelectChild, window, cx);
        panel.select_last(&menu::SelectLast, window, cx);
        panel.confirm(&menu::Confirm, window, cx);
    });
    cx.run_until_parked();
    let cursor_row = workspace.update_in(cx, |workspace, _, cx| {
        let editor = workspace
            .active_item(cx)
            .and_then(|item| item.downcast::<Editor>())
            .unwrap();
        editor.update(cx, |editor, cx| {
            editor
                .selections
                .newest::<language::Point>(&editor.display_snapshot(cx))
                .head()
                .row
        })
    });
    assert_eq!(cursor_row, 3);

    set_max_columns(3, cx);
    assert_eq!(columns(&panel, cx), [vec!["*b", "d.txt"], vec!["*c.rs"]]);
    assert!(outline_items(&panel, cx).is_some());

    cx.update(|_, cx| {
        cx.update_global::<SettingsStore, _>(|store, cx| {
            store.update_user_settings(cx, |settings| {
                settings.columns_panel.get_or_insert_default().show_outline = Some(false);
            });
        });
    });
    cx.run_until_parked();
    assert_eq!(
        columns(&panel, cx),
        [vec!["*a", "e.txt"], vec!["*b", "d.txt"], vec!["*c.rs"]]
    );
    assert_eq!(outline_items(&panel, cx), None);

    set_max_columns(1, cx);
    assert_eq!(columns(&panel, cx), [["*c.rs"]]);
    assert_eq!(outline_items(&panel, cx), None);
}

#[gpui::test]
async fn test_sort_order(cx: &mut TestAppContext) {
    init_test(cx);
    let fs = FakeFs::new(cx.executor());
    fs.insert_tree(
        path!("/root"),
        json!({
            "z": {},
            "a.txt": "",
            "b.rs": "",
            "c.txt": "",
            "d.rs": "",
            "Makefile": "",
        }),
    )
    .await;
    let project = Project::test(fs, [path!("/root").as_ref()], cx).await;
    let window = cx.add_window(|window, cx| MultiWorkspace::test_new(project.clone(), window, cx));
    let workspace = window
        .read_with(cx, |multi_workspace, _| multi_workspace.workspace().clone())
        .unwrap();
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    let panel = workspace.update_in(cx, ColumnsPanel::new);
    cx.run_until_parked();

    assert_eq!(
        columns(&panel, cx),
        [["z", "a.txt", "b.rs", "c.txt", "d.rs", "Makefile"]]
    );

    cx.update(|_, cx| {
        cx.update_global::<SettingsStore, _>(|store, cx| {
            store.update_user_settings(cx, |settings| {
                settings.columns_panel.get_or_insert_default().sort_order =
                    Some(settings::ProjectPanelSortOrder::Extension);
            });
        });
    });
    cx.run_until_parked();
    assert_eq!(
        columns(&panel, cx),
        [["z", "Makefile", "b.rs", "d.rs", "a.txt", "c.txt"]]
    );
}

#[gpui::test]
async fn test_reveals_the_active_entry(cx: &mut TestAppContext) {
    init_test(cx);
    let (panel, workspace, mut cx) = build_panel(&[path!("/root")], cx).await;
    let cx = &mut cx;
    set_max_columns(3, cx);

    let worktree_id = workspace.read_with(cx, |workspace, cx| {
        let worktree = workspace.project().read(cx).worktrees(cx).next().unwrap();
        worktree.read(cx).id()
    });
    workspace
        .update_in(cx, |workspace, window, cx| {
            workspace.open_path((worktree_id, rel_path("a/d.txt")), None, true, window, cx)
        })
        .await
        .unwrap();
    cx.executor().advance_clock(OUTLINE_LOAD_DEBOUNCE);
    cx.run_until_parked();

    assert_eq!(
        columns(&panel, cx),
        [vec!["*a", "e.txt"], vec!["b", "*d.txt"]]
    );
    assert_eq!(outline_items(&panel, cx), Some(Vec::new()));
}

#[gpui::test]
async fn test_multiple_worktrees_are_listed_in_the_first_column(cx: &mut TestAppContext) {
    init_test(cx);
    let (panel, _workspace, mut cx) = build_panel(&[path!("/root"), path!("/other")], cx).await;
    let cx = &mut cx;
    set_max_columns(3, cx);

    assert_eq!(columns(&panel, cx), [["root", "other"]]);

    click(&panel, 0, 1, cx);
    assert_eq!(columns(&panel, cx), [vec!["root", "*other"], vec!["f.txt"]]);

    panel.update_in(cx, |panel, window, cx| {
        panel.select_parent(&SelectParent, window, cx);
        panel.select_previous(&menu::SelectPrevious, window, cx);
    });
    assert_eq!(
        columns(&panel, cx),
        [vec!["*root", "other"], vec!["a", "e.txt"]]
    );
}
