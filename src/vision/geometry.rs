use image::{Rgb, RgbImage};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

impl Point {
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    fn cross(self, b: Self, c: Self) -> f32 {
        (b.x - self.x) * (c.y - self.y) - (c.x - self.x) * (b.y - self.y)
    }
}

/// Positions in the upright photo that correspond to the displayed PDF's TL, TR, BR, BL.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Corners(pub [Point; 4]);

impl Corners {
    pub const FRAME: Self = Self([
        Point::new(0., 0.),
        Point::new(1., 0.),
        Point::new(1., 1.),
        Point::new(0., 1.),
    ]);

    pub fn turned(mut self, quarters: usize) -> Self {
        self.0.rotate_left(quarters % 4);
        self
    }

    fn area(self) -> f32 {
        let [a, b, c, d] = self.0;
        (a.cross(b, c) + a.cross(c, d)) / 2.
    }

    pub fn valid(self) -> bool {
        let p = self.0;
        self.area() > 0.02
            && (0..4).all(|i| {
                (0.0..=1.0).contains(&p[i].x)
                    && (0.0..=1.0).contains(&p[i].y)
                    && p[i].cross(p[(i + 1) % 4], p[(i + 2) % 4]) > 0.01
            })
    }
}

/// Projective map from the unit page to an arbitrary convex quadrilateral.
pub(super) struct Warp([f32; 8]);

impl Warp {
    pub fn new(corners: Corners) -> Self {
        let [a, b, c, d] = corners.0;
        let dx = a.x - b.x + c.x - d.x;
        let dy = a.y - b.y + c.y - d.y;
        let det = c.cross(b, d);
        let g = (dx * (d.y - c.y) - dy * (d.x - c.x)) / det;
        let h = (dy * (b.x - c.x) - dx * (b.y - c.y)) / det;
        Self([
            b.x - a.x + g * b.x,
            d.x - a.x + h * d.x,
            a.x,
            b.y - a.y + g * b.y,
            d.y - a.y + h * d.y,
            a.y,
            g,
            h,
        ])
    }

    pub fn at(&self, x: f32, y: f32) -> Point {
        let [a, b, c, d, e, f, g, h] = self.0;
        let z = 1. + g * x + h * y;
        Point::new((a * x + b * y + c) / z, (d * x + e * y + f) / z)
    }

    pub fn rectify(&self, src: &RgbImage, (w, h): (u32, u32)) -> RgbImage {
        let (sw, sh) = src.dimensions();
        let dx = 1. / w as f32;
        let dy = 1. / h as f32;
        RgbImage::from_fn(w, h, |x, y| {
            let p = self.at((x as f32 + 0.5) * dx, (y as f32 + 0.5) * dy);
            if !(0.0..=1.0).contains(&p.x) || !(0.0..=1.0).contains(&p.y) {
                return Rgb([255; 3]);
            }
            let sx = (p.x * sw as f32 - 0.5).max(0.);
            let sy = (p.y * sh as f32 - 0.5).max(0.);
            let (x0, y0) = (sx as u32, sy as u32);
            let (x1, y1) = ((x0 + 1).min(sw - 1), (y0 + 1).min(sh - 1));
            let (u, v) = (sx - x0 as f32, sy - y0 as f32);
            let a = src.get_pixel(x0, y0);
            let b = src.get_pixel(x1, y0);
            let c = src.get_pixel(x0, y1);
            let d = src.get_pixel(x1, y1);
            Rgb(std::array::from_fn(|i| {
                let top = a[i] as f32 * (1. - u) + b[i] as f32 * u;
                let bottom = c[i] as f32 * (1. - u) + d[i] as f32 * u;
                (top * (1. - v) + bottom * v + 0.5) as u8
            }))
        })
    }
}

pub(super) fn detect(photo: &RgbImage) -> Corners {
    let scale = (600. / photo.width().max(photo.height()) as f32).min(1.);
    let w = (photo.width() as f32 * scale) as usize;
    let h = (photo.height() as f32 * scale) as usize;
    let small = image::imageops::thumbnail(photo, w as u32, h as u32);
    let mut hist = [0usize; 256];
    let gray: Vec<_> = small
        .pixels()
        .map(|p| {
            let intensity = (p[0] as usize + 2 * p[1] as usize + p[2] as usize) / 4;
            hist[intensity] += 1;
            intensity
        })
        .collect();
    // Otsu separates a pale sheet from a darker desk; cap the cut for paper in shadow.
    let total: usize = gray.iter().sum();
    let (mut count, mut sum, mut best, mut cut, mut white) = (0, 0, 0., 0, 0);
    for (i, n) in hist.iter().enumerate() {
        count += n;
        sum += i * n;
        if count < w * h * 95 / 100 {
            white = i;
        }
        if count == 0 || count == w * h {
            continue;
        }
        let gap = sum as f64 / count as f64 - (total - sum) as f64 / (w * h - count) as f64;
        let score = (count * (w * h - count)) as f64 * gap * gap;
        if score > best {
            best = score;
            cut = i;
        }
    }
    let threshold = (cut + 5).clamp(white * 55 / 100, white * 90 / 100);
    let mut pixels: Vec<_> = gray.into_iter().map(|p| p >= threshold).collect();
    let mut sheet = Vec::new();
    let mut component = Vec::new();
    for start in 0..pixels.len() {
        if !pixels[start] {
            continue;
        }
        component.clear();
        component.push(start);
        pixels[start] = false;
        let mut next = 0;
        while next < component.len() {
            let i = component[next];
            next += 1;
            let mut add = |j| {
                if pixels[j] {
                    pixels[j] = false;
                    component.push(j);
                }
            };
            if !i.is_multiple_of(w) {
                add(i - 1);
            }
            if i % w + 1 < w {
                add(i + 1);
            }
            if i >= w {
                add(i - w);
            }
            if i + w < w * h {
                add(i + w);
            }
        }
        if component.len() > sheet.len() {
            std::mem::swap(&mut sheet, &mut component);
        }
    }
    if sheet.len() < w * h / 10 {
        return Corners::FRAME;
    }
    let mut span = vec![(w, 0); h];
    for &p in &sheet {
        let s = &mut span[p / w];
        s.0 = s.0.min(p % w);
        s.1 = s.1.max(p % w + 1);
    }

    // Reduce the convex boundary by dropping the vertex with least area loss.
    let mut boundary = Vec::new();
    for (y, (left, right)) in span.into_iter().enumerate().filter(|(_, s)| s.0 < s.1) {
        for x in [left, right] {
            for row in [y, y + 1] {
                boundary.push(Point::new(x as f32 / w as f32, row as f32 / h as f32));
            }
        }
    }
    boundary.sort_unstable_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    boundary.dedup();
    let mut hull: Vec<Point> = Vec::new();
    for _ in 0..2 {
        let base = hull.len();
        for &p in &boundary {
            while hull.len() >= base + 2
                && hull[hull.len() - 2].cross(hull[hull.len() - 1], p) <= 0.
            {
                hull.pop();
            }
            hull.push(p);
        }
        hull.pop();
        boundary.reverse();
    }
    while hull.len() > 4 {
        let n = hull.len();
        let weight = |i: usize| hull[(i + n - 1) % n].cross(hull[i], hull[(i + 1) % n]);
        let i = (0..n)
            .min_by(|a, b| weight(*a).total_cmp(&weight(*b)))
            .unwrap();
        hull.remove(i);
    }
    let Ok(quad) = <[Point; 4]>::try_from(hull) else {
        return Corners::FRAME;
    };
    let quad = Corners(quad);
    let fraction = sheet.len() as f32 / (w * h) as f32 / quad.area();
    if !quad.valid() || !(0.50..=1.08).contains(&fraction) {
        return Corners::FRAME;
    }
    let first = (0..4)
        .min_by(|&a, &b| {
            let key = |i: usize| quad.0[i].x + quad.0[i].y;
            key(a).total_cmp(&key(b))
        })
        .unwrap();
    quad.turned(first)
}
