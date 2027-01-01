<p align="center"><img src="docs/images/banner.svg" width="100%" alt="Rusty Carbon: Layer handwritten corrections over original PDF pages"></p>
<h1 align="center"><img src="docs/images/icon.svg" width="40" height="40" align="middle" alt=""> Rusty Carbon</h1>
<p align="center">
  <a href="https://github.com/rusty-win-tools/Carbon/actions/workflows/windows.yml"><img src="https://github.com/rusty-win-tools/Carbon/actions/workflows/windows.yml/badge.svg?branch=main" alt="Windows CI and release"></a>
  <a href="https://github.com/rusty-win-tools/Carbon/actions/workflows/security.yml"><img src="https://github.com/rusty-win-tools/Carbon/actions/workflows/security.yml/badge.svg?branch=main" alt="Repository security"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="MIT license"></a>
</p>
<p align="center"><a href="#windows-downloads">Install</a> &middot; <a href="#combine-reorder-and-comment">Combine, reorder and comment</a> &middot; <a href="#shortcuts">Shortcuts</a> &middot; <a href="#layers-and-privacy">Privacy</a> &middot; <a href="#build-and-test">Build</a> &middot; <a href="https://github.com/rusty-win-tools/Carbon/blob/main/docs/images/icon.ico?raw=true">Windows icon</a></p>

Combine PDF pages, trace each one to its original file, pin comments and bring handwritten corrections back from paper. **The originals are never overwritten.** Existing text stays searchable and selectable; handwriting is not converted to text.

## Windows downloads

Choose the download that matches **Settings > System > About > System type**. No GitHub account is required.

| Your PC | Installer | Portable |
| --- | --- | --- |
| Intel or AMD (x64) | [Install x64](https://github.com/rusty-win-tools/Carbon/releases/latest/download/Carbon-windows-x64.msi) | [x64 ZIP](https://github.com/rusty-win-tools/Carbon/releases/latest/download/Carbon-windows-x64.zip) |
| Windows on Arm (ARM64) | [Install ARM64](https://github.com/rusty-win-tools/Carbon/releases/latest/download/Carbon-windows-arm64.msi) | [ARM64 ZIP](https://github.com/rusty-win-tools/Carbon/releases/latest/download/Carbon-windows-arm64.zip) |

- **Installer:** Close the app before updating. Run the MSI, then open **Rusty Carbon** from Start. It installs for your account only. Uninstall in **Settings > Apps** without removing your data or portable copies.
- **Portable:** Extract the **entire ZIP** into a new folder and run `Carbon.exe`. Keep `rusty-carbon-engine.exe`, the runtime, resources and subfolders together.

Both formats contain the WinUI 3 app, its local Rust engine, .NET and the Windows App SDK.
`Carbon.exe` alone is not a portable copy. To check the download in PowerShell, run
`Get-FileHash .\Carbon-windows-x64.msi -Algorithm SHA256`, replacing the filename with your MSI or ZIP.
Compare the hash with the entry in [SHA256SUMS.txt](https://github.com/rusty-win-tools/Carbon/releases/latest/download/SHA256SUMS.txt) from the same release.

Requires Windows 10 or 11.

## Combine, reorder and comment

1. **Open PDFs** starts a session. Select multiple PDFs together or drop them on Carbon. **Add PDFs** (`Ctrl+M`) or another drop appends to the current session without clearing edits. Carbon reads and checks all the new files before replacing the preview. If a batch fails, remove or re-export the reported file and try again.
2. **Arrange pages** shows the source thumbnails in output order. Drag a page onto its new position, or select it and use **Earlier**, **Later**, or enter a page number and choose **Move here**. Source number, filename and original page stay attached to the page, even for files with identical names. Double-click or press `Enter` for **Page review**. Thumbnails show the source; review shows applied layers and new pins.
3. In **Page review**, **Add note**, click the page and enter the comment. **Comments** lets you move, change or discard new pins before saving. `Esc` cancels placement. Read previously saved comments in a PDF viewer’s Comments panel. Paper notes are optional.
4. **Save as** creates a real, separate PDF; combining or reordering alone is enough. PDF bookmarks and page labels in combined or reordered copies list source filenames and original page numbers without drawing over the content. Carbon also stores this information on each output page so it survives reopening and further assembly. These labels are for navigation, **not authenticated evidence**. Viewers differ in page label and annotation support.

Assembly copies page objects, content streams, inherited resources, crop boxes, rotation, page annotations and default layer visibility. It rebuilds the page tree, bookmarks and layer list. Document-level features such as original bookmarks, tags, named destinations, attachments and alternate layer configurations are not merged. Links that rely on them may no longer work. Interactive forms must be exported as ordinary, non-interactive pages before combining or reordering. Check the copy before sharing.

## From paper to PDF

1. Photograph one flat sheet per image. Include all four edges, use even light and place the sheet on a darker surface. Blue or red pen works especially well.
2. Open the original PDF and add photos, or drag them all into Carbon. Photos can come first and need not be in page order. Several photos can add independent layers to the same page. File paths also work as command-line arguments.
3. In **Match & refine**, compare **Overlay**, **Ink alone**, **Original PDF** and **Aligned print**. Set the confidence cutoff in **Layers**. Check flagged results yourself, then select **I checked this layer** or choose **Omit**.
4. If necessary, enter a different **PDF page**. In **Edit corners**, drag TL, TR, BR and BL to the corresponding corners of the printed page. Turn the labels for sideways print. **Re-match** searches with those corners; **Apply preview** uses your chosen page. Leave **Refine using print** on to compensate for printer scaling and margins, or turn it off for an exact four-corner warp.
5. Raise **Threshold** to reject shadows; lower it to recover faint marks. Increase **Print guard** to suppress doubled type, or decrease it for notes very close to text. **Colored ink only** drops neutral marks. Apply the preview again after edits.
6. Use **Page review** for the combined result. **Save as** requires a new filename. Carbon verifies the page and layer structure and publishes the completed copy without replacing existing files.

## Layers and privacy

Each photo contributes one cropped raster stamp with a PDF soft mask and its own optional-content group. **Show** makes it visible. **Hide** saves it switched off. **Omit** excludes it from the active annotations. Use a compatible reader’s Layers or Comments panel, or reopen the copy in Carbon, adjust the saved stamps in **Layers**, then save another copy. Some readers ignore layer visibility or custom stamp appearances. Hide a stamp if a reader selects it instead of the underlying text.

Carbon runs locally. It does not upload PDFs, photos or ink, or use cloud OCR. The session stays in memory; the shell keeps appearance preferences and a session lock locally. For one PDF with unchanged page order, Save as appends a revision to the original bytes. Combined or reordered copies are rewritten, not flattened. They include source PDF filenames (not folder paths) in their provenance. Source photos and photo filenames are not attached. **This is not redaction**: hidden marks are embedded, and removed annotations can remain in earlier revisions.

## Accuracy and limits

Matching compares print patterns at several scales and orientations. Confidence reflects visual similarity and separation from the next candidate; it is not a probability. Similar forms, sparse or blank pages, different editions, cropped edges, glare, curved pages and heavy shadows may need manual correction. Print subtraction can leave fragments or miss pencil, pale highlights, edge notes and black ink crossing black text. Inspect the mask before sharing. Carbon does not add OCR to scans or reconstruct editable pen strokes.

- PDFs: 1–500 pages total, up to 128 MiB of input including the current snapshot when appending. Encrypted, signed or damaged PDFs are not supported.
- Up to 32 photos per batch. To continue, reopen the saved PDF. Supported: JPEG, PNG, WebP, BMP, TIFF (first frame). Use at least 96 pixels per side, up to 50 megapixels and 64 MiB per file.
- Processing uses up to 3,200 pixels on the photo’s long edge and a 1,792-pixel page render for ink extraction. Original PDF page resolution is unchanged.

## Shortcuts

| Keys | Action |
| --- | --- |
| Ctrl+O / Ctrl+M / Ctrl+I / Ctrl+S | Open PDFs / append PDFs / add photos / save as |
| Ctrl+Left / Ctrl+Right | Move the selected page earlier / later in Arrange pages |
| Page Up / Page Down | Previous or next photo or review page |
| 1–5 | Overlay / ink / original / aligned / corners |
| Enter / H / Delete | Apply edits / toggle visibility / remove photo with confirmation |
| Ctrl+B | Collapse or expand the sidebar |

Scroll to zoom, drag to pan, double-click to fit. Right-click a photo name in **Layers** for more actions.

## App updates

**App updates > Check for updates** compares this copy with the latest stable release on GitHub.
Turn on **Check automatically** for daily checks while the app is open and an in-app notice for each new version.
Checks are optional and off by default. They request only this app's public release address, never upload
your files or install anything. Check preferences and results are saved locally.

## Worksets and offline guide

Open **Worksets** from the sidebar or press **Ctrl+Alt+J**. Search page names,
saved worksets and the built-in guide. Press Enter to open the first matching page.
Choose **Build**, add pages in the order you use them, rearrange the steps and
save a named workset. Reopen it under **Saved** and choose a step to go there.
Press **Ctrl+Alt+J** again to pick up at the next step. A step changes the view;
it never automatically runs a command. Up to 24 worksets are stored locally in
`worksets.txt` alongside appearance settings.

To reuse inputs, drop them into the app first. **Attach last drop** adds up to
64 local paths to a draft. Saving records the paths in plain text, not the files
or unsaved changes. Review the list and use **Open inputs in this view** to send
it through the normal drop handler. Existing format and item limits still apply.
Removing a workset never removes source files.

## WinUI 3 and local builds

The Windows downloads use WinUI 3 and a local Rust engine. Settings and
Worksets live in `%LOCALAPPDATA%\Rusty\Carbon.WinUI`, separate from the classic app.

For a framework-dependent build, use the .NET 10 SDK, Windows App Runtime 2, stable Rust
for MSVC, Visual C++ tools and the Windows SDK:

```powershell
dotnet build .\winui\RustyCarbon.csproj -c Release -r win-x64 -p:Platform=x64
cargo test --locked --release --manifest-path .\winui\engine\Cargo.toml
```

Open `Carbon.exe` in the build output. Keep `rusty-carbon-engine.exe` and
the other output files beside it. Press **Ctrl+Alt+J** for Worksets and help.

For a self-contained build, run `.\release.ps1` from the repository root.
It checks the Rust engine, publishes the WinUI project and verifies the ZIP
under `dist`. The root Cargo project also contains the classic interface.
GitHub Actions builds x64 and ARM64, checks the installers against the ZIPs,
and publishes both formats and checksums only for the PR merge at the tip of `main`.

## Build and test

Use stable Rust with the MSVC toolchain, Visual Studio C++ build tools and the Windows SDK. Run `.\release.ps1` in PowerShell. The classic app uses the vendored `pulse_ui` (egui/eframe), native `Windows.Data.Pdf` rendering, `image` for local decoding, `lopdf` for PDF assembly and incremental updates, `rfd` for file dialogs and `winresource` at build time. No separate PDF runtime is required.

`cargo test --locked` runs Windows-native round trips with generated searchable PDFs and simulated camera captures, including multi-source reordering, provenance, Unicode notes, damaged inputs, perspective, shadows, rotation, manual overrides, layer visibility, removal and overwrite protection. These fixtures are not a real-camera accuracy benchmark.

### Build the Windows installer

From the repository root in PowerShell 7.3 or later, with the .NET 10 SDK:

```powershell
.\release.ps1 -Architecture x64
.\installer\build.ps1 -Architecture x64
```

Use `arm64` in both commands for Windows on Arm. The installer script restores WiX 5.0.2
in a temporary folder and checks every installed file against the ZIP before writing
the MSI to `dist`.
