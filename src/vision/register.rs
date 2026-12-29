use super::{Corners, Point, geometry::Warp, ink::white_balance};
use image::RgbImage;

const SIDE: usize = 192;

struct Plane {
    w: usize,
    h: usize,
    data: Vec<f32>,
}

impl Plane {
    fn new(image: &RgbImage) -> Self {
        let data = image
            .pixels()
            .map(|p| {
                let [r, g, b] = p.0.map(u16::from);
                // Give neutral print more influence than colored marks.
                let luma = (r + 2 * g + b + 2 * r.max(g).max(b)) / 6;
                242u16.saturating_sub(luma) as f32 / 242.
            })
            .collect();
        Self {
            w: image.width() as usize,
            h: image.height() as usize,
            data,
        }
    }

    fn sample(&self, p: Point) -> f32 {
        let x = p.x * self.w as f32 - 0.5;
        let y = p.y * self.h as f32 - 0.5;
        if x < 0. || y < 0. || x > (self.w - 1) as f32 || y > (self.h - 1) as f32 {
            return 0.;
        }
        let i = x as usize + y as usize * self.w;
        let u = x.fract();
        let v = y.fract();
        if x as usize + 1 == self.w || y as usize + 1 == self.h {
            return self.data[i];
        }
        let pair = |j: usize| self.data[j] * (1. - u) + self.data[j + 1] * u;
        pair(i) * (1. - v) + pair(i + self.w) * v
    }

    fn grid(w: usize, h: usize, f: impl Fn(f32, f32) -> f32) -> Vec<f32> {
        let mut data = Vec::with_capacity(w * h);
        for y in 0..h {
            let v = (y as f32 + 0.5) / h as f32;
            for x in 0..w {
                data.push(f((x as f32 + 0.5) / w as f32, v));
            }
        }
        data
    }

    fn pyramid(self, limit: usize) -> Vec<Self> {
        let mut levels = vec![self];
        loop {
            let prev = levels.last().unwrap();
            let (w, h) = (prev.w / 2, prev.h / 2);
            if w.max(h) < limit || w.min(h) < 8 {
                break;
            }
            let data = Self::grid(w, h, |x, y| prev.sample(Point::new(x, y)));
            levels.push(Self { w, h, data });
        }
        levels.reverse();
        levels
    }

    fn turn(&self) -> Self {
        let mut data = Vec::with_capacity(self.w * self.h);
        for y in 0..self.w {
            for x in 0..self.h {
                data.push(self.data[x * self.w + self.w - 1 - y]);
            }
        }
        Self {
            w: self.h,
            h: self.w,
            data,
        }
    }
}

fn normalize(mut values: Vec<f32>) -> Vec<f32> {
    let mean = values.iter().sum::<f32>() / values.len() as f32;
    let mut variance = 0.;
    for value in &mut values {
        *value -= mean;
        variance += *value * *value;
    }
    let norm = variance.sqrt().max(0.001);
    for value in &mut values {
        *value /= norm;
    }
    values
}

fn correlation(a: &[f32], b: &[f32]) -> f32 {
    a.iter()
        .zip(b)
        .map(|(x, y)| x * y)
        .sum::<f32>()
        .clamp(-1., 1.)
}

pub(crate) struct Template {
    levels: Vec<Plane>,
    coarse: Vec<f32>,
}

impl Template {
    pub fn new(page: &RgbImage) -> Self {
        let image = image::imageops::thumbnail(page, SIDE as u32, SIDE as u32);
        let levels = Plane::new(&image).pyramid(24);
        let coarse = normalize(levels[0].data.clone());
        Self { levels, coarse }
    }
}

// The printer may shrink the page, add margins, or skew the image within
// the detected sheet. Fit that second transform in centered page coordinates.
#[derive(Clone, Copy, Debug)]
pub(super) struct Fit([f32; 8]);

impl Fit {
    pub const IDENTITY: Self = Self([1., 0., 0., 0., 1., 0., 0., 0.]);

    fn at(self, x: f32, y: f32) -> Point {
        let [a, b, c, d, e, f, g, h] = self.0;
        let (u, v) = (x - 0.5, y - 0.5);
        let z = 1. + u * g + v * h;
        Point::new((a * u + b * v + c) / z + 0.5, (d * u + e * v + f) / z + 0.5)
    }

    fn plausible(self) -> bool {
        Corners::FRAME.0.iter().all(|p| {
            let q = self.at(p.x, p.y);
            (q.x - p.x).abs().max((q.y - p.y).abs()) < 0.16
        })
    }

    pub fn compose(self, paper: &Warp) -> Warp {
        Warp::new(Corners(Corners::FRAME.0.map(|p| {
            let q = self.at(p.x, p.y);
            paper.at(q.x, q.y)
        })))
    }
}

// Pivoted elimination for the eight homography increments.
fn solve(mut a: [[f32; 8]; 8], mut b: [f32; 8]) -> Option<[f32; 8]> {
    for col in 0..8 {
        let row = (col..8).max_by(|&i, &j| a[i][col].abs().total_cmp(&a[j][col].abs()))?;
        a.swap(row, col);
        b.swap(row, col);
        let pivot = a[col][col];
        if pivot.abs() < 1e-8 {
            return None;
        }
        for value in &mut a[col][col..] {
            *value /= pivot;
        }
        b[col] /= pivot;
        for i in 0..8 {
            if i == col {
                continue;
            }
            let m = a[i][col];
            for j in col..8 {
                a[i][j] -= m * a[col][j];
            }
            b[i] -= m * b[col];
        }
    }
    Some(b)
}

fn refine(reference: &Plane, photo: &Plane, mut fit: Fit) -> Fit {
    let (w, h) = (reference.w, reference.h);
    let stride = (w.max(h) / 180).max(1);
    let mut samples = Vec::new();
    let mut normal = [[0.; 8]; 8];
    // Only printed edges contribute to the normal equations. Blank paper
    // (including new handwriting there) must not pull the registration.
    for y in (1..h - 1).step_by(stride) {
        for x in (1..w - 1).step_by(stride) {
            let i = x + y * w;
            let data = &reference.data;
            let gx = (data[i + 1] - data[i - 1]) * 0.5;
            let gy = (data[i + w] - data[i - w]) * 0.5;
            if gx.abs() + gy.abs() < 0.012 && data[i] < 0.05 {
                continue;
            }
            let u = (x as f32 + 0.5) / w as f32;
            let v = (y as f32 + 0.5) / h as f32;
            let (cx, cy) = (u - 0.5, v - 0.5);
            let (dx, dy) = (gx * w as f32, gy * h as f32);
            let z = -dx * cx - dy * cy;
            let jac = [dx * cx, dx * cy, dx, dy * cx, dy * cy, dy, z * cx, z * cy];
            for k in 0..8 {
                for l in 0..8 {
                    normal[k][l] += jac[k] * jac[l];
                }
            }
            samples.push((u, v, data[i], jac));
        }
    }
    if samples.len() < 15 {
        return fit;
    }
    let damping = (normal[2][2] + normal[5][5]) * 0.0005;
    for (i, row) in normal.iter_mut().enumerate() {
        row[i] += damping;
    }
    let mut best = fit;
    let mut best_loss = f32::INFINITY;
    let mut step_limit = 0.85;
    for _ in 0..18 {
        let mut rhs = [0.; 8];
        let mut loss = 0.;
        for &(u, v, t, jac) in &samples {
            let error = t - photo.sample(fit.at(u, v));
            let residual = error.clamp(-0.40, 0.40);
            loss += residual * (2. * error - residual);
            for k in 0..8 {
                rhs[k] += jac[k] * residual;
            }
        }
        if loss >= best_loss {
            step_limit *= 0.4;
            if step_limit < 0.05 {
                break;
            }
            fit = Fit(std::array::from_fn(|i| {
                best.0[i] + 0.4 * (fit.0[i] - best.0[i])
            }));
            continue;
        }
        best = fit;
        best_loss = loss;
        let Some(delta) = solve(normal, rhs) else {
            break;
        };
        let size = delta.iter().map(|x| x.abs()).fold(0., f32::max) * w.max(h) as f32;
        if size < 0.015 {
            break;
        }
        let step = (4. / size).min(step_limit);
        let candidate = Fit(std::array::from_fn(|i| fit.0[i] + step * delta[i]));
        if !candidate.plausible() {
            break;
        }
        fit = candidate;
    }
    best
}

#[derive(Clone, Copy)]
struct Candidate {
    page: usize,
    turns: usize,
    fit: Fit,
    score: f32,
}

pub(super) struct Match {
    pub page: usize,
    pub corners: Corners,
    pub fit: Fit,
    pub confidence: f32,
    pub second: Option<usize>,
}

pub(super) fn find(
    photo: &RgbImage,
    corners: Corners,
    pages: &[Template],
    fixed: Option<usize>,
) -> Match {
    let mut sheet = Warp::new(corners).rectify(photo, (576, 576));
    white_balance(&mut sheet);
    let mut views = vec![Template::new(&sheet).levels];
    if fixed.is_none() {
        for _ in 0..3 {
            let rotated = views.last().unwrap().iter().map(Plane::turn).collect();
            views.push(rotated);
        }
    }
    let mut candidates: Vec<_> = (0..pages.len())
        .filter(|&i| fixed.is_none_or(|p| p == i))
        .map(|page| Candidate {
            page,
            turns: 0,
            fit: Fit::IDENTITY,
            score: -2.,
        })
        .collect();
    // Screen every page at multiple common printer scales and offsets, then
    // refine only the strongest candidates at four increasing resolutions.
    for (turns, levels) in views.iter().enumerate() {
        for scale in [1., 0.95, 0.90, 1.045] {
            for (dx, dy, angle) in [
                (0., 0., 0.),
                (-0.026, 0., 0.),
                (0.026, 0., 0.),
                (0., -0.026, 0.),
                (0., 0.026, 0.),
                (0., 0., -0.055),
                (0., 0., 0.055),
            ] {
                let fit = Fit([scale, -angle, dx, angle, scale, dy, 0., 0.]);
                let grid = normalize(Plane::grid(24, 24, |x, y| levels[1].sample(fit.at(x, y))));
                for c in &mut candidates {
                    let score = correlation(&grid, &pages[c.page].coarse);
                    if score > c.score {
                        *c = Candidate {
                            page: c.page,
                            turns,
                            fit,
                            score,
                        };
                    }
                }
            }
        }
    }
    candidates.sort_by(|a, b| b.score.total_cmp(&a.score));
    candidates.truncate(8);
    for c in &mut candidates {
        let levels = &views[c.turns];
        let reference = &pages[c.page].levels;
        for (original, moving) in reference.iter().zip(levels) {
            c.fit = refine(original, moving, c.fit);
        }
        let moving = levels.last().unwrap();
        let detail = normalize(Plane::grid(SIDE, SIDE, |x, y| {
            moving.sample(c.fit.at(x, y))
        }));
        let original = normalize(reference.last().unwrap().data.clone());
        c.score = 0.25 * c.score + 0.75 * correlation(&original, &detail);
    }
    candidates.sort_by(|a, b| b.score.total_cmp(&a.score));
    let best = candidates[0];
    let second = candidates.get(1);
    let gap = second.map_or(1., |other| ((best.score - other.score) / 0.18).min(1.));
    Match {
        page: best.page,
        corners: corners.turned(best.turns),
        fit: best.fit,
        confidence: best.score.max(0.) * (0.28 + 0.72 * gap),
        second: second.map(|c| c.page),
    }
}

pub(super) fn fine_alignment(
    original: &RgbImage,
    photo: &RgbImage,
    corners: Corners,
    mut fit: Fit,
) -> Fit {
    let mut sheet = Warp::new(corners).rectify(photo, original.dimensions());
    white_balance(&mut sheet);
    let reference = Plane::new(original).pyramid(90);
    let moving = Plane::new(&sheet).pyramid(90);
    for (a, b) in reference.iter().zip(&moving) {
        fit = refine(a, b, fit);
    }
    fit
}
