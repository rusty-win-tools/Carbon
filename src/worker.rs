use crate::{
    pdf::{self, Existing, Ink, Note, Origin, Overlay, Visibility},
    render::{Apartment, Renderer},
    vision::{self, Corners, Estimate, InkOptions, Placement, Registered, Template},
};
use anyhow::{Context, Result, ensure};
use image::{DynamicImage, ImageDecoder, ImageReader, RgbImage, RgbaImage, imageops};
use pulse_ui::egui::{self, ColorImage};
use std::{
    borrow::Cow,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread,
};

const EDGE: u32 = 1792;
const PREVIEW: u32 = EDGE / 2;

#[derive(Clone, Copy)]
pub enum Search {
    Automatic,
    MatchCorners(Corners),
    Place(Placement),
    Retune(Estimate),
}

pub enum Job {
    Open {
        paths: Vec<PathBuf>,
        append: bool,
    },
    Page {
        index: usize,
        existing: Vec<Visibility>,
    },
    Process {
        path: PathBuf,
        search: Search,
        options: InkOptions,
    },
    Save {
        path: PathBuf,
        existing: Vec<Visibility>,
        layers: Vec<Overlay>,
        notes: Vec<Note>,
        order: Vec<usize>,
    },
}

pub struct Loaded {
    pub path: PathBuf,
    pub pages: usize,
    pub combined: bool,
    pub origins: Vec<Origin>,
    pub thumbnails: Vec<Arc<ColorImage>>,
    pub existing: Vec<Existing>,
    pub page: Arc<ColorImage>,
}

pub struct Processed {
    pub estimate: Estimate,
    pub options: InkOptions,
    pub ink: Arc<Ink>,
    pub original: Arc<ColorImage>,
    pub aligned: Arc<ColorImage>,
    pub photo: Arc<ColorImage>,
    pub mask: Arc<ColorImage>,
}

pub enum Event {
    Progress(String, f32),
    Loaded(Loaded),
    Page(usize, Arc<ColorImage>),
    Processed(Processed),
    Saved(PathBuf),
    Failed(String),
    Cancelled,
}

pub struct Worker {
    jobs: Sender<Job>,
    events: Receiver<Event>,
    stop: Arc<AtomicBool>,
}

struct Notifications {
    tx: Sender<Event>,
    ctx: egui::Context,
    stop: Arc<AtomicBool>,
}

impl Notifications {
    fn post(&self, event: Event) {
        let _ = self.tx.send(event);
        self.ctx.request_repaint();
    }

    fn progress(&self, message: impl Into<String>, portion: f32) -> Result<()> {
        ensure!(!self.stop.load(Ordering::Relaxed), "Cancelled");
        self.post(Event::Progress(message.into(), portion));
        Ok(())
    }
}

impl Worker {
    pub fn start(ctx: &egui::Context) -> Self {
        let (jobs, receiver) = mpsc::channel();
        let (tx, events) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let notice = Notifications {
            tx,
            ctx: ctx.clone(),
            stop: stop.clone(),
        };
        thread::spawn(move || {
            let _apartment = match Apartment::start() {
                Ok(apartment) => apartment,
                Err(err) => {
                    notice.post(Event::Failed(format!(
                        "Cannot start Windows PDF rendering: {err}"
                    )));
                    return;
                }
            };
            let mut book = None;
            for job in receiver {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    perform(&mut book, job, &notice)
                }));
                notice.post(match result {
                    Ok(Ok(event)) => event,
                    Ok(Err(_)) if notice.stop.load(Ordering::Relaxed) => Event::Cancelled,
                    Ok(Err(err)) => Event::Failed(format!("{err:#}")),
                    Err(_) => {
                        Event::Failed("This file could not be processed. Try another file.".into())
                    }
                });
            }
        });
        Self { jobs, events, stop }
    }

    pub fn send(&self, job: Job) -> bool {
        self.stop.store(false, Ordering::Relaxed);
        self.jobs.send(job).is_ok()
    }

    pub fn cancel(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    pub fn next_event(&self) -> Option<Event> {
        self.events.try_recv().ok()
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.cancel();
    }
}

struct Book {
    sources: Vec<PathBuf>,
    bytes: Vec<u8>,
    renderer: Renderer,
    pages: Vec<Template>,
    cache: Option<Cache>,
}

struct Cache {
    path: PathBuf,
    placement: Placement,
    pair: Registered,
    photo: Arc<ColorImage>,
    aligned: Arc<ColorImage>,
    original: Arc<ColorImage>,
}

fn perform(book: &mut Option<Book>, job: Job, notice: &Notifications) -> Result<Event> {
    if let Job::Open { paths, append } = job {
        ensure!(
            !paths.is_empty() && paths.len() <= 500,
            "Choose 1 to 500 PDFs"
        );
        let mut sources = Vec::new();
        let mut inputs = Vec::new();
        let mut budget = 128 << 20;
        if append {
            let old = book.as_ref().context("Open a PDF first")?;
            sources.clone_from(&old.sources);
            budget = (128_usize << 20).saturating_sub(old.bytes.len());
            inputs.push((old.sources[0].as_path(), old.bytes.as_slice()));
        }
        let mut files = Vec::new();
        for path in paths {
            notice.progress(format!("Reading {}", path.display()), 0.)?;
            let file =
                File::open(&path).with_context(|| format!("Cannot open {}", path.display()))?;
            ensure!(file.metadata()?.is_file(), "Choose a regular PDF file");
            let mut bytes = Vec::new();
            file.take(budget as u64 + 1).read_to_end(&mut bytes)?;
            ensure!(
                bytes.len() <= budget,
                "Choose PDFs totaling at most 128 MiB"
            );
            budget -= bytes.len();
            sources.push(path.clone());
            files.push((path, bytes));
        }
        let bytes = if sources.len() == 1 {
            files.pop().unwrap().1
        } else {
            notice.progress("Combining original pages and annotations", 0.04)?;
            inputs.extend(files.iter().map(|(p, b)| (p.as_path(), b.as_slice())));
            pdf::assemble(&inputs, None)?
        };
        drop(files);
        let path = sources[0].clone();
        let combined = sources.len() > 1;
        let (origins, existing) = pdf::inspect(&bytes, &path)?;
        let count = origins.len();
        let renderer = Renderer::open(&bytes)?;
        ensure!(
            renderer.count()? == count,
            "The Windows renderer and PDF reader disagree about the page count"
        );
        let mut pages = Vec::with_capacity(count);
        let mut thumbnails = Vec::with_capacity(count);
        for i in 0..count {
            notice.progress(
                format!("Indexing page {} of {count}", i + 1),
                0.1 + 0.88 * i as f32 / count as f32,
            )?;
            let page = renderer
                .page(i, 576)
                .with_context(|| format!("Cannot index page {}", i + 1))?;
            pages.push(Template::new(&page));
            thumbnails.push(scaled(&page, 180));
        }
        notice.progress("Preparing the page preview", 0.99)?;
        let page = preview(&renderer.page(0, PREVIEW)?);
        *book = Some(Book {
            sources,
            bytes,
            renderer,
            pages,
            cache: None,
        });
        return Ok(Event::Loaded(Loaded {
            path,
            pages: count,
            combined,
            origins,
            thumbnails,
            existing,
            page,
        }));
    }
    let book = book.as_mut().context("Open an original PDF first")?;
    match job {
        Job::Page { index, existing } => {
            notice.progress("Preparing page review", 0.3)?;
            let page = if existing.is_empty() {
                book.renderer.page(index, PREVIEW)?
            } else {
                // Even PDF renderers that ignore optional content should show
                // an accurate preview of the selected layer visibility.
                let states: Vec<_> = existing
                    .into_iter()
                    .map(|v| match v {
                        Visibility::Hidden => Visibility::Omit,
                        other => other,
                    })
                    .collect();
                let bytes = pdf::annotate(&book.bytes, &states, &[], &[])?;
                Renderer::open(&bytes)?.page(index, PREVIEW)?
            };
            Ok(Event::Page(index, preview(&page)))
        }
        Job::Process {
            path,
            search,
            options,
        } => process(book, path, search, options, notice).map(Event::Processed),
        Job::Save {
            path,
            existing,
            layers,
            notes,
            order,
        } => {
            ensure!(
                !book.sources.contains(&path),
                "Choose a different filename from the original PDF"
            );
            notice.progress("Building and checking transparent layers", 0.2)?;
            let mut output = if existing.is_empty() && layers.is_empty() && notes.is_empty() {
                Cow::Borrowed(book.bytes.as_slice())
            } else {
                Cow::Owned(pdf::annotate(&book.bytes, &existing, &layers, &notes)?)
            };
            if !order.iter().copied().eq(0..book.pages.len()) {
                notice.progress("Verifying page order and source labels", 0.6)?;
                output = Cow::Owned(pdf::assemble(&[(&book.sources[0], &output)], Some(&order))?);
            }
            ensure!(
                Renderer::open(&output)?.count()? == book.pages.len(),
                "Windows could not verify the exported page count"
            );
            notice.progress("Saving a new PDF", 0.9)?;
            pdf::publish(&path, &output)?;
            Ok(Event::Saved(path))
        }
        Job::Open { .. } => unreachable!(),
    }
}

fn photo(path: &Path) -> Result<RgbImage> {
    let file = File::open(path)?;
    ensure!(file.metadata()?.len() <= 64 << 20, "Photo exceeds 64 MiB");
    let reader = ImageReader::new(std::io::BufReader::new(file)).with_guessed_format()?;
    let mut decoder = reader.into_decoder()?;
    let (w, h) = decoder.dimensions();
    ensure!(
        w.min(h) >= 96
            && w.max(h) / w.min(h) < 10
            && u64::from(w) * u64::from(h) <= 50_000_000
            && decoder.total_bytes() <= 256 << 20,
        "Use a photo at least 96 px wide and high, up to 50 megapixels"
    );
    let orientation = decoder.orientation()?;
    let mut img = DynamicImage::from_decoder(decoder)?;
    img.apply_orientation(orientation);
    if w.max(h) > 3200 {
        img = img.thumbnail(3200, 3200);
    }
    if !img.color().has_alpha() {
        return Ok(img.into_rgb8());
    }
    let rgba = img.into_rgba8();
    Ok(RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let [r, g, b, a] = rgba.get_pixel(x, y).0;
        image::Rgb([r, g, b].map(|c| 255 - ((255 - c) as u16 * a as u16 / 255) as u8))
    }))
}

fn preview(photo: &RgbImage) -> Arc<ColorImage> {
    scaled(photo, PREVIEW)
}

fn scaled(photo: &RgbImage, edge: u32) -> Arc<ColorImage> {
    let (w, h) = photo.dimensions();
    let factor = (edge as f32 / w.max(h) as f32).min(1.);
    let scaled = imageops::thumbnail(
        photo,
        (w as f32 * factor).round() as u32,
        (h as f32 * factor).round() as u32,
    );
    Arc::new(ColorImage::from_rgb(
        [scaled.width() as usize, scaled.height() as usize],
        &scaled,
    ))
}

fn mask_preview(mut image: RgbaImage) -> Arc<ColorImage> {
    for p in image.pixels_mut() {
        for k in 0..3 {
            p[k] = (p[k] as u16 * p[3] as u16 / 255) as u8;
        }
    }
    let (w, h) = (image.width().div_ceil(2), image.height().div_ceil(2));
    let mask = imageops::thumbnail(&image, w, h);
    Arc::new(ColorImage::from_rgba_premultiplied(
        [w as usize, h as usize],
        &mask,
    ))
}

fn process(
    book: &mut Book,
    path: PathBuf,
    search: Search,
    options: InkOptions,
    notice: &Notifications,
) -> Result<Processed> {
    let cached = match search {
        Search::Retune(estimate)
            if book
                .cache
                .as_ref()
                .is_some_and(|c| c.path == path && c.placement == estimate.placement) =>
        {
            Some(estimate)
        }
        _ => None,
    };
    let estimate = if let Some(estimate) = cached {
        estimate
    } else {
        notice.progress("Decoding and orienting the photo", 0.04)?;
        let photo = photo(&path).context("Cannot read this photo")?;
        notice.progress("Finding the sheet and matching print", 0.18)?;
        let estimate = match search {
            Search::Automatic => vision::locate(&photo, &book.pages, None, None, true)?,
            Search::MatchCorners(corners) => {
                vision::locate(&photo, &book.pages, Some(corners), None, true)?
            }
            Search::Place(p) => vision::locate(
                &photo,
                &book.pages,
                Some(p.corners),
                Some(p.page),
                p.auto_align,
            )?,
            Search::Retune(estimate) => estimate,
        };
        notice.progress("Correcting perspective and aligning print", 0.48)?;
        let original = book.renderer.page(estimate.placement.page, EDGE)?;
        let pair = Registered::new(&photo, original, estimate);
        book.cache = Some(Cache {
            path,
            placement: estimate.placement,
            photo: preview(&photo),
            aligned: preview(&pair.aligned),
            original: preview(&pair.original),
            pair,
        });
        estimate
    };
    let cache = book.cache.as_ref().unwrap();
    notice.progress("Separating ink from print", 0.77)?;
    let mask = cache.pair.ink(options);
    let ink = Arc::new(Ink::from_mask(&mask));
    notice.progress("Preparing the preview", 0.95)?;
    Ok(Processed {
        estimate,
        options,
        ink,
        mask: mask_preview(mask),
        photo: cache.photo.clone(),
        original: cache.original.clone(),
        aligned: cache.aligned.clone(),
    })
}
