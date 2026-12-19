mod columns_panel_settings;

#[cfg(test)]
mod columns_panel_tests;

use std::{mem, ops::Range, path::Path, sync::Arc, time::Duration};

use editor::{Editor, SelectionEffects, items::entry_git_aware_label_color, scroll::Autoscroll};
use file_icons::FileIcons;
use fs::Fs;
use git::status::GitSummary;
use gpui::{
    Action, AnyElement, App, AsyncWindowContext, ClickEvent, Context, Entity, EventEmitter,
    FocusHandle, Focusable, KeyContext, Pixels, ScrollStrategy, StyledText, Subscription, Task,
    UniformListScrollHandle, WeakEntity, Window, actions, uniform_list,
};
use language::{Anchor, Buffer, BufferEvent, OutlineItem, ToPoint as _};
use project::{
    EntryKind, Project, ProjectEntryId, ProjectPath,
    git_store::{GitStoreEvent, RepositoryEvent, git_traversal::ChildEntriesGitIter},
};
use settings::{DockSide, Settings, SettingsStore};
use ui::{IconButton, ListItem, Tooltip, WithScrollbar, prelude::*};
use util::{
    paths::{SortMode, compare_rel_paths_by},
    rel_path::RelPath,
};
use workspace::{
    PreviewTabsSettings, Workspace,
    dock::{DockPosition, Panel, PanelEvent},
    notifications::DetachAndPromptErr as _,
};

pub use columns_panel_settings::ColumnsPanelSettings;

actions!(
    columns_panel,
    [
        /// Moves the selection to the column of the parent folder.
        SelectParent,
        /// Moves the selection into the selected folder, or into the outline of the selected file.
        SelectChild,
        /// Toggles showing the outline of the selected file as the last column.
        ToggleOutline,
        /// Toggles the columns panel.
        Toggle,
        /// Toggles focus on the columns panel.
        ToggleFocus,
    ]
);

const COLUMNS_PANEL_KEY: &str = "ColumnsPanel";
const OUTLINE_LOAD_DEBOUNCE: Duration = Duration::from_millis(50);

pub fn init(cx: &mut App) {
    cx.observe_new(|workspace: &mut Workspace, _, _| {
        workspace.register_action(|workspace, _: &ToggleFocus, window, cx| {
            workspace.toggle_panel_focus::<ColumnsPanel>(window, cx);
        });
        workspace.register_action(|workspace, _: &Toggle, window, cx| {
            if !workspace.toggle_panel_focus::<ColumnsPanel>(window, cx) {
                workspace.close_panel::<ColumnsPanel>(window, cx);
            }
        });
    })
    .detach();
}

/// Browses the project as Miller columns: each column lists one folder, and
/// choosing a folder lists its contents in the next column.
pub struct ColumnsPanel {
    project: Entity<Project>,
    workspace: WeakEntity<Workspace>,
    fs: Arc<dyn Fs>,
    focus_handle: FocusHandle,
    /// The deepest folder whose contents are listed. `None` when the deepest
    /// column is the list of the project's worktrees.
    directory: Option<ProjectPath>,
    /// The entry under the cursor, always a child of `directory`.
    selected: Option<ProjectPath>,
    columns: Vec<Column>,
    outline: Option<FileOutline>,
    /// The outline item under the cursor, when the cursor is in the outline column.
    outline_selected: Option<usize>,
    settings: ColumnsPanelSettings,
    _subscriptions: Vec<Subscription>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ColumnKind {
    Worktrees,
    Directory(ProjectPath),
}

struct Column {
    kind: ColumnKind,
    entries: Vec<ColumnEntry>,
    highlighted: Option<usize>,
    scroll_handle: UniformListScrollHandle,
}

#[derive(Clone)]
struct ColumnEntry {
    path: ProjectPath,
    name: SharedString,
    is_dir: bool,
    is_ignored: bool,
    git_summary: GitSummary,
}

struct FileOutline {
    path: ProjectPath,
    buffer: Option<Entity<Buffer>>,
    items: Vec<OutlineItem<Anchor>>,
    state: OutlineState,
    scroll_handle: UniformListScrollHandle,
    refresh_task: Task<()>,
    _load_task: Task<()>,
    _buffer_subscription: Option<Subscription>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OutlineState {
    Loading,
    Loaded,
    Unavailable,
}

#[derive(Clone, Copy)]
enum Movement {
    Next,
    Previous,
    First,
    Last,
}

impl Movement {
    fn apply(self, current: Option<usize>, count: usize) -> usize {
        let last = count.saturating_sub(1);
        match self {
            Movement::Next => current.map_or(0, |current| (current + 1).min(last)),
            Movement::Previous => current.map_or(last, |current| current.saturating_sub(1)),
            Movement::First => 0,
            Movement::Last => last,
        }
    }
}

fn parent_directory(path: &ProjectPath) -> Option<ProjectPath> {
    Some(ProjectPath {
        worktree_id: path.worktree_id,
        path: path.path.parent()?.into_arc(),
    })
}

impl ColumnsPanel {
    pub async fn load(
        workspace: WeakEntity<Workspace>,
        mut cx: AsyncWindowContext,
    ) -> anyhow::Result<Entity<Self>> {
        workspace.update_in(&mut cx, |workspace, window, cx| {
            Self::new(workspace, window, cx)
        })
    }

    pub fn new(
        workspace: &mut Workspace,
        _window: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Entity<Self> {
        let project = workspace.project().clone();
        let fs = workspace.app_state().fs.clone();
        let workspace = workspace.weak_handle();
        cx.new(|cx| {
            let git_store = project.read(cx).git_store().clone();
            let subscriptions = vec![
                cx.subscribe(&project, |this: &mut Self, _, event, cx| match event {
                    project::Event::ActiveEntryChanged(Some(entry_id)) => {
                        this.reveal_entry(*entry_id, cx);
                    }
                    project::Event::WorktreeUpdatedEntries(_, _)
                    | project::Event::WorktreeAdded(_)
                    | project::Event::WorktreeRemoved(_)
                    | project::Event::WorktreeOrderChanged => {
                        this.update_columns(cx);
                    }
                    _ => {}
                }),
                cx.subscribe(&git_store, |this: &mut Self, _, event, cx| match event {
                    GitStoreEvent::RepositoryUpdated(_, RepositoryEvent::StatusesChanged, _)
                    | GitStoreEvent::RepositoryAdded
                    | GitStoreEvent::DiffBaseChanged(_)
                    | GitStoreEvent::RepositoryRemoved(_) => {
                        this.update_columns(cx);
                    }
                    _ => {}
                }),
                cx.observe_global::<SettingsStore>(|this: &mut Self, cx| {
                    let settings = *ColumnsPanelSettings::get_global(cx);
                    if this.settings != settings {
                        this.settings = settings;
                        this.update_columns(cx);
                    }
                }),
            ];

            let mut this = Self {
                project: project.clone(),
                workspace,
                fs,
                focus_handle: cx.focus_handle(),
                directory: None,
                selected: None,
                columns: Vec::new(),
                outline: None,
                outline_selected: None,
                settings: *ColumnsPanelSettings::get_global(cx),
                _subscriptions: subscriptions,
            };
            this.update_columns(cx);
            if let Some(entry_id) = project.read(cx).active_entry() {
                this.reveal_entry(entry_id, cx);
            }
            this
        })
    }

    /// The list of worktrees is only a column of its own when there is more
    /// than one folder to choose from.
    fn shows_worktrees_column(&self, cx: &App) -> bool {
        let mut worktrees = self.project.read(cx).visible_worktrees(cx);
        match (worktrees.next(), worktrees.next()) {
            (Some(worktree), None) => worktree.read(cx).is_single_file(),
            _ => true,
        }
    }

    /// Whether the path is a folder, or `None` when it is not in the project.
    fn is_directory(&self, path: &ProjectPath, cx: &App) -> Option<bool> {
        let worktree = self
            .project
            .read(cx)
            .worktree_for_id(path.worktree_id, cx)?;
        let worktree = worktree.read(cx);
        if !worktree.is_visible() {
            return None;
        }
        if path.path.is_empty() {
            return Some(!worktree.is_single_file());
        }
        Some(worktree.entry_for_path(&path.path)?.is_dir())
    }

    /// Moves the location to the nearest one that still exists, since entries
    /// can be removed or renamed while they are shown.
    fn validate_location(&mut self, cx: &App) {
        let directory = self.directory.take().and_then(|directory| {
            directory
                .path
                .ancestors()
                .map(|path| ProjectPath {
                    worktree_id: directory.worktree_id,
                    path: path.into_arc(),
                })
                .find(|path| self.is_directory(path, cx) == Some(true))
        });
        self.directory = directory.or_else(|| {
            if self.shows_worktrees_column(cx) {
                return None;
            }
            let worktree = self.project.read(cx).visible_worktrees(cx).next()?;
            Some(ProjectPath {
                worktree_id: worktree.read(cx).id(),
                path: RelPath::empty_arc(),
            })
        });

        let selected_is_valid = self.selected.as_ref().is_some_and(|selected| {
            self.is_directory(selected, cx).is_some()
                && parent_directory(selected) == self.directory
        });
        if !selected_is_valid {
            self.selected = None;
        }
    }

    fn set_location(
        &mut self,
        directory: Option<ProjectPath>,
        selected: Option<ProjectPath>,
        cx: &mut Context<Self>,
    ) {
        self.directory = directory;
        self.selected = selected;
        self.outline_selected = None;
        let shown_directories = self
            .directory
            .iter()
            .chain(self.selected.iter())
            .cloned()
            .collect::<Vec<_>>();
        for directory in shown_directories {
            self.load_directory(&directory, cx);
        }
        self.update_columns(cx);
        for column in &self.columns {
            if let Some(highlighted) = column.highlighted {
                column
                    .scroll_handle
                    .scroll_to_item(highlighted, ScrollStrategy::Nearest);
            }
        }
    }

    /// Folders that are ignored or outside the project are not scanned until
    /// they are first shown.
    fn load_directory(&mut self, directory: &ProjectPath, cx: &mut Context<Self>) {
        let Some(worktree) = self
            .project
            .read(cx)
            .worktree_for_id(directory.worktree_id, cx)
        else {
            return;
        };
        let Some(entry_id) = worktree
            .read(cx)
            .entry_for_path(&directory.path)
            .filter(|entry| entry.kind == EntryKind::UnloadedDir)
            .map(|entry| entry.id)
        else {
            return;
        };
        let expand = self.project.update(cx, |project, cx| {
            project.expand_entry(directory.worktree_id, entry_id, cx)
        });
        if let Some(expand) = expand {
            expand.detach_and_log_err(cx);
        }
    }

    fn update_columns(&mut self, cx: &mut Context<Self>) {
        self.validate_location(cx);

        let mut kinds = Vec::new();
        if self.shows_worktrees_column(cx) {
            kinds.push(ColumnKind::Worktrees);
        }
        if let Some(directory) = &self.directory {
            let first_directory = kinds.len();
            kinds.extend(directory.path.ancestors().map(|path| {
                ColumnKind::Directory(ProjectPath {
                    worktree_id: directory.worktree_id,
                    path: path.into_arc(),
                })
            }));
            if let Some(directories) = kinds.get_mut(first_directory..) {
                directories.reverse();
            }
        }

        // With a single column there is no room to preview the selected entry
        // next to the folder it is in.
        let max_columns = self.settings.max_columns.max(1);
        let mut shows_outline = false;
        if max_columns > 1
            && let Some(selected) = &self.selected
        {
            match self.is_directory(selected, cx) {
                Some(true) => kinds.push(ColumnKind::Directory(selected.clone())),
                Some(false) => shows_outline = self.settings.show_outline,
                None => {}
            }
        }

        let visible_count = max_columns - usize::from(shows_outline);
        let hidden_count = kinds.len().saturating_sub(visible_count);
        let deepest = self.selected.clone().or_else(|| self.directory.clone());
        let previous_columns = mem::take(&mut self.columns);
        let columns = kinds
            .into_iter()
            .skip(hidden_count)
            .map(|kind| {
                let entries = self.column_entries(&kind, cx);
                let highlighted = deepest.as_ref().and_then(|deepest| {
                    entries.iter().position(|entry| {
                        entry.path.worktree_id == deepest.worktree_id
                            && deepest.path.starts_with(&entry.path.path)
                    })
                });
                let scroll_handle = previous_columns
                    .iter()
                    .find(|column| column.kind == kind)
                    .map(|column| column.scroll_handle.clone())
                    .unwrap_or_else(UniformListScrollHandle::new);
                Column {
                    kind,
                    entries,
                    highlighted,
                    scroll_handle,
                }
            })
            .collect();
        self.columns = columns;

        let outline_path = self.selected.clone().filter(|_| shows_outline);
        match outline_path {
            Some(path) => {
                if self
                    .outline
                    .as_ref()
                    .is_none_or(|outline| outline.path != path)
                {
                    self.outline_selected = None;
                    self.load_outline(path, cx);
                }
            }
            None => {
                self.outline = None;
                self.outline_selected = None;
            }
        }
        cx.notify();
    }

    fn column_entries(&self, kind: &ColumnKind, cx: &App) -> Vec<ColumnEntry> {
        let project = self.project.read(cx);
        match kind {
            ColumnKind::Worktrees => project
                .visible_worktrees(cx)
                .map(|worktree| {
                    let worktree = worktree.read(cx);
                    ColumnEntry {
                        path: ProjectPath {
                            worktree_id: worktree.id(),
                            path: RelPath::empty_arc(),
                        },
                        name: worktree.root_name_str().to_string().into(),
                        is_dir: !worktree.is_single_file(),
                        is_ignored: false,
                        git_summary: GitSummary::default(),
                    }
                })
                .collect(),
            ColumnKind::Directory(directory) => {
                let Some(worktree) = project.worktree_for_id(directory.worktree_id, cx) else {
                    return Vec::new();
                };
                let snapshot = worktree.read(cx).snapshot();
                let repository_snapshots = project.git_store().read(cx).display_repo_snapshots(cx);
                let mut entries =
                    ChildEntriesGitIter::new(&repository_snapshots, &snapshot, &directory.path)
                        .filter_map(|child| {
                            Some(ColumnEntry {
                                path: ProjectPath {
                                    worktree_id: directory.worktree_id,
                                    path: child.entry.path.clone(),
                                },
                                name: child.entry.path.file_name()?.to_string().into(),
                                is_dir: child.entry.is_dir(),
                                is_ignored: child.entry.is_ignored,
                                git_summary: child.git_summary,
                            })
                        })
                        .collect::<Vec<_>>();
                let sort_order = self.settings.sort_order.into();
                entries.sort_by(|a, b| {
                    compare_rel_paths_by(
                        (&a.path.path, !a.is_dir),
                        (&b.path.path, !b.is_dir),
                        SortMode::DirectoriesFirst,
                        sort_order,
                    )
                });
                entries
            }
        }
    }

    fn load_outline(&mut self, path: ProjectPath, cx: &mut Context<Self>) {
        let load_task = cx.spawn({
            let path = path.clone();
            async move |this, cx| {
                cx.background_executor().timer(OUTLINE_LOAD_DEBOUNCE).await;
                let Ok(open_buffer) = this.update(cx, |this, cx| {
                    this.project
                        .update(cx, |project, cx| project.open_buffer(path, cx))
                }) else {
                    return;
                };
                let buffer = open_buffer.await;
                this.update(cx, |this, cx| this.outline_buffer_opened(buffer, cx))
                    .ok();
            }
        });
        self.outline = Some(FileOutline {
            path,
            buffer: None,
            items: Vec::new(),
            state: OutlineState::Loading,
            scroll_handle: UniformListScrollHandle::new(),
            refresh_task: Task::ready(()),
            _load_task: load_task,
            _buffer_subscription: None,
        });
    }

    fn outline_buffer_opened(
        &mut self,
        buffer: anyhow::Result<Entity<Buffer>>,
        cx: &mut Context<Self>,
    ) {
        let Some(outline) = self.outline.as_mut() else {
            return;
        };
        match buffer {
            Ok(buffer) => {
                outline._buffer_subscription = Some(cx.subscribe(&buffer, |this, _, event, cx| {
                    if matches!(event, BufferEvent::Reparsed) {
                        this.refresh_outline_items(cx);
                    }
                }));
                outline.buffer = Some(buffer);
                self.refresh_outline_items(cx);
            }
            // Files that are not text, such as images, have no outline to show.
            Err(_) => {
                outline.state = OutlineState::Unavailable;
                cx.notify();
            }
        }
    }

    fn refresh_outline_items(&mut self, cx: &mut Context<Self>) {
        let Some(outline) = self.outline.as_mut() else {
            return;
        };
        let Some(buffer) = outline.buffer.as_ref() else {
            return;
        };
        let snapshot = buffer.read(cx).snapshot();
        let syntax_theme = cx.theme().syntax().clone();
        let items = cx.background_spawn(async move { snapshot.outline(Some(&syntax_theme)).items });
        outline.refresh_task = cx.spawn(async move |this, cx| {
            let items = items.await;
            this.update(cx, |this, cx| {
                let Some(outline) = this.outline.as_mut() else {
                    return;
                };
                if this
                    .outline_selected
                    .is_some_and(|selected| selected >= items.len())
                {
                    this.outline_selected = None;
                }
                outline.items = items;
                outline.state = OutlineState::Loaded;
                cx.notify();
            })
            .ok();
        });
    }

    fn reveal_entry(&mut self, entry_id: ProjectEntryId, cx: &mut Context<Self>) {
        if !self.settings.auto_reveal_entries {
            return;
        }
        let Some(path) = self.project.read(cx).path_for_entry(entry_id, cx) else {
            return;
        };
        if self.selected.as_ref() == Some(&path) || self.is_directory(&path, cx).is_none() {
            return;
        }
        self.set_location(parent_directory(&path), Some(path), cx);
    }

    fn active_column(&self) -> Option<&Column> {
        let kind = match &self.directory {
            Some(directory) => ColumnKind::Directory(directory.clone()),
            None => ColumnKind::Worktrees,
        };
        self.columns.iter().find(|column| column.kind == kind)
    }

    fn move_selection(&mut self, movement: Movement, cx: &mut Context<Self>) {
        if let Some(current) = self.outline_selected {
            let Some(outline) = self
                .outline
                .as_ref()
                .filter(|outline| !outline.items.is_empty())
            else {
                return;
            };
            let index = movement.apply(Some(current), outline.items.len());
            outline
                .scroll_handle
                .scroll_to_item(index, ScrollStrategy::Nearest);
            self.outline_selected = Some(index);
            cx.notify();
            return;
        }

        let Some(column) = self.active_column() else {
            return;
        };
        let current = self.selected.as_ref().and_then(|selected| {
            column
                .entries
                .iter()
                .position(|entry| &entry.path == selected)
        });
        let index = movement.apply(current, column.entries.len());
        let Some(entry) = column.entries.get(index) else {
            return;
        };
        let selected = entry.path.clone();
        self.set_location(self.directory.clone(), Some(selected), cx);
    }

    fn enter_directory(&mut self, directory: ProjectPath, cx: &mut Context<Self>) {
        self.set_location(Some(directory), None, cx);
        self.move_selection(Movement::First, cx);
    }

    fn can_select_parent(&self, cx: &App) -> bool {
        self.outline_selected.is_some()
            || self.directory.as_ref().is_some_and(|directory| {
                !directory.path.is_empty() || self.shows_worktrees_column(cx)
            })
    }

    fn select_parent(&mut self, _: &SelectParent, _: &mut Window, cx: &mut Context<Self>) {
        if self.outline_selected.take().is_some() {
            cx.notify();
            return;
        }
        let Some(directory) = self.directory.clone() else {
            return;
        };
        match parent_directory(&directory) {
            Some(parent) => self.set_location(Some(parent), Some(directory), cx),
            None => {
                if self.shows_worktrees_column(cx) {
                    self.set_location(None, Some(directory), cx);
                }
            }
        }
    }

    fn select_child(&mut self, _: &SelectChild, _: &mut Window, cx: &mut Context<Self>) {
        if self.outline_selected.is_some() {
            return;
        }
        let Some(selected) = self.selected.clone() else {
            self.move_selection(Movement::First, cx);
            return;
        };
        match self.is_directory(&selected, cx) {
            Some(true) => self.enter_directory(selected, cx),
            Some(false) => {
                if let Some(outline) = self
                    .outline
                    .as_ref()
                    .filter(|outline| !outline.items.is_empty())
                {
                    outline
                        .scroll_handle
                        .scroll_to_item(0, ScrollStrategy::Nearest);
                    self.outline_selected = Some(0);
                    cx.notify();
                }
            }
            None => {}
        }
    }

    fn toggle_outline(&mut self, _: &ToggleOutline, _: &mut Window, cx: &mut Context<Self>) {
        let show_outline = !self.settings.show_outline;
        settings::update_settings_file(self.fs.clone(), cx, move |settings, _| {
            settings.columns_panel.get_or_insert_default().show_outline = Some(show_outline);
        });
    }

    fn select_next(&mut self, _: &menu::SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        self.move_selection(Movement::Next, cx);
    }

    fn select_previous(
        &mut self,
        _: &menu::SelectPrevious,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selection(Movement::Previous, cx);
    }

    fn select_first(&mut self, _: &menu::SelectFirst, _: &mut Window, cx: &mut Context<Self>) {
        self.move_selection(Movement::First, cx);
    }

    fn select_last(&mut self, _: &menu::SelectLast, _: &mut Window, cx: &mut Context<Self>) {
        self.move_selection(Movement::Last, cx);
    }

    fn confirm(&mut self, _: &menu::Confirm, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self.outline_selected {
            self.open_outline_item(index, window, cx);
            return;
        }
        let Some(selected) = self.selected.clone() else {
            return;
        };
        match self.is_directory(&selected, cx) {
            Some(true) => self.enter_directory(selected, cx),
            Some(false) => self.open_file(selected, true, false, window, cx),
            None => {}
        }
    }

    fn click_entry(
        &mut self,
        column_index: usize,
        entry_index: usize,
        click_count: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(column) = self.columns.get(column_index) else {
            return;
        };
        let Some(entry) = column.entries.get(entry_index).cloned() else {
            return;
        };
        let column_directory = match &column.kind {
            ColumnKind::Worktrees => None,
            ColumnKind::Directory(directory) => Some(directory.clone()),
        };
        window.focus(&self.focus_handle, cx);
        if entry.is_dir {
            self.set_location(Some(entry.path), None, cx);
        } else {
            self.set_location(column_directory, Some(entry.path.clone()), cx);
            let focus_opened_item = click_count > 1;
            let allow_preview = click_count == 1
                && PreviewTabsSettings::get_global(cx).enable_preview_from_project_panel;
            self.open_file(entry.path, focus_opened_item, allow_preview, window, cx);
        }
    }

    fn open_file(
        &mut self,
        path: ProjectPath,
        focus_opened_item: bool,
        allow_preview: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(workspace) = self.workspace.upgrade() else {
            return;
        };
        workspace
            .update(cx, |workspace, cx| {
                workspace.open_path_preview(
                    path,
                    None,
                    focus_opened_item,
                    allow_preview,
                    true,
                    window,
                    cx,
                )
            })
            .detach_and_prompt_err("Failed to open file", window, cx, |_, _, _| None);
    }

    fn open_outline_item(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(outline) = self.outline.as_ref() else {
            return;
        };
        let (Some(item), Some(buffer)) = (outline.items.get(index), outline.buffer.clone()) else {
            return;
        };
        let Some(workspace) = self.workspace.upgrade() else {
            return;
        };
        let position = item.range.start;
        let path = outline.path.clone();
        let allow_preview = PreviewTabsSettings::get_global(cx).enable_preview_from_project_panel;
        let open = workspace.update(cx, |workspace, cx| {
            workspace.open_path_preview(path, None, true, allow_preview, true, window, cx)
        });
        cx.spawn_in(window, async move |_, cx| {
            let item = open.await?;
            if let Some(editor) = item.downcast::<Editor>() {
                editor.update_in(cx, |editor, window, cx| {
                    let point = position.to_point(&buffer.read(cx).snapshot());
                    editor.change_selections(
                        SelectionEffects::scroll(Autoscroll::center()),
                        window,
                        cx,
                        |selections| selections.select_ranges([point..point]),
                    );
                })?;
            }
            anyhow::Ok(())
        })
        .detach_and_prompt_err("Failed to open file", window, cx, |_, _, _| None);
    }

    fn location_label(&self, cx: &App) -> SharedString {
        let Some(directory) = &self.directory else {
            return "Project".into();
        };
        let project = self.project.read(cx);
        let Some(worktree) = project.worktree_for_id(directory.worktree_id, cx) else {
            return SharedString::default();
        };
        worktree
            .read(cx)
            .root_name()
            .join(&directory.path)
            .as_rel_path()
            .display(project.path_style(cx))
            .to_string()
            .into()
    }

    fn dispatch_context(&self, cx: &App) -> KeyContext {
        let mut dispatch_context = KeyContext::new_with_defaults(cx.platform_info().os);
        dispatch_context.add("ColumnsPanel");
        dispatch_context.add("menu");
        dispatch_context
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .w_full()
            .px_1()
            .py_0p5()
            .gap_1()
            .border_b_1()
            .border_color(cx.theme().colors().border_variant)
            .child(
                IconButton::new("columns-panel-parent", IconName::ChevronLeft)
                    .icon_size(IconSize::Small)
                    .disabled(!self.can_select_parent(cx))
                    .tooltip(Tooltip::text("Parent Folder"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.select_parent(&SelectParent, window, cx);
                    })),
            )
            .child(
                div().flex_1().min_w_0().child(
                    Label::new(self.location_label(cx))
                        .size(LabelSize::Small)
                        .color(Color::Muted)
                        .truncate_start(),
                ),
            )
            .when(self.settings.max_columns > 1, |this| {
                let show_outline = self.settings.show_outline;
                this.child(
                    IconButton::new("columns-panel-toggle-outline", IconName::ListTree)
                        .icon_size(IconSize::Small)
                        .toggle_state(show_outline)
                        .tooltip(Tooltip::text(if show_outline {
                            "Hide Outline"
                        } else {
                            "Show Outline"
                        }))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.toggle_outline(&ToggleOutline, window, cx);
                        })),
                )
            })
    }

    fn render_column(
        &self,
        column_index: usize,
        column: &Column,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if column.entries.is_empty() {
            return div()
                .p_2()
                .child(
                    Label::new("Empty")
                        .size(LabelSize::Small)
                        .color(Color::Muted),
                )
                .into_any_element();
        }
        div()
            .size_full()
            .child(
                uniform_list(
                    "entries",
                    column.entries.len(),
                    cx.processor(move |this, range: Range<usize>, _, cx| {
                        this.render_entries(column_index, range, cx)
                    }),
                )
                .size_full()
                .track_scroll(&column.scroll_handle),
            )
            .vertical_scrollbar_for(&column.scroll_handle, window, cx)
            .into_any_element()
    }

    fn render_entries(
        &self,
        column_index: usize,
        range: Range<usize>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(column) = self.columns.get(column_index) else {
            return Vec::new();
        };
        let Some(entries) = column.entries.get(range.clone()) else {
            return Vec::new();
        };
        range
            .zip(entries)
            .map(|(entry_index, entry)| {
                let is_highlighted = column.highlighted == Some(entry_index);
                let icon_path = Path::new(entry.name.as_ref());
                let icon = if entry.is_dir {
                    FileIcons::get_folder_icon(is_highlighted, icon_path, cx)
                        .map(Icon::from_path)
                        .unwrap_or_else(|| Icon::new(IconName::Folder))
                } else {
                    FileIcons::get_icon(icon_path, cx)
                        .map(Icon::from_path)
                        .unwrap_or_else(|| Icon::new(IconName::File))
                };
                let label_color = entry_git_aware_label_color(
                    entry.git_summary,
                    entry.is_ignored,
                    is_highlighted,
                );
                ListItem::new(entry_index)
                    .toggle_state(is_highlighted)
                    .start_slot(icon.color(Color::Muted))
                    .child(Label::new(entry.name.clone()).color(label_color).truncate())
                    .end_slot::<Icon>(entry.is_dir.then(|| {
                        Icon::new(IconName::ChevronRight)
                            .size(IconSize::XSmall)
                            .color(Color::Muted)
                    }))
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        this.click_entry(
                            column_index,
                            entry_index,
                            event.click_count(),
                            window,
                            cx,
                        );
                    }))
                    .into_any_element()
            })
            .collect()
    }

    fn render_outline(
        &self,
        outline: &FileOutline,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let message = match outline.state {
            OutlineState::Loading => None,
            OutlineState::Loaded if outline.items.is_empty() => Some("No outline"),
            OutlineState::Loaded => None,
            OutlineState::Unavailable => Some("No outline for this file"),
        };
        if let Some(message) = message {
            return div()
                .p_2()
                .child(
                    Label::new(message)
                        .size(LabelSize::Small)
                        .color(Color::Muted),
                )
                .into_any_element();
        }
        div()
            .size_full()
            .child(
                uniform_list(
                    "outline",
                    outline.items.len(),
                    cx.processor(move |this, range: Range<usize>, window, cx| {
                        this.render_outline_items(range, window, cx)
                    }),
                )
                .size_full()
                .track_scroll(&outline.scroll_handle),
            )
            .vertical_scrollbar_for(&outline.scroll_handle, window, cx)
            .into_any_element()
    }

    fn render_outline_items(
        &self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(items) = self
            .outline
            .as_ref()
            .and_then(|outline| outline.items.get(range.clone()))
        else {
            return Vec::new();
        };
        let text_style = window.text_style();
        range
            .zip(items)
            .map(|(item_index, item)| {
                ListItem::new(item_index)
                    .toggle_state(self.outline_selected == Some(item_index))
                    .indent_level(item.depth)
                    .indent_step_size(px(12.))
                    .child(div().text_ui(cx).truncate().child(
                        StyledText::new(item.text.clone()).with_default_highlights(
                            &text_style,
                            item.highlight_ranges.iter().cloned(),
                        ),
                    ))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        window.focus(&this.focus_handle, cx);
                        this.outline_selected = Some(item_index);
                        this.open_outline_item(item_index, window, cx);
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect()
    }
}

impl Render for ColumnsPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let border_color = cx.theme().colors().border_variant;
        let mut columns = Vec::with_capacity(self.columns.len() + 1);
        for (column_index, column) in self.columns.iter().enumerate() {
            columns.push(self.render_column(column_index, column, window, cx));
        }
        if let Some(outline) = &self.outline {
            columns.push(self.render_outline(outline, window, cx));
        }
        let column_count = columns.len();

        v_flex()
            .id("columns-panel")
            .key_context(self.dispatch_context(cx))
            .track_focus(&self.focus_handle)
            .size_full()
            .on_action(cx.listener(Self::select_next))
            .on_action(cx.listener(Self::select_previous))
            .on_action(cx.listener(Self::select_first))
            .on_action(cx.listener(Self::select_last))
            .on_action(cx.listener(Self::select_parent))
            .on_action(cx.listener(Self::select_child))
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::toggle_outline))
            .child(self.render_header(cx))
            .child(div().flex().flex_1().min_h_0().w_full().children(
                columns.into_iter().enumerate().map(|(index, column)| {
                    div()
                        .id(("column", index))
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .when(index + 1 < column_count, |this| {
                            this.border_r_1().border_color(border_color)
                        })
                        .child(column)
                }),
            ))
    }
}

impl Focusable for ColumnsPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EventEmitter<PanelEvent> for ColumnsPanel {}

impl Panel for ColumnsPanel {
    fn persistent_name() -> &'static str {
        "Columns Panel"
    }

    fn panel_key() -> &'static str {
        COLUMNS_PANEL_KEY
    }

    fn position(&self, _: &Window, cx: &App) -> DockPosition {
        match ColumnsPanelSettings::get_global(cx).dock {
            DockSide::Left => DockPosition::Left,
            DockSide::Right => DockPosition::Right,
        }
    }

    fn position_is_valid(&self, position: DockPosition) -> bool {
        matches!(position, DockPosition::Left | DockPosition::Right)
    }

    fn set_position(&mut self, position: DockPosition, _: &mut Window, cx: &mut Context<Self>) {
        settings::update_settings_file(self.fs.clone(), cx, move |settings, _| {
            let dock = match position {
                DockPosition::Left | DockPosition::Bottom => DockSide::Left,
                DockPosition::Right => DockSide::Right,
            };
            settings.columns_panel.get_or_insert_default().dock = Some(dock);
        });
    }

    fn default_size(&self, _: &Window, cx: &App) -> Pixels {
        ColumnsPanelSettings::get_global(cx).default_width
    }

    fn icon(&self, _: &Window, cx: &App) -> Option<IconName> {
        ColumnsPanelSettings::get_global(cx)
            .button
            .then_some(IconName::Columns)
    }

    fn icon_tooltip(&self, _: &Window, _: &App) -> Option<&'static str> {
        Some("Columns Panel")
    }

    fn toggle_action(&self) -> Box<dyn Action> {
        Box::new(ToggleFocus)
    }

    fn activation_priority(&self) -> u32 {
        8
    }

    fn hide_button_setting(&self, _: &App) -> Option<workspace::HideStatusItem> {
        Some(workspace::HideStatusItem::new(|settings| {
            settings.columns_panel.get_or_insert_default().button = Some(false);
        }))
    }
}
