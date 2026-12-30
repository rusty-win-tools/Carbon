use super::*;
use lopdf::{Bookmark, decode_text_string, text_string};
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Origin {
    pub file: String,
    pub source: usize,
    pub page: usize,
}

impl Origin {
    pub fn label(&self) -> String {
        format!("{} · {} · p. {}", self.source, self.file, self.page)
    }

    fn read(page: &Dictionary, path: &Path, number: usize) -> Result<Self> {
        if !page.has(b"CarbonOrigin") {
            return Ok(Self {
                file: path
                    .file_name()
                    .context("Missing PDF name")?
                    .to_string_lossy()
                    .into(),
                source: 1,
                page: number,
            });
        }
        let origin = page.get(b"CarbonOrigin")?.as_dict()?;
        let file = decode_text_string(origin.get(b"File")?)?;
        let source = origin.get(b"Source")?.as_i64()?;
        let page = origin.get(b"Page")?.as_i64()?;
        ensure!(
            !file.trim().is_empty()
                && file.len() <= 1024
                && !file.contains(['/', '\\', ':'])
                && !file.chars().any(char::is_control)
                && (1..=500).contains(&page)
                && (1..=500).contains(&source),
            "Damaged Carbon page provenance"
        );
        Ok(Self {
            file,
            source: source as usize,
            page: page as usize,
        })
    }
}

fn origins(doc: &Document, path: &Path) -> Result<Vec<Origin>> {
    let mut seen = BTreeSet::new();
    let mut pages = Vec::new();
    for id in doc.page_iter() {
        ensure!(pages.len() < 500, "Choose a PDF with at most 500 pages");
        let page = doc.get_dictionary(id)?;
        ensure!(
            seen.insert(id) && page.get_type()? == b"Page",
            "Invalid PDF page tree"
        );
        page_box(doc, id)?;
        pages.push(Origin::read(page, path, pages.len() + 1)?);
    }
    let tree = doc.catalog()?.get_deref(b"Pages", doc)?.as_dict()?;
    ensure!(
        !pages.is_empty() && tree.get_deref(b"Count", doc)?.as_i64()? == pages.len() as i64,
        "The PDF has no usable pages or an inconsistent page count. Re-export the original"
    );
    Ok(pages)
}

pub(crate) fn inspect(bytes: &[u8], path: &Path) -> Result<(Vec<Origin>, Vec<Existing>)> {
    let doc = parse(bytes)?;
    Ok((origins(&doc, path)?, previous(&doc)?))
}

#[derive(Default)]
struct Assembly {
    output: Document,
    pages: Vec<(ObjectId, Origin, usize, Vec<Visibility>)>,
    groups: Vec<Object>,
    off: Vec<Object>,
    sources: usize,
}

impl Assembly {
    fn append(&mut self, path: &Path, bytes: &[u8]) -> Result<()> {
        let mut doc = parse(bytes)?;
        let trace = origins(&doc, path)?;
        ensure!(
            self.pages.len() + trace.len() <= 500,
            "Combine at most 500 pages"
        );
        let form = child(&doc, doc.catalog()?, b"AcroForm")?;
        ensure!(
            !form.has(b"XFA") && array(&doc, &form, b"Fields")?.is_empty(),
            "Interactive forms cannot be combined safely. Export a non-interactive copy first"
        );
        // A dangling reference in one input must not accidentally point into another input.
        let references = doc.traverse_objects(|_| {});
        ensure!(
            references.iter().all(|id| doc.objects.contains_key(id)),
            "This PDF has missing objects. Re-export it before combining"
        );
        doc.renumber_objects_with(self.output.max_id + 1);
        let oc = child(&doc, doc.catalog()?, b"OCProperties")?;
        {
            let hidden = switched_off(&doc, &oc)?;
            for group in array(&doc, &oc, b"OCGs")? {
                if hidden(group.as_reference()?) {
                    self.off.push(group.clone());
                }
                self.groups.push(group);
            }
        }
        let mut layers = vec![Vec::new(); trace.len()];
        for layer in previous(&doc)? {
            layers[layer.page].push(layer.visibility);
        }
        // Keep source numbers stable even when reopening a copy that starts with source 2.
        let mut sources: BTreeMap<_, _> = trace
            .iter()
            .map(|o| ((o.source, o.file.clone()), 0))
            .collect();
        for id in sources.values_mut() {
            self.sources += 1;
            *id = self.sources;
        }
        let ids: Vec<_> = doc.page_iter().collect();
        for ((id, mut origin), stamps) in ids.into_iter().zip(trace).zip(layers) {
            origin.source = sources[&(origin.source, origin.file.clone())];
            // Reparenting must not change effective resource dictionaries, geometry or rotation.
            for key in [b"Resources".as_slice(), b"MediaBox", b"CropBox", b"Rotate"] {
                if let Some((ancestor, value)) = inherited_entry(&doc, id, key)?
                    && ancestor != id
                {
                    // Share a direct inherited resource dictionary rather than copying it per page.
                    let value = if key == b"Resources" && !matches!(value, Object::Reference(_)) {
                        let resource = doc.add_object(value.clone());
                        doc.get_dictionary_mut(ancestor)?.set(key, resource);
                        Object::Reference(resource)
                    } else {
                        value.clone()
                    };
                    doc.get_dictionary_mut(id)?.set(key, value);
                }
            }
            let page = doc.get_dictionary(id)?;
            if page.has(b"Contents") {
                match page.get_deref(b"Contents", &doc)? {
                    Object::Stream(_) | Object::Null => (),
                    Object::Array(items) => {
                        for item in items {
                            doc.dereference(item)?.1.as_stream()?;
                        }
                    }
                    _ => bail!("Invalid page content. Re-export this PDF first"),
                }
            }
            let annots = array(&doc, page, b"Annots")?;
            for annot in &annots {
                let dict = doc.dereference(annot)?.1.as_dict()?;
                ensure!(
                    dict.get(b"Subtype")?.as_name()? != b"Widget",
                    "Interactive form controls cannot be combined. Export a non-interactive PDF first"
                );
            }
            self.pages.push((id, origin, annots.len(), stamps));
        }
        self.output.max_id = doc.max_id;
        self.output.objects.append(&mut doc.objects);
        Ok(())
    }

    fn finish(mut self, order: &[usize]) -> Result<Vec<u8>> {
        let count = self.pages.len();
        ensure!(
            order.len() == count
                && order
                    .iter()
                    .copied()
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .eq(0..count),
            "Each source page must appear exactly once"
        );
        let doc = &mut self.output;
        let parent = doc.new_object_id();
        let mut kids = Vec::with_capacity(count);
        let mut labels = Vec::with_capacity(2 * count);
        for (index, &page) in order.iter().enumerate() {
            let (id, origin, _, _) = &self.pages[page];
            let page = doc.get_dictionary_mut(*id)?;
            page.set("Parent", parent);
            page.set("CarbonOrigin", dictionary!{
                "File"=>text_string(&origin.file), "Source"=>origin.source as i64, "Page"=>origin.page as i64,
            });
            kids.push(Object::Reference(*id));
            let label = origin.label();
            labels.push(Object::Integer(index as i64));
            labels.push(dictionary! {"P"=>text_string(&label)}.into());
            doc.add_bookmark(Bookmark::new(label, [0., 0., 0.], 0, *id), None);
        }
        doc.set_object(
            parent,
            dictionary! {"Type"=>"Pages", "Kids"=>kids, "Count"=>count as i64},
        );
        let mut catalog = dictionary! {
            "Type"=>"Catalog", "Pages"=>parent, "PageLabels"=>dictionary!{"Nums"=>labels},
            "PageMode"=>"UseOutlines", "Outlines"=>doc.build_outline().context("No PDF pages")?,
        };
        if !self.groups.is_empty() {
            catalog.set(
                "OCProperties",
                dictionary! {
                    "OCGs"=>self.groups.clone(),
                    "D"=>dictionary!{"Order"=>self.groups, "BaseState"=>"ON", "OFF"=>self.off},
                },
            );
        }
        let root = doc.add_object(catalog);
        doc.trailer.set("Root", root);
        doc.prune_objects();
        doc.renumber_objects();
        let mut bytes = Vec::new();
        doc.save_to(&mut bytes)?;
        drop(self.output);
        let check = parse(&bytes)?;
        let trace = origins(&check, Path::new(""))?;
        let mut layers = vec![Vec::new(); trace.len()];
        for layer in previous(&check)? {
            layers[layer.page].push(layer.visibility);
        }
        ensure!(
            trace.len() == count,
            "Could not verify the combined page count"
        );
        for (i, id) in check.page_iter().enumerate() {
            let (_, origin, annotations, stamps) = &self.pages[order[i]];
            ensure!(
                &trace[i] == origin
                    && &layers[i] == stamps
                    && array(&check, check.get_dictionary(id)?, b"Annots")?.len() == *annotations,
                "Could not verify annotations and source for page {}",
                i + 1
            );
        }
        Ok(bytes)
    }
}

pub(crate) fn assemble(inputs: &[(&Path, &[u8])], order: Option<&[usize]>) -> Result<Vec<u8>> {
    ensure!(!inputs.is_empty(), "Choose at least one PDF");
    let mut combined = Assembly {
        output: Document::with_version("1.7"),
        ..Default::default()
    };
    for &(path, bytes) in inputs {
        combined
            .append(path, bytes)
            .with_context(|| format!("Cannot combine {}", path.display()))?;
    }
    if let Some(order) = order {
        combined.finish(order)
    } else {
        let order: Vec<_> = (0..combined.pages.len()).collect();
        combined.finish(&order)
    }
}
