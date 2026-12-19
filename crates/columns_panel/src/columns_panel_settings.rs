use gpui::Pixels;
use settings::{DockSide, IntoGpui, ProjectPanelSortOrder, RegisterSetting, Settings};

pub const MAX_COLUMN_LIMIT: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, RegisterSetting)]
pub struct ColumnsPanelSettings {
    pub button: bool,
    pub default_width: Pixels,
    pub dock: DockSide,
    pub max_columns: usize,
    pub sort_order: ProjectPanelSortOrder,
    pub show_outline: bool,
    pub auto_reveal_entries: bool,
}

impl Settings for ColumnsPanelSettings {
    fn from_settings(content: &settings::SettingsContent) -> Self {
        let panel = content.columns_panel.as_ref().unwrap();
        Self {
            button: panel.button.unwrap(),
            default_width: panel.default_width.unwrap().into_gpui(),
            dock: panel.dock.unwrap(),
            max_columns: panel.max_columns.unwrap().clamp(1, MAX_COLUMN_LIMIT),
            sort_order: panel.sort_order.unwrap(),
            show_outline: panel.show_outline.unwrap(),
            auto_reveal_entries: panel.auto_reveal_entries.unwrap(),
        }
    }
}
