use crate::{
    Error, Frame, RgbImage,
    color::{Mixture, stroke},
    guides::Guides,
    path,
    profile::{line_width, runs},
    region::{Region, extent, span},
};

const PEN_CORE: f32 = 0.78; // Strong short profiles estimate the pen independently of faint fringes.
const AXIS_SNAP_DEGREES: f64 = 0.5; // Shallow calibration tilt still admits sampling on source columns.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TraceParams {
    /// Optional nominal or sampled stroke color in 8-bit sRGB.
    pub line_color: Option<[u8; 3]>,
    /// Residual color distance in 8-bit sRGB units.
    pub color_tolerance: f32,
    /// Minimum membership to extend a run, relative to typical stroke peaks.
    pub weak_threshold: f32,
    /// Minimum peak membership of a run, relative to typical stroke peaks.
    pub strong_threshold: f32,
    /// Cost per pixel of separation between successive runs.
    pub jump_penalty: f64,
    /// Cost per column spent in the gap state.
    pub gap_penalty: f64,
    /// Cost to enter or leave the gap state.
    pub gap_open: f64,
    /// Maximum unobserved distance in image pixels. Zero disables filling.
    pub max_gap_px: f64,
    /// Additional limit in estimated transverse pen widths.
    pub max_gap_widths: f64,
}

impl Default for TraceParams {
    fn default() -> Self {
        Self {
            line_color: None,
            color_tolerance: 74.,
            weak_threshold: 0.30,
            strong_threshold: 0.38,
            jump_penalty: 2.,
            gap_penalty: 0.25,
            gap_open: 6.,
            max_gap_px: 12.,
            max_gap_widths: 8.,
        }
    }
}

#[derive(Debug)]
#[non_exhaustive]
pub struct Trace {
    /// Sampling lattice for the mask, missed pixels and stroke profiles.
    pub lattice: Frame,
    pub mask: crate::MaskRuns,
    pub(crate) bands: Vec<Vec<[f64; 3]>>,
    /// Separate polylines, in the original image's pixel coordinates.
    pub parts: Vec<Vec<[f64; 2]>>,
    /// Reconstructed edges, in the same pixel coordinates as the polylines.
    pub filled: Vec<[[f64; 2]; 2]>,
    pub background: [f64; 3],
    /// Estimated visible stroke color. An empty result retains the hint or background.
    pub line_color: [u8; 3],
    /// Estimated line width in pixels, zero if the selected path is empty.
    pub width: f64,
    pub quality: crate::TraceQuality,
}

fn alpha_map(
    region: &Region<'_>,
    guides: &Guides,
    mixture: &Mixture,
) -> image::ImageBuffer<image::Luma<f32>, Vec<f32>> {
    let mut map = image::ImageBuffer::new(region.xs.len() as u32, region.ys.len() as u32);
    for (j, row) in region.rows.iter().enumerate() {
        let y = region.ys.start + j as u32;
        for x in row.clone() {
            let rgb = region.image.get_pixel(x, y).0;
            let a = mixture.alpha(rgb);
            if a > 0. && !guides.is_ruling(x, y, rgb) {
                map[(x - region.xs.start, j as u32)] = image::Luma([a]);
            }
        }
    }
    crate::legend::suppress(region, &mut map);
    map
}

/// Trace one line of the requested or automatically detected color inside a convex quadrilateral in boundary order.
pub fn trace(
    image: &RgbImage,
    frame: &Frame,
    area: &[[f64; 2]; 4],
    params: &TraceParams,
) -> Result<Trace, Error> {
    crate::Settings {
        params: *params,
        ..Default::default()
    }
    .trace(image, frame, area)
}

pub(crate) fn trace_with(
    image: &RgbImage,
    frame: &Frame,
    area: &[[f64; 2]; 4],
    settings: &crate::Settings,
    guide: Option<&crate::Guide>,
) -> Result<Trace, Error> {
    let params = &settings.params;
    settings
        .check_path(f64::from(image.width()).hypot(f64::from(image.height())))
        .map_err(|_| Error::InvalidTraceParams)?;
    let region = Region::new(image, area)?;
    let background = region.background;
    let mut direction = crate::direction::measured_frame(&region, *frame);
    // Anchor sampling to a source pixel near the image center. Moving the
    // search polygon then cannot change the phase of a rotated lattice.
    let anchor = [image.width() / 2, image.height() / 2];
    direction.origin = anchor.map(|v| f64::from(v) + 0.5);
    let mut guides = Guides::new(&region, direction);
    let mut lattice = guides.frame;
    let direct = lattice.u[1].abs() <= AXIS_SNAP_DEGREES.to_radians().sin();
    if direct {
        lattice.u = [lattice.u[0].signum(), 0.];
        lattice.v = [0., lattice.v[1].signum()];
    }
    let band = guide
        .map(|g| {
            let [[lo, hi], _] = region.bounds(&lattice);
            crate::guide::Band::new(g, &lattice, lo.floor() as i64 - 2, hi.ceil() as i64 + 2)
        })
        .transpose()?;
    let band = band.as_ref();
    let mut ink = stroke(&region, &lattice, &guides, params, false, band);
    let contrast = ink.map_or(0., |(rgb, _)| crate::color::contrast(background, rgb));
    if guides.spines.restore_level(contrast) {
        ink = stroke(&region, &lattice, &guides, params, false, band);
    }
    let follow = |ink| trace_color(&region, &guides, area, lattice, ink, settings, band);
    let mut primary = ink.map(follow);
    let nonempty = primary.as_ref().filter(|t| !t.parts.is_empty());
    let mostly_filled = |t: &Trace| {
        let q = t.quality;
        q.filled_length > q.length - q.filled_length
    };
    // A path made mostly of fills may follow dots. Vote again including the long plateaus.
    if nonempty.is_none_or(mostly_filled) {
        let auto = TraceParams {
            line_color: None,
            ..*params
        };
        if let Some(next) = stroke(&region, &lattice, &guides, &auto, true, band)
            && nonempty.is_none_or(|t| t.line_color != next.0)
        {
            let alternate = follow(next);
            if !alternate.parts.is_empty() {
                return Ok(alternate);
            }
            if primary
                .as_ref()
                .is_none_or(|t| t.parts.is_empty() && t.mask.ink.is_empty())
            {
                primary = Some(alternate);
            }
        }
    }
    let mask = match primary {
        Some(t) if !t.parts.is_empty() => return Ok(t),
        Some(t) => t.mask,
        None => Default::default(),
    };
    Ok(Trace {
        mask,
        parts: Vec::new(),
        lattice,
        bands: Vec::new(),
        filled: Vec::new(),
        background,
        line_color: params
            .line_color
            .unwrap_or(background.map(|c| c.round() as u8)),
        width: 0.,
        quality: Default::default(),
    })
}

fn trace_color(
    region: &Region<'_>,
    guides: &Guides,
    area: &[[f64; 2]; 4],
    lattice: Frame,
    (line_color, peak): ([u8; 3], f32),
    settings: &crate::Settings,
    band: Option<&crate::guide::Band>,
) -> Trace {
    let params = &settings.params;
    let background = region.background;
    let direct = lattice.u[1] == 0.;
    let origin = [region.xs.start, region.ys.start];
    let [ox, oy] = std::array::from_fn(|i| lattice.origin[i].floor() as i64 - i64::from(origin[i]));
    let params = &TraceParams {
        weak_threshold: params.weak_threshold * peak,
        strong_threshold: params.strong_threshold * peak,
        ..*params
    };
    let mixture = Mixture::new(background, line_color, params.color_tolerance);
    let map = alpha_map(region, guides, &mixture);
    let polygon = area.map(|p| lattice.to_axes(p));
    let [x, y] = origin.map(f64::from);
    let right = f64::from(region.xs.end);
    let bottom = f64::from(region.ys.end);
    let bounds = [[x, y], [right, y], [right, bottom], [x, bottom]].map(|p| lattice.to_axes(p));
    let (s0, s1) = extent(&polygon, 0);
    let (b0, b1) = extent(&bounds, 0);
    let first = s0.max(b0).ceil() as i64;
    let get = |x: i64, y: i64| {
        map.get_pixel_checked(x as u32, y as u32)
            .map_or(0., |v| v[0])
    };
    let sample = |s: i64, t: i64| {
        if band.is_some_and(|b| !b.contains(s, t)) {
            return 0.;
        }
        if direct {
            return get(ox + s * lattice.u[0] as i64, oy + t * lattice.v[1] as i64);
        }
        let x = s as f64 * lattice.u[0] + t as f64 * lattice.v[0] + ox as f64;
        let y = s as f64 * lattice.u[1] + t as f64 * lattice.v[1] + oy as f64;
        let (i, j) = (x.floor() as i64, y.floor() as i64);
        let (fx, fy) = ((x - i as f64) as f32, (y - j as f64) as f32);
        let row = |j| get(i, j) * (1. - fx) + get(i + 1, j) * fx;
        row(j) * (1. - fy) + row(j + 1) * fy
    };
    let mut limits = Vec::new();
    let mut columns = Vec::new();
    for s in first..=s1.min(b1).floor() as i64 {
        let (lo, hi) = span(&polygon, 0, s as f64);
        let (b_lo, b_hi) = span(&bounds, 0, s as f64);
        let ts = lo.max(b_lo).ceil() as i64..=hi.min(b_hi).floor() as i64;
        limits.push(ts.clone());
        let ts = if let Some(band) = band {
            let (a, b) = band.bounds(s);
            (*ts.start()).max(a.ceil() as i64)..=(*ts.end()).min(b.floor() as i64)
        } else {
            ts
        };
        columns.push(runs(ts.map(|t| (t, sample(s, t))), params));
    }
    path::exclude_boxes(&mut columns);
    // A column through an inclined dash overestimates its transverse width.
    let mut short = Vec::new();
    for pair in columns.windows(2) {
        for r in pair[0]
            .iter()
            .filter(|r| r.hi - r.lo <= crate::profile::SHORT_PROFILE && r.peak >= PEN_CORE * peak)
        {
            let slope = pair[1]
                .iter()
                .filter(|v| v.end >= r.start && v.start <= r.end)
                .map(|v| (v.center - r.center).abs())
                .min_by(f64::total_cmp)
                .unwrap_or(0.);
            short.push(r.mass / 1_f64.hypot(slope));
        }
    }
    let pen = settings
        .line_width
        .unwrap_or_else(|| crate::profile::median(&mut short).unwrap_or(1.).max(1.));
    let limit = params.max_gap_px.min(pen * params.max_gap_widths);
    // Only a ruling that reaches half the stroke contrast across the plot
    // can supply strong fragments along its whole length.
    let min_depth = (0.5 * crate::color::contrast(background, line_color)) as u8;
    path::exclude_dots(
        &mut columns,
        &limits,
        limit,
        crate::guides::dot_edge_reach(pen),
        |i, t| {
            region
                .nearest(&lattice, (first + i as i64) as f64, t)
                .map_or((false, false), |(x, y, rgb)| {
                    guides.dotted(x, y, rgb, min_depth)
                })
        },
    );
    let mask = crate::quality::mask(&columns);
    let repairs = path::repair(
        &mut columns,
        |i, y| limits[i].contains(&y) && band.is_none_or(|b| b.contains(first + i as i64, y)),
        pen,
        limit,
        params,
        peak,
        |x, y| sample(first + x as i64, y),
    );
    let sample = |s: i64, t: i64| sample(s, t).max(repairs.alpha((s - first) as usize, t));
    let mut costs = *params;
    if repairs.fragmented {
        costs.gap_open /= 2.; // Repeated interruptions reduce the cost of opening a gap.
    }
    let selected = path::viterbi(&columns, &costs, peak, |i, y| {
        band.map_or(0., |b| b.penalty([(first + i as i64) as f64, y]))
    });
    let width = settings
        .line_width
        .unwrap_or_else(|| line_width(&selected, first, sample, params));
    let mut parts = crate::vertical::polylines(
        &selected,
        first,
        &lattice,
        width,
        sample,
        guides.frame.v[0] * lattice.u[0] + guides.frame.v[1] * lattice.u[1],
    );
    // A component confined to a few pixels can be a speck beside the curve.
    if parts.len() > 1 && settings.speck_radius > 0. {
        parts.retain(|p| {
            p.points.iter().any(|q| {
                (q[0] - p.points[0][0]).hypot(q[1] - p.points[0][1]) > settings.speck_radius
            })
        });
    }
    let mut filled = repairs.marked(&parts, &lattice, first);
    let (parts, bands): (Vec<_>, Vec<_>) = path::join(
        parts,
        &lattice,
        if params.max_gap_px == 0. {
            0.
        } else {
            settings.end_gap_px.unwrap_or(limit)
        },
        &mut filled,
        band,
    )
    .into_iter()
    .map(|p| (p.points, p.band))
    .unzip();
    let (mut quality, mask) = crate::quality::measure(&mask, first, &lattice, &parts, &filled);
    quality.clipped = crate::quality::clipped(region.image, area, &parts, &mixture, width);
    Trace {
        lattice,
        bands,
        quality,
        mask,
        filled,
        parts,
        background,
        line_color,
        width,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::region::Quad;
    use anyhow::Result;
    use image::Rgb;

    const BLUE: [u8; 3] = [0, 0, 255];
    const AREA: Quad = [[0., 0.], [32., 0.], [32., 24.], [0., 24.]];

    fn params() -> TraceParams {
        TraceParams {
            line_color: Some(BLUE),
            ..Default::default()
        }
    }
    fn frame() -> Result<Frame> {
        Ok(Frame::new([1.2, 21.3], [19.7, 21.3], [4., 0.])?)
    }

    fn full_image(image: &RgbImage, color: Option<[u8; 3]>) -> Result<Trace> {
        let (w, h) = (f64::from(image.width()), f64::from(image.height()));
        let area = [[0., 0.], [w, 0.], [w, h], [0., h]];
        let frame = Frame::new(area[3], area[2], area[0])?;
        Ok(trace(
            image,
            &frame,
            &area,
            &TraceParams {
                line_color: color,
                ..Default::default()
            },
        )?)
    }

    #[test]
    fn auto_recovers_long_plateau_among_colored_dots() -> Result<()> {
        let orange = [238, 91, 19];
        let image = RgbImage::from_fn(128, 80, |x, y| {
            Rgb(
                if y == if x < 91 { 24 } else { 41 } || x == 91 && (24..=41).contains(&y) {
                    orange
                } else if y % 17 == 5 && x % 5 == 0 || x % 21 == 6 && y % 5 == 0 {
                    [151, 192, 210]
                } else {
                    [255; 3]
                },
            )
        });
        let result = full_image(&image, None)?;
        assert_eq!(result.line_color, orange);
        assert_eq!(result.parts.len(), 1);
        let path = &result.parts[0];
        assert!(path[0][0] < 2. && path.last().unwrap()[0] > 125.);
        assert!(
            path.iter().all(|&[x, y]| (x - 91.5).abs() < 1.
                || (y - if x < 91.5 { 24.5 } else { 41.5 }).abs() < 1.)
        );
        Ok(())
    }

    #[test]
    fn near_white_paper_noise_is_not_a_curve() -> Result<()> {
        let image = RgbImage::from_fn(128, 80, |x, y| {
            Rgb(if (x + 2 * y) % 4 == 0 && y == 18 + x % 25 {
                [247, 251, 255]
            } else {
                [255; 3]
            })
        });
        assert!(full_image(&image, None)?.parts.is_empty());
        Ok(())
    }

    #[test]
    fn oblique_background_ridges_preserve_a_subpixel_peak_tip() -> Result<()> {
        use rstar::{PointDistance, primitives::Line};
        let tip = [57.81, 10.28];
        let vertices = [
            [3., 49.],
            [tip[0] - 5.3, 49.],
            tip,
            [tip[0] + 3.05, 49.],
            [125., 49.],
        ];
        let image = RgbImage::from_fn(128, 80, |x, y| {
            let pixel = [f64::from(x) + 0.5, f64::from(y) + 0.5];
            let distance = vertices
                .windows(2)
                .map(|v| Line::new(v[0], v[1]).distance_2(&pixel))
                .fold(f64::INFINITY, f64::min)
                .sqrt();
            let paper = if (y + (pixel[0] * 8.36 / 128.).round() as u32) % 16 == 1 {
                175.
            } else {
                255.
            };
            let coverage = (0.95 - distance).clamp(0., 1.);
            Rgb([15., 39., 224.]
                .map(|ink| (paper * (1. - coverage) + ink * coverage).round() as u8))
        });
        let result = full_image(&image, Some([15, 39, 224]))?;
        assert_eq!(result.parts.len(), 1);
        assert!(
            result.parts[0]
                .iter()
                .any(|p| (p[0] - tip[0]).hypot(p[1] - tip[1]) <= 1.)
        );
        Ok(())
    }

    #[test]
    fn gray_stroke_crosses_dark_rulings_without_fills() -> Result<()> {
        let image = RgbImage::from_fn(128, 80, |x, y| {
            let on_grid = x % 25 == 14 && y % 7 != 0;
            let on_line = y == 16 + x / 4;
            let gray = match (on_grid, on_line) {
                (true, true) => 42,
                (true, false) => 75,
                (false, true) => 145,
                _ => 255,
            };
            Rgb([gray; 3])
        });
        let result = full_image(&image, Some([145; 3]))?;
        assert_eq!(result.parts.len(), 1);
        assert!(result.filled.is_empty());
        assert!(
            result.parts[0]
                .iter()
                .all(|&[x, y]| (y - (16. + x / 4.)).abs() < 1.5)
        );
        Ok(())
    }

    #[test]
    fn short_step_next_to_a_dotted_level_keeps_both_corners() -> Result<()> {
        let image = RgbImage::from_fn(128, 80, |x, y| {
            let grid = (y + 1) % 20 == 0 && x % 4 < 3;
            let level = if x < 39 {
                29
            } else if x < 57 {
                20
            } else {
                49
            };
            let line = y == level
                || x == 39 && (20..=29).contains(&y)
                || x == 57 && (20..=49).contains(&y);
            Rgb([match (grid, line) {
                (true, true) => 42,
                (true, false) => 75,
                (false, true) => 145,
                _ => 255,
            }; 3])
        });
        let result = full_image(&image, Some([145; 3]))?;
        assert_eq!(result.parts.len(), 1);
        for x in [39.5, 57.5] {
            assert!(
                result.parts[0]
                    .iter()
                    .any(|p| (p[0] - x).hypot(p[1] - 20.5) <= 1.)
            );
        }
        assert!(result.filled.is_empty());
        Ok(())
    }

    fn sample_curve(ink: impl Fn(u32, u32) -> bool) -> Result<Trace> {
        let im = RgbImage::from_fn(100, 64, |x, y| Rgb(if ink(x, y) { BLUE } else { [255; 3] }));
        let f = Frame::new([0., 64.], [100., 64.], [0., 0.])?;
        Ok(trace(
            &im,
            &f,
            &[[0., 0.], [100., 0.], [100., 64.], [0., 64.]],
            &params(),
        )?)
    }

    #[test]
    fn dashed_level_crosses_full_height_dotted_guide() -> Result<()> {
        check_dotted_crossing(6, 10, false)
    }

    #[test]
    fn dotted_level_crosses_full_height_dotted_guide() -> Result<()> {
        check_dotted_crossing(2, 5, true)
    }

    fn check_dotted_crossing(on: u32, period: u32, thick: bool) -> Result<()> {
        let r = sample_curve(|x, y| {
            x % period < on && (y == 30 || thick && y == 31) || (48..50).contains(&x) && y % 5 < 2
        })?;
        assert_eq!(r.parts.len(), 1);
        let p = &r.parts[0];
        assert!(p[0][0] < 2. && p[p.len() - 1][0] > 94.);
        assert!(p.iter().all(|q| (q[1] - 31.).abs() <= 1.));
        assert!(!r.filled.is_empty());
        assert!(r.filled.iter().flatten().all(|q| (q[1] - 31.).abs() <= 1.));
        Ok(())
    }

    #[test]
    fn dashed_step_stops_short_of_both_plot_edges() -> Result<()> {
        for grid in [None, Some(62)] {
            let traced = sample_curve(|x, y| {
                x <= 50 && y == 8
                    || x >= 50 && y == 55
                    || x == 50 && (8..=55).contains(&y) && (y - 8) % 10 < 6
                    || Some(x) == grid && y % 5 < 2
            })?;
            assert_eq!(traced.parts.len(), 1);
            let path = &traced.parts[0];
            assert!(path[0][0] < 2. && path.last().unwrap()[0] > 97.);
            for y in 10..54 {
                let y = f64::from(y) + 0.5;
                let mut crossed = false;
                for pair in path.windows(2) {
                    let [a, b] = [pair[0], pair[1]];
                    if (a[1] <= y) != (b[1] <= y) {
                        let x = a[0] + (b[0] - a[0]) * (y - a[1]) / (b[1] - a[1]);
                        assert!((x - 50.5).abs() <= 1., "unexpected crossing at {x}, {y}");
                        crossed = true;
                    }
                }
                assert!(crossed, "missing crossing at {y}");
            }
            assert!(path.iter().all(|p| (7.5..=56.5).contains(&p[1])));
        }
        Ok(())
    }

    #[test]
    fn dashes_with_longer_spacing_do_not_form_a_ruling() -> Result<()> {
        let r = sample_curve(|x, y| y == 30 && x % 10 < 6 || (48..50).contains(&x) && y % 15 < 7)?;
        assert_eq!(r.parts.len(), 1);
        assert!(r.parts[0].iter().all(|q| (q[1] - 30.5).abs() <= 1.));
        Ok(())
    }

    #[test]
    fn nearby_dotted_level_does_not_displace_solid_step() -> Result<()> {
        let r = sample_curve(|x, y| {
            (29..=30).contains(&y) && x % 6 < 4
                || y == if x < 45 { 34 } else { 12 }
                || x == 45 && (12..=34).contains(&y)
        })?;
        assert_eq!(r.parts.len(), 1);
        assert!(
            r.parts[0].iter().all(|&[x, y]| (x - 45.5).abs() < 1.
                || (y - if x < 45. { 34.5 } else { 12.5 }).abs() < 1.)
        );
        assert!(r.filled.is_empty());
        Ok(())
    }

    #[test]
    fn dashed_level_between_rows_of_same_color_dots() -> Result<()> {
        let r = sample_curve(|x, y| {
            (y == 30 && x % 11 < 7) || (x % 19 == 8 && y % 5 < 2) || (y % 17 == 4 && x % 5 < 2)
        })?;
        assert_eq!(r.parts.len(), 1);
        let points = &r.parts[0];
        assert!(points[0][0] < 3. && points[points.len() - 1][0] > 94.);
        assert!(points.iter().all(|q| (q[1] - 30.5).abs() < 1.));
        Ok(())
    }

    #[test]
    fn filled_grid_color_hint_retries_the_curve_color() -> Result<()> {
        let grid = [110, 168, 200];
        let line = [230, 80, 25];
        let im = RgbImage::from_fn(136, 82, |x, y| {
            Rgb(if y == 20 + x / 5 {
                line
            } else if (y == 65 && x % 5 < 2) || (x == 58 && y % 5 < 2) {
                grid
            } else {
                [255; 3]
            })
        });
        let f = Frame::new([0., 82.], [136., 82.], [0., 0.])?;
        let r = trace(
            &im,
            &f,
            &[[0., 0.], [136., 0.], [136., 82.], [0., 82.]],
            &TraceParams {
                line_color: Some(grid),
                ..params()
            },
        )?;
        assert_eq!(r.line_color, line);
        assert_eq!(r.parts.len(), 1);
        assert!(r.parts[0].len() >= 130);
        Ok(())
    }

    #[test]
    fn separated_dashes_form_one_marked_line() -> Result<()> {
        let r = sample_curve(|x, y| y == 30 && x % 10 < 6)?;
        assert_eq!(r.parts.len(), 1);
        for x in (8..91).step_by(10) {
            assert!(
                r.filled
                    .iter()
                    .any(|[a, b]| a[0].min(b[0]) <= x as f64 && a[0].max(b[0]) >= x as f64)
            );
        }
        Ok(())
    }

    #[test]
    fn missing_knee_follows_both_arms() -> Result<()> {
        let r = sample_curve(|x, y| {
            (x < 48 && y == 40 && (x + 8) % 10 < 6)
                || (x == 50 && (17..39).contains(&y) && !(27..30).contains(&y))
                || (x >= 50 && y == 17 && (x - 50) % 10 < 6)
        })?;
        assert_eq!(r.parts.len(), 1);
        assert!(
            r.parts[0]
                .iter()
                .any(|p| (p[0] - 50.5).hypot(p[1] - 40.5) <= 1.)
        );
        assert!(!r.filled.is_empty());
        Ok(())
    }

    #[test]
    fn wide_gap_stays_open() -> Result<()> {
        let r = sample_curve(|x, y| y == 30 && !(30..70).contains(&x))?;
        assert_eq!(r.parts.len(), 2);
        assert!(r.filled.is_empty());
        Ok(())
    }

    #[test]
    fn speck_above_level_is_absent() -> Result<()> {
        let r = sample_curve(|x, y| y == 40 || (46..49).contains(&x) && (24..27).contains(&y))?;
        assert_eq!(r.parts.len(), 1);
        assert!(r.parts[0].iter().all(|p| (p[1] - 40.5).abs() < 0.01));
        Ok(())
    }

    #[test]
    fn aligned_dots_form_one_path() -> Result<()> {
        let r = sample_curve(|x, y| (30..32).contains(&y) && x % 5 < 2)?;
        assert_eq!(r.parts.len(), 1);
        let p = &r.parts[0];
        assert!(p[0][0] < 2. && p.last().unwrap()[0] > 94.);
        assert!(!r.filled.is_empty());
        Ok(())
    }

    #[test]
    fn three_dashes_make_one_vertical() -> Result<()> {
        let r = sample_curve(|x, y| {
            x <= 50 && y == 42
                || x >= 50 && y == 16
                || x == 50
                    && ((16..=22).contains(&y) || (26..=32).contains(&y) || (36..=42).contains(&y))
        })?;
        assert_eq!(r.parts.len(), 1);
        for y in [24., 34.] {
            assert!(r.filled.iter().any(|[a, b]| (a[0] - 50.5).abs() <= 1.
                && (b[0] - 50.5).abs() <= 1.
                && a[1].min(b[1]) <= y
                && a[1].max(b[1]) >= y));
        }
        Ok(())
    }

    #[test]
    fn horizontal_line_and_distant_blob() -> Result<()> {
        let mut im = RgbImage::from_pixel(32, 24, Rgb([255; 3]));
        for x in 0..32 {
            im.put_pixel(x, 16, Rgb(BLUE));
        }
        for y in 1..7 {
            for x in 8..15 {
                im.put_pixel(x, y, Rgb(BLUE));
            }
        }
        let result = trace(&im, &frame()?, &AREA, &params())?;
        let expected: Vec<_> = (0..32).map(|x| [f64::from(x) + 0.5, 16.5]).collect();
        assert_eq!(result.parts, [expected]);
        assert_eq!(result.width, 1.);
        assert_eq!(result.background, [255.; 3]);
        Ok(())
    }

    #[test]
    fn soft_line_uses_both_edges_of_weak_run() -> Result<()> {
        let mut im = RgbImage::from_pixel(32, 24, Rgb([255; 3]));
        for x in 0..32 {
            for (y, c) in [(9, 192), (10, 125), (11, 188)] {
                im.put_pixel(x, y, Rgb([c, c, 255]));
            }
        }
        let result = trace(&im, &frame()?, &AREA, &params())?;
        let expected = (9.5 * 63. + 10.5 * 130. + 11.5 * 67.) / 260.;
        assert_eq!(result.parts.len(), 1);
        assert_eq!(result.parts[0].len(), 32);
        assert!(
            result.parts[0]
                .iter()
                .all(|p| (p[1] - expected).abs() < 1e-6)
        );
        Ok(())
    }

    #[test]
    fn vertical_step_order_follows_neighbors() -> Result<()> {
        for (left, right) in [(4, 17), (17, 4)] {
            let mut im = RgbImage::from_pixel(32, 24, Rgb([255; 3]));
            for x in 0..32 {
                im.put_pixel(x, if x < 14 { left } else { right }, Rgb(BLUE));
            }
            for y in 4..=17 {
                im.put_pixel(14, y, Rgb(BLUE));
            }
            let r = trace(&im, &frame()?, &AREA, &params())?;
            assert_eq!(r.parts.len(), 1);
            assert_eq!(r.parts[0].len(), 33);
            assert_eq!(
                r.parts[0][14..16],
                [
                    [14.5, f64::from(left) + 0.5],
                    [14.5, f64::from(right) + 0.5]
                ]
            );
        }
        Ok(())
    }

    // Pixel coverage of a round pen, with optional optical blur.
    fn painted(points: &[[f64; 2]], width: f64, blur: f32, antialias: bool) -> Result<Trace> {
        let distance = |x: f64, y: f64, v: &[[f64; 2]]| {
            let [dx, dy] = [v[1][0] - v[0][0], v[1][1] - v[0][1]];
            let t = (((x - v[0][0]) * dx + (y - v[0][1]) * dy) / (dx * dx + dy * dy)).clamp(0., 1.);
            (x - v[0][0] - t * dx).hypot(y - v[0][1] - t * dy)
        };
        let im = RgbImage::from_fn(90, 80, |x, y| {
            let mut ink = 0;
            for i in 0..8 {
                for j in 0..8 {
                    let px = f64::from(x) + (f64::from(i) + 0.5) / 8.;
                    let py = f64::from(y) + (f64::from(j) + 0.5) / 8.;
                    ink += u32::from(points.windows(2).any(|v| distance(px, py, v) <= width / 2.));
                }
            }
            let pale = if !antialias && ink > 0 {
                0
            } else {
                (255 - 255 * ink / 64) as u8
            };
            Rgb([pale, pale, 255])
        });
        let im = if blur > 0. {
            image::imageops::blur(&im, blur)
        } else {
            im
        };
        Ok(trace(
            &im,
            &frame()?,
            &[[0., 0.], [90., 0.], [90., 80.], [0., 80.]],
            &params(),
        )?)
    }

    #[test]
    fn narrow_peak_keeps_its_tip_and_sloping_feet() -> Result<()> {
        for width in [0.8, 2.] {
            let points = [
                [3., 62.],
                [40.1, 53.2],
                [43.2, 13.2],
                [45.6, 51.9],
                [86., 42.],
            ];
            let r = painted(&points, width, 0., true)?;
            assert_eq!(r.parts.len(), 1);
            for &p in &points[1..4] {
                let d = r.parts[0]
                    .iter()
                    .map(|q| (q[0] - p[0]).hypot(q[1] - p[1]))
                    .fold(f64::INFINITY, f64::min);
                assert!(d <= 1., "width={width} point={p:?} distance={d}");
            }
        }
        Ok(())
    }

    #[test]
    fn visible_pulse_sides_keep_their_separation() -> Result<()> {
        for (span, aa) in [
            (2., true),
            (3.5, true),
            (6., true),
            (3.5, false),
            (6., false),
        ] {
            let x = 40.2;
            let r = painted(
                &[
                    [3., 60.],
                    [x, 60.],
                    [x, 16.],
                    [x + span, 16.],
                    [x + span, 60.],
                    [85., 60.],
                ],
                2.5,
                0.,
                aa,
            )?;
            assert_eq!(r.parts.len(), 1);
            let crossings: Vec<_> = r.parts[0]
                .windows(2)
                .filter_map(|v| {
                    let [a, b] = [v[0], v[1]];
                    ((a[1] - 38.) * (b[1] - 38.) < 0.)
                        .then(|| a[0] + (b[0] - a[0]) * (38. - a[1]) / (b[1] - a[1]))
                })
                .collect();
            assert_eq!(crossings.len(), 2, "{span}: {crossings:?}");
            if span > 2. {
                assert!(
                    (crossings[0] - x).abs() < 0.5 && (crossings[1] - x - span).abs() < 0.5,
                    "{span}: {crossings:?}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn blurred_steep_slope_has_no_return_in_y() -> Result<()> {
        for points in [
            vec![[4., 9.], [35., 9.], [41., 69.], [86., 69.]],
            vec![[35., 9.], [41., 69.], [86., 55.]],
            vec![[4., 21.], [35., 9.], [41., 69.]],
            vec![[3., 17.], [35., 9.], [41., 69.], [48., 15.], [85., 22.]],
        ] {
            let r = painted(&points, 2., 1.35, false)?;
            assert_eq!(r.parts.len(), 1);
            let mut ordinates = Vec::new();
            for v in r.parts[0].windows(2) {
                let [a, b] = [v[0], v[1]];
                if b[0] < 35. || a[0] > 41. {
                    continue;
                }
                if a[0] == b[0] {
                    ordinates.extend([a[1], b[1]]);
                    continue;
                }
                for x in [a[0].max(35.), b[0].min(41.)] {
                    ordinates.push(a[1] + (b[1] - a[1]) * (x - a[0]) / (b[0] - a[0]));
                }
            }
            assert!(
                ordinates.iter().any(|&y| y < 12.) && ordinates.iter().any(|&y| y > 66.),
                "{points:?} {ordinates:?} {:?}",
                r.parts[0]
                    .iter()
                    .filter(|p| p[0] > 32. && p[0] < 44.)
                    .collect::<Vec<_>>()
            );
            assert!(
                ordinates.windows(2).all(|p| p[1] >= p[0] - 0.25),
                "{ordinates:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn vertical_center_uses_transverse_coverage_once() -> Result<()> {
        for (center, width) in [(14.5_f64, 3_f64), (10.3, 1.)] {
            let im = RgbImage::from_fn(32, 24, |x, y| {
                let x = f64::from(x);
                let coverage =
                    ((x + 1.).min(center + width / 2.) - x.max(center - width / 2.)).clamp(0., 1.);
                let horizontal = (x + 0.5 < center && (f64::from(y) - 4.).abs() < width / 2.)
                    || (x + 0.5 >= center && (f64::from(y) - 19.).abs() < width / 2.);
                let a = if horizontal {
                    1.
                } else if (4..=19).contains(&y) {
                    coverage
                } else {
                    0.
                };
                let pale = (255. * (1. - a)).round() as u8;
                Rgb([pale, pale, 255])
            });
            let r = trace(&im, &frame()?, &AREA, &params())?;
            let changes: Vec<_> = r
                .parts
                .iter()
                .flat_map(|p| p.windows(2))
                .filter(|w| (w[0][1] - w[1][1]).abs() > 5.)
                .collect();
            assert_eq!(changes.len(), 1);
            for p in changes[0] {
                assert!((p[0] - center).abs() < 0.1, "{p:?}");
            }
        }
        Ok(())
    }

    #[test]
    fn one_column_peak_keeps_tip_and_returns_to_level() -> Result<()> {
        let im = RgbImage::from_fn(48, 40, |x, y| {
            Rgb(if y == 28 || x == 22 && (8..=28).contains(&y) {
                BLUE
            } else {
                [255; 3]
            })
        });
        let a = [[0., 0.], [48., 0.], [48., 40.], [0., 40.]];
        let r = trace(&im, &frame()?, &a, &params())?;
        assert!(r.parts[0].windows(3).any(|w| (w[0][1] - 28.5).abs() < 1.
            && (w[1][1] - 8.5).abs() < 1.
            && (w[2][1] - 28.5).abs() < 1.
            && (w[0][0] - w[2][0]).abs() < 0.2));
        Ok(())
    }

    #[test]
    fn step_over_or_beside_a_vertical_ruling() -> Result<()> {
        for at in [30, 32] {
            let im = RgbImage::from_fn(96, 64, |x, y| {
                Rgb(
                    if y == if x < at { 14 } else { 48 } || x == at && (14..=48).contains(&y) {
                        BLUE
                    } else if x % 20 == 10 || y % 16 == 0 {
                        [175; 3]
                    } else {
                        [255; 3]
                    },
                )
            });
            let a = [[0., 0.], [96., 0.], [96., 64.], [0., 64.]];
            let r = trace(&im, &frame()?, &a, &TraceParams::default())?;
            assert_eq!(r.parts.len(), 1);
            assert!(r.parts[0].windows(2).any(
                |w| w[0] == [f64::from(at) + 0.5, 14.5] && w[1] == [f64::from(at) + 0.5, 48.5]
            ));
            assert!(r.parts[0].iter().all(|p| (14.4..48.6).contains(&p[1])));
        }
        Ok(())
    }

    #[test]
    fn steep_colored_start_beside_side() -> Result<()> {
        let im = RgbImage::from_fn(120, 80, |x, y| {
            Rgb(
                if (x == 5 && (8..=66).contains(&y)) || (5..115).contains(&x) && y == 66 {
                    BLUE
                } else if x == 3 || x == 117 || y == 2 || y == 77 {
                    [45; 3]
                } else {
                    [255; 3]
                },
            )
        });
        let a = [[0., 0.], [120., 0.], [120., 80.], [0., 80.]];
        let r = trace(&im, &frame()?, &a, &TraceParams::default())?;
        assert!(
            r.parts
                .iter()
                .flatten()
                .any(|p| (p[0] - 5.5).abs() < 1. && (p[1] - 8.5).abs() < 1.)
        );
        Ok(())
    }

    #[test]
    fn rotated_slices_follow_axis_and_use_only_search_polygon() -> Result<()> {
        let frame = Frame::new([8.5, 12.5], [20.5, 17.5], [9., 1.])?;
        let area = [[0., -3.], [24., -3.], [24., 3.], [0., 3.]].map(|p| frame.to_pixel(p));
        let im = RgbImage::from_fn(44, 32, |x, y| {
            let [_, t] = frame.to_axes([f64::from(x) + 0.5, f64::from(y) + 0.5]);
            if t.abs() > 3. {
                return Rgb(BLUE);
            }
            let gray = (255. * t.abs().min(1.)).round() as u8;
            Rgb([gray, gray, 255])
        });
        let r = trace(&im, &frame, &area, &params())?;
        assert_eq!(r.background, [255.; 3]);
        assert_eq!(r.parts.len(), 1);
        assert!(r.parts[0].len() >= 23);
        for points in r.parts[0].windows(2) {
            let p = frame.to_axes(points[0]);
            let q = frame.to_axes(points[1]);
            assert!((q[0] - p[0] - 1.).abs() < 1e-9);
            assert!(p[1].abs() < 0.25);
        }
        Ok(())
    }

    #[test]
    fn thick_stroke_and_reversed_x_use_the_original_pixel_grid() -> Result<()> {
        let image = RgbImage::from_fn(32, 24, |_, y| {
            Rgb(if (8..17).contains(&y) { BLUE } else { [255; 3] })
        });
        let frame = Frame::new([23.1, 20.5], [1., 20.5], [5., 1.])?;
        let found = trace(&image, &frame, &AREA, &params())?;
        let expected: Vec<_> = (0..32).rev().map(|x| [f64::from(x) + 0.5, 12.5]).collect();
        assert_eq!(found.parts, [expected]);
        assert_eq!(found.width, 9.);
        Ok(())
    }

    #[test]
    fn auto_prefers_colored_stroke_to_gray_grid_and_black_ink() -> Result<()> {
        let image = RgbImage::from_fn(32, 24, |x, y| {
            Rgb(if y == 15 {
                BLUE
            } else if (2..6).contains(&y) && x % 3 != 0 {
                [0; 3]
            } else if x % 6 == 0 {
                [150; 3]
            } else {
                [255; 3]
            })
        });
        let r = trace(&image, &frame()?, &AREA, &TraceParams::default())?;
        assert_eq!(r.line_color, BLUE);
        assert!(
            r.parts.len() == 1 && r.parts[0].len() == 32 && r.parts[0].iter().all(|p| p[1] == 15.5)
        );
        Ok(())
    }

    #[test]
    fn refines_nominal_and_edge_colors_to_the_visible_stroke() -> Result<()> {
        let image = RgbImage::from_fn(32, 24, |_, y| {
            Rgb(match y {
                10 => [210, 210, 255],
                11 => [245, 245, 255],
                _ => [255; 3],
            })
        });
        for color in [BLUE, [245, 245, 255]] {
            let r = trace(
                &image,
                &frame()?,
                &AREA,
                &TraceParams {
                    line_color: Some(color),
                    ..params()
                },
            )?;
            assert_eq!(r.line_color, [210, 210, 255]);
            assert_eq!(r.parts[0].len(), 32);
            assert!(r.parts[0].iter().all(|p| (10.5..11.).contains(&p[1])));
        }
        Ok(())
    }

    #[test]
    fn nominal_color_can_have_only_a_faint_residual_hue() -> Result<()> {
        let observed = [176, 173, 174];
        let im = RgbImage::from_fn(32, 24, |_, y| {
            Rgb(if y == 12 { observed } else { [255; 3] })
        });
        let params = TraceParams {
            line_color: Some([140, 86, 75]),
            ..Default::default()
        };
        let r = trace(&im, &frame()?, &AREA, &params)?;
        assert_eq!(r.line_color, observed);
        assert_eq!(r.parts.iter().map(Vec::len).sum::<usize>(), 32);
        Ok(())
    }

    #[test]
    fn black_curve_crosses_gray_guide_and_keeps_one_column_peak() -> Result<()> {
        let image = RgbImage::from_fn(32, 24, |x, y| {
            Rgb(if y == 16 || (x == 22 && (6..=16).contains(&y)) {
                [0; 3]
            } else if x == 8 {
                [128; 3]
            } else {
                [255; 3]
            })
        });
        let r = trace(&image, &frame()?, &AREA, &TraceParams::default())?;
        assert_eq!(r.parts.len(), 1);
        assert_eq!(r.parts[0].len(), 34);
        assert_eq!(
            &r.parts[0][22..25],
            &[[22.5, 16.5], [22.5, 6.5], [22.5, 16.5]]
        );
        assert_eq!(r.parts[0][8], [8.5, 16.5]);
        assert!(r.parts[0].contains(&[22.5, 6.5]));
        Ok(())
    }

    #[test]
    fn detached_swatch_inside_a_rounded_legend_is_excluded() -> Result<()> {
        let im = RgbImage::from_fn(128, 64, |x, y| {
            Rgb(
                if y == 32 && !(50..110).contains(&x) || y == 25 && (56..77).contains(&x) {
                    BLUE
                } else if ((y == 18 || y == 40) && (52..108).contains(&x))
                    || ((x == 50 || x == 109) && (20..39).contains(&y))
                {
                    [192; 3]
                } else {
                    [255; 3]
                },
            )
        });
        let area = [[0., 0.], [128., 0.], [128., 64.], [0., 64.]];
        let r = trace(&im, &frame()?, &area, &params())?;
        assert!(r.parts.iter().flatten().all(|p| (p[1] - 32.5).abs() < 0.1));
        assert!(r.parts.iter().flatten().any(|p| p[0] > 122.));
        Ok(())
    }

    #[test]
    fn neutral_rendering_of_a_nominal_blue_stroke() -> Result<()> {
        let im = RgbImage::from_fn(32, 24, |_, y| {
            Rgb(if y == 12 { [142; 3] } else { [255; 3] })
        });
        let r = trace(
            &im,
            &frame()?,
            &AREA,
            &TraceParams {
                line_color: Some([32, 46, 66]),
                ..params()
            },
        )?;
        assert_eq!(r.parts[0].len(), 32);
        assert_eq!(r.line_color, [142; 3]);
        Ok(())
    }
    #[test]
    fn hidden_curve_leaves_a_gap_inside_a_legend_border() -> Result<()> {
        let image = RgbImage::from_fn(96, 32, |x, y| {
            Rgb(if y == 16 && !(36..60).contains(&x) {
                [0; 3]
            } else if ((x == 36 || x == 59) && (9..=23).contains(&y))
                || ((y == 9 || y == 23) && (36..60).contains(&x))
            {
                [161; 3]
            } else {
                [255; 3]
            })
        });
        let area = [[0., 0.], [96., 0.], [96., 32.], [0., 32.]];
        let r = trace(&image, &frame()?, &area, &TraceParams::default())?;
        assert_eq!(r.parts.len(), 2);
        assert!(r.parts.iter().flatten().all(|p| (p[1] - 16.5).abs() < 0.1));
        Ok(())
    }

    fn gray_chart(on_grid: bool, event: bool, curve: u8, grid: u8) -> Result<()> {
        let base = if on_grid { 32 } else { 39 };
        let im = RgbImage::from_fn(161, 96, |x, y| {
            let step = event && (68..94).contains(&x);
            let ink = y == if step { 12 } else { base }
                || event && [68, 93].contains(&x) && (12..=base).contains(&y);
            Rgb(if ink {
                [curve; 3]
            } else if x % 20 == 9 || y % 16 == 0 {
                [grid; 3]
            } else {
                [255; 3]
            })
        });
        let area = [[0., 0.], [161., 0.], [161., 96.], [0., 96.]];
        let found = trace(&im, &frame()?, &area, &TraceParams::default())?;
        assert_eq!(found.parts.len(), 1);
        let part = &found.parts[0];
        assert_eq!(part.first(), Some(&[0.5, base as f64 + 0.5]));
        assert_eq!(part.last(), Some(&[160.5, base as f64 + 0.5]));
        assert!(
            part.iter().all(|p| p[1] <= base as f64 + 0.5
                && p[1] >= if event { 12.5 } else { base as f64 + 0.5 })
        );
        if event {
            assert!(part.contains(&[80.5, 12.5]));
        }
        Ok(())
    }

    #[test]
    fn gray_level_overlapping_a_ruling_survives_between_events() -> Result<()> {
        gray_chart(true, true, 127, 176)
    }
    #[test]
    fn constant_gray_stroke_between_rulings_is_kept() -> Result<()> {
        gray_chart(false, false, 127, 176)
    }

    #[test]
    fn lighter_gray_level_on_a_darker_grid_is_kept() -> Result<()> {
        gray_chart(true, false, 153, 128)
    }

    #[test]
    fn plot_spines_inside_the_area_leave_the_whole_curve() -> Result<()> {
        let area = [[0., 0.], [180., 0.], [180., 96.], [0., 96.]];
        let image = RgbImage::from_fn(180, 96, |x, y| {
            let level = if x < 64 { 6 } else { 6 + (x - 64) / 3 };
            let curve = (5..175).contains(&x) && y == level;
            let side = ([2, 177].contains(&x) && (5..=91).contains(&y))
                || ([3, 93].contains(&y) && (2..=177).contains(&x));
            Rgb(if curve {
                [110; 3]
            } else if side {
                [20; 3]
            } else {
                [255; 3]
            })
        });
        let r = trace(&image, &frame()?, &area, &TraceParams::default())?;
        assert_eq!(r.parts.len(), 1);
        assert_eq!(r.parts[0].len(), 170);
        assert_eq!(r.parts[0][0], [5.5, 6.5]);
        assert_eq!(r.parts[0][169], [174.5, 42.5]);
        Ok(())
    }

    #[test]
    fn a_single_visible_side_does_not_pull_the_path_to_an_edge() -> Result<()> {
        let area = [[0., 0.], [120., 0.], [120., 80.], [0., 80.]];
        for which in 0..4 {
            let image = RgbImage::from_fn(120, 80, |x, y| {
                let side = [x == 2, x == 117, y == 2, y == 77][which];
                let data = (5..115).contains(&x) && y == 16 + x / 5;
                Rgb(if side {
                    [12; 3]
                } else if data {
                    [128; 3]
                } else {
                    [255; 3]
                })
            });
            let r = trace(&image, &frame()?, &area, &TraceParams::default())?;
            assert_eq!(
                r.parts,
                [(5..115)
                    .map(|x| [f64::from(x) + 0.5, f64::from(16 + x / 5) + 0.5])
                    .collect::<Vec<_>>()]
            );
        }
        Ok(())
    }

    #[test]
    fn constant_near_top_without_a_frame_is_kept() -> Result<()> {
        let im = RgbImage::from_fn(96, 48, |_, y| Rgb(if y == 2 { [85; 3] } else { [255; 3] }));
        let area = [[0., 0.], [96., 0.], [96., 48.], [0., 48.]];
        let r = trace(&im, &frame()?, &area, &TraceParams::default())?;
        assert_eq!(
            r.parts,
            [(0..96)
                .map(|x| [f64::from(x) + 0.5, 2.5])
                .collect::<Vec<_>>()]
        );
        Ok(())
    }

    #[test]
    fn a_near_edge_plateau_can_turn_back_into_the_plot() -> Result<()> {
        let area = [[0., 0.], [180., 0.], [180., 96.], [0., 96.]];
        let image = RgbImage::from_fn(180, 96, |x, y| {
            let level = if x < 143 { 3 } else { 3 + (x - 143) / 2 };
            Rgb(if y == level {
                [100; 3]
            } else if x % 20 == 3 || y % 17 == 11 {
                [176; 3]
            } else {
                [255; 3]
            })
        });
        let r = trace(&image, &frame()?, &area, &TraceParams::default())?;
        assert_eq!(
            r.parts,
            [(0..180)
                .map(|x| [
                    f64::from(x) + 0.5,
                    f64::from(if x < 143 { 3 } else { 3 + (x - 143) / 2 }) + 0.5
                ])
                .collect::<Vec<_>>()]
        );
        Ok(())
    }

    #[test]
    fn dark_signal_wins_over_a_partly_occluded_tinted_grid() -> Result<()> {
        let image = RgbImage::from_fn(180, 80, |x, y| {
            let middle = 39. + (x as f64 / 32.).sin() * 11.;
            let curve = (y as f64 - middle).abs() < 3. + f64::from((x * 7) % 13);
            Rgb(if curve {
                [51, 23, 26]
            } else if x % 30 == 15 || [7, 28, 39, 66].contains(&y) {
                [198, 219, 239]
            } else {
                [255; 3]
            })
        });
        let area = [[0., 0.], [180., 0.], [180., 80.], [0., 80.]];
        let r = trace(&image, &frame()?, &area, &TraceParams::default())?;
        assert_eq!(r.line_color, [51, 23, 26]);
        assert!(r.parts.iter().flatten().count() >= 180);
        Ok(())
    }

    fn rotated_ruling_error(jitter: f64) -> Result<()> {
        let angle = 0.4_f64.to_radians();
        let grid = Frame::new([4., 90.], [244., 90. + 240. * angle.tan()], [4., 3.])?;
        let marks = Frame::new(
            [4., 90.],
            [244., 90. + 240. * angle.tan() + jitter],
            [4., 3.],
        )?;
        // The window builds the search area from the same marks.
        let area = [[0., 0.], [240., 0.], [240., 84.], [0., 84.]].map(|p| marks.to_pixel(p));
        let image = RgbImage::from_fn(250, 98, |x, y| {
            let [s, t] = grid.to_axes([f64::from(x) + 0.5, f64::from(y) + 0.5]);
            let line = (t - 14. - 0.20 * s).abs() <= 0.76;
            let ruling = (s + 7.).rem_euclid(34.) < 1.35 || (t + 3.).rem_euclid(17.) < 1.35;
            Rgb(if line {
                [100, 100, 120]
            } else if ruling {
                [176; 3]
            } else {
                [255; 3]
            })
        });
        let r = trace(&image, &marks, &area, &TraceParams::default())?;
        let points: Vec<_> = r.parts.iter().flatten().map(|&p| grid.to_axes(p)).collect();
        assert!(points.len() >= 230);
        assert!(points.iter().all(|[s, t]| (t - 14. - 0.2 * s).abs() < 2.));
        Ok(())
    }
    #[test]
    fn tilted_grid_is_removed_when_tracing_in_image_columns() -> Result<()> {
        rotated_ruling_error(0.)
    }

    #[test]
    fn one_pixel_axis_error_does_not_leave_spurs() -> Result<()> {
        rotated_ruling_error(1.)?;
        rotated_ruling_error(-1.)
    }

    #[test]
    fn isolated_lettering_is_not_a_curve() -> Result<()> {
        let image = RgbImage::from_fn(96, 32, |x, y| {
            Rgb(
                if (31..51).contains(&x) && (8..19).contains(&y) && (x % 4 != 0 || y == 8) {
                    BLUE
                } else {
                    [255; 3]
                },
            )
        });
        let area = [[0., 0.], [96., 0.], [96., 32.], [0., 32.]];
        for p in [params(), TraceParams::default()] {
            assert!(trace(&image, &frame()?, &area, &p)?.parts.is_empty());
        }
        Ok(())
    }

    #[test]
    fn one_pixel_mark_error_keeps_original_sampling_columns() -> Result<()> {
        let image = RgbImage::from_fn(32, 24, |x, y| {
            Rgb(if y == 16 || (x == 15 && (4..16).contains(&y)) {
                BLUE
            } else {
                [255; 3]
            })
        });
        let straight = Frame::new([0., 20.], [500., 20.], [0., 1.])?;
        let tilted = Frame::new([0., 20.], [500., 21.], [0., 1.])?;
        assert_eq!(
            trace(&image, &straight, &AREA, &params())?.parts,
            trace(&image, &tilted, &AREA, &params())?.parts
        );
        Ok(())
    }

    #[test]
    fn rejects_empty_search_area_and_invalid_thresholds() -> Result<()> {
        let image = RgbImage::new(32, 24);
        for area in [[[1., 2.]; 4], AREA.map(|[x, y]| [x - 32., y])] {
            assert!(matches!(
                trace(&image, &frame()?, &area, &params()),
                Err(Error::InvalidArea)
            ));
        }
        let p = TraceParams {
            strong_threshold: f32::NAN,
            ..params()
        };
        assert!(matches!(
            trace(&image, &frame()?, &AREA, &p),
            Err(Error::InvalidTraceParams)
        ));
        Ok(())
    }

    #[test]
    fn zero_gap_limit_keeps_missing_columns_open_and_blank_images_stay_empty() -> Result<()> {
        let mut im = RgbImage::from_pixel(32, 24, Rgb([255; 3]));
        let blank = trace(&im, &frame()?, &AREA, &params())?;
        assert!(blank.parts.is_empty());
        for x in (0..14).chain(18..32) {
            im.put_pixel(x, 12, Rgb(BLUE));
        }
        let r = trace(
            &im,
            &frame()?,
            &AREA,
            &TraceParams {
                max_gap_px: 0.,
                ..params()
            },
        )?;
        assert_eq!(r.parts.iter().map(Vec::len).collect::<Vec<_>>(), [14, 14]);
        Ok(())
    }
}
