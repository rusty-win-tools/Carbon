use super::*;
use anyhow::Result;
use image::{Rgb, RgbImage, Rgba, RgbaImage, imageops};
use lopdf::{Document, Object, Stream, dictionary};
use render::{Apartment, Renderer};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

fn sample_pdf() -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let parent = doc.new_object_id();
    let font = doc.add_object(dictionary! {
        "Type"=>"Font", "Subtype"=>"Type1", "BaseFont"=>"Helvetica"
    });
    let note = doc.add_object(dictionary! {
        "Type"=>"Annot", "Subtype"=>"Text", "Contents"=>Object::string_literal("Keep this comment"),
        "Rect"=>vec![525.into(),700.into(),543.into(),718.into()],
    });
    let annots = doc.add_object(vec![Object::Reference(note)]);
    let mut kids = Vec::new();
    for (i, title) in [
        "Cobalt invoice 3429",
        "Second chapter",
        "A searchable appendix",
    ]
    .into_iter()
    .enumerate()
    {
        let mut content = format!("BT /F1 26 Tf 65 680 Td ({title}) Tj ET\n");
        for row in 0..12 {
            let x = if i == 2 { 268 } else { 66 };
            let y = 615 - row * (23 + i * 5);
            let w = 80 + (row * 37 + i * 39) % 140;
            if i == 0 && row % 4 == 0 {
                continue;
            }
            content.push_str(&format!(
                "BT /F1 13 Tf {x} {y} Td (Item {row} - searchable example) Tj ET\n"
            ));
            content.push_str(&format!("{x} {} {w} 3 re f\n", y - 7));
        }
        if i == 0 {
            content.push_str("360 390 120 95 re S 360 445 120 1 re f\n");
        }
        let stream = doc.add_object(Stream::new(dictionary! {}, content.into_bytes()));
        let mut page = dictionary! { "Type"=>"Page", "Parent"=>parent, "Contents"=>stream };
        if i == 0 {
            page.set("Annots", annots);
        }
        if i == 1 {
            page.set("Rotate", 90);
        }
        kids.push(doc.add_object(page).into());
    }
    doc.set_object(
        parent,
        dictionary! {
            "Type"=>"Pages", "Count"=>3, "Kids"=>kids,
            "MediaBox"=>vec![0.into(),0.into(),600.into(),780.into()],
            "CropBox"=>vec![20.into(),10.into(),580.into(),750.into()],
            "Resources"=>dictionary! { "Font"=>dictionary! { "F1"=>font } },
        },
    );
    let group =
        doc.add_object(dictionary! {"Type"=>"OCG", "Name"=>Object::string_literal("Print")});
    let catalog = doc.add_object(dictionary!{
        "Type"=>"Catalog", "Pages"=>parent,
        "OCProperties"=>dictionary!{
            "OCGs"=>vec![Object::Reference(group)],
            "D"=>dictionary!{"Order"=>vec![Object::Reference(group)], "ON"=>vec![Object::Reference(group)]},
        },
    });
    doc.trailer.set("Root", catalog);
    let mut bytes = Vec::new();
    doc.save_modern(&mut bytes).unwrap();
    bytes
}

fn stroke(w: u32, h: u32) -> Arc<Ink> {
    let mut mask = RgbaImage::new(w, h);
    for i in 0..24 {
        mask.put_pixel(100 + i, 120 + i, Rgba([0, 32, 205, 200]));
    }
    Arc::new(Ink::from_mask(&mask))
}

#[test]
fn transparent_stamps_round_trip_without_flattening_searchable_text() -> Result<()> {
    let input = sample_pdf();
    let original = Document::load_mem(&input)?;
    let text = original.extract_text(&[1, 2, 3])?;
    assert!(text.contains("Cobalt invoice 3429") && text.contains("searchable appendix"));
    let output = pdf::annotate(
        &input,
        &[],
        &[
            Overlay {
                page: 0,
                visibility: Visibility::Shown,
                ink: stroke(560, 740),
            },
            Overlay {
                page: 1,
                visibility: Visibility::Hidden,
                ink: stroke(740, 560),
            },
        ],
        &[],
    )?;
    assert!(output.starts_with(&input));
    let doc = Document::load_mem(&output)?;
    assert_eq!(doc.extract_text(&[1, 2, 3])?, text);
    let pages = doc.get_pages();
    for id in pages.values() {
        assert_eq!(doc.get_page_content(*id), original.get_page_content(*id));
    }
    let annotations = doc.get_page_annotations(pages[&1])?;
    assert_eq!(annotations.len(), 2);
    assert_eq!(
        annotations[0].get(b"Contents")?.as_str()?,
        b"Keep this comment"
    );
    let second = doc.get_page_annotations(pages[&2])?[0];
    for (stamp, expected) in [
        (annotations[1], [120., 606., 144., 630.]),
        (second, [140., 110., 164., 134.]),
    ] {
        let rect = stamp.get(b"Rect")?.as_array()?;
        for (v, e) in rect.iter().zip(expected) {
            assert!((v.as_float()? - e).abs() < 0.01);
        }
        let form = stamp
            .get(b"AP")?
            .as_dict()?
            .get_deref(b"N", &doc)?
            .as_stream()?;
        let rgb = form
            .dict
            .get(b"Resources")?
            .as_dict()?
            .get(b"XObject")?
            .as_dict()?
            .get_deref(b"Ink", &doc)?
            .as_stream()?;
        let alpha = rgb
            .dict
            .get_deref(b"SMask", &doc)?
            .as_stream()?
            .get_plain_content()?;
        assert_eq!(alpha.len(), 24 * 24);
        assert_eq!(alpha.iter().filter(|&&a| a == 200).count(), 24);
        assert_eq!(alpha.iter().filter(|&&a| a == 0).count(), 24 * 23);
    }
    let (_, previous) = pdf::inspect(&output, Path::new("copy.pdf"))?;
    assert_eq!(previous[0].visibility, Visibility::Shown);
    assert_eq!(previous[1].visibility, Visibility::Hidden);
    let updated = pdf::annotate(&output, &[Visibility::Omit, Visibility::Shown], &[], &[])?;
    let (_, remaining) = pdf::inspect(&updated, Path::new("copy.pdf"))?;
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].visibility, Visibility::Shown);
    assert_eq!(remaining[0].page, 1);
    let doc = Document::load_mem(&updated)?;
    assert_eq!(doc.get_page_annotations(pages[&1])?.len(), 1);
    assert_eq!(doc.extract_text(&[1, 2, 3])?, text);
    assert_eq!(
        doc.catalog()?
            .get(b"OCProperties")?
            .as_dict()?
            .get(b"OCGs")?
            .as_array()?
            .len(),
        2
    );
    Ok(())
}

#[test]
fn combined_pages_retain_searchable_streams_origins_notes_and_independent_layers() -> Result<()> {
    let _apartment = Apartment::start()?;
    let plain = sample_pdf();
    let annotated = pdf::annotate(
        &plain,
        &[],
        &[Overlay {
            page: 0,
            visibility: Visibility::Hidden,
            ink: stroke(560, 740),
        }],
        &[Note {
            page: 1,
            x: 0.25,
            y: 0.75,
            text: "Review 記録".into(),
        }],
    )?;
    let second = pdf::annotate(&annotated, &[Visibility::Shown], &[], &[])?;
    let order = [4, 0, 5, 1, 2, 3];
    let merged = pdf::assemble(
        &[
            (Path::new(r"A\Résumé.pdf"), &annotated),
            (Path::new(r"B\Résumé.pdf"), &second),
        ],
        Some(&order),
    )?;
    let name = Path::new("output.pdf");
    let (trace, layers) = pdf::inspect(&merged, name)?;
    let result = Document::load_mem(&merged)?;
    let input = Document::load_mem(&plain)?;
    let pages = result.get_pages();
    let labels = result
        .catalog()?
        .get(b"PageLabels")?
        .as_dict()?
        .get(b"Nums")?
        .as_array()?;
    let mut bookmark = result
        .catalog()?
        .get_deref(b"Outlines", &result)?
        .as_dict()?;
    let renderer = Renderer::open(&merged)?;
    assert_eq!(renderer.count()?, 6);
    for (i, &source) in order.iter().enumerate() {
        let page = i as u32 + 1;
        let original = (source % 3 + 1) as u32;
        assert_eq!(trace[i].file, "Résumé.pdf");
        assert_eq!(
            (trace[i].source, trace[i].page),
            (source / 3 + 1, original as usize)
        );
        assert_eq!(
            result.get_page_content(pages[&page]),
            input.get_page_content(input.get_pages()[&original])
        );
        assert_eq!(
            result.extract_text(&[page])?,
            input.extract_text(&[original])?
        );
        assert_eq!(
            lopdf::decode_text_string(labels[i * 2 + 1].as_dict()?.get(b"P")?)?,
            trace[i].label()
        );
        bookmark = bookmark
            .get_deref(if i == 0 { b"First" } else { b"Next" }, &result)?
            .as_dict()?;
        assert_eq!(
            lopdf::decode_text_string(bookmark.get(b"Title")?)?,
            trace[i].label()
        );
        assert_eq!(
            bookmark
                .get_deref(b"A", &result)?
                .as_dict()?
                .get(b"D")?
                .as_array()?[0]
                .as_reference()?,
            pages[&page]
        );
        let picture = renderer.page(i, 740)?;
        if original == 2 {
            assert!(picture.width() > picture.height());
            let note = result.get_page_annotations(pages[&page])?[0];
            assert_eq!(
                lopdf::decode_text_string(note.get(b"Contents")?)?,
                "Review 記録"
            );
            let rect = note.get(b"Rect")?.as_array()?;
            assert_eq!(rect[0].as_float()?, 429.5);
            assert_eq!(rect[1].as_float()?, 184.5);
        }
    }
    assert_eq!(
        layers
            .iter()
            .map(|l| (l.page, l.visibility))
            .collect::<Vec<_>>(),
        [(1, Visibility::Hidden), (5, Visibility::Shown)]
    );
    assert_eq!(result.get_page_annotations(pages[&2])?.len(), 2);
    let next = pdf::annotate(&merged, &[Visibility::Shown, Visibility::Omit], &[], &[])?;
    let (origins, adjusted) = pdf::inspect(&next, name)?;
    assert_eq!(origins, trace);
    assert_eq!(adjusted.len(), 1);
    assert_eq!(
        (adjusted[0].page, adjusted[0].visibility),
        (1, Visibility::Shown)
    );
    Ok(())
}

#[test]
fn assembly_rejects_damaged_sources_and_invalid_page_plans() -> Result<()> {
    let original = sample_pdf();
    let source = (Path::new("a.pdf"), original.as_slice());
    for bad in [&[1, 2][..], &[1, 1, 0], &[0, 2, 8]] {
        assert!(pdf::assemble(&[source], Some(bad)).is_err());
    }
    assert!(pdf::assemble(&[source, (Path::new("bad.pdf"), b"not a PDF")], None).is_err());
    let mut damaged = Document::load_mem(&original)?;
    let id = damaged.get_pages()[&1];
    damaged
        .get_dictionary_mut(id)?
        .set("Contents", Object::Reference((1_000_000, 0)));
    let mut bytes = Vec::new();
    damaged.save_to(&mut bytes)?;
    assert!(pdf::assemble(&[(source.0, &bytes)], None).is_err());
    Ok(())
}

fn ink_line(u: f32) -> f32 {
    0.838 + (u * 65.).sin() * 0.025
}

// Photograph a shrunken print through a known perspective transform, with
// a warm light gradient, dark desk, blue pen stroke and black underline.
fn capture(page: &RgbImage) -> RgbImage {
    let (w, h) = page.dimensions();
    let (cw, ch) = (w * 6 / 5, h * 6 / 5);
    RgbImage::from_fn(cw, ch, |x, y| {
        let sx = (x as f32 + 0.5) / cw as f32;
        let sy = (y as f32 + 0.5) / ch as f32;
        let (a, b, c) = (0.82 - 0.06 * sx, -0.06 + 0.015 * sx, sx - 0.12);
        let (d, e, f) = (0.035 - 0.06 * sy, 0.835 + 0.015 * sy, sy - 0.067);
        let (u, v) = (
            (c * e - b * f) / (a * e - b * d),
            (a * f - c * d) / (a * e - b * d),
        );
        if !(0.0..1.).contains(&u) || !(0.0..1.).contains(&v) {
            return Rgb([31, 28, 30]);
        }
        let light = 0.68 + 0.17 * u + 0.10 * v;
        let (u, v) = ((u - 0.512) / 0.94 + 0.5, (v - 0.495) / 0.94 + 0.5);
        let p = if (0.18..0.72).contains(&u) && (v - ink_line(u)).abs() < 0.004 {
            [15, 60, 202]
        } else if (0.44..0.77).contains(&u) && (v - 0.93).abs() < 0.003 {
            [28; 3]
        } else if (0.0..1.).contains(&u) && (0.0..1.).contains(&v) {
            page.get_pixel((u * w as f32) as u32, (v * h as f32) as u32)
                .0
        } else {
            [255; 3]
        };
        Rgb(std::array::from_fn(|k| {
            (p[k] as f32 * light * [1., 0.97, 0.9][k]) as u8
        }))
    })
}

fn evaluate(mask: &RgbaImage) {
    let mut hits = 0;
    let mut leaked = 0;
    let mut black = 0;
    for (x, y, p) in mask.enumerate_pixels() {
        if p[3] < 50 {
            continue;
        }
        let u = x as f32 / mask.width() as f32;
        let v = y as f32 / mask.height() as f32;
        if (v - ink_line(u)).abs() < 0.018 && p[2] > p[0] {
            hits += 1;
        } else if (v - 0.93).abs() < 0.012 {
            black += 1;
        } else {
            leaked += 1;
        }
    }
    assert!(
        hits > 1100 && black > 450 && leaked < hits,
        "Blue: {hits} black: {black} print leaked: {leaked}"
    );
}

#[test]
fn perspective_shadows_rotation_and_shuffled_photos_match_the_right_pages() -> Result<()> {
    let _runtime = Apartment::start()?;
    let renderer = Renderer::open(&sample_pdf())?;
    let templates: Vec<_> = (0..3)
        .map(|i| vision::Template::new(&renderer.page(i, 576).unwrap()))
        .collect();
    for index in [2, 0, 1] {
        let page = renderer.page(index, 900)?;
        let photo = imageops::rotate90(&capture(&page));
        let estimate = vision::locate(&photo, &templates, None, None, true)?;
        assert_eq!(estimate.placement.page, index, "{estimate:?}");
        assert!(estimate.confidence > 0.55, "{estimate:?}");
        let aligned = vision::Registered::new(&photo, page, estimate);
        evaluate(&aligned.ink(InkOptions::default()));
    }
    Ok(())
}

#[test]
fn ambiguous_pages_need_review_and_manual_alignment_excludes_print() -> Result<()> {
    let original = RgbImage::from_fn(500, 600, |x, y| {
        if x > 75 && x < 300 && y > 190 && y < 207 {
            Rgb([0; 3])
        } else {
            Rgb([255; 3])
        }
    });
    let mut photo = original.clone();
    for x in 200..210 {
        for y in 150..260 {
            photo.put_pixel(x, y, Rgb([0, 20, 210]));
        }
    }
    for x in 80..120 {
        for y in 330..340 {
            photo.put_pixel(x, y, Rgb([172; 3]));
        }
    }
    let pages = [
        vision::Template::new(&original),
        vision::Template::new(&original),
    ];
    let automatic = vision::locate(&photo, &pages, None, None, true)?;
    assert!(automatic.confidence < 0.3);
    let manual = vision::locate(&photo, &pages, Some(Corners::FRAME), Some(1), false)?;
    assert_eq!(manual.placement.page, 1);
    let aligned = vision::Registered::new(&photo, original, manual);
    let mask = aligned.ink(InkOptions::default());
    assert_eq!(mask.get_pixel(100, 195)[3], 0);
    assert!(mask.get_pixel(205, 195)[3] > 130);
    assert!(mask.get_pixel(95, 335)[3] > 0);
    for opt in [
        InkOptions {
            color_only: true,
            ..Default::default()
        },
        InkOptions {
            threshold: 125,
            ..Default::default()
        },
    ] {
        let mask = aligned.ink(opt);
        assert_eq!(mask.get_pixel(95, 335)[3], 0);
        assert!(mask.get_pixel(205, 195)[3] > 130);
    }
    let mut invalid = Corners::FRAME;
    invalid.0.swap(0, 1);
    assert!(vision::locate(&photo, &pages, Some(invalid), Some(0), false).is_err());
    Ok(())
}

struct Fixture(PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn wait(worker: &Worker, job: Job) -> Event {
    match finish(worker, job) {
        Event::Failed(err) => panic!("{err}"),
        event => event,
    }
}

fn finish(worker: &Worker, job: Job) -> Event {
    assert!(worker.send(job));
    let start = std::time::Instant::now();
    loop {
        if let Some(event) = worker.next_event() {
            match event {
                Event::Progress(..) => (),
                event => return event,
            }
        }
        assert!(start.elapsed() < Duration::from_secs(100));
        std::thread::sleep(Duration::from_millis(15));
    }
}

#[test]
fn appending_is_transactional_and_export_maps_new_notes_to_reordered_pages() -> Result<()> {
    let unique = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let dir = Fixture(PathBuf::from("target").join(format!("carbon-append-{unique}")));
    fs::create_dir_all(&dir.0)?;
    let a = dir.0.join("first.pdf");
    let b = dir.0.join("second.pdf");
    let bad = dir.0.join("empty.pdf");
    let copy = dir.0.join("combined.pdf");
    let plain = sample_pdf();
    fs::write(&a, &plain)?;
    fs::write(
        &b,
        pdf::annotate(
            &plain,
            &[],
            &[Overlay {
                page: 0,
                visibility: Visibility::Shown,
                ink: stroke(560, 740),
            }],
            &[],
        )?,
    )?;
    fs::write(&bad, [])?;
    let worker = Worker::start(&pulse_ui::egui::Context::default());
    wait(
        &worker,
        Job::Open {
            paths: vec![a.clone()],
            append: false,
        },
    );
    let Event::Loaded(book) = wait(
        &worker,
        Job::Open {
            paths: vec![b.clone()],
            append: true,
        },
    ) else {
        panic!("No combined document");
    };
    assert_eq!((book.origins.len(), book.thumbnails.len()), (6, 6));
    assert_eq!(book.existing[0].page, 3);
    assert!(matches!(
        finish(
            &worker,
            Job::Open {
                paths: vec![bad],
                append: true
            }
        ),
        Event::Failed(_)
    ));
    let order = [3, 0, 2, 5, 1, 4];
    wait(
        &worker,
        Job::Save {
            path: copy.clone(),
            existing: vec![Visibility::Hidden],
            layers: vec![],
            order: order.to_vec(),
            notes: vec![Note {
                page: 1,
                x: 0.1,
                y: 0.6,
                text: "New comment".into(),
            }],
        },
    );
    let bytes = fs::read(&copy)?;
    let (origins, layers) = pdf::inspect(&bytes, &copy)?;
    for (index, &page) in order.iter().enumerate() {
        assert_eq!(origins[index], book.origins[page]);
    }
    assert_eq!(
        (layers[0].page, layers[0].visibility),
        (0, Visibility::Hidden)
    );
    let doc = Document::load_mem(&bytes)?;
    assert_eq!(
        doc.get_page_annotations(doc.get_pages()[&5])?[0]
            .get(b"Contents")?
            .as_str()?,
        b"New comment"
    );
    let next = pdf::assemble(&[(&copy, &bytes), (&a, &plain)], None)?;
    let (more, _) = pdf::inspect(&next, &copy)?;
    assert_eq!(&more[..6], origins);
    assert_eq!(more[6].source, 3);
    assert_eq!(fs::read(a)?, plain);
    Ok(())
}

#[test]
fn file_to_file_worker_round_trip_and_no_clobber() -> Result<()> {
    let _runtime = Apartment::start()?;
    let unique = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let path = PathBuf::from("target").join(format!("carbon-case-{unique}"));
    fs::create_dir_all(&path)?;
    let dir = Fixture(path);
    let input = sample_pdf();
    let source = dir.0.join("source.pdf");
    let photo = dir.0.join("notes.jpg");
    let copy = dir.0.join("notes.pdf");
    fs::write(&source, &input)?;
    capture(&Renderer::open(&input)?.page(0, 1100)?).save(&photo)?;
    let worker = Worker::start(&pulse_ui::egui::Context::default());
    assert!(matches!(
        wait(
            &worker,
            Job::Open {
                paths: vec![source.clone()],
                append: false
            }
        ),
        Event::Loaded(_)
    ));
    let Event::Processed(item) = wait(
        &worker,
        Job::Process {
            path: photo,
            search: Search::Automatic,
            options: InkOptions::default(),
        },
    ) else {
        panic!("Process did not return ink");
    };
    assert_eq!(item.estimate.placement.page, 0);
    assert!(
        (0.001..0.03).contains(&item.ink.coverage()),
        "coverage = {}",
        item.ink.coverage()
    );
    assert!(matches!(
        wait(
            &worker,
            Job::Save {
                path: copy.clone(),
                existing: vec![],
                order: vec![0, 1, 2],
                notes: vec![],
                layers: vec![Overlay {
                    page: 0,
                    visibility: Visibility::Shown,
                    ink: item.ink
                }],
            }
        ),
        Event::Saved(_)
    ));
    let output = fs::read(&copy)?;
    let parsed = Document::load_mem(&output)?;
    assert!(parsed.extract_text(&[1])?.contains("Cobalt invoice 3429"));
    assert_eq!(pdf::inspect(&output, &copy)?.1.len(), 1);
    let rendered = Renderer::open(&output)?;
    assert_eq!(rendered.count()?, 3);
    let annotated = rendered.page(0, 900)?;
    let blues = annotated
        .pixels()
        .filter(|p| p[2].saturating_sub(p[0]) > 60)
        .count();
    assert!(
        blues > 500,
        "Saved annotation not rendered: {blues} blue pixels"
    );
    let hidden = pdf::annotate(&output, &[Visibility::Hidden], &[], &[])?;
    let invisible = Renderer::open(&hidden)?.page(0, 900)?;
    let hidden_blues = invisible
        .pixels()
        .filter(|p| p[2].saturating_sub(p[0]) > 60)
        .count();
    assert!(
        hidden_blues < 20,
        "Hidden stamp still rendered: {hidden_blues}"
    );
    assert!(pdf::publish(&copy, b"bad replacement").is_err());
    assert!(pdf::publish(&source, b"bad replacement").is_err());
    assert_eq!(fs::read(&copy)?, output);
    assert_eq!(fs::read(&source)?, input);
    assert_eq!(fs::read_dir(&dir.0)?.count(), 3);
    Ok(())
}
