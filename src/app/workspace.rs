use super::*;
use pulse_ui::{Palette, badge, bold, card, glyph_button, panel, primary, section, small};
use std::sync::Arc;

pub(super) fn visibility(ui: &mut Ui, value: &mut Visibility) -> bool {
    let before = *value;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.;
        ui.selectable_value(value, Visibility::Shown, "Show")
            .on_hover_text("Show this layer in the copy");
        ui.selectable_value(value, Visibility::Hidden, "Hide")
            .on_hover_text("Save in the PDF, off by default in layer-aware readers");
        ui.selectable_value(value, Visibility::Omit, "Omit")
            .on_hover_text("Leave this layer out of the active annotations");
    });
    *value != before
}

pub(super) fn split(ui: &mut Ui) -> (Ui, Ui) {
    let (bounds, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
    let side = (bounds.width() * 0.34).clamp(266., 325.);
    let mut preview = bounds;
    preview.max.x -= side + 12.;
    let mut editor = bounds;
    editor.min.x = editor.max.x - side;
    let mut make = |id, rect| {
        let mut child = ui.new_child(UiBuilder::new().id_salt(id).max_rect(rect));
        child.set_clip_rect(rect.intersect(ui.clip_rect()));
        child
    };
    (make("paper", preview), make("controls", editor))
}

impl Carbon {
    pub(super) fn toolbar(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        let idle = self.busy.is_none();
        let title = [
            "Match & refine",
            "Layers",
            "Page review",
            "Arrange pages",
            "Guide",
        ][self.tab];
        if self.tab != 0 || self.original.is_some() || !self.photos.is_empty() {
            pulse_ui::header(ui, title, |ui| {
                let reason = self.save_blocker();
                ui.add_enabled_ui(idle && reason.is_none(), |ui| {
                    if primary(ui, t, "Save as…")
                        .on_hover_text("Save a new PDF  (Ctrl+S)")
                        .on_disabled_hover_text(reason.unwrap_or_default())
                        .clicked()
                    {
                        self.action = Some(Action::Save);
                    }
                });
                ui.add_enabled_ui(idle, |ui| {
                    if ui
                        .button("Add photos")
                        .on_hover_text("Choose printouts  (Ctrl+I)")
                        .clicked()
                    {
                        self.action = Some(Action::ChoosePhotos);
                    }
                    if ui
                        .button("Open PDFs")
                        .on_hover_text("Start a new session  (Ctrl+O)")
                        .clicked()
                    {
                        self.action = Some(Action::ChoosePdf);
                    }
                    if self.original.is_some()
                        && ui
                            .button("Add PDFs")
                            .on_hover_text("Append without losing edits  (Ctrl+M)")
                            .clicked()
                    {
                        self.action = Some(Action::Append);
                    }
                });
            });
        }
        if let Some(book) = &self.original {
            ui.horizontal(|ui| {
                let issues = self
                    .photos
                    .iter()
                    .filter(|p| p.status(self.cutoff).blocks())
                    .count();
                if issues > 0 {
                    if ui
                        .small_button(RichText::new(format!("{issues} to check")).color(t.warning))
                        .clicked()
                    {
                        let i = self
                            .photos
                            .iter()
                            .position(|p| p.status(self.cutoff).blocks())
                            .unwrap();
                        self.action = Some(Action::Inspect(i));
                    }
                } else {
                    let count = self
                        .photos
                        .iter()
                        .filter(|p| p.state != Visibility::Omit)
                        .count()
                        + self
                            .existing
                            .iter()
                            .filter(|&&v| v != Visibility::Omit)
                            .count();
                    badge(ui, t, &format!("{count} layers"));
                }
                ui.label(small(t, format!("{} pages", book.pages)));
                let title = if book.combined {
                    format!(
                        "Combined from {} sources",
                        book.origins.iter().map(|o| o.source).max().unwrap_or(1)
                    )
                } else {
                    name(&book.path)
                };
                ui.add(Label::new(small(t, title)).truncate())
                    .on_hover_text(book.path.display().to_string());
            });
        }
        if let Some(work) = &self.busy {
            ui.horizontal(|ui| {
                ui.spinner();
                if !matches!(work, Work::Save | Work::Page(_))
                    && ui.small_button("Cancel").clicked()
                {
                    self.paused = true;
                    self.worker.cancel();
                }
                let prefix = match work {
                    Work::Photo(i) => format!("Photo {} of {}   ·   ", i + 1, self.photos.len()),
                    Work::Page(i) => format!("Page {}   ·   ", i + 1),
                    _ => String::new(),
                };
                ui.add(Label::new(format!("{prefix}{}", self.progress.0)).truncate());
            });
            pulse_ui::meter(ui, t, self.progress.1, t.accent);
        } else if self.paused
            && self
                .photos
                .iter()
                .any(|p| p.status(self.cutoff) == Status::Queued)
            && ui.button("Resume matching").clicked()
        {
            self.paused = false;
        }
        if let Some(message) = &self.error {
            let dismiss = ui
                .horizontal(|ui| {
                    let dismiss = ui.small_button("Dismiss").clicked();
                    ui.add(Label::new(RichText::new(message).color(t.danger)).truncate())
                        .on_hover_text(message);
                    dismiss
                })
                .inner;
            if dismiss {
                self.error = None;
            }
        }
    }

    fn welcome(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        let waiting = !self.photos.is_empty();
        ScrollArea::vertical().show(ui, |ui| {
            let pad = ((ui.available_height() - 320.) / 2.).clamp(14., 140.);
            card(t).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.vertical_centered(|ui| {
                    ui.add_space(if waiting { 8. } else { pad });
                    let (rect, _) = ui.allocate_exact_size(vec2(100., 95.), Sense::hover());
                    let painter = ui.painter();
                    let sheet = Rect::from_min_size(rect.min + vec2(13., 10.), vec2(64., 78.));
                    painter.rect_filled(sheet.translate(vec2(9., -8.)), 8, t.hover);
                    painter.rect_filled(sheet, 8, t.surface);
                    painter.rect_stroke(
                        sheet,
                        8,
                        Stroke::new(1.5_f32, t.accent),
                        StrokeKind::Inside,
                    );
                    for (i, x) in [50., 39., 48.].into_iter().enumerate() {
                        let y = 17. + i as f32 * 9.;
                        painter.line_segment(
                            [sheet.min + vec2(11., y), sheet.min + vec2(x, y)],
                            Stroke::new(2_f32, t.sub),
                        );
                    }
                    painter.add(Shape::line(
                        [
                            (11., 58.),
                            (20., 49.),
                            (19., 62.),
                            (35., 48.),
                            (32., 59.),
                            (53., 52.),
                        ]
                        .map(|(x, y)| sheet.min + vec2(x, y))
                        .to_vec(),
                        Stroke::new(2.5_f32, t.accent),
                    ));
                    ui.heading(if waiting {
                        "Choose the original PDF"
                    } else {
                        "Arrange PDFs and bring back paper notes"
                    });
                    ui.label(small(
                        t,
                        if waiting {
                            format!(
                                "{} photos queued. Carbon will match them when the PDF opens.",
                                self.photos.len()
                            )
                        } else {
                            "Drop one or more PDFs here. Include printout photos to match handwritten notes."
                                .into()
                        },
                    ));
                    ui.add_space(8.);
                    ui.add_enabled_ui(self.busy.is_none(), |ui| {
                        ui.vertical_centered(|ui| {
                            if primary(ui, t, "Open PDFs").clicked() {
                                self.action = Some(Action::ChoosePdf);
                            }
                            if ui.button("Add photos first").clicked() {
                                self.action = Some(Action::ChoosePhotos);
                            }
                        });
                    });
                    ui.add_space(8.);
                    ui.label(small(
                        t,
                        "JPG, PNG, WebP, BMP or TIFF   ·   Processed on this PC",
                    ));
                    ui.add_space(if waiting { 8. } else { pad });
                });
            });
            if waiting {
                for (i, shot) in self.photos.iter().enumerate() {
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(self.busy.is_none(), Button::new("Remove"))
                            .clicked()
                        {
                            self.action = Some(Action::Remove(i));
                        }
                        ui.add(Label::new(name(&shot.path)).truncate());
                    });
                }
            }
        });
    }

    pub(super) fn workspace(&mut self, ui: &mut Ui) {
        if self.original.is_none() {
            self.welcome(ui);
            return;
        }
        let t = self.shell.t;
        let (mut left, mut right) = split(ui);
        if self.photos.is_empty() {
            self.review.controls(&mut left, false);
            self.review.show(
                &mut left,
                t,
                vec![self.original.as_ref().unwrap().page.clone()],
                None,
            );
            ScrollArea::vertical().show(&mut right, |ui| {
                panel(ui, t, |ui| {
                    ui.label(section("Document ready"));
                    ui.label(format!(
                        "Page {} of {}",
                        self.plan.number(self.page),
                        self.original.as_ref().unwrap().pages
                    ));
                    ui.label(small(
                        t,
                        self.original.as_ref().unwrap().origins[self.page].label(),
                    ));
                    if ui.button("Review & comment").clicked() {
                        self.tab = 2;
                    }
                    if ui.button("Arrange pages").clicked() {
                        self.plan.select(self.page);
                        self.tab = 3;
                    }
                    ui.separator();
                    ui.label("Drop photos in any order. Keep all four paper edges visible.");
                    if ui
                        .add_enabled_ui(self.busy.is_none(), |ui| primary(ui, t, "Add photos"))
                        .inner
                        .clicked()
                    {
                        self.action = Some(Action::ChoosePhotos);
                    }
                    if !self.existing.is_empty() && ui.button("Manage saved layers").clicked() {
                        self.tab = 1;
                    }
                });
            });
            return;
        }
        let pages = self.original.as_ref().unwrap().pages;
        self.preview(&mut left);
        ScrollArea::vertical()
            .id_salt("refine")
            .auto_shrink([false, true])
            .show(&mut right, |ui| {
                card(t).inner_margin(12).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 7.;
                    self.picker(ui);
                    ui.separator();
                    ui.add_enabled_ui(self.busy.is_none(), |ui| self.inspector(ui, pages));
                });
            });
    }

    pub(super) fn composite(&self, page: usize, base: Arc<ColorImage>) -> Vec<Arc<ColorImage>> {
        let mut stack = vec![base];
        for shot in &self.photos {
            if shot.state == Visibility::Shown
                && let Some(r) = &shot.result
                && r.estimate.placement.page == page
            {
                stack.push(r.mask.clone());
            }
        }
        stack
    }

    fn preview(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        let shot = &self.photos[self.selected];
        let Some(result) = &shot.result else {
            let (title, text) = if let Some(err) = &shot.failure {
                ("Photo could not be read", err.as_str())
            } else {
                (
                    "Waiting for a match",
                    "Carbon will compare the print with every indexed page.",
                )
            };
            pulse_ui::empty(ui, t, "\u{e8b9}", title, text);
            return;
        };
        self.canvas.controls(ui, true);
        let page = result.estimate.placement.page;
        let edited = shot.edited();
        let note = match self.canvas.view {
            View::Corners => {
                "Drag each label to its paper corner. TL marks the start of the printed page."
            }
            _ if edited => "Unapplied changes • this preview still shows the last result.",
            View::Overlay if shot.state != Visibility::Shown => {
                "This layer is not shown. Choose Ink alone to inspect it."
            }
            View::Overlay => "All shown layers on this page • scroll to zoom, drag to pan",
            View::Original => "The original PDF without new notes",
            View::Aligned => "The corrected photo, before print subtraction",
            View::Ink => "Only this photo’s extracted marks, shown on white",
        };
        let origin = self.original.as_ref().unwrap().origins[page].label();
        let detail = format!(
            "Output {}   ·   {origin}   ·   {note}",
            self.plan.number(page)
        );
        ui.add(Label::new(small(t, &detail)).truncate())
            .on_hover_text(detail);
        let images = match self.canvas.view {
            View::Overlay => self.composite(page, result.original.clone()),
            View::Original => vec![result.original.clone()],
            View::Ink => vec![result.mask.clone()],
            View::Aligned => vec![result.aligned.clone()],
            View::Corners => vec![result.photo.clone()],
        };
        let corners = (self.canvas.view == View::Corners && self.busy.is_none())
            .then_some(&mut self.photos[self.selected].place.corners);
        self.canvas.show(ui, t, images, corners);
    }

    fn picker(&mut self, ui: &mut Ui) {
        let i = self.selected;
        let t = self.shell.t;
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("Photo {} / {}", i + 1, self.photos.len())).font(bold(16.)),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled_ui(i + 1 < self.photos.len(), |ui| {
                        glyph_button(ui, "\u{e76c}", "Next photo  (PgDn)")
                    })
                    .inner
                    .clicked()
                {
                    self.action = Some(Action::Inspect(i + 1));
                }
                if ui
                    .add_enabled_ui(i > 0, |ui| {
                        glyph_button(ui, "\u{e76b}", "Previous photo  (PgUp)")
                    })
                    .inner
                    .clicked()
                {
                    self.action = Some(Action::Inspect(i - 1));
                }
            });
        });
        ComboBox::from_id_salt("photo")
            .width(ui.available_width())
            .truncate()
            .selected_text(name(&self.photos[i].path))
            .show_ui(ui, |ui| {
                for (index, photo) in self.photos.iter().enumerate() {
                    let status = photo.status(self.cutoff);
                    let text = format!("{}   ·   {}", index + 1, name(&photo.path));
                    let color = if status.blocks() { t.warning } else { t.ink };
                    if ui
                        .selectable_label(index == i, RichText::new(text).color(color))
                        .clicked()
                    {
                        self.action = Some(Action::Inspect(index));
                    }
                }
            })
            .response
            .on_hover_text(self.photos[i].path.display().to_string());
    }

    fn inspector(&mut self, ui: &mut Ui, pages: usize) {
        let t = self.shell.t;
        let i = self.selected;
        let photo = &mut self.photos[i];
        let status = photo.status(self.cutoff);
        ui.horizontal(|ui| {
            if let Some(r) = &photo.result {
                let caption = if r.estimate.manual {
                    "Manual".to_owned()
                } else {
                    format!("{:.0}% match", r.estimate.confidence * 100.)
                };
                badge(ui, t, &caption);
            }
            let color = if status.blocks() { t.warning } else { t.sub };
            ui.label(RichText::new(status.text()).color(color));
        });
        if visibility(ui, &mut photo.state) {
            self.dirty = true;
        }
        let Some(r) = &photo.result else {
            if photo.failure.is_some() && ui.button("Retry photo").clicked() {
                self.action = Some(Action::Process(i, Search::Automatic));
            }
            if ui.button("Remove photo…").clicked() {
                self.action = Some(Action::Remove(i));
            }
            return;
        };
        if status == Status::NoInk {
            ui.label(RichText::new("Lower the threshold or omit this photo.").color(t.warning));
        }
        if r.ink.coverage() > 0.055 {
            ui.label(RichText::new("A lot of print may remain. Check Ink alone.").color(t.warning));
        }
        if photo.needs_review(self.cutoff)
            && !photo.edited()
            && r.ink.coverage() > 0.
            && photo.state != Visibility::Omit
        {
            ui.checkbox(&mut photo.checked, "I checked this layer");
        }
        if photo.edited() {
            let valid = photo.place.corners.valid();
            let search = photo.search();
            ui.horizontal(|ui| {
                if ui
                    .add_enabled_ui(valid, |ui| primary(ui, t, "Apply preview"))
                    .inner
                    .clicked()
                {
                    self.action = Some(Action::Process(i, search));
                }
                if ui.button("Undo").clicked() {
                    photo.place = r.estimate.placement;
                    photo.options = r.options;
                }
            });
            if !valid {
                ui.colored_label(t.danger, "Corners must be distinct and clockwise.");
            }
        }
        ui.separator();
        ui.horizontal(|ui| {
            ui.label("PDF page");
            let mut number = self.plan.number(photo.place.page);
            ui.add(DragValue::new(&mut number).range(1..=pages).speed(0.15));
            photo.place.page = self.plan.order[number - 1];
            ui.label(small(t, format!("of {pages}")));
        });
        let origin = self.original.as_ref().unwrap().origins[photo.place.page].label();
        ui.add(Label::new(small(t, &origin)).truncate())
            .on_hover_text(origin);
        if let Some(second) = r.estimate.alternative
            && ui
                .small_button(format!("Try second match: p. {}", self.plan.number(second)))
                .clicked()
        {
            photo.place.page = second;
        }
        ui.checkbox(&mut photo.place.auto_align, "Refine using print")
            .on_hover_text("Match printer margins and scale. Turn off for exact manual corners.");
        ui.horizontal(|ui| {
            if ui
                .selectable_label(self.canvas.view == View::Corners, "Edit corners")
                .clicked()
            {
                self.canvas.set(if self.canvas.view == View::Corners {
                    View::Overlay
                } else {
                    View::Corners
                });
            }
            if ui
                .button("Auto")
                .on_hover_text("Detect the paper and match the page again")
                .clicked()
            {
                self.action = Some(Action::Process(i, Search::Automatic));
            }
        });
        if self.canvas.view == View::Corners {
            ui.label(small(
                t,
                "Put TL at the print’s top left, then TR, BR and BL clockwise.",
            ));
            ui.horizontal(|ui| {
                if ui.button("Turn left").clicked() {
                    photo.place.corners = photo.place.corners.turned(1);
                }
                if ui.button("Turn right").clicked() {
                    photo.place.corners = photo.place.corners.turned(3);
                }
            });
            ui.horizontal(|ui| {
                if ui.button("Full frame").clicked() {
                    photo.place.corners = Corners::FRAME;
                }
                if ui
                    .add_enabled(photo.place.corners.valid(), Button::new("Re-match"))
                    .on_hover_text("Match all pages using these corners")
                    .clicked()
                {
                    self.action = Some(Action::Process(
                        i,
                        Search::MatchCorners(photo.place.corners),
                    ));
                }
            });
        }
        ui.separator();
        ui.label(
            RichText::new(format!("Ink   ·   {:.2}% of page", 100. * r.ink.coverage()))
                .font(bold(15.)),
        );
        ui.spacing_mut().slider_width = (ui.available_width() - 80.).max(100.);
        ui.label(small(t, "Threshold • higher removes faint marks"));
        ui.add(Slider::new(&mut photo.options.threshold, 10..=220));
        ui.label(small(t, "Print guard • ignore near printed edges"));
        ui.add(Slider::new(&mut photo.options.print_guard, 0..=9).suffix(" px"));
        ui.checkbox(&mut photo.options.color_only, "Colored ink only");
        ui.collapsing("Review threshold", |ui| confidence(ui, t, &mut self.cutoff));
        if ui
            .small_button(RichText::new("Remove photo…").color(t.danger))
            .clicked()
        {
            self.action = Some(Action::Remove(i));
        }
    }
}

pub(super) fn confidence(ui: &mut Ui, t: Palette, cutoff: &mut u8) {
    ui.label(small(
        t,
        "Check matches below this confidence before saving.",
    ));
    ui.add(Slider::new(cutoff, 0..=100).suffix("%"));
}
