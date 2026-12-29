# Rusty Carbon

![Rusty Carbon](docs/images/banner.svg)

Bring handwritten corrections on paper back to a PDF. Carbon matches photos to the original pages, straightens the paper and adds the new marks as transparent PDF annotations. **The original file is never overwritten.** Existing text stays searchable and selectable; handwriting is not converted to text.

[Download Rusty Carbon for Windows](https://github.com/rusty-win-tools/Carbon/releases/latest) · Windows 10/11, x64 or ARM64

## From paper to PDF

1. Photograph one flat sheet per image. Include all four edges, use even light and place the sheet on a darker surface. Blue or red pen works especially well.
2. Open the original PDF and add photos, or drag them all into Carbon. Photos can come first and need not be in page order. Several photos can add independent layers to the same page. File paths also work as command-line arguments.
3. In **Match & refine**, compare **Overlay**, **Ink alone**, **Original PDF** and **Aligned print**. Set the confidence cutoff in **Layers**. Check flagged results yourself, then select **I checked this layer** or choose **Omit**.
4. If necessary, enter a different **PDF page**. In **Edit corners**, drag TL, TR, BR and BL to the corresponding corners of the printed page. Turn the labels for sideways print. **Re-match** searches with those corners; **Apply preview** uses your chosen page. Leave **Refine using print** on to compensate for printer scaling and margins, or turn it off for an exact four-corner warp.
5. Raise **Threshold** to reject shadows; lower it to recover faint marks. Increase **Print guard** to suppress doubled type, or decrease it for notes very close to text. **Colored ink only** drops neutral marks. Apply the preview again after edits.
6. Use **Page review** for the combined result. **Save as** requires a new filename. Carbon verifies the page and layer structure and publishes the completed copy without replacing existing files.

## Layers and privacy

Each photo contributes one cropped raster stamp with a PDF soft mask and its own optional-content group. **Show** makes it visible. **Hide** saves it switched off. **Omit** excludes it from the active annotations. Use a compatible reader’s Layers or Comments panel, or reopen the copy in Carbon, adjust the saved stamps in **Layers**, then save another copy. Some readers ignore layer visibility or custom stamp appearances. Hide a stamp if a reader selects it instead of the underlying text.

Carbon runs locally. It does not upload PDFs, photos or ink, or use cloud OCR. The session stays in memory; the shell keeps appearance preferences and a session lock locally. Save as appends a PDF revision to the original bytes, not a flattened page image. The output contains the original document and selected marks, not source photo files or their filenames. **This is not redaction**: hidden marks are embedded, and removed annotations can remain in earlier revisions.

## Accuracy and limits

Matching compares print patterns at several scales and orientations. Confidence reflects visual similarity and separation from the next candidate; it is not a probability. Similar forms, sparse or blank pages, different editions, cropped edges, glare, curved pages and heavy shadows may need manual correction. Print subtraction can leave fragments or miss pencil, pale highlights, edge notes and black ink crossing black text. Inspect the mask before sharing. Carbon does not add OCR to scans or reconstruct editable pen strokes.

- PDF: 1–500 pages, up to 128 MiB. Encrypted, signed or damaged PDFs are not supported.
- Up to 32 photos per batch. To continue, reopen the saved PDF. Supported: JPEG, PNG, WebP, BMP, TIFF (first frame). Use at least 96 pixels per side, up to 50 megapixels and 64 MiB per file.
- Processing uses up to 3,200 pixels on the photo’s long edge and a 1,792-pixel page render for ink extraction. Original PDF page resolution is unchanged.

## Shortcuts

| Keys | Action |
| --- | --- |
| Ctrl+O / Ctrl+I / Ctrl+S | Open PDF / add photos / save as |
| Page Up / Page Down | Previous or next photo or review page |
| 1–5 | Overlay / ink / original / aligned / corners |
| Enter / H / Delete | Apply edits / toggle visibility / remove photo with confirmation |
| Ctrl+B | Collapse or expand the sidebar |

Scroll to zoom, drag to pan, double-click to fit. Right-click a photo name in **Layers** for more actions.

## Build and test

Use stable Rust with the MSVC toolchain, Visual Studio C++ build tools and the Windows SDK. Run `.\release.ps1` in PowerShell. The app uses the vendored `pulse_ui` (egui/eframe), native `Windows.Data.Pdf` rendering, `image` for local decoding, `lopdf` for incremental PDF updates, `rfd` for file dialogs and `winresource` at build time. No separate PDF runtime is required.

`cargo test --locked` runs Windows-native round trips with generated searchable PDFs and simulated camera captures, including perspective, shadows, rotation, manual overrides, layer visibility, removal and overwrite protection. These fixtures are not a real-camera accuracy benchmark.
