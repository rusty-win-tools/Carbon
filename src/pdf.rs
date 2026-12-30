use anyhow::{Context, Result, bail, ensure};
use image::RgbaImage;
use lopdf::{
    Dictionary, Document, IncrementalDocument, LoadOptions, Object, ObjectId, Stream, dictionary,
};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::Write,
    path::Path,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
use windows::{
    Win32::Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW},
    core::HSTRING,
};

mod assembly;
pub use assembly::Origin;
pub(crate) use assembly::{assemble, inspect};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Visibility {
    Shown,
    Hidden,
    Omit,
}

#[derive(Clone, Debug)]
pub struct Existing {
    pub page: usize,
    pub name: String,
    pub visibility: Visibility,
    stamp: ObjectId,
    group: ObjectId,
}

pub struct Ink {
    w: u32,
    h: u32,
    dots: Vec<(u32, [u8; 4])>,
}

impl Ink {
    pub fn from_mask(mask: &RgbaImage) -> Self {
        let dots = mask
            .pixels()
            .enumerate()
            .filter(|(_, p)| p[3] != 0)
            .map(|(i, p)| (i as u32, p.0))
            .collect();
        Self {
            w: mask.width(),
            h: mask.height(),
            dots,
        }
    }

    pub fn coverage(&self) -> f32 {
        self.dots.len() as f32 / (self.w * self.h) as f32
    }
}

pub struct Overlay {
    pub page: usize,
    pub visibility: Visibility,
    pub ink: Arc<Ink>,
}

#[derive(Clone, Debug)]
pub struct Note {
    pub page: usize,
    pub x: f32,
    pub y: f32,
    pub text: String,
}

fn parse(bytes: &[u8]) -> Result<Document> {
    let options = LoadOptions::with_max_decompressed_size(64 << 20);
    let doc =
        Document::load_mem_with_options(bytes, options).context("Cannot read the PDF structure")?;
    ensure!(
        !doc.trailer.has(b"Encrypt") && !doc.is_encrypted() && !doc.was_encrypted(),
        "Choose an unencrypted PDF"
    );
    ensure!(
        doc.xref_start != 0 && doc.xref_recovery.is_none(),
        "This PDF needs repair. Re-export it before adding layers"
    );
    ensure!(
        !doc.objects.values().any(|obj| obj
            .as_dict()
            .is_ok_and(|d| d.has(b"ByteRange") && d.has(b"Contents"))),
        "Signed documents are not supported. Choose an unsigned PDF"
    );
    Ok(doc)
}

fn child(doc: &Document, parent: &Dictionary, key: &[u8]) -> Result<Dictionary> {
    if parent.has(key) {
        Ok(parent.get_deref(key, doc)?.as_dict()?.clone())
    } else {
        Ok(Dictionary::new())
    }
}

fn array(doc: &Document, parent: &Dictionary, key: &[u8]) -> Result<Vec<Object>> {
    if parent.has(key) {
        Ok(parent.get_deref(key, doc)?.as_array()?.clone())
    } else {
        Ok(Vec::new())
    }
}

fn contains(list: &[Object], id: ObjectId) -> bool {
    list.iter().any(|o| o.as_reference().ok() == Some(id))
}

fn switched_off(doc: &Document, oc: &Dictionary) -> Result<impl Fn(ObjectId) -> bool> {
    let defaults = child(doc, oc, b"D")?;
    let off = array(doc, &defaults, b"OFF")?;
    let on = array(doc, &defaults, b"ON")?;
    let base_off = defaults
        .get(b"BaseState")
        .and_then(Object::as_name)
        .is_ok_and(|v| v == b"OFF");
    Ok(move |id| contains(&off, id) || (base_off && !contains(&on, id)))
}

fn previous(doc: &Document) -> Result<Vec<Existing>> {
    let oc = child(doc, doc.catalog()?, b"OCProperties")?;
    let hidden = switched_off(doc, &oc)?;
    let mut result = Vec::new();
    for (page, id) in doc.page_iter().enumerate() {
        for entry in array(doc, doc.get_dictionary(id)?, b"Annots")? {
            let Ok(stamp) = entry.as_reference() else {
                continue;
            };
            let Ok(dict) = doc.get_dictionary(stamp) else {
                continue;
            };
            if dict.get(b"Name").and_then(Object::as_name).ok() != Some(b"CarbonInk".as_slice())
                || dict.get(b"Subtype").and_then(Object::as_name).ok() != Some(b"Stamp".as_slice())
            {
                continue;
            }
            let Ok(group) = dict.get(b"OC").and_then(Object::as_reference) else {
                continue;
            };
            let name = doc.get_dictionary(group)?.get(b"Name")?.as_str()?;
            result.push(Existing {
                name: String::from_utf8_lossy(name).into_owned(),
                page,
                stamp,
                group,
                visibility: if hidden(group) {
                    Visibility::Hidden
                } else {
                    Visibility::Shown
                },
            });
        }
    }
    Ok(result)
}

fn inherited_entry<'a>(
    doc: &'a Document,
    mut id: ObjectId,
    key: &[u8],
) -> Result<Option<(ObjectId, &'a Object)>> {
    for _ in 0..64 {
        let dict = doc.get_dictionary(id)?;
        if dict.has(key) {
            return Ok(Some((id, dict.get(key)?)));
        }
        if !dict.has(b"Parent") {
            return Ok(None);
        }
        id = dict.get(b"Parent")?.as_reference()?;
    }
    bail!("Invalid page hierarchy")
}

fn inherited<'a>(doc: &'a Document, page: ObjectId, key: &[u8]) -> Result<Option<&'a Object>> {
    let Some((_, value)) = inherited_entry(doc, page, key)? else {
        return Ok(None);
    };
    Ok(Some(doc.dereference(value)?.1))
}

fn page_box(doc: &Document, page: ObjectId) -> Result<([f32; 4], i64)> {
    let get_box = |v: &Object| -> Result<[f32; 4]> {
        let items = v.as_array()?;
        ensure!(items.len() == 4, "Invalid page box");
        let mut bounds = [0.; 4];
        for (out, item) in bounds.iter_mut().zip(items) {
            *out = doc.dereference(item)?.1.as_float()?;
        }
        Ok(bounds)
    };
    let mut bounds = get_box(inherited(doc, page, b"MediaBox")?.context("Missing PDF media box")?)?;
    if let Some(crop) = inherited(doc, page, b"CropBox")? {
        let crop = get_box(crop)?;
        for i in 0..2 {
            bounds[i] = bounds[i].max(crop[i]);
            bounds[i + 2] = bounds[i + 2].min(crop[i + 2]);
        }
    }
    ensure!(
        bounds.iter().all(|x| x.is_finite()) && bounds[0] < bounds[2] && bounds[1] < bounds[3],
        "Invalid PDF crop box"
    );
    let angle = inherited(doc, page, b"Rotate")?
        .map(Object::as_i64)
        .transpose()?
        .unwrap_or(0);
    ensure!(angle % 90 == 0, "Unsupported PDF page rotation");
    Ok((bounds, angle.rem_euclid(360)))
}

fn image(
    doc: &mut Document,
    width: u32,
    height: u32,
    space: &str,
    mask: Option<ObjectId>,
    bytes: Vec<u8>,
) -> Result<ObjectId> {
    let mut dict = dictionary! {
        "Type"=>"XObject", "Subtype"=>"Image", "Width"=>width, "Height"=>height,
        "BitsPerComponent"=>8, "ColorSpace"=>space,
    };
    if let Some(mask) = mask {
        dict.set("SMask", mask);
    }
    let mut stream = Stream::new(dict, bytes);
    stream.compress()?;
    Ok(doc.add_object(stream))
}

fn stamp(
    update: &mut IncrementalDocument,
    page: ObjectId,
    ink: &Ink,
    name: String,
) -> Result<(ObjectId, ObjectId)> {
    ensure!(!ink.dots.is_empty(), "This layer has no ink");
    let (bounds, rotation) = page_box(update.get_prev_documents(), page)?;
    let [left, bottom, right, top] = bounds;
    let (width, height) = if rotation % 180 == 0 {
        (ink.w, ink.h)
    } else {
        (ink.h, ink.w)
    };
    // Undo page rotation before converting the top-down raster to PDF user space.
    let unrotate = |i| {
        let (x, y) = (i % ink.w, i / ink.w);
        match rotation {
            90 => (y, ink.w - 1 - x),
            180 => (ink.w - 1 - x, ink.h - 1 - y),
            270 => (ink.h - 1 - y, x),
            _ => (x, y),
        }
    };
    let (mut x0, mut y0, mut x1, mut y1) = (width, height, 0, 0);
    for &(i, _) in &ink.dots {
        let (x, y) = unrotate(i);
        x0 = x0.min(x);
        x1 = x1.max(x + 1);
        y0 = y0.min(y);
        y1 = y1.max(y + 1);
    }
    let (w, h) = (x1 - x0, y1 - y0);
    let mut rgb = vec![0; (w * h * 3) as usize];
    let mut alpha = vec![0; (w * h) as usize];
    for &(i, p) in &ink.dots {
        let (x, y) = unrotate(i);
        let j = ((y - y0) * w + x - x0) as usize;
        rgb[3 * j..3 * j + 3].copy_from_slice(&p[..3]);
        alpha[j] = p[3];
    }
    let px = |x| left + (right - left) * x as f32 / width as f32;
    let py = |y| top - (top - bottom) * y as f32 / height as f32;
    let rect = [px(x0), py(y1), px(x1), py(y0)];
    let (rw, rh) = (rect[2] - rect[0], rect[3] - rect[1]);
    let doc = &mut update.new_document;
    let mask = image(doc, w, h, "DeviceGray", None, alpha)?;
    let picture = image(doc, w, h, "DeviceRGB", Some(mask), rgb)?;
    let form = doc.add_object(Stream::new(
        dictionary! {
            "Type"=>"XObject", "Subtype"=>"Form", "FormType"=>1,
            "BBox"=>vec![0.into(),0.into(),rw.into(),rh.into()],
            "Resources"=>dictionary! { "XObject"=>dictionary! { "Ink"=>picture } },
        },
        format!("q {rw:.6} 0 0 {rh:.6} 0 0 cm /Ink Do Q\n").into_bytes(),
    ));
    let group =
        doc.add_object(dictionary! { "Type"=>"OCG", "Name"=>Object::string_literal(name.clone()) });
    let annot = doc.add_object(dictionary! {
        "Type"=>"Annot", "Subtype"=>"Stamp", "Name"=>"CarbonInk", "P"=>page,
        "NM"=>Object::string_literal(format!("Carbon-{}",group.0)),
        "T"=>Object::string_literal("Rusty Carbon"), "Contents"=>Object::string_literal(name),
        "Rect"=>rect.map(Object::from).to_vec(), "Border"=>vec![0.into(),0.into(),0.into()],
        "F"=>4, "OC"=>group, "AP"=>dictionary! { "N"=>form },
    });
    Ok((annot, group))
}

fn pin(update: &mut IncrementalDocument, page: ObjectId, note: &Note) -> Result<ObjectId> {
    ensure!(
        (0.0..=1.).contains(&note.x)
            && (0.0..=1.).contains(&note.y)
            && !note.text.trim().is_empty()
            && note.text.chars().count() <= 4000,
        "Choose a point on the page and enter a comment (up to 4,000 characters)"
    );
    let ([left, bottom, right, top], rotation) = page_box(update.get_prev_documents(), page)?;
    // Convert from the rotated, cropped Windows preview to unrotated PDF coordinates.
    let (u, v) = match rotation {
        90 => (note.y, note.x),
        180 => (1. - note.x, note.y),
        270 => (1. - note.y, 1. - note.x),
        _ => (note.x, 1. - note.y),
    };
    let (w, h) = (right - left, top - bottom);
    let size = 21_f32.min(w).min(h);
    let x = left + (u * w - size / 2.).clamp(0., w - size);
    let y = bottom + (v * h - size / 2.).clamp(0., h - size);
    let doc = &mut update.new_document;
    let icon = doc.add_object(Stream::new(
        dictionary! {
            "Type"=>"XObject", "Subtype"=>"Form",
            "BBox"=>vec![0.into(),0.into(),20.into(),20.into()],
            "Resources"=>Dictionary::new(),
        },
        b"q 1 .84 .24 rg .28 .2 .05 RG 1 1 18 18 re B 4 14 m 16 14 l 4 10 m 16 10 l 4 6 m 11 6 l S Q\n".to_vec(),
    ));
    Ok(doc.add_object(dictionary! {
        "Type"=>"Annot", "Subtype"=>"Text", "Name"=>"Comment", "P"=>page,
        "T"=>Object::string_literal("Rusty Carbon"), "Contents"=>lopdf::text_string(note.text.trim()),
        "Rect"=>[x,y,x+size,y+size].map(Object::from).to_vec(),
        "F"=>4, "C"=>vec![1.into(),0.84.into(),0.24.into()], "AP"=>dictionary!{"N"=>icon},
    }))
}

fn annotations<'a>(
    doc: &Document,
    edits: &'a mut BTreeMap<ObjectId, Vec<Object>>,
    page: ObjectId,
) -> Result<&'a mut Vec<Object>> {
    use std::collections::btree_map::Entry;
    Ok(match edits.entry(page) {
        Entry::Occupied(e) => e.into_mut(),
        Entry::Vacant(e) => e.insert(array(doc, doc.get_dictionary(page)?, b"Annots")?),
    })
}

pub fn annotate(
    bytes: &[u8],
    existing: &[Visibility],
    layers: &[Overlay],
    notes: &[Note],
) -> Result<Vec<u8>> {
    let doc = parse(bytes)?;
    let pages: Vec<_> = doc.page_iter().collect();
    let old = previous(&doc)?;
    ensure!(old.len() == existing.len(), "The layer list has changed");
    let root = doc.trailer.get(b"Root")?.as_reference()?;
    let mut catalog = doc.catalog()?.clone();
    if doc.version.as_str() < "1.5" && !catalog.has(b"Version") {
        catalog.set("Version", "1.5");
    }
    let mut oc = child(&doc, &catalog, b"OCProperties")?;
    let mut config = child(&doc, &oc, b"D")?;
    let mut groups = array(&doc, &oc, b"OCGs")?;
    let mut order = array(&doc, &config, b"Order")?;
    let mut on = array(&doc, &config, b"ON")?;
    let mut off = array(&doc, &config, b"OFF")?;
    let mut edits = BTreeMap::new();
    let mut update = IncrementalDocument::create_from(bytes.to_vec(), doc);
    let remove = |items: &mut Vec<Object>, id| items.retain(|o| o.as_reference().ok() != Some(id));
    for (&mode, prev) in existing.iter().zip(&old) {
        if mode == prev.visibility {
            continue;
        }
        remove(&mut on, prev.group);
        remove(&mut off, prev.group);
        match mode {
            Visibility::Shown => on.push(prev.group.into()),
            Visibility::Hidden => off.push(prev.group.into()),
            Visibility::Omit => {
                remove(&mut groups, prev.group);
                remove(&mut order, prev.group);
                let list = annotations(update.get_prev_documents(), &mut edits, pages[prev.page])?;
                remove(list, prev.stamp);
            }
        }
    }
    for (index, layer) in layers
        .iter()
        .enumerate()
        .filter(|(_, l)| l.visibility != Visibility::Omit)
    {
        let &page = pages
            .get(layer.page)
            .context("Layer page is out of range")?;
        let name = format!(
            "Carbon - page {} - notes {}",
            layer.page + 1,
            old.len() + index + 1
        );
        let (annot, group) = stamp(&mut update, page, &layer.ink, name)?;
        annotations(update.get_prev_documents(), &mut edits, page)?.push(annot.into());
        groups.push(group.into());
        order.push(group.into());
        match layer.visibility {
            Visibility::Shown => on.push(group.into()),
            Visibility::Hidden => off.push(group.into()),
            Visibility::Omit => unreachable!(),
        }
    }
    let mut pinned = Vec::new();
    for note in notes {
        let &page = pages.get(note.page).context("Note page is out of range")?;
        let id = pin(&mut update, page, note)?;
        annotations(update.get_prev_documents(), &mut edits, page)?.push(id.into());
        pinned.push((page, id));
    }
    for (page, annots) in edits {
        update.opt_clone_object_to_new_document(page)?;
        update
            .new_document
            .get_dictionary_mut(page)?
            .set("Annots", annots);
    }
    config.set("Order", order);
    config.set("ON", on);
    config.set("OFF", off);
    oc.set("D", config);
    oc.set("OCGs", groups);
    catalog.set("OCProperties", oc);
    update.new_document.set_object(root, catalog);
    let mut output = Vec::new();
    update.save_to(&mut output)?;
    drop(update);
    let check = parse(&output).context("Could not verify the new PDF")?;
    let expected = existing.iter().filter(|&&m| m != Visibility::Omit).count()
        + layers
            .iter()
            .filter(|l| l.visibility != Visibility::Omit)
            .count();
    ensure!(
        output.starts_with(bytes)
            && check.page_iter().eq(pages)
            && previous(&check)?.len() == expected,
        "Could not verify pages and layers. No copy was saved"
    );
    for ((page, id), note) in pinned.into_iter().zip(notes) {
        ensure!(
            contains(&array(&check, check.get_dictionary(page)?, b"Annots")?, id)
                && lopdf::decode_text_string(check.get_dictionary(id)?.get(b"Contents")?)?
                    == note.text.trim(),
            "Could not verify a page comment. No copy was saved"
        );
    }
    Ok(output)
}

pub fn publish(path: &Path, bytes: &[u8]) -> Result<()> {
    ensure!(
        path.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
            && path
                .file_name()
                .is_some_and(|n| !n.to_string_lossy().contains(':')),
        "Choose a new .pdf filename"
    );
    ensure!(
        !path.try_exists()?,
        "File already exists. Choose a new name; Carbon never overwrites files"
    );
    let suffix = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let pending = path.with_file_name(format!(".carbon-{}-{suffix}.pending", std::process::id()));
    let mut file = File::create_new(&pending).context("Cannot write to that folder")?;
    let result = (|| -> Result<()> {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        // Same-directory move without REPLACE_EXISTING also protects against
        // another program creating the destination between the check and move.
        unsafe {
            MoveFileExW(
                &HSTRING::from(pending.as_os_str()),
                &HSTRING::from(path.as_os_str()),
                MOVEFILE_WRITE_THROUGH,
            )?;
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(pending);
    }
    result.context("Could not publish the new PDF. Check the folder and use a fresh filename")
}
