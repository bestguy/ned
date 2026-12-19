> [!IMPORTANT]
> Remove this line to confirm you've reviewed this PR before submitting.
# ned

A fork of [Zed](https://github.com/zed-industries/zed) that adds vertical tabs: each pane's tabs can be laid out in a column on its left or right instead of a row above it. Vertical tabs are on by default.

Configure them in `settings.json`:

```json
{
  "tab_bar": {
    "orientation": "vertical",
    "vertical_width": 200,
    "vertical_side": "left"
  }
}
```

- `tab_bar.orientation`: `"vertical"` (default) or `"horizontal"`.
- `tab_bar.vertical_width`: width of the tab column in pixels (default `200`).
- `tab_bar.vertical_side`: `"left"` (default) or `"right"`, the side of the pane the tab column is on.

It also adds a columns panel, which browses the project as Miller columns like the column view in the macOS Finder: each column lists one folder, choosing a folder lists its contents in the next column, and choosing a file opens it and shows its outline in the last column. Open it from the status bar, from View > Columns Panel, or with `columns panel: toggle focus`.

```json
{
  "columns_panel": {
    "max_columns": 2
  }
}
```

- `columns_panel.max_columns`: the most columns shown side by side, from `1` to `3` (default `2`). The outline counts as a column, and is only shown when more than one column is allowed.
- `columns_panel.sort_order`: how names are ordered within each column, with the same values as `project_panel.sort_order` (default `"default"`). `"extension"` groups files by type.
- `columns_panel.show_outline`: whether the outline of the selected file is shown as the last column (default `true`). Toggle it with the button in the panel header or `columns panel: toggle outline`.

The original Zed README follows.

---

# Zed

[![Zed](https://img.shields.io/endpoint?url=https://raw.githubusercontent.com/zed-industries/zed/main/assets/badge/v0.json)](https://zed.dev)
[![CI](https://github.com/zed-industries/zed/actions/workflows/run_tests.yml/badge.svg)](https://github.com/zed-industries/zed/actions/workflows/run_tests.yml)

Welcome to Zed, a high-performance, multiplayer code editor from the creators of [Atom](https://github.com/atom/atom) and [Tree-sitter](https://github.com/tree-sitter/tree-sitter).

![Zed screenshot](./assets/readme/screenshot.png)

---

### Installation

On macOS, Linux, and Windows you can [download Zed directly](https://zed.dev/download) or install Zed via your local package manager ([macOS](https://zed.dev/docs/installation#macos)/[Linux](https://zed.dev/docs/linux#installing-via-a-package-manager)/[Windows](https://zed.dev/docs/windows#package-managers)).

Other platforms are not yet available:

- Web ([tracking discussion](https://github.com/zed-industries/zed/discussions/26195))

### Developing Zed

- [Building Zed for macOS](./docs/src/development/macos.md)
- [Building Zed for Linux](./docs/src/development/linux.md)
- [Building Zed for Windows](./docs/src/development/windows.md)

### Contributing

See [CONTRIBUTING.md](./CONTRIBUTING.md) for ways you can contribute to Zed.

Also... we're hiring! Check out our [jobs](https://zed.dev/jobs) page for open roles.

### Licensing

Zed source code is licensed primarily under GPL-3.0-or-later, with Apache-2.0 components where marked.

License information for third party dependencies must be correctly provided for CI to pass.

We use [`cargo-about`](https://github.com/EmbarkStudios/cargo-about) to automatically comply with open source licenses. If CI is failing, check the following:

- Is it showing a `no license specified` error for a crate you've created? If so, add `publish = false` under `[package]` in your crate's Cargo.toml.
- Is the error `failed to satisfy license requirements` for a dependency? If so, first determine what license the project has and whether this system is sufficient to comply with this license's requirements. If you're unsure, ask a lawyer. Once you've verified that this system is acceptable add the license's SPDX identifier to the `accepted` array in `script/licenses/zed-licenses.toml`.
- Is `cargo-about` unable to find the license for a dependency? If so, add a clarification field at the end of `script/licenses/zed-licenses.toml`, as specified in the [cargo-about book](https://embarkstudios.github.io/cargo-about/cli/generate/config.html#crate-configuration).

## Sponsorship

Zed is developed by **Zed Industries, Inc.**, a for-profit company.

If you’d like to financially support the project, you can do so via GitHub Sponsors.
Sponsorships go directly to Zed Industries and are used as general company revenue.
There are no perks or entitlements associated with sponsorship.
