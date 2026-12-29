use image::{RgbImage, Rgba, RgbaImage};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InkOptions {
    pub threshold: u8,
    pub print_guard: u8,
    pub color_only: bool,
}

impl Default for InkOptions {
    fn default() -> Self {
        Self {
            threshold: 52,
            print_guard: 3,
            color_only: false,
        }
    }
}

// A high percentile per tile estimates the local paper color without treating
// text as shadow. Interpolation avoids seams across the corrected photograph.
pub(super) fn white_balance(photo: &mut RgbImage) {
    let (w, h) = photo.dimensions();
    let side = (w.max(h) / 24).max(12);
    let (cols, rows) = (w.div_ceil(side), h.div_ceil(side));
    let mut tiles = vec![[0.; 3]; (cols * rows) as usize];
    for y in 0..rows {
        for x in 0..cols {
            let mut hist = [[0u32; 64]; 3];
            let mut count = 0;
            for j in (y * side..((y + 1) * side).min(h)).step_by(2) {
                for i in (x * side..((x + 1) * side).min(w)).step_by(2) {
                    let p = photo.get_pixel(i, j);
                    for k in 0..3 {
                        hist[k][p[k] as usize / 4] += 1;
                    }
                    count += 1;
                }
            }
            tiles[(y * cols + x) as usize] = hist.map(|values| {
                let mut top = 0;
                for (i, n) in values.into_iter().enumerate().rev() {
                    top += n;
                    if top * 8 > count {
                        return (4 * i + 3).max(112) as f32;
                    }
                }
                255.
            });
        }
    }
    let axis = |pos, len: f32| {
        let value = ((pos as f32 + 0.5) / side as f32 - 0.5).clamp(0., len - 1.);
        (value as usize, value.ceil() as usize, value.fract())
    };
    let columns: Vec<_> = (0..w).map(|i| axis(i, cols as f32)).collect();
    for (j, row) in photo.rows_mut().enumerate() {
        let (y0, y1, v) = axis(j as u32, rows as f32);
        for (p, &(x0, x1, u)) in row.zip(&columns) {
            for k in 0..3 {
                let value = |y: usize| {
                    let i = y * cols as usize;
                    tiles[i + x0][k] * (1. - u) + tiles[i + x1][k] * u
                };
                let paper = value(y0) * (1. - v) + value(y1) * v;
                p[k] = (255. * p[k] as f32 / paper + 0.5) as u8;
            }
        }
    }
}

fn color([r, g, b]: [u8; 3]) -> [u8; 2] {
    let min = r.min(g).min(b);
    [255 - min, r.max(g).max(b) - min]
}

fn print_mask(pdf: &RgbImage, radius: usize) -> Vec<[u8; 2]> {
    let (w, h) = (pdf.width() as usize, pdf.height() as usize);
    let mut mask: Vec<_> = pdf.pixels().map(|p| color(p.0)).collect();
    if radius == 0 {
        return mask;
    }
    let merge = |a: [u8; 2], b: &[u8; 2]| [a[0].max(b[0]), a[1].max(b[1])];
    let mut line = vec![[0; 2]; w];
    for row in mask.chunks_exact_mut(w) {
        line.copy_from_slice(row);
        for (x, value) in row.iter_mut().enumerate() {
            let range = x.saturating_sub(radius)..(x + radius + 1).min(w);
            *value = line[range].iter().fold([0; 2], merge);
        }
    }
    let mut result = vec![[0; 2]; w * h];
    for (y, row) in result.chunks_exact_mut(w).enumerate() {
        for j in y.saturating_sub(radius)..(y + radius + 1).min(h) {
            for (out, p) in row.iter_mut().zip(&mask[j * w..]) {
                *out = merge(*out, p);
            }
        }
    }
    result
}

pub(super) fn extract(pdf: &RgbImage, aligned: &RgbImage, opt: InkOptions) -> RgbaImage {
    let (w, h) = pdf.dimensions();
    let print = print_mask(pdf, opt.print_guard as usize);
    let border = (w.max(h) / 200).max(2);
    let mut ink = RgbaImage::new(w, h);
    for (x, y, p) in aligned.enumerate_pixels() {
        if x < border || y < border || x >= w - border || y >= h - border {
            continue;
        }
        let [dark, chroma] = color(p.0);
        let [printed, tint] = print[(y * w + x) as usize];
        let added_color = chroma.saturating_sub(tint).saturating_sub(12);
        let mut strength = added_color;
        if !opt.color_only {
            strength = strength.max(dark.saturating_sub(printed));
        }
        if strength <= opt.threshold {
            continue;
        }
        // Unmix from white. A semi-transparent black pen edge should not
        // introduce a second white background over the original page.
        let rgb =
            p.0.map(|v| ((v - (255 - dark)) as u16 * 255 / dark as u16) as u8);
        let opacity = (dark as u16 * (strength - opt.threshold).min(24) as u16 / 24) as u8;
        ink.put_pixel(x, y, Rgba([rgb[0], rgb[1], rgb[2], opacity]));
    }
    // Reject isolated specks without eroding the center line of a thin stroke.
    let data = ink.as_mut();
    let stride = w as usize * 4;
    let mut noisy = Vec::new();
    for i in (stride + 4..data.len() - stride - 4).step_by(4) {
        if data[i + 3] == 0 {
            continue;
        }
        let mut neighbors = 0;
        for j in [i - stride, i, i + stride] {
            for k in [j - 4, j, j + 4] {
                neighbors += usize::from(data[k + 3] != 0);
            }
        }
        if neighbors < 3 {
            noisy.push(i);
        }
    }
    for i in noisy {
        data[i..i + 4].fill(0);
    }
    ink
}
