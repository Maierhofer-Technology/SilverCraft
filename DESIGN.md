# SilverCraft interface design

SilverCraft helps an operator position film, inspect its detail, and preserve the scanner samples. Keep the current frame at the center of the window. An operator opening yesterday’s TIFFs should be able to work with the scanner unplugged.

## Window and workspaces

Follow the TerraCraft desktop layout. Use a slim charcoal app bar at the top for application context and Settings. Give the workspace switcher and the active ribbon separate white cards on the off-white canvas below it. Open the switcher directly beneath its button. Keep the bottom status bar in view for the current source, operation progress, completion, or an actionable error. Opening a menu or changing workspaces must preserve the frame selection.

- **Capture** selects a source, connects a scanner, shows its capabilities, and scans the current frame. The Frames list and document tabs identify each open capture by name and show the current selection. Thumbnail grids and a filmstrip are planned for larger sets.
- **Position & focus** groups whole-frame travel, fine film positioning, and manual focus separately. Show the unit beside each value. Distinguish the requested motion from device readback and optical confirmation. Each activation submits one movement.
- **Inspect** shows a single frame at fit or actual pixels, its transmission image or a positive proof, and a histogram. Label which samples the histogram measures. Give the preview the space released when the Inspector closes.
- **Export** identifies the selected frame, its provenance, output format, dimensions, and bit depth before saving. Keep archival RGB16 TIFF output independent of preview inversion, zoom, shading correction, and display tone adjustments.

## Source, connection, and capabilities

Show **Source**, **Connect**, and **Capabilities** together in Capture. Discovery lists candidates by device, including ambiguous USB identities. Let the operator choose a particular device and connect explicitly. Show the confirmed model and the operations its driver supports for that device and current medium. For an unverified mode, show the reason the action is unavailable. On disconnect, update the status and keep open TIFFs accessible. Opening an existing file or synthetic replay requires no hardware action. Label synthetic data in the grid, detail view, and export.

## Appearance and interaction

Use light orange for selection fills, graphite for text and linework, and a darker burnt orange for accent text or outlines on white. Keep ordinary text at a contrast ratio of at least 4.5 to 1. Pair color with a label, focus outline, or selection mark. Use short US English action labels, consistent glyphs, and tooltips or accessible names for icon-only buttons. Use the approved white-paper sketch with its orange slide mount, graphite scanner, and transparent corners for the application icon. [Artwork and provenance](assets/README.md)

Keep the frame list, ribbon commands, menus, and Settings operable by keyboard. At the 780 × 530 logical-point minimum window, let ribbon groups wrap or scroll, let the Inspector collapse, and allow long content to scroll. Verify the layout with enlarged interface text. A control, its units, and its action must stay reachable together.

Open Settings from the app-bar gear. Use a centered dialog with page navigation, a heading, and a consistent footer. **Workbench** groups interface scale and Inspector visibility. **Preview** groups display mode and zoom defaults. **Restore defaults** edits the draft, **Cancel** discards it, and **Apply** saves it. Preferences belong to the user of this installation.

## Design references

The four Craft repositories use different documentation paths. SilverCraft keeps its own decisions in this root file. Use the following sources when reviewing a change.

| Reference | What it documents | Source checked |
|---|---|---|
| TerraCraft 0.5.0 | App bar, floating ribbon, bottom status, and draft-based Settings | Maintainer checkout `gnss/plan-studio`, tag `v0.5.0` (`c316d31`), `src/main.rs`, `src/workbench_ui.rs`, and `src/settings_ui.rs` |
| SolidCraft | Commands grouped by task in ribbon sections | [docs/ribbon-layout.md](https://github.com/tangency-labs/solidcraft/blob/3161556097de07f23d4fe370d871edf29a3c9c79/docs/ribbon-layout.md) |
| PdfCraft | A UI checklist records observed behavior, implementation status, and gaps | [docs/ui-parity.md](https://github.com/storytold/pdfcraft/blob/1f262934822557831b5f6a8fb81a95516a74fab5/docs/ui-parity.md) |
| LightCraft | Grid, detail, filmstrip, and image zoom are documented as distinct interactions | [docs/ui-parity.md](https://github.com/storytold/lightcraft/blob/41bba7b486dd5064bebdbe82f229f0de81d61872/docs/ui-parity.md) |
| PhotoCraft | Shared visual tokens, text contrast, and handling labels in narrow panels | [docs/ui-design.md](https://github.com/storytold/photocraft/blob/2de7eb5779839b83bd7aace63d9e8033313d8015/docs/ui-design.md) |

Keep **Ko-fi** and **New issue** independently accessible in the top bar. The latter opens the private project’s issue template chooser. The planned scanner manager shows installed and available model-specific driver packages before offering installation.

Use synthetic fixtures for shared screenshots and design reviews. Keep scanner-owner photographs and traces private.
