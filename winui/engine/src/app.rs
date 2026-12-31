#[path = r"..\..\..\src"]
mod source {
    pub mod pdf;
    pub mod render;
    pub mod vision;
}

use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use image::{
    DynamicImage, ImageDecoder, ImageFormat, ImageReader, Rgb, RgbImage, RgbaImage, imageops,
};
use pdf::{Existing, Ink, Note, Origin, Overlay, Visibility};
use render::{Apartment, Renderer};
use serde::Deserialize;
use serde_json::{Value, json};
use source::{pdf, render, vision};
use std::{
    fs::File,
    io::{BufReader, Cursor, Read},
    path::{Path, PathBuf},
    sync::Arc,
};
use vision::{Corners, Estimate, InkOptions, Point, Registered, Template};

const PREVIEW: u32 = 896;

#[derive(Default)]
pub struct Engine {
    book: Option<Book>,
    waiting: Vec<Photo>,
}

struct Book {
    paths: Vec<PathBuf>,
    bytes: Vec<u8>,
    renderer: Renderer,
    origins: Vec<Origin>,
    templates: Vec<Template>,
    draft: Option<(usize, Draft)>,
    cutoff: u8,
    original_visibility: Vec<Visibility>,
    edits: Edits,
    _apartment: Apartment,
}

#[derive(Clone, Default)]
struct Edits {
    order: Vec<usize>,
    current: usize,
    notes: Vec<Note>,
    existing: Vec<Existing>,
    photos: Vec<Photo>,
}

#[derive(Clone)]
struct Photo {
    path: PathBuf,
    name: String,
    image: Arc<RgbImage>,
    layer: Option<Layer>,
    visibility: Visibility,
    checked: bool,
}

#[derive(Clone)]
struct Layer {
    estimate: Estimate,
    options: InkOptions,
    ink: Arc<Ink>,
    preview: Arc<RgbaImage>,
}

struct Draft {
    pair: Registered,
    estimate: Estimate,
    options: InkOptions,
    mask: RgbaImage,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Command {
    Open {
        paths: Vec<PathBuf>,
        append: bool,
    },
    Import {
        paths: Vec<PathBuf>,
        append: bool,
    },
    Thumbnail {
        index: usize,
    },
    Page {
        index: usize,
    },
    Move {
        target: usize,
        from: Option<usize>,
    },
    Note {
        index: Option<usize>,
        x: f32,
        y: f32,
        text: String,
    },
    RemoveNote {
        index: usize,
    },
    Photo {
        path: PathBuf,
    },
    Inspect {
        index: usize,
    },
    Cutoff {
        percent: u8,
    },
    AcceptMatches {
        count: usize,
    },
    Align {
        target: Option<usize>,
        corners: Option<[[f32; 2]; 4]>,
        refine: bool,
        threshold: u8,
        guard: u8,
        color: bool,
    },
    Accept {
        checked: bool,
    },
    Discard {
        index: Option<usize>,
    },
    Layer {
        index: usize,
        mode: String,
    },
    Preview {
        view: String,
    },
    Save {
        path: PathBuf,
    },
    Close,
}

fn mode(state: Visibility) -> &'static str {
    match state {
        Visibility::Shown => "Show",
        Visibility::Hidden => "Hide",
        Visibility::Omit => "Omit",
    }
}

fn decode_photo(path: &Path) -> Result<RgbImage> {
    ensure!(crate::store::local(path), "Choose a local photo.");
    let file = File::open(path)?;
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file() && metadata.len() <= 64 << 20,
        "Choose a photo up to 64 MiB."
    );
    let reader = ImageReader::new(BufReader::new(file)).with_guessed_format()?;
    let expected = ImageFormat::from_path(path)?;
    ensure!(
        matches!(
            expected,
            ImageFormat::Jpeg
                | ImageFormat::Png
                | ImageFormat::Bmp
                | ImageFormat::Tiff
                | ImageFormat::WebP
        ) && reader.format() == Some(expected),
        "Choose a JPEG, PNG, WebP, BMP or TIFF with the correct extension."
    );
    let mut decoder = reader.into_decoder()?;
    let (w, h) = decoder.dimensions();
    ensure!(
        w.min(h) >= 96
            && w.max(h) / w.min(h) < 10
            && u64::from(w) * u64::from(h) <= 50_000_000
            && decoder.total_bytes() <= 256 << 20,
        "Choose a photo at least 96 pixels on both sides and up to 50 megapixels."
    );
    let orientation = decoder.orientation()?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    if w.max(h) > 3200 {
        image = image.thumbnail(3200, 3200);
    }
    if !image.color().has_alpha() {
        return Ok(image.to_rgb8());
    }
    let rgba = image.into_rgba8();
    let mut page = RgbImage::from_pixel(rgba.width(), rgba.height(), Rgb([255; 3]));
    blend(&mut page, &rgba);
    Ok(page)
}

fn blend(image: &mut RgbImage, mask: &RgbaImage) {
    debug_assert_eq!(image.dimensions(), mask.dimensions());
    for (pixel, overlay) in image.pixels_mut().zip(mask.pixels()) {
        let alpha = u16::from(overlay[3]);
        for i in 0..3 {
            pixel[i] =
                ((u16::from(pixel[i]) * (255 - alpha) + u16::from(overlay[i]) * alpha) / 255) as u8;
        }
    }
}

impl Layer {
    fn new(draft: &Draft) -> Self {
        let ink = Ink::from_mask(&draft.mask);
        // Premultiply before downsampling so transparent neighbors cannot darken fine pen strokes.
        let mut mask = draft.mask.clone();
        for pixel in mask.pixels_mut() {
            for i in 0..3 {
                pixel[i] = (u16::from(pixel[i]) * u16::from(pixel[3]) / 255) as u8;
            }
        }
        let preview =
            imageops::thumbnail(&mask, mask.width().div_ceil(2), mask.height().div_ceil(2));
        Self {
            estimate: draft.estimate,
            options: draft.options,
            ink: Arc::new(ink),
            preview: Arc::new(preview),
        }
    }

    fn page(&self) -> usize {
        self.estimate.placement.page
    }

    fn draw(&self, image: &mut RgbImage) {
        let resized;
        let mask = if self.preview.dimensions() == image.dimensions() {
            self.preview.as_ref()
        } else {
            resized = imageops::resize(
                &*self.preview,
                image.width(),
                image.height(),
                imageops::FilterType::Triangle,
            );
            &resized
        };
        for (pixel, ink) in image.pixels_mut().zip(mask.pixels()) {
            let remaining = 255 - u16::from(ink[3]);
            for i in 0..3 {
                let background = (u16::from(pixel[i]) * remaining / 255) as u8;
                pixel[i] = background.saturating_add(ink[i]);
            }
        }
    }
}

impl Photo {
    fn load(paths: &[PathBuf], previous: &[Photo]) -> Result<Vec<Self>> {
        ensure!(
            paths.len() + previous.len() <= 32,
            "Up to 32 photos fit in one session. Save and reopen for another batch."
        );
        let mut photos = Vec::with_capacity(paths.len());
        for path in paths {
            ensure!(
                !previous
                    .iter()
                    .chain(&photos)
                    .any(|p| p.path.as_os_str().eq_ignore_ascii_case(path.as_os_str())),
                "Already in the photo queue: {}",
                path.display()
            );
            let name = path
                .file_name()
                .context("Choose a photo file.")?
                .to_string_lossy()
                .into_owned();
            let image = decode_photo(path).with_context(|| format!("Cannot load {name}"))?;
            photos.push(Self {
                path: path.clone(),
                name,
                image: Arc::new(image),
                layer: None,
                visibility: Visibility::Shown,
                checked: false,
            });
        }
        Ok(photos)
    }

    fn status(&self, cutoff: u8) -> &'static str {
        if self.visibility == Visibility::Omit {
            return "Omitted";
        }
        let Some(layer) = &self.layer else {
            return "Waiting";
        };
        if layer.ink.coverage() == 0. {
            return "No ink";
        }
        if self.checked {
            return "Ready";
        }
        if layer.estimate.manual
            || layer.estimate.confidence * 100. < f32::from(cutoff)
            || layer.ink.coverage() > 0.055
        {
            "Check match"
        } else {
            "Matched"
        }
    }

    fn approve(&mut self, checked: bool) -> Result<()> {
        ensure!(checked, "Review the layer against the original first.");
        let layer = self.layer.as_ref().context("Match this photo first.")?;
        ensure!(
            layer.ink.coverage() > 0.,
            "No ink detected. Lower the threshold or omit this photo."
        );
        ensure!(
            self.visibility != Visibility::Omit,
            "Choose Show or Hide to include this photo."
        );
        self.checked = true;
        Ok(())
    }
}

fn encode(image: &RgbImage) -> Result<String> {
    let mut bytes = Cursor::new(Vec::new());
    image.write_to(&mut bytes, ImageFormat::Png)?;
    Ok(STANDARD.encode(bytes.into_inner()))
}

impl Edits {
    fn page(&self) -> usize {
        self.order[self.current]
    }

    fn position(&self, source: usize) -> Option<usize> {
        self.order.iter().position(|&page| page == source)
    }

    fn update(&mut self, command: Command) -> Result<()> {
        match command {
            Command::Page { index } => {
                ensure!(index < self.order.len(), "Choose an existing page.");
                self.current = index;
            }
            Command::Move { target, from } => {
                ensure!(target < self.order.len(), "Choose a valid output position.");
                let from = from.unwrap_or(self.current);
                ensure!(from < self.order.len(), "Choose an existing page.");
                let source = self.order.remove(from);
                self.order.insert(target, source);
                self.current = target;
            }
            Command::Note { index, x, y, text } => {
                ensure!(
                    (0.0..=1.).contains(&x)
                        && (0.0..=1.).contains(&y)
                        && !text.trim().is_empty()
                        && text.chars().count() <= 4000,
                    "Pick a point on the page and enter up to 4,000 characters."
                );
                let note = Note {
                    page: self.page(),
                    x,
                    y,
                    text: text.trim().to_owned(),
                };
                if let Some(index) = index {
                    let previous = self.notes.get_mut(index).context("Select a comment.")?;
                    ensure!(
                        previous.page == note.page,
                        "Return to the comment's original page to edit it."
                    );
                    *previous = note;
                } else {
                    ensure!(self.notes.len() < 1000, "Up to 1,000 comments per session.");
                    self.notes.push(note);
                }
            }
            Command::RemoveNote { index } => {
                ensure!(index < self.notes.len(), "Select a comment.");
                self.notes.remove(index);
            }
            Command::Layer { index, mode } => {
                let mode = match mode.as_str() {
                    "Show" => Visibility::Shown,
                    "Hide" => Visibility::Hidden,
                    "Omit" => Visibility::Omit,
                    _ => bail!("Choose a layer visibility."),
                };
                let page = if let Some(existing) = self.existing.get_mut(index) {
                    existing.visibility = mode;
                    Some(existing.page)
                } else {
                    let photo = self
                        .photos
                        .get_mut(index - self.existing.len())
                        .context("Choose a layer.")?;
                    photo.visibility = mode;
                    photo.layer.as_ref().map(Layer::page)
                };
                if let Some(page) = page {
                    self.current = self.position(page).context("Missing layer page.")?;
                }
            }
            _ => bail!("Unsupported edit."),
        }
        Ok(())
    }

    fn approve_matches(&mut self, cutoff: u8, count: usize) -> Result<()> {
        let eligible = self
            .photos
            .iter_mut()
            .filter(|p| p.status(cutoff) == "Matched")
            .collect::<Vec<_>>();
        ensure!(
            count > 0 && count == eligible.len(),
            "Review the current number of matched photos first."
        );
        for photo in eligible {
            photo.approve(true)?;
        }
        Ok(())
    }
}

impl Book {
    fn open(paths: Vec<PathBuf>, append: Option<&Book>) -> Result<Self> {
        ensure!((1..=500).contains(&paths.len()), "Choose 1–500 PDFs.");
        let mut budget = 128usize << 20;
        let mut all = Vec::new();
        let mut inputs = Vec::new();
        if let Some(old) = append {
            budget = budget.saturating_sub(old.bytes.len());
            inputs.push((old.paths[0].as_path(), old.bytes.as_slice()));
            all.clone_from(&old.paths);
        }
        let mut files = Vec::new();
        for path in &paths {
            ensure!(
                crate::store::local(path)
                    && path
                        .extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("pdf")),
                "Choose local PDFs."
            );
            let file =
                File::open(path).with_context(|| format!("Cannot read {}", path.display()))?;
            ensure!(file.metadata()?.is_file(), "Choose regular PDF files.");
            let mut bytes = Vec::new();
            file.take(budget as u64 + 1).read_to_end(&mut bytes)?;
            budget = budget
                .checked_sub(bytes.len())
                .context("PDFs must total at most 128 MiB.")?;
            files.push(bytes);
        }
        all.extend(paths.iter().cloned());
        let bytes = if all.len() == 1 {
            files.remove(0)
        } else {
            inputs.extend(
                paths
                    .iter()
                    .zip(&files)
                    .map(|(p, b)| (p.as_path(), b.as_slice())),
            );
            pdf::assemble(&inputs, None)?
        };
        let (origins, mut existing) = pdf::inspect(&bytes, &all[0])?;
        let apartment = Apartment::start()?;
        let renderer = Renderer::open(&bytes)?;
        ensure!(
            renderer.count()? == origins.len(),
            "Inconsistent page count. Export the source PDF again."
        );
        let mut edits = append.map(|old| old.edits.clone()).unwrap_or_default();
        let original_visibility = existing.iter().map(|l| l.visibility).collect();
        for (next, old) in existing.iter_mut().zip(&edits.existing) {
            next.visibility = old.visibility;
        }
        edits.existing = existing;
        edits.order.extend(edits.order.len()..origins.len());
        Ok(Self {
            paths: all,
            bytes,
            renderer,
            origins,
            templates: vec![],
            draft: None,
            cutoff: append.map_or(60, |old| old.cutoff),
            original_visibility,
            edits,
            _apartment: apartment,
        })
    }

    fn match_photo(
        &mut self,
        index: usize,
        page: Option<usize>,
        corners: Option<Corners>,
        refine: bool,
        adjustments: Option<InkOptions>,
    ) -> Result<Value> {
        let photo = self
            .edits
            .photos
            .get(index)
            .context("Select a photo in this batch.")?;
        let saved = photo.layer.as_ref();
        let options = adjustments
            .or_else(|| saved.map(|l| l.options))
            .unwrap_or_default();
        ensure!(
            (10..=220).contains(&options.threshold) && options.print_guard <= 9,
            "Check the ink controls."
        );
        if self.templates.is_empty() {
            self.templates = (0..self.origins.len())
                .map(|index| {
                    self.renderer
                        .page(index, 576)
                        .map(|image| Template::new(&image))
                })
                .collect::<Result<_>>()?;
        }
        let source = page
            .map(|n| {
                self.edits
                    .order
                    .get(n)
                    .copied()
                    .context("Choose a PDF page.")
            })
            .transpose()?;
        let reuse = saved.filter(|layer| {
            let p = layer.estimate.placement;
            adjustments.is_none()
                || (Some(p.page) == source && Some(p.corners) == corners && p.auto_align == refine)
        });
        let estimate = match reuse {
            Some(layer) => layer.estimate,
            None => vision::locate(&photo.image, &self.templates, corners, source, refine)?,
        };
        let pair = Registered::new(
            &photo.image,
            self.renderer.page(estimate.placement.page, PREVIEW * 2)?,
            estimate,
        );
        let mask = pair.ink(options);
        let draft = Draft {
            pair,
            estimate,
            options,
            mask,
        };
        let mut edits = self.edits.clone();
        if adjustments.is_some() || saved.is_none() {
            edits.photos[index].layer = Some(Layer::new(&draft));
            edits.photos[index].checked = false;
        }
        edits.current = edits
            .position(estimate.placement.page)
            .context("Missing page.")?;
        let next = (index, draft);
        let result = self.view(&edits, Some(&next), "overlay")?;
        self.edits = edits;
        self.draft = Some(next);
        Ok(result)
    }

    fn review(&self, edits: &Edits) -> Result<RgbImage> {
        let page = edits.page();
        let mut image = if edits.existing.is_empty() {
            self.renderer.page(page, PREVIEW)?
        } else {
            // Some renderers ignore layer visibility. Omit hidden stamps for preview only.
            let states: Vec<_> = edits
                .existing
                .iter()
                .map(|layer| match layer.visibility {
                    Visibility::Hidden => Visibility::Omit,
                    other => other,
                })
                .collect();
            let bytes = pdf::annotate(&self.bytes, &states, &[], &[])?;
            Renderer::open(&bytes)?.page(page, PREVIEW)?
        };
        for layer in edits
            .photos
            .iter()
            .filter(|p| p.visibility == Visibility::Shown)
            .filter_map(|p| p.layer.as_ref())
            .filter(|l| l.page() == page)
        {
            layer.draw(&mut image);
        }
        Ok(image)
    }

    fn blocker(&self, edits: &Edits) -> Option<String> {
        for photo in &edits.photos {
            let status = photo.status(self.cutoff);
            if !matches!(status, "Ready" | "Omitted") {
                return Some(format!(
                    "{}: {status}. Check this layer or omit it.",
                    photo.name
                ));
            }
        }
        if self.paths.len() == 1
            && edits.order.iter().copied().eq(0..self.origins.len())
            && edits.notes.is_empty()
            && edits
                .photos
                .iter()
                .all(|p| p.visibility == Visibility::Omit)
            && edits
                .existing
                .iter()
                .map(|l| l.visibility)
                .eq(self.original_visibility.iter().copied())
        {
            return Some("Combine or reorder pages, add a comment or change a layer first.".into());
        }
        None
    }

    fn view(&self, edits: &Edits, draft: Option<&(usize, Draft)>, view: &str) -> Result<Value> {
        let image = if view == "page" {
            self.review(edits)?
        } else {
            let (index, draft) = draft.context("Add a photo to match.")?;
            let mut image = match view {
                "photo" => (*edits.photos[*index].image).clone(),
                "aligned" => draft.pair.aligned.clone(),
                "original" | "overlay" => draft.pair.original.clone(),
                "ink" => {
                    RgbImage::from_pixel(draft.mask.width(), draft.mask.height(), Rgb([255; 3]))
                }
                _ => bail!("Choose a preview."),
            };
            if matches!(view, "overlay" | "ink") {
                blend(&mut image, &draft.mask);
            }
            let scale = (1200.0 / image.width().max(image.height()) as f32).min(1.);
            imageops::thumbnail(
                &image,
                (image.width() as f32 * scale).round() as u32,
                (image.height() as f32 * scale).round() as u32,
            )
        };
        let pending = draft.map(|(index,d)| {
            let estimate = d.estimate;
            let coverage = d.mask.pixels().filter(|p| p[3] != 0).count() as f32 / (d.mask.width() * d.mask.height()) as f32;
            let photo=&edits.photos[*index];
            json!({"name": photo.name, "index":index,"checked":photo.checked,"mode":mode(photo.visibility),
                "target": edits.position(estimate.placement.page), "match":estimate.confidence,
                "alternative":estimate.alternative.and_then(|p| edits.position(p)), "manual":estimate.manual,
                "refine":estimate.placement.auto_align, "corners":estimate.placement.corners.0.map(|p| [p.x,p.y]),
                "coverage":coverage,"threshold":d.options.threshold,"guard":d.options.print_guard,"color":d.options.color_only})
        });
        let notes: Vec<_> = edits
            .notes
            .iter()
            .map(|n| json!({"page":edits.position(n.page),"x":n.x,"y":n.y,"text":n.text}))
            .collect();
        let mut layers: Vec<_> = edits.existing.iter().map(|l|
            json!({"name":l.name,"page":edits.position(l.page),"mode":mode(l.visibility),"status":"Saved"})).collect();
        for (index, photo) in edits.photos.iter().enumerate() {
            let layer = photo.layer.as_ref();
            layers.push(json!({"name":photo.name,"mode":mode(photo.visibility),"status":photo.status(self.cutoff),
                "photo":index,"page":layer.and_then(|l|edits.position(l.page())),
                "confidence":layer.map(|l|l.estimate.confidence),"manual":layer.is_some_and(|l|l.estimate.manual)}));
        }
        let pages: Vec<_> = edits
            .order
            .iter()
            .map(|&i| self.origins[i].label())
            .collect();
        Ok(
            json!({"state":{"pages":pages,"index":edits.current,"notes":notes,"layers":layers,
            "draft":pending,"view":view,"sources":self.paths.len(),"sourcePage":edits.page(),"order":edits.order,
            "existing":edits.existing.len(),"cutoff":self.cutoff,"blocker":self.blocker(edits)},"image":encode(&image)?}),
        )
    }

    fn save(&self, path: &Path) -> Result<()> {
        if let Some(reason) = self.blocker(&self.edits) {
            bail!("{reason}");
        }
        ensure!(
            crate::store::local(path)
                && path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
                && !path.try_exists()?
                && !self
                    .edits
                    .photos
                    .iter()
                    .any(|p| p.path.as_os_str().eq_ignore_ascii_case(path.as_os_str()))
                && !self
                    .paths
                    .iter()
                    .any(|source| source.as_os_str().eq_ignore_ascii_case(path.as_os_str())),
            "Choose a new local filename. Carbon never overwrites an existing file."
        );
        let edits = &self.edits;
        let states: Vec<_> = edits.existing.iter().map(|l| l.visibility).collect();
        let layers: Vec<_> = edits
            .photos
            .iter()
            .filter(|p| p.visibility != Visibility::Omit)
            .filter_map(|p| {
                p.layer.as_ref().map(|l| Overlay {
                    page: l.page(),
                    visibility: p.visibility,
                    ink: l.ink.clone(),
                })
            })
            .collect();
        let mut output = if states.is_empty() && layers.is_empty() && edits.notes.is_empty() {
            self.bytes.clone()
        } else {
            pdf::annotate(&self.bytes, &states, &layers, &edits.notes)?
        };
        if !edits.order.iter().copied().eq(0..self.origins.len()) {
            output = pdf::assemble(&[(&self.paths[0], &output)], Some(&edits.order))?;
        }
        ensure!(
            Renderer::open(&output)?.count()? == self.origins.len(),
            "Could not verify the PDF copy."
        );
        pdf::publish(path, &output)
    }

    fn run(&mut self, command: Command) -> Result<Value> {
        match command {
            Command::Thumbnail { index } => {
                let source = *self
                    .edits
                    .order
                    .get(index)
                    .context("Choose an existing page.")?;
                Ok(json!(encode(&self.renderer.page(source, 160)?)?))
            }
            Command::Inspect { index } => self.match_photo(index, None, None, true, None),
            Command::Cutoff { percent } => {
                ensure!(percent <= 100, "Choose a percentage between 0 and 100.");
                let old = self.cutoff;
                self.cutoff = percent;
                let result = self.view(&self.edits, self.draft.as_ref(), "page");
                if result.is_err() {
                    self.cutoff = old;
                }
                result
            }
            Command::AcceptMatches { count } => {
                let mut edits = self.edits.clone();
                edits.approve_matches(self.cutoff, count)?;
                let result = self.view(&edits, self.draft.as_ref(), "page")?;
                self.edits = edits;
                Ok(result)
            }
            Command::Align {
                target,
                corners,
                refine,
                threshold,
                guard,
                color,
            } => {
                let (index, _) = self.draft.as_ref().context("Add a photo first.")?;
                let corners = corners.map(|points| Corners(points.map(|[x, y]| Point::new(x, y))));
                self.match_photo(
                    *index,
                    target,
                    corners,
                    refine,
                    Some(InkOptions {
                        threshold,
                        print_guard: guard,
                        color_only: color,
                    }),
                )
            }
            Command::Accept { checked } => {
                let mut edits = self.edits.clone();
                let (index, draft) = self.draft.as_ref().context("Select a matched photo.")?;
                edits.photos[*index].approve(checked)?;
                edits.current = edits
                    .position(draft.estimate.placement.page)
                    .context("Missing layer page.")?;
                let result = self.view(&edits, self.draft.as_ref(), "page")?;
                self.edits = edits;
                Ok(result)
            }
            Command::Discard { index } => {
                let mut edits = self.edits.clone();
                let index = index
                    .or_else(|| self.draft.as_ref().map(|(i, _)| *i))
                    .context("Choose a photo.")?;
                ensure!(index < edits.photos.len(), "Choose a photo.");
                edits.photos.remove(index);
                let result = self.view(&edits, None, "page")?;
                self.edits = edits;
                self.draft = None;
                Ok(result)
            }
            Command::Preview { view } => self.view(&self.edits, self.draft.as_ref(), &view),
            Command::Save { path } => {
                self.save(&path)?;
                Ok(json!(true))
            }
            _ => {
                let mut edits = self.edits.clone();
                edits.update(command)?;
                let result = self.view(&edits, self.draft.as_ref(), "page")?;
                self.edits = edits;
                Ok(result)
            }
        }
    }
}

impl Engine {
    fn waiting_view(&self) -> Value {
        json!({"state":{"pages":[],"index":0,"sources":0,"draft":null,"view":"page",
            "waiting":self.waiting.iter().map(|photo|&photo.name).collect::<Vec<_>>()},"image":null})
    }

    fn import(&mut self, paths: Vec<PathBuf>, append: bool) -> Result<Value> {
        ensure!(
            (1..=532).contains(&paths.len()),
            "Choose up to 500 PDFs and 32 photos."
        );
        let mut pdfs = Vec::new();
        let mut photos = Vec::new();
        for path in paths {
            ensure!(crate::store::local(&path), "Choose local files.");
            match path
                .extension()
                .unwrap_or_default()
                .to_string_lossy()
                .to_ascii_lowercase()
                .as_str()
            {
                "pdf" => pdfs.push(path),
                "jpg" | "jpeg" | "tif" | "tiff" | "webp" | "png" | "bmp" => photos.push(path),
                _ => bail!("Choose PDFs or supported photos. No files were added."),
            }
        }
        if pdfs.is_empty() {
            if let Some(book) = &mut self.book {
                let mut edits = book.edits.clone();
                let added = Photo::load(&photos, &edits.photos)?;
                edits.photos.extend(added);
                let preview = book.view(&edits, book.draft.as_ref(), "page")?;
                book.edits = edits;
                return Ok(preview);
            }
            let added = Photo::load(&photos, &self.waiting)?;
            self.waiting.extend(added);
            return Ok(self.waiting_view());
        }
        let old = if append { self.book.as_ref() } else { None };
        let mut next = Book::open(pdfs, old)?;
        next.edits.photos.extend(self.waiting.iter().cloned());
        let added = Photo::load(&photos, &next.edits.photos)?;
        next.edits.photos.extend(added);
        let preview = next.view(&next.edits, None, "page")?;
        self.waiting.clear();
        self.book = Some(next);
        Ok(preview)
    }

    pub fn handle(&mut self, request: &Value) -> Result<Value> {
        match serde_json::from_value(request.clone())? {
            Command::Open { paths, append } => {
                ensure!(
                    paths.iter().all(|path| path
                        .extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))),
                    "Choose local PDFs."
                );
                self.import(paths, append)
            }
            Command::Import { paths, append } => self.import(paths, append),
            Command::Photo { path } => {
                let Some(book) = &mut self.book else {
                    return self.import(vec![path], true);
                };
                let photo = Photo::load(&[path], &book.edits.photos)?;
                let index = book.edits.photos.len();
                book.edits.photos.extend(photo);
                let result = book.match_photo(index, None, None, true, None);
                if result.is_err() {
                    book.edits.photos.pop();
                }
                result
            }
            Command::Discard { index: Some(index) } if self.book.is_none() => {
                ensure!(index < self.waiting.len(), "Select a photo.");
                self.waiting.remove(index);
                Ok(self.waiting_view())
            }
            Command::Close => {
                self.book = None;
                self.waiting.clear();
                Ok(json!(true))
            }
            command => self
                .book
                .as_mut()
                .context("Open a PDF first.")?
                .run(command),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(image: Arc<RgbImage>, draft: &Draft) -> Photo {
        Photo {
            path: "notes.png".into(),
            name: "notes".into(),
            image,
            layer: Some(Layer::new(draft)),
            checked: false,
            visibility: Visibility::Shown,
        }
    }

    #[test]
    fn reordering_keeps_comments_attached_to_the_source() -> Result<()> {
        let mut edits = Edits {
            order: vec![0, 1, 2],
            current: 1,
            ..Edits::default()
        };
        edits.update(Command::Note {
            index: None,
            x: 0.2,
            y: 0.4,
            text: "  Review ✓ ".into(),
        })?;
        edits.update(Command::Move {
            target: 0,
            from: None,
        })?;
        assert_eq!(edits.order, [1, 0, 2]);
        assert_eq!(edits.position(edits.notes[0].page), Some(0));
        assert_eq!(edits.notes[0].text, "Review ✓");
        edits.update(Command::Page { index: 1 })?;
        assert!(
            edits
                .update(Command::Note {
                    index: Some(0),
                    x: 0.2,
                    y: 0.5,
                    text: "Wrong page".into()
                })
                .is_err()
        );
        assert_eq!(edits.notes[0].text, "Review ✓");
        assert!(
            edits
                .update(Command::Move {
                    target: 3,
                    from: None
                })
                .is_err()
        );
        assert!(
            edits
                .update(Command::Note {
                    index: None,
                    x: 1.2,
                    y: 0.,
                    text: "X".into()
                })
                .is_err()
        );
        assert_eq!(edits.notes.len(), 1);
        Ok(())
    }

    #[test]
    fn blank_and_unreviewed_photo_layers_cannot_be_exported() -> Result<()> {
        let original = RgbImage::from_pixel(300, 450, Rgb([255; 3]));
        let photo = Arc::new(original.clone());
        let estimate = vision::locate(
            &photo,
            &[Template::new(&original)],
            Some(Corners::FRAME),
            Some(0),
            false,
        )?;
        let pair = Registered::new(&photo, original, estimate);
        let options = InkOptions::default();
        let mask = pair.ink(options);
        let mut draft = Draft {
            pair,
            estimate,
            mask,
            options,
        };
        let mut edits = Edits {
            order: vec![0],
            ..Edits::default()
        };
        assert!(sample(photo.clone(), &draft).approve(true).is_err());
        draft.mask.put_pixel(42, 86, image::Rgba([0, 0, 255, 255]));
        edits.photos.push(sample(photo, &draft));
        assert!(edits.photos[0].approve(false).is_err());
        edits.photos[0].approve(true)?;
        let mut review = RgbImage::from_pixel(150, 225, Rgb([255; 3]));
        edits.photos[0].layer.as_ref().unwrap().draw(&mut review);
        let stroke = review.get_pixel(21, 43);
        assert!(
            stroke[0] < 210 && stroke[2] == 255,
            "Fine blue stroke: {stroke:?}"
        );
        edits.update(Command::Layer {
            index: 0,
            mode: "Hide".into(),
        })?;
        assert_eq!(edits.photos.len(), 1);
        assert_eq!(edits.photos[0].visibility, Visibility::Hidden);
        Ok(())
    }

    #[test]
    fn bulk_approval_excludes_manual_blank_and_flagged_photos() -> Result<()> {
        let source = RgbImage::from_pixel(300, 450, Rgb([255; 3]));
        let photo = Arc::new(source.clone());
        let mut estimate = vision::locate(
            &photo,
            &[Template::new(&source)],
            Some(Corners::FRAME),
            Some(0),
            false,
        )?;
        let pair = Registered::new(&photo, source, estimate);
        let options = InkOptions::default();
        let mask = pair.ink(options);
        estimate.confidence = 0.85;
        let mut draft = Draft {
            pair,
            options,
            estimate,
            mask,
        };
        let blank = sample(photo.clone(), &draft);
        draft.mask.put_pixel(12, 14, image::Rgba([0, 0, 255, 255]));
        let manual = sample(photo.clone(), &draft);
        draft.estimate.manual = false;
        let automatic = sample(photo.clone(), &draft);
        let mut edits = Edits {
            order: vec![0, 1],
            photos: vec![blank, manual, automatic],
            ..Edits::default()
        };
        assert!(edits.approve_matches(90, 1).is_err());
        assert!(edits.approve_matches(60, 2).is_err());
        edits.approve_matches(60, 1)?;
        assert_eq!(
            edits
                .photos
                .iter()
                .map(|p| p.status(60))
                .collect::<Vec<_>>(),
            ["No ink", "Check match", "Ready"]
        );
        edits.update(Command::Layer {
            index: 0,
            mode: "Omit".into(),
        })?;
        assert_eq!(edits.photos[0].status(60), "Omitted");
        edits.update(Command::Move {
            from: Some(0),
            target: 1,
        })?;
        assert_eq!(
            edits.position(edits.photos[2].layer.as_ref().unwrap().page()),
            Some(1)
        );
        Ok(())
    }

    #[test]
    fn invalid_batch_never_replaces_waiting_inputs() {
        let mut engine = Engine::default();
        engine.waiting.push(Photo {
            path: "page.png".into(),
            name: "Queued".into(),
            image: Arc::new(RgbImage::new(100, 150)),
            layer: None,
            visibility: Visibility::Shown,
            checked: false,
        });
        assert!(engine.handle(&json!({"op":"import","append":true,"paths":[r"C:\example.pdf",r"C:\unsupported.dat"]})).is_err());
        assert_eq!(engine.waiting_view()["state"]["waiting"], json!(["Queued"]));
        assert!(
            engine
                .handle(&json!({"op":"import","append":true,"paths":vec![r"C:\example.png";32]}))
                .is_err()
        );
        assert_eq!(engine.waiting.len(), 1);
    }

    #[test]
    fn photographed_ink_isolated_from_print_survives_pdf_round_trip() -> Result<()> {
        use lopdf::{Document, Stream, dictionary};

        let mut doc = Document::with_version("1.7");
        let pages = doc.new_object_id();
        let print = doc.add_object(Stream::new(
            dictionary! {},
            b"20 140 120 10 re f\n".to_vec(),
        ));
        let page = doc.add_object(dictionary! {
            "Type"=>"Page", "Parent"=>pages, "Contents"=>print, "Resources"=>dictionary! {},
            "MediaBox"=>vec![0.into(),0.into(),200.into(),300.into()]
        });
        doc.set_object(
            pages,
            dictionary! {"Type"=>"Pages","Count"=>1,"Kids"=>vec![page.into()]},
        );
        let catalog = doc.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages});
        doc.trailer.set("Root", catalog);
        let mut bytes = Vec::new();
        doc.save_to(&mut bytes)?;
        let original = RgbImage::from_fn(400, 600, |x, y| {
            if (40..280).contains(&x) && (300..320).contains(&y) {
                Rgb([0; 3])
            } else {
                Rgb([255; 3])
            }
        });
        let mut photo = original.clone();
        for y in 250..380 {
            for x in 130..142 {
                photo.put_pixel(x, y, Rgb([0, 38, 240]));
            }
        }
        let estimate = vision::locate(
            &photo,
            &[Template::new(&original)],
            Some(Corners::FRAME),
            Some(0),
            false,
        )?;
        let pair = Registered::new(&photo, original, estimate);
        let options = InkOptions::default();
        let mask = pair.ink(options);
        assert_eq!(mask.get_pixel(50, 310)[3], 0);
        assert!(mask.get_pixel(136, 310)[3] > 180);
        let mut photo = sample(
            Arc::new(photo),
            &Draft {
                pair,
                estimate,
                options,
                mask,
            },
        );
        photo.approve(true)?;
        let layer = photo.layer.as_ref().unwrap();
        let annotated = pdf::annotate(
            &bytes,
            &[],
            &[Overlay {
                page: layer.page(),
                visibility: photo.visibility,
                ink: layer.ink.clone(),
            }],
            &[],
        )?;
        let (_, layers) = pdf::inspect(&annotated, Path::new("proof.pdf"))?;
        assert_eq!(layers.len(), 1);
        assert_eq!(layers[0].visibility, Visibility::Shown);
        assert_eq!(
            Document::load_mem(&annotated)?.get_page_content(page),
            doc.get_page_content(page)
        );
        Ok(())
    }
}
