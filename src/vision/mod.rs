mod geometry;
mod ink;
mod register;

use anyhow::{Result, ensure};
use geometry::Warp;
use image::{RgbImage, RgbaImage};
use ink::white_balance;
use register::Fit;

pub use geometry::{Corners, Point};
pub use ink::InkOptions;
pub(crate) use register::Template;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub page: usize,
    pub corners: Corners,
    pub auto_align: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Estimate {
    pub placement: Placement,
    pub confidence: f32,
    pub alternative: Option<usize>,
    pub manual: bool,
    fit: Fit,
}

pub fn locate(
    photo: &RgbImage,
    pages: &[Template],
    corners: Option<Corners>,
    page: Option<usize>,
    auto_align: bool,
) -> Result<Estimate> {
    ensure!(
        !pages.is_empty() && page.is_none_or(|p| p < pages.len()),
        "Choose a page in this PDF"
    );
    let corners = corners.unwrap_or_else(|| geometry::detect(photo));
    ensure!(
        corners.valid(),
        "Use four distinct corners in clockwise order"
    );
    if !auto_align && let Some(page) = page {
        return Ok(Estimate {
            placement: Placement {
                page,
                corners,
                auto_align,
            },
            confidence: 0.,
            alternative: None,
            manual: true,
            fit: Fit::IDENTITY,
        });
    }
    let best = register::find(photo, corners, pages, page);
    Ok(Estimate {
        placement: Placement {
            page: best.page,
            corners: best.corners,
            auto_align,
        },
        confidence: best.confidence,
        alternative: best.second,
        manual: page.is_some(),
        fit: best.fit,
    })
}

pub struct Registered {
    pub original: RgbImage,
    pub aligned: RgbImage,
}

impl Registered {
    pub fn new(photo: &RgbImage, original: RgbImage, estimate: Estimate) -> Self {
        let Placement {
            corners,
            auto_align,
            ..
        } = estimate.placement;
        let fit = if auto_align {
            register::fine_alignment(&original, photo, corners, estimate.fit)
        } else {
            Fit::IDENTITY
        };
        let mut aligned = fit
            .compose(&Warp::new(corners))
            .rectify(photo, original.dimensions());
        white_balance(&mut aligned);
        Self { original, aligned }
    }

    pub fn ink(&self, options: InkOptions) -> RgbaImage {
        ink::extract(&self.original, &self.aligned, options)
    }
}
