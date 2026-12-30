use super::*;
use pulse_ui::{bold, small};

// Only this permutation changes. Photo matches, saved stamps and pins always point to
// the immutable page index in the worker's snapshot, never a shifting output position.
#[derive(Default)]
pub(super) struct Plan {
    pub order: Vec<usize>,
    pub selected: usize,
    target: usize,
    thumbnails: Vec<Option<TextureHandle>>,
}

impl Plan {
    pub fn extend(&mut self, count: usize) {
        let first = self.order.len();
        self.order.extend(first..count);
        self.thumbnails.resize(count, None);
        self.select(first);
    }

    pub fn select(&mut self, page: usize) {
        self.selected = page;
        self.target = self.number(page);
    }

    pub fn number(&self, page: usize) -> usize {
        self.order.iter().position(|&p| p == page).unwrap() + 1
    }

    pub fn reordered(&self) -> bool {
        !self.order.iter().copied().eq(0..self.order.len())
    }

    pub fn move_to(&mut self, number: usize) {
        self.order.remove(self.number(self.selected) - 1);
        self.order.insert(number - 1, self.selected);
        self.target = number;
    }
}

#[derive(Clone, Copy)]
pub(super) enum Pin {
    New,
    Move(usize),
}

impl Carbon {
    pub(super) fn arrange(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        let Some(book) = self.original.as_ref() else {
            pulse_ui::empty(
                ui,
                t,
                "\u{e8a9}",
                "Open one or more PDFs",
                "Drop files here to arrange page thumbnails. Each page keeps its source and annotations.",
            );
            return;
        };
        let plan = &mut self.plan;
        let selected = plan.selected;
        let number = plan.number(selected);
        let mut movement = None;
        ui.add_enabled_ui(self.busy.is_none(), |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui.add_enabled(number > 1, Button::new("Earlier")).on_hover_text("Ctrl+Left").clicked() {
                    movement = Some((selected, number - 1));
                }
                if ui.add_enabled(number < book.pages, Button::new("Later")).on_hover_text("Ctrl+Right").clicked() {
                    movement = Some((selected, number + 1));
                }
                ui.add(DragValue::new(&mut plan.target).range(1..=book.pages).prefix("Page "));
                if ui.add_enabled(plan.target != number, Button::new("Move here")).clicked() {
                    movement = Some((selected, plan.target));
                }
                if ui.button("Review & comment").on_hover_text("Enter").clicked() {
                    self.action = Some(Action::Page(selected));
                }
            });
            ui.label(format!("Output {number}   ←   {}", book.origins[selected].label()));
            ui.label(small(t, "Drag a source thumbnail onto its new position. Double-click to review all layers. Source filenames appear in PDF bookmarks and page labels."));
            let columns = (ui.available_width() / 165.).floor().max(1.) as usize;
            ScrollArea::vertical().id_salt("arrange").show_rows(
                ui, 210., book.pages.div_ceil(columns), |ui, rows| {
                    let width = (ui.available_width() - (columns - 1) as f32 * ui.spacing().item_spacing.x) / columns as f32;
                    for row in rows {
                        ui.horizontal(|ui| {
                            for position in row * columns..((row + 1) * columns).min(book.pages) {
                                let page = plan.order[position];
                                let (rect, response) = ui.allocate_exact_size(vec2(width, 210.), Sense::click_and_drag());
                                let origin = &book.origins[page];
                                let title = format!("Output {}   ←   {}", position + 1, origin.label());
                                response.widget_info(|| WidgetInfo::selected(WidgetType::Button, ui.is_enabled(), selected == page, &title));
                                if response.clicked() || response.drag_started() {
                                    plan.select(page);
                                }
                                if response.double_clicked() {
                                    self.action = Some(Action::Page(page));
                                }
                                response.dnd_set_drag_payload(page);
                                let hovered = response.dnd_hover_payload::<usize>().is_some();
                                if let Some(source) = response.dnd_release_payload::<usize>()
                                    && *source < book.pages && *source != page
                                {
                                    movement = Some((*source, position + 1));
                                }
                                let bg = if hovered || plan.selected == page { t.hover } else if response.hovered() { t.surface } else { t.panel };
                                let paint = ui.painter();
                                paint.rect_filled(rect, 8, bg);
                                if hovered || plan.selected == page || response.has_focus() {
                                    paint.rect_stroke(rect, 8, Stroke::new(2_f32, t.accent), StrokeKind::Inside);
                                }
                                let texture = plan.thumbnails[page].get_or_insert_with(|| {
                                    ui.ctx().load_texture("Page thumbnail", book.thumbnails[page].clone(), TextureOptions::LINEAR)
                                });
                                let size = texture.size_vec2();
                                let scale = ((width - 16.) / size.x).min(123. / size.y);
                                let image = Rect::from_center_size(pos2(rect.center().x, rect.top() + 94.), size * scale);
                                paint.image(texture.id(), image, Rect::from_min_max(Pos2::ZERO, pos2(1.,1.)), Color32::WHITE);
                                let line = |top| Rect::from_min_size(rect.min + vec2(7., top), vec2(width - 14., 22.));
                                let count = self.notes.iter().filter(|n| n.page == page).count();
                                let mut label = format!("Output {}", position + 1);
                                if count > 0 {
                                    label.push_str(&format!("  ·  {count} notes"));
                                }
                                pulse_ui::text(ui, line(5.), &label, bold(14.), t.accent, Align::Center);
                                pulse_ui::text(ui, line(160.), &origin.file, bold(13.), t.ink, Align::Center);
                                pulse_ui::text(ui, line(182.), &format!("Source {}  ·  p. {}", origin.source, origin.page),
                                    FontId::proportional(13.), t.sub, Align::Center);
                                response.on_hover_text(title).on_hover_cursor(CursorIcon::Grab);
                            }
                        });
                    }
                },
            );
        });
        if let Some((page, target)) = movement {
            plan.select(page);
            plan.move_to(target);
            self.dirty = true;
        }
    }

    pub(super) fn comment_panel(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        ScrollArea::vertical().id_salt(("pins", self.page)).show(ui, |ui| {
            pulse_ui::panel(ui, t, |ui| {
                ui.label(pulse_ui::section("New comments"));
                ui.label(small(t, "These pins become PDF comments. Read saved text in a PDF viewer’s Comments panel."));
                ui.add_enabled_ui(self.busy.is_none(), |ui| {
                    if self.placing.is_some() {
                        ui.label("Click the page to place the pin.");
                        if ui.button("Cancel pin (Esc)").clicked() {
                            self.placing = None;
                        }
                    } else if ui.button("Place a pin").clicked() {
                        self.placing = Some(Pin::New);
                    }
                    for (index, note) in self.notes.iter_mut().enumerate().filter(|(_, n)| n.page == self.page) {
                        ui.push_id(index, |ui| {
                            ui.separator();
                            ui.horizontal(|ui| {
                                ui.label(format!("Pin {}", index + 1));
                                if ui.small_button("Move").clicked() {
                                    self.placing = Some(Pin::Move(index));
                                }
                                if ui.small_button("Remove…").clicked() {
                                    self.confirm = Some(Confirm::RemoveNote(index));
                                }
                            });
                            let edit = ui.add(TextEdit::multiline(&mut note.text)
                                .hint_text("Write a comment…").char_limit(4000).desired_rows(3)
                                .desired_width(ui.available_width()));
                            if self.focus_pin == Some(index) && self.busy.is_none() {
                                edit.request_focus();
                                edit.scroll_to_me(Some(Align::Center));
                                self.focus_pin = None;
                            }
                            self.dirty |= edit.changed();
                            if note.text.trim().is_empty() {
                                ui.colored_label(t.warning, "Enter text or remove this pin.");
                            }
                        });
                    }
                });
            });
        });
    }

    pub(super) fn review_canvas(&mut self, ui: &mut Ui) {
        self.review.controls(ui, false);
        let images = self.composite(self.page, self.original.as_ref().unwrap().page.clone());
        let Some((response, rect)) = self.review.show(ui, self.shell.t, images, None) else {
            return;
        };
        if self.busy.is_none() && self.placing.is_some() && response.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
            if response.clicked()
                && let Some(point) = response
                    .interact_pointer_pos()
                    .filter(|&p| rect.contains(p))
            {
                let pos = (point - rect.min) / rect.size();
                match self.placing.take().unwrap() {
                    Pin::New => {
                        self.focus_pin = Some(self.notes.len());
                        self.notes.push(Note {
                            page: self.page,
                            x: pos.x,
                            y: pos.y,
                            text: String::new(),
                        });
                    }
                    Pin::Move(i) => {
                        self.notes[i].x = pos.x;
                        self.notes[i].y = pos.y;
                    }
                }
                self.dirty = true;
            }
        }
        let paint = ui.painter_at(response.rect);
        for (i, pin) in self
            .notes
            .iter()
            .enumerate()
            .filter(|(_, n)| n.page == self.page)
        {
            let point = rect.min + rect.size() * vec2(pin.x, pin.y);
            let marker = Rect::from_center_size(point, vec2(24., 22.));
            paint.rect_filled(marker, 4, Color32::from_rgb(255, 214, 61));
            paint.rect_stroke(
                marker,
                4,
                Stroke::new(1_f32, Color32::BLACK),
                StrokeKind::Inside,
            );
            paint.text(
                point,
                Align2::CENTER_CENTER,
                i + 1,
                bold(12.),
                Color32::BLACK,
            );
            if response.hover_pos().is_some_and(|p| marker.contains(p)) {
                response.clone().on_hover_text(&pin.text);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moving_and_appending_never_changes_a_pin_or_photo_target() {
        let mut plan = Plan::default();
        plan.extend(3);
        plan.select(0);
        plan.move_to(3);
        plan.extend(5);
        assert_eq!(plan.order, [1, 2, 0, 3, 4]);
        plan.move_to(2);
        assert_eq!(plan.number(0), 4);
        assert_eq!(plan.order, [1, 3, 2, 0, 4]);
    }
}
