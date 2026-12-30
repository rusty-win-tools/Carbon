use carbon::{Corners, Point};
use pulse_ui::{Palette, bold, egui::*, glyph_button};
use std::sync::Arc;

#[derive(Clone, Copy, Default, PartialEq)]
pub enum View {
    #[default]
    Overlay,
    Ink,
    Original,
    Aligned,
    Corners,
}

impl View {
    pub const ALL: [Self; 5] = [
        Self::Overlay,
        Self::Ink,
        Self::Original,
        Self::Aligned,
        Self::Corners,
    ];
    fn name(self) -> &'static str {
        match self {
            Self::Overlay => "Overlay",
            Self::Ink => "Ink alone",
            Self::Original => "Original PDF",
            Self::Aligned => "Aligned print",
            Self::Corners => "Edit corners",
        }
    }
}

pub struct Canvas {
    pub view: View,
    zoom: f32,
    pan: Vec2,
    dragging: Option<usize>,
    textures: Vec<(Arc<ColorImage>, TextureHandle)>,
}

impl Default for Canvas {
    fn default() -> Self {
        Self {
            view: View::Overlay,
            zoom: 1.,
            pan: Vec2::ZERO,
            dragging: None,
            textures: Vec::new(),
        }
    }
}

impl Canvas {
    pub fn fit(&mut self) {
        self.zoom = 1.;
        self.pan = Vec2::ZERO;
        self.dragging = None;
    }

    pub fn set(&mut self, view: View) {
        if (self.view == View::Corners) != (view == View::Corners) {
            self.fit();
        }
        self.view = view;
    }

    fn scale(&mut self, factor: f32, anchor: Vec2) {
        let zoom = (self.zoom * factor).clamp(1., 8.);
        self.pan = (self.pan - anchor) * (zoom / self.zoom) + anchor;
        self.zoom = zoom;
    }

    pub fn controls(&mut self, ui: &mut Ui, choose: bool) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 5.;
            if choose {
                ComboBox::from_id_salt("preview_kind")
                    .width(140.)
                    .selected_text(self.view.name())
                    .show_ui(ui, |ui| {
                        for (i, kind) in View::ALL.into_iter().enumerate() {
                            if ui
                                .selectable_label(
                                    self.view == kind,
                                    format!("{}   {}", i + 1, kind.name()),
                                )
                                .clicked()
                            {
                                self.set(kind);
                            }
                        }
                    });
            } else {
                ui.label("Page preview");
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if glyph_button(ui, "\u{e8a3}", "Fit page  (double-click)").clicked() {
                    self.fit();
                }
                if glyph_button(ui, "\u{e710}", "Zoom in").clicked() {
                    self.scale(1.3, Vec2::ZERO);
                }
                ui.label(format!("{:.0}%", 100. * self.zoom));
                if glyph_button(ui, "\u{e738}", "Zoom out").clicked() {
                    self.scale(1. / 1.3, Vec2::ZERO);
                }
            });
        });
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        t: Palette,
        images: Vec<Arc<ColorImage>>,
        mut corners: Option<&mut Corners>,
    ) -> Option<(Response, Rect)> {
        let size = ui.available_size().max(vec2(1., 1.));
        let (response, paint) = ui.allocate_painter(size, Sense::click_and_drag());
        let bounds = response.rect;
        paint.rect_filled(bounds, 10, t.surface);
        let main = images.first()?;
        let raw = vec2(main.size[0] as f32, main.size[1] as f32);
        let frame = bounds.shrink(if corners.is_some() { 20. } else { 9. });
        let fit = (frame.width() / raw.x)
            .min(frame.height() / raw.y)
            .max(0.01);
        if response.double_clicked() {
            self.fit();
        }
        if response.hovered()
            && let Some(cursor) = response.hover_pos()
        {
            let wheel = ui.input(|i| i.smooth_scroll_delta.y);
            if wheel.abs() > 0.01 {
                self.scale((wheel / 300.).exp(), cursor - bounds.center());
            }
        }
        let display = raw * (fit * self.zoom);
        let mut rect = Rect::from_center_size(bounds.center() + self.pan, display);
        let at = |p: Point| rect.min + vec2(p.x, p.y) * display;
        let nearest = |pos: Pos2| {
            corners
                .as_deref()?
                .0
                .iter()
                .position(|&p| at(p).distance(pos) < 23.)
        };
        let handle = response.hover_pos().and_then(nearest);
        if response.drag_started() {
            self.dragging = ui.input(|i| i.pointer.press_origin()).and_then(nearest);
        }
        if response.drag_stopped() {
            self.dragging = None;
        }
        if response.dragged() {
            if let (Some(points), Some(index), Some(pos)) = (
                corners.as_deref_mut(),
                self.dragging,
                response.interact_pointer_pos(),
            ) {
                let relative = (pos - rect.min) / display;
                points.0[index] = Point::new(relative.x.clamp(0., 1.), relative.y.clamp(0., 1.));
            } else {
                self.pan += response.drag_delta();
            }
        }
        let limit = ((display - frame.size()) * 0.5).max(Vec2::ZERO);
        self.pan = self.pan.clamp(-limit, limit);
        rect = Rect::from_center_size(bounds.center() + self.pan, display);
        if response.dragged() {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        } else if response.hovered() && (handle.is_some() || self.zoom > 1.) {
            ui.ctx().set_cursor_icon(CursorIcon::Grab);
        }
        if response.secondary_clicked() {
            self.fit();
        }

        paint.rect_filled(rect, 0, Color32::WHITE);
        self.textures
            .retain(|(loaded, _)| images.iter().any(|img| Arc::ptr_eq(loaded, img)));
        for image in images {
            let id = if let Some((_, texture)) = self
                .textures
                .iter()
                .find(|(img, _)| Arc::ptr_eq(img, &image))
            {
                texture.id()
            } else {
                let texture =
                    ui.ctx()
                        .load_texture("carbon-preview", image.clone(), TextureOptions::LINEAR);
                let id = texture.id();
                self.textures.push((image, texture));
                id
            };
            paint.image(
                id,
                rect,
                Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                Color32::WHITE,
            );
        }
        if let Some(points) = corners {
            let positions = points.0.map(|p| rect.min + vec2(p.x, p.y) * rect.size());
            let color = if points.valid() { t.accent } else { t.danger };
            for (i, &point) in positions.iter().enumerate() {
                let edge = [point, positions[(i + 1) % 4]];
                paint.line_segment(edge, Stroke::new(4_f32, t.contrast));
                paint.line_segment(edge, Stroke::new(2_f32, color));
            }
            for (i, &point) in positions.iter().enumerate() {
                let active = handle == Some(i) || self.dragging == Some(i);
                let radius = if active { 17. } else { 14. };
                paint.circle(point, radius, color, Stroke::new(2_f32, t.contrast));
                paint.text(
                    point,
                    Align2::CENTER_CENTER,
                    ["TL", "TR", "BR", "BL"][i],
                    bold(13.),
                    t.contrast,
                );
            }
        }
        Some((response, rect))
    }
}
