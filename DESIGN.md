# SilverCraft interface design

SilverCraft helps an operator position film, inspect its detail, and preserve the scanner samples. Keep the current frame at the center of the window. An operator opening yesterday’s TIFFs should be able to work with the scanner unplugged.

## Window and workspaces

Follow the TerraCraft desktop layout. Use a slim charcoal app bar at the top for application context and Settings. Give the workspace switcher and the active ribbon separate white cards on the off-white canvas below it. Open the switcher directly beneath its button. Keep the bottom status bar in view for the current source, operation progress, completion, or an actionable error. Opening a menu or changing workspaces must preserve the frame selection.

- **Capture** shows the project folder and naming sequence and scans the current frame. **Scan series…** checks the full optical gate before saving each 35 mm color negative, with bounded leader search and forward alignment. SilverCraft advances the film between captures and keeps saved frames if the series stops. The status bar shows progress and offers **Stop series**. The Frames list shows the SilverCraft-generated .tiff files in the chosen project folder and marks the selected frame. The tabs represent scanner sessions. Thumbnail grids and a filmstrip are planned for larger sets.
- **Position & focus** is the first workspace and groups preview acquisition, whole-frame travel, fine film positioning, and manual focus separately. Show the unit beside each value. Distinguish the requested motion from device readback and optical confirmation. Each activation submits one movement.
- **Inspect** shows a single frame at fit or actual pixels, its transmission image or a positive proof, and a histogram. Arrow Up and Arrow Down step through project frames. The density tool reads relative optical density from raw transmission samples. **Edit frames…** sets the estimated analog capture date and an optional filename sequence. Label which samples the histogram measures. Give the preview the space released when the Inspector closes.
- **Dust & scratches** compares the original, the mask and the repaired result at the same magnification. Keep the manual tools available for RGB-only sources. Offer automatic repair only for a registered infrared plane. Restore strokes exclude false positives. Label repair exports as separate copies.
- **Export** identifies the selected frame, its provenance, output format, dimensions, and bit depth before saving. Keep archival RGB16 TIFF output independent of preview inversion, zoom, shading correction, repairs, and display tone adjustments.

## Source, connection, and capabilities

Follow the KOMPASS start layout for scanner selection. Keep the product identity and Settings in a left navigation rail. Use large action cards for USB refresh, opening a scan folder, and opening TIFFs. List individual devices below the actions, with their USB addresses and connection state. Each row is a single click or keyboard target. A ready row opens the scanner directly after identity verification. If the driver is missing or supports only planning, open the matching package entry. Open **Settings → Drivers** from every scanner-package shortcut. Keep devices in use by another tab visible and disabled. Command+T or Ctrl+T opens a new tab at this picker. A tab binds to one explicit device and retains its own project and operation state. Show the confirmed model and the operations its driver supports for that device and current medium. For an unverified mode, show the reason the action is unavailable. On disconnect, update the status and keep open TIFFs accessible. Opening an existing file or synthetic replay requires no hardware action. Label synthetic data in the preview and export.

## Appearance and interaction

Use light orange for selection fills, graphite for text and linework, and a darker burnt orange for accent text or outlines on white. Keep ordinary text at a contrast ratio of at least 4.5 to 1. Pair color with a label, focus outline, or selection mark. Use short US English action labels, consistent glyphs, and tooltips or accessible names for icon-only buttons. Use the approved white-paper sketch with its orange slide mount, graphite scanner, and transparent corners for the application icon. [Artwork and provenance](assets/README.md)

Keep the frame list, ribbon commands, menus, and Settings operable by keyboard. At the 780 × 530 logical-point minimum window, let ribbon groups wrap or scroll, let the Inspector collapse, and allow long content to scroll. Verify the layout with enlarged interface text. A control, its units, and its action must stay reachable together.

Open Settings from the app-bar gear. Use a centered dialog with page navigation, a heading, and a consistent footer. **Workbench** groups appearance, interface scale and Inspector visibility. Show System, Light and Dark with preview swatches and a drawn selection mark. Preview the theme across the whole window. **Preview** groups display mode and zoom defaults. **Restore defaults** edits the draft, **Cancel** discards it, and **Apply** saves it. Preferences belong to the user of this installation.

## Design references

The four Craft repositories use different documentation paths. SilverCraft keeps its own decisions in this root file. Use the following sources when reviewing a change.

| Reference | What it documents | Source checked |
|---|---|---|
| TerraCraft 0.5.0 | App bar, floating ribbon, bottom status, and draft-based Settings | Maintainer checkout `gnss/plan-studio`, tag `v0.5.0` (`c316d31`), `src/main.rs`, `src/workbench_ui.rs`, and `src/settings_ui.rs` |
| KOMPASS | Start-page navigation rail and action cards | Maintainer checkout `kompass/workbench`, commit `12f9823`, `src/workspace.rs` and `docs/images/v0.4-start.png` |
| SolidCraft | Commands grouped by task in ribbon sections | [docs/ribbon-layout.md](https://github.com/tangency-labs/solidcraft/blob/3161556097de07f23d4fe370d871edf29a3c9c79/docs/ribbon-layout.md) |
| PdfCraft | A UI checklist records observed behavior, implementation status, and gaps | [docs/ui-parity.md](https://github.com/storytold/pdfcraft/blob/1f262934822557831b5f6a8fb81a95516a74fab5/docs/ui-parity.md) |
| LightCraft | Grid, detail, filmstrip, and image zoom are documented as distinct interactions | [docs/ui-parity.md](https://github.com/storytold/lightcraft/blob/41bba7b486dd5064bebdbe82f229f0de81d61872/docs/ui-parity.md) |
| PhotoCraft | Shared visual tokens, text contrast, and handling labels in narrow panels | [docs/ui-design.md](https://github.com/storytold/photocraft/blob/2de7eb5779839b83bd7aace63d9e8033313d8015/docs/ui-design.md) |

Keep **☕ Donate**, **New issue**, and **Updates** accessible in the top bar. Donate opens Ko-fi. New issue opens the project’s issue template chooser. Updates sits between New issue and Settings and opens the app updater. Use **Settings → Drivers** for scanner packages. Group installed versions first, then available models. Search by model name, alias, or USB ID. Put the README link under **Package details**. Make the effect of an installation on new connections clear. **Settings → Updates** shows the available app version before downloading the installer. Both pages use the same navigation and theme as Workbench and Preview. Package operations run independently of preference drafts.

Use synthetic fixtures for shared screenshots and design reviews. Keep scanner-owner photographs and traces private.
