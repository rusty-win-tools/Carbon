use super::{
    workspace::{confidence, visibility},
    *,
};
use pulse_ui::{Palette, card, glyph_button, item, panel, section, small};

impl Carbon {
    pub(super) fn layers(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        let idle = self.busy.is_none();
        ScrollArea::vertical().show(ui, |ui| {
            panel(ui, t, |ui| {
                ui.columns(2, |cols| {
                    cols[0].label(section("Match confidence"));
                    confidence(&mut cols[0], t, &mut self.cutoff);
                    cols[1].label(section("In the new PDF"));
                    cols[1].label(small(
                        t,
                        concat!(
                            "Hide saves a layer switched off. Omit leaves it out of the active ",
                            "annotations. Neither is secure redaction."
                        ),
                    ));
                    if cols[1].button("Review pages").clicked() {
                        self.tab = 2;
                    }
                });
            });
            if self.photos.is_empty() && self.existing.is_empty() {
                pulse_ui::empty(
                    ui,
                    t,
                    "\u{e81e}",
                    "No handwriting layers yet",
                    "Add printout photos or reopen a PDF saved by Carbon.",
                );
                return;
            }
            if !self.photos.is_empty() {
                ui.label(section("This batch"));
                for i in 0..self.photos.len() {
                    ui.push_id(("photo", i), |ui| self.photo_row(ui, i));
                }
            }
            if let Some(book) = &self.original
                && !book.existing.is_empty()
            {
                ui.label(section("Already in the PDF"));
                ui.label(small(t, "Select a saved layer to review its page."));
                for (i, layer) in book.existing.iter().enumerate() {
                    ui.push_id(("old", i), |ui| {
                        let detail = format!(
                            "Output {}   ·   {}",
                            self.plan.number(layer.page),
                            book.origins[layer.page].label()
                        );
                        let response = layer_row(ui, t, &layer.name, &detail, false, |ui| {
                            ui.add_enabled_ui(idle, |ui| {
                                if visibility(ui, &mut self.existing[i]) {
                                    self.dirty = true;
                                    self.refresh = true;
                                }
                                if glyph_button(ui, "\u{e8a5}", "View page").clicked() {
                                    self.action = Some(Action::Page(layer.page));
                                }
                            });
                        });
                        if response.clicked() {
                            self.action = Some(Action::Page(layer.page));
                        }
                    });
                }
            }
        });
    }

    fn photo_row(&mut self, ui: &mut Ui, i: usize) {
        let t = self.shell.t;
        let idle = self.busy.is_none();
        let photo = &mut self.photos[i];
        let status = photo.status(self.cutoff);
        let mut detail = status.text().to_owned();
        if let Some(result) = &photo.result {
            let m = result.estimate;
            let confidence = if m.manual {
                "Manual".into()
            } else {
                format!("{:.0}%", m.confidence * 100.)
            };
            detail = format!(
                "Output {}   ·   {confidence}   ·   {detail}",
                self.plan.number(m.placement.page)
            );
        }
        let response = layer_row(ui, t, &name(&photo.path), &detail, status.blocks(), |ui| {
            ui.add_enabled_ui(idle, |ui| {
                if visibility(ui, &mut photo.state) {
                    self.dirty = true;
                }
                if glyph_button(ui, "\u{e74d}", "Remove photo from session").clicked() {
                    self.action = Some(Action::Remove(i));
                }
            });
        });
        let response =
            response.on_hover_text(format!("{}\nClick to inspect", photo.path.display()));
        if response.clicked() {
            self.action = Some(Action::Inspect(i));
        }
        response.context_menu(|ui| {
            if ui.button("Match & refine").clicked() {
                self.action = Some(Action::Inspect(i));
                ui.close();
            }
            ui.add_enabled_ui(idle, |ui| {
                let toggle = if photo.state == Visibility::Shown {
                    "Hide layer"
                } else {
                    "Show layer"
                };
                if ui.button(toggle).clicked() {
                    self.action = Some(Action::Toggle(i));
                    ui.close();
                }
                if ui.button("Remove photo…").clicked() {
                    self.action = Some(Action::Remove(i));
                    ui.close();
                }
            });
        });
    }

    pub(super) fn pages(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        let Some(book) = &self.original else {
            pulse_ui::empty(
                ui,
                t,
                "\u{e8a5}",
                "Open a PDF to review pages",
                "You can browse every page, including pages without notes.",
            );
            return;
        };
        let current = self.plan.number(self.page) - 1;
        let mut index = current;
        let count = book.pages;
        ui.add_enabled_ui(self.busy.is_none(), |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled_ui(index > 0, |ui| {
                        glyph_button(ui, "\u{e76b}", "Previous page  (PgUp)")
                    })
                    .inner
                    .clicked()
                {
                    index -= 1;
                }
                ComboBox::from_id_salt("review_page")
                    .width(145.)
                    .show_index(ui, &mut index, count, |i| {
                        format!("Page {} of {count}", i + 1)
                    });
                if ui
                    .add_enabled_ui(index + 1 < count, |ui| {
                        glyph_button(ui, "\u{e76c}", "Next page  (PgDn)")
                    })
                    .inner
                    .clicked()
                {
                    index += 1;
                }
                let shown = self
                    .existing
                    .iter()
                    .zip(&book.existing)
                    .filter(|(v, l)| l.page == self.page && **v == Visibility::Shown)
                    .count()
                    + self
                        .photos
                        .iter()
                        .filter(|p| {
                            p.state == Visibility::Shown
                                && p.result
                                    .as_ref()
                                    .is_some_and(|r| r.estimate.placement.page == self.page)
                        })
                        .count();
                ui.label(small(t, format!("{shown} shown layers")));
                if ui.button("Layers").clicked() {
                    self.tab = 1;
                }
                if ui.button("Arrange").clicked() {
                    self.plan.select(self.page);
                    self.tab = 3;
                }
                if ui.selectable_label(self.comments, "Comments").clicked() {
                    self.comments = !self.comments;
                    self.placing = None;
                }
                if ui.button("Add note").clicked() {
                    self.comments = true;
                    self.placing = Some(Pin::New);
                }
            });
        });
        ui.label(format!(
            "Output {}   ←   {}",
            current + 1,
            book.origins[self.page].label()
        ));
        if index != current {
            self.action = Some(Action::Page(self.plan.order[index]));
        }
        if self.comments {
            let (mut left, mut right) = workspace::split(ui);
            self.review_canvas(&mut left);
            self.comment_panel(&mut right);
        } else {
            self.review_canvas(ui);
        }
    }

    pub(super) fn guide(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        let topics = [
            (
                "Combine and arrange",
                "Open multiple PDFs or use Add PDFs (Ctrl+M) to append. In Arrange pages, drag a thumbnail to its new position or select it and use Ctrl+Left / Right. Double-click for Page review. Output numbers change; source names and original pages stay with their marks. Combined and reordered copies include these filenames in bookmarks and page labels.",
            ),
            (
                "Pin a comment",
                "In Page review choose Add note, click the page and type your text. Use Comments to edit or move new pins before saving. A PDF reader’s Comments panel shows saved notes. Both notes and handwriting are optional.",
            ),
            (
                "1   Photograph the paper",
                "Use one flat sheet per photo. Show all four edges against a darker surface, in even light. Drop an original PDF and JPG, PNG, WebP, BMP or TIFF photos together, or add either first.",
            ),
            (
                "2   Check the match",
                "Each photo is compared to every page, not to file order. Confidence is a similarity estimate, not a probability. Repeated layouts, blank pages and shadows need your judgment. Set the review threshold in Layers.",
            ),
            (
                "3   Correct the geometry",
                "Select Edit corners. Drag TL to the print’s top left, then TR, BR and BL clockwise. Turn the labels for sideways prints. Re-match searches all pages again. To pin a page, change PDF page and apply. Disable Refine using print for exact manual placement.",
            ),
            (
                "4   Inspect the ink",
                "Try Ink alone to spot leftover print. Raise the threshold to suppress shadows, increase print guard for doubled letters, or choose Colored ink only to reject gray marks. Apply preview after edits. Lower settings may recover pencil. Black ink over black print can be lost.",
            ),
            (
                "5   Save a copy",
                "Review flagged photos or omit them. Save as writes a new PDF with transparent stamp annotations and independent PDF layers. Some readers ignore layer visibility or custom stamp appearances. Reopen the copy here to change or remove Carbon layers, then save under another name.",
            ),
            (
                "Local processing",
                "All matching runs on your PC. No cloud OCR or handwriting recognition is used. The original file is never written. Hidden marks are still embedded, and old layers can remain in prior PDF revisions even after removal. Do not use Carbon to redact documents.",
            ),
            (
                "Shortcuts",
                "Ctrl+O  Open PDF   ·   Ctrl+I  Add photos   ·   Ctrl+S  Save as   ·   Ctrl+B  Sidebar\nPgUp / PgDn  Previous / next   ·   1–5  Preview mode   ·   H  Show / hide   ·   Enter  Apply   ·   Delete  Remove\nScroll to zoom, drag to pan and double-click to fit. Right-click a photo name in Layers for actions.",
            ),
        ];
        ScrollArea::vertical().show(ui, |ui| {
            for (title, text) in topics {
                panel(ui, t, |ui| {
                    ui.label(section(title));
                    ui.label(text);
                });
            }
        });
    }
}

fn layer_row(
    ui: &mut Ui,
    t: Palette,
    title: &str,
    detail: &str,
    warning: bool,
    actions: impl FnOnce(&mut Ui),
) -> Response {
    card(t)
        .inner_margin(7)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                let width = (ui.available_width() - 264.).max(140.);
                let response = ui
                    .allocate_ui_with_layout(vec2(width, 62.), Layout::top_down(Align::Min), |ui| {
                        item(
                            ui,
                            Palette {
                                sub: if warning { t.warning } else { t.sub },
                                ..t
                            },
                            title,
                            detail,
                            false,
                        )
                    })
                    .inner;
                actions(ui);
                response
            })
            .inner
        })
        .inner
}
