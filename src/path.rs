use crate::{TraceParams, profile::Run, vertical::StrokePart};

const COMB_RUNS: usize = 5; // Repeated neighboring fragments can confirm a common vertical.
const MIN_ELONGATION: f64 = 5.; // A dash needs a distinct major axis for projecting its ends.
const PAIR_MASS: f64 = 1.4; // An isolated pair must carry more ink than a single pen cross section.
const MIN_AXIS_TILT: f64 = 0.13; // An almost axial dash needs no transverse endpoint correction.
const PLATEAU_DRIFT: f64 = 0.65; // Neighboring centers on a horizontal arm agree within a pixel.
const LINK_PEAK: f32 = 0.69; // Isolated oblique joins require two visible cores.
const PAIR_PEAK: f32 = 0.63; // A pair of isolated vertical fragments needs stronger endpoints.
const CHAIN_PEAK: f32 = 0.43; // Repeated collinear dashes support weaker endpoints.
const MIN_COMB_PEAK: f32 = 0.55; // Several aligned marks can corroborate a faint vertical limb.
const MAX_RUN_REWARD: f64 = 2.; // A tall glyph cannot pay for a long jump by its mass alone.
const MIN_CURVE_SUPPORT: usize = 12; // Detached grid dots cannot establish an alternative continuous curve.
const MAX_DOT_HEIGHT: f64 = 12.; // Only short fragments of a measured ruling are removed.
// Seven pixels per side distinguish a rectangle from the corners of a thick step.
const MIN_BOX_SIDE: usize = 7;
// Legend sides are thin, allowing a couple of pixels for antialiasing at corners.
const MAX_EDGE_THICKNESS: f64 = 5.;
const CORNER_TOLERANCE: f64 = 2.5;
const CORNER_COLUMNS: usize = 2;

// Four connected sides form a closed contour. A single-valued curve can
// cross such a contour but cannot itself trace both of its horizontal sides.
pub(crate) fn exclude_boxes(columns: &mut [Vec<Run>]) {
    let mut boxes = Vec::new();
    for (left, column) in columns.iter().enumerate() {
        for side in column.iter().filter(|r| r.hi - r.lo >= MIN_BOX_SIDE as f64) {
            let (lo, hi) = (side.lo, side.hi);
            let upright = |r: &Run| {
                (r.lo - lo).abs() < CORNER_TOLERANCE && (r.hi - hi).abs() < CORNER_TOLERANCE
            };
            let edge = |r: &Run, h: f64| {
                r.hi - r.lo < MAX_EDGE_THICKNESS && (r.center - h).abs() < CORNER_TOLERANCE
            };
            let mut paired = 0;
            for (dx, next) in columns[left + 1..].iter().enumerate() {
                if next.iter().any(upright) && paired >= MIN_BOX_SIDE {
                    boxes.push((left, left + dx + 1, lo, hi));
                    break;
                }
                if next.iter().any(|r| edge(r, lo)) && next.iter().any(|r| edge(r, hi)) {
                    paired += 1;
                } else if dx >= CORNER_COLUMNS && dx + 1 > paired + CORNER_COLUMNS {
                    break;
                }
            }
        }
    }
    for (left, right, lo, hi) in boxes {
        for (i, column) in columns[left..=right].iter_mut().enumerate() {
            column.retain(|r| {
                let wall = (i <= CORNER_COLUMNS || right - left - i <= CORNER_COLUMNS)
                    && (r.lo - lo).abs() < CORNER_TOLERANCE
                    && (r.hi - hi).abs() < CORNER_TOLERANCE;
                let edge = r.hi - r.lo < MAX_EDGE_THICKNESS
                    && ((r.center - lo).abs() < CORNER_TOLERANCE
                        || (r.center - hi).abs() < CORNER_TOLERANCE);
                !wall && !edge
            });
        }
    }
}

/// At each column the last state is the gap. Only backpointers need the whole history.
pub(crate) fn viterbi(
    columns: &[Vec<Run>],
    params: &TraceParams,
    typical_peak: f32,
    penalty: impl Fn(usize, f64) -> f64,
) -> Vec<Option<Run>> {
    let mut history = Vec::with_capacity(columns.len());
    let mut previous: &[Run] = &[];
    let mut scores = vec![0.];
    for (x, current) in columns.iter().enumerate() {
        let gap = previous.len();
        let mut parents = Vec::with_capacity(current.len() + 1);
        let mut next = Vec::with_capacity(current.len() + 1);
        for run in current.iter().map(Some).chain(std::iter::once(None)) {
            let mut best = scores[gap] - if run.is_some() { params.gap_open } else { 0. };
            let mut parent = gap;
            for (i, old) in previous.iter().enumerate() {
                let cost = run.map_or(params.gap_open, |r| {
                    params.jump_penalty * (old.start - r.end).max(r.start - old.end).max(0.)
                });
                if scores[i] - cost > best {
                    (best, parent) = (scores[i] - cost, i);
                }
            }
            let reward = run.map_or(-params.gap_penalty, |r| {
                let strength = f64::from((r.peak / typical_peak).min(1.));
                r.mass.min(MAX_RUN_REWARD) * (0.5 + 0.5 * strength) - penalty(x, r.center)
            });
            next.push(best + reward);
            parents.push(parent);
        }
        history.push(parents);
        scores = next;
        previous = current;
    }
    let mut state = scores
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))
        .expect("each column has a gap state")
        .0;
    let mut selected = vec![None; columns.len()];
    for i in (0..columns.len()).rev() {
        selected[i] = columns[i].get(state).copied();
        state = history[i][state];
    }
    selected
}

type Point = [f64; 2];

#[derive(Clone, Copy)]
struct Link {
    ids: [usize; 2],
    ends: [Point; 2],
    knee: Option<Point>,
    distance: f64,
}

fn root(parents: &mut [usize], mut i: usize) -> usize {
    while parents[i] != i {
        parents[i] = parents[parents[i]];
        i = parents[i];
    }
    i
}

// Connect observed 8-neighbors first. Two sides of a solid peak or a glyph
// usually already belong to one component and need no invented shortcut.
fn components(columns: &[Vec<Run>]) -> (Vec<usize>, Vec<usize>) {
    let mut offsets = vec![0];
    for c in columns {
        offsets.push(offsets.last().copied().unwrap_or(0) + c.len());
    }
    let mut ids: Vec<_> = (0..*offsets.last().expect("offsets include the end")).collect();
    for i in 1..columns.len() {
        let previous = &columns[i - 1];
        let mut k = 0;
        for (j, run) in columns[i].iter().enumerate() {
            while k < previous.len() && previous[k].end < run.start {
                k += 1;
            }
            for (n, r) in previous[k..].iter().enumerate() {
                if r.start > run.end {
                    break;
                }
                let a = root(&mut ids, offsets[i] + j);
                let b = root(&mut ids, offsets[i - 1] + k + n);
                ids[a] = b;
            }
        }
    }
    for i in 0..ids.len() {
        ids[i] = root(&mut ids, i);
    }
    (offsets, ids)
}

pub(crate) fn exclude_dots(
    columns: &mut [Vec<Run>],
    limits: &[std::ops::RangeInclusive<i64>],
    limit: f64,
    edge: f64,
    dot: impl Fn(usize, f64) -> (bool, bool),
) {
    // A train of short runs reaching both edges is also visible directly in
    // the sampling column. Leave a hole for the curve to cross on its own slope.
    for (c, range) in columns.iter_mut().zip(limits) {
        if c.len() >= 2
            && c[0].start <= *range.start() as f64 + edge
            && c[c.len() - 1].end >= *range.end() as f64 - edge
            && c.windows(2).all(|p| p[1].start - p[0].end <= limit)
        {
            c.retain(|r| r.end - r.start > MAX_DOT_HEIGHT);
        }
    }
    // On a measured ruling, keep each crossing component and drop detached dots.
    let (offsets, ids) = components(columns);
    let mut flags = vec![(true, true); ids.len()];
    let mut support = vec![0; ids.len()];
    for (i, c) in columns.iter().enumerate() {
        for (j, r) in c.iter().enumerate() {
            let (grid, level) = dot(i, r.center);
            let id = ids[offsets[i] + j];
            let f = &mut flags[id];
            f.0 &= grid && r.end - r.start <= MAX_DOT_HEIGHT;
            f.1 &= (level || grid) && r.end - r.start <= MAX_DOT_HEIGHT;
            support[id] += usize::from(!grid && !level);
        }
    }
    let evidence = offsets
        .windows(2)
        .filter(|w| {
            ids[w[0]..w[1]]
                .iter()
                .any(|&id| support[id] >= MIN_CURVE_SUPPORT)
        })
        .count();
    let alternative = evidence * 2 > columns.len();
    for (i, c) in columns.iter_mut().enumerate() {
        let mut group = ids[offsets[i]..offsets[i + 1]].iter();
        c.retain(|_| {
            let (grid, level) = flags[*group.next().expect("one component per run")];
            !(grid || level && alternative)
        });
    }
}

pub(crate) struct Repairs {
    pub(crate) fragmented: bool,
    // Sparse rows of replacement pigment, indexed by sampling column.
    columns: Vec<std::collections::BTreeMap<i64, f32>>,
}

impl Repairs {
    pub(crate) fn alpha(&self, x: usize, y: i64) -> f32 {
        self.columns
            .get(x)
            .and_then(|c| c.get(&y))
            .copied()
            .unwrap_or(0.)
    }

    fn paint(
        &mut self,
        a: Point,
        b: Point,
        width: f64,
        peak: f32,
        sample: &impl Fn(usize, i64) -> f32,
        weak: f32,
    ) {
        let [dx, dy] = [b[0] - a[0], b[1] - a[1]];
        let len2 = dx * dx + dy * dy;
        if len2 == 0. {
            return;
        }
        let radius = width / 2. + 0.5;
        let start = (a[0].min(b[0]) - radius).ceil().max(0.) as usize;
        let stop = ((a[0].max(b[0]) + radius).floor() as usize + 1).min(self.columns.len());
        for (x, column) in self.columns.iter_mut().enumerate().take(stop).skip(start) {
            for y in
                (a[1].min(b[1]) - radius).ceil() as i64..=(a[1].max(b[1]) + radius).floor() as i64
            {
                let (sx, sy) = (x as f64 - a[0], y as f64 - a[1]);
                let f = (sx * dx + sy * dy) / len2;
                if !(0. ..=1.).contains(&f) {
                    continue;
                }
                let alpha = (radius - (sx - f * dx).hypot(sy - f * dy)).clamp(0., 1.) as f32 * peak;
                if alpha >= weak && sample(x, y) < weak {
                    column
                        .entry(y)
                        .and_modify(|v| *v = v.max(alpha))
                        .or_insert(alpha);
                }
            }
        }
    }

    pub(crate) fn marked(
        &self,
        parts: &[StrokePart],
        frame: &crate::Frame,
        first: i64,
    ) -> Vec<[Point; 2]> {
        let mut fills = Vec::new();
        if self.columns.iter().all(|c| c.is_empty()) {
            return fills;
        }
        for e in parts.iter().flat_map(|p| p.points.windows(2)) {
            let [a, b] = [frame.to_axes(e[0]), frame.to_axes(e[1])];
            let col = |s: f64| (s.round() as i64 - first) as usize;
            let lo = col(a[0].min(b[0])).min(self.columns.len());
            let hi = col(a[0].max(b[0]))
                .saturating_add(1)
                .min(self.columns.len());
            if lo >= hi || self.columns[lo..hi].iter().all(|c| c.is_empty()) {
                continue;
            }
            let d = [b[0] - a[0], b[1] - a[1]];
            let n = (4. * d[0].hypot(d[1])).ceil() as usize;
            let at = |i: f64| [a[0] + d[0] * i / n as f64, a[1] + d[1] * i / n as f64];
            let mut start = None;
            for i in 0..=n {
                let marked = i < n && {
                    let p = at(i as f64 + 0.5);
                    self.alpha(col(p[0]), p[1].round() as i64) > 0.
                };
                if marked {
                    start.get_or_insert(i);
                } else if let Some(j) = start.take() {
                    fills.push([frame.to_pixel(at(j as f64)), frame.to_pixel(at(i as f64))]);
                }
            }
        }
        fills
    }
}

pub(crate) fn repair(
    columns: &mut [Vec<Run>],
    contains: impl Fn(usize, i64) -> bool,
    width: f64,
    limit: f64,
    params: &TraceParams,
    peak: f32,
    sample: impl Fn(usize, i64) -> f32,
) -> Repairs {
    let mut patches = Repairs {
        fragmented: false,
        columns: (0..columns.len()).map(|_| Default::default()).collect(),
    };
    if limit <= 0. {
        return patches;
    }
    let (offsets, ids) = components(columns);
    let mut moments = vec![[0.; 6]; ids.len()];
    let mut bounds = vec![(usize::MAX, 0); ids.len()];
    for (i, col) in columns.iter().enumerate() {
        for j in 0..col.len() {
            let id = ids[offsets[i] + j];
            let r = col[j];
            let x = i as f64;
            let y = r.center;
            for (sum, v) in moments[id].iter_mut().zip([
                1.,
                x,
                y,
                x * x,
                x * y,
                y * y + (r.hi - r.lo).powi(2) / 12.,
            ]) {
                *sum += r.mass * v;
            }
            let span = &mut bounds[id];
            span.0 = span.0.min(i);
            span.1 = i;
        }
    }
    // A continuous body occupying most columns needs only a link between
    // exposed ends. Detached lettering inside a long hole has no such support.
    let large_span = (columns.len() / 12).max(MIN_CURVE_SUPPORT); // A continuous body spans multiple columns.
    let large = |id: usize| bounds[id].1 - bounds[id].0 >= large_span;
    let solid_min = columns.len() * 3 / 4; // A solid curve has long connected ink in most columns.
    let solid = columns
        .iter()
        .enumerate()
        .filter(|(i, c)| (0..c.len()).any(|j| large(ids[offsets[*i] + j])))
        .count()
        > solid_min;
    patches.fragmented = !solid;
    let comb = |col: &[Run]| {
        col.windows(COMB_RUNS).any(|w| {
            w.windows(2)
                .all(|p| p[1].start - p[0].end <= limit && p[0].peak >= MIN_COMB_PEAK * peak)
        })
    };
    let comb_min = columns.len() / 10; // Recurring columns of dashes corroborate a perforated curve.
    let perforated = columns.iter().filter(|c| comb(c)).count() > comb_min;
    // Fit the long axis of individual straight dashes. The nearest ink in
    // two thick strokes can be on their flanks rather than on the centerline.
    let max_variance = width * width / 4.; // A straight dash fits inside the transverse pen radius.
    let axis = |id: usize, p: Point| {
        let [n, x, y, xx, xy, yy] = moments[id];
        let (cx, cy) = (x / n, y / n);
        let (xx, xy, yy) = (xx / n - cx * cx, xy / n - cx * cy, yy / n - cy * cy);
        let d = (xx - yy).hypot(2. * xy);
        let major = (xx + yy + d) / 2.;
        let minor = (xx + yy - d) / 2.;
        if major <= MIN_ELONGATION * minor.max(0.25) || minor > max_variance {
            return p;
        }
        let angle = (2. * xy).atan2(xx - yy) / 2.;
        let (v, u) = angle.sin_cos();
        if u.abs().min(v.abs()) < MIN_AXIS_TILT {
            return p;
        }
        let normal = (p[1] - cy) * u - (p[0] - cx) * v;
        [p[0] + normal * v, p[1] - normal * u]
    };
    let mut links = Vec::new();
    for (i, col) in columns.iter().enumerate() {
        let repeated = perforated || (!solid && comb(col));
        let joins_plateau = (0..col.len()).any(|k| {
            let id = ids[offsets[i] + k];
            large(id) && (i == bounds[id].0 || i == bounds[id].1)
        });
        // Several short collinear strokes expose the same upright even when its
        // flanks touch elsewhere, as on a narrow pulse or a steep return limb.
        for (k, pair) in col.windows(2).enumerate() {
            let (a, b) = (pair[0], pair[1]);
            let gap = b.start - a.end;
            if solid && !repeated && !joins_plateau
                || gap > limit
                || a.peak.min(b.peak) < (if repeated { CHAIN_PEAK } else { PAIR_PEAK }) * peak
            {
                continue;
            }
            let close_above = k > 0 && a.start - col[k - 1].end <= limit;
            let close_below = k + 2 < col.len() && col[k + 2].start - b.end <= limit;
            if !close_above
                && !close_below
                && (solid && !repeated || a.mass.min(b.mass) < width * PAIR_MASS)
            {
                continue;
            }
            // Observed thick rows get filled independently on each sampling column.
            for y in a.end.ceil() as i64..=b.start.floor() as i64 {
                patches.columns[i].insert(y, a.peak.min(b.peak));
            }
        }
        for (k, a) in col.iter().enumerate() {
            let id = ids[offsets[i] + k];
            let stop = columns
                .len()
                .min(i.saturating_add(limit.ceil() as usize).saturating_add(2));
            for j in i..stop {
                let dx = (j - i) as f64;
                let candidate = &columns[j];
                let pos = candidate.partition_point(|r| r.end + limit < a.start);
                for (n, b) in candidate[pos..].iter().enumerate() {
                    if b.start > a.end + limit {
                        break;
                    }
                    let other = ids[offsets[j] + pos + n];
                    if id == other || (i == j && k >= pos + n) {
                        continue;
                    }
                    if solid
                        && !(large(id)
                            && large(other)
                            && bounds[id].1 <= bounds[other].0 + 1
                            && i + 2 >= bounds[id].1
                            && j <= bounds[other].0 + 2)
                    {
                        continue;
                    }
                    if a.peak.min(b.peak) < LINK_PEAK * peak {
                        continue;
                    }
                    let contact = |r: &Run, y: f64| {
                        let margin = (width / 2.).min((r.hi - r.lo) / 2.);
                        y.clamp(r.lo + margin, r.hi - margin)
                    };
                    let ay = contact(a, b.center);
                    let by = contact(b, ay);
                    let upright = |r: &Run| r.hi - r.lo > 2. * width + 1.;
                    let flat = |x: usize, r: &Run| {
                        [x.checked_sub(1), x.checked_add(1)]
                            .into_iter()
                            .flatten()
                            .filter_map(|s| columns.get(s))
                            .any(|c| {
                                c.iter().any(|v| {
                                    (v.center - r.center).abs() < PLATEAU_DRIFT
                                        && v.end - v.start <= width + 2.
                                })
                            })
                    };
                    let knee = if upright(a) && !upright(b) && flat(j, b) {
                        Some([i as f64, by])
                    } else if upright(b) && !upright(a) && flat(i, a) {
                        Some([j as f64, ay])
                    } else {
                        None
                    };
                    let distance = if knee.is_some() {
                        dx + (by - ay).abs()
                    } else {
                        dx.hypot(by - ay)
                    };
                    if distance <= limit + 1. {
                        links.push(Link {
                            ids: [id, other],
                            ends: [[i as f64, ay], [j as f64, by]],
                            knee,
                            distance,
                        });
                    }
                }
            }
        }
    }
    links.sort_by(|a, b| a.distance.total_cmp(&b.distance));
    // Use the shortest supported links first, without closing loops in the ink.
    let mut parents = ids;
    for link in links {
        let [a, b] = link.ids.map(|id| root(&mut parents, id));
        if a == b {
            continue;
        }
        parents[a] = b;
        let [mut p, mut q] = link.ends;
        if link.knee.is_none() && !solid {
            p = axis(link.ids[0], p);
            q = axis(link.ids[1], q);
        }
        let knee = link.knee.unwrap_or(q);
        patches.paint(p, knee, width, peak, &sample, params.weak_threshold);
        patches.paint(knee, q, width, peak, &sample, params.weak_threshold);
    }
    for (x, (column, patch)) in columns.iter_mut().zip(&mut patches.columns).enumerate() {
        patch.retain(|y, _| contains(x, *y));
        let mut rows = patch.keys().copied();
        let Some(mut lo) = rows.next() else { continue };
        let mut hi = rows.next_back().unwrap_or(lo);
        let i = column.partition_point(|r| r.end < (lo - 1) as f64);
        let j = column.partition_point(|r| r.start <= (hi + 1) as f64);
        for r in &column[i..j] {
            lo = lo.min(r.start.ceil() as i64);
            hi = hi.max(r.end.floor() as i64);
        }
        let mut old = column[i..j].iter().peekable();
        let replacement = crate::profile::runs(
            (lo..=hi).map(|y| {
                while old.peek().is_some_and(|r| r.end < y as f64) {
                    old.next();
                }
                let observed = if old.peek().is_some_and(|r| r.start <= y as f64) {
                    sample(x, y)
                } else {
                    0.
                };
                (y, observed.max(patch.get(&y).copied().unwrap_or(0.)))
            }),
            params,
        );
        column.splice(i..j, replacement);
    }
    patches
}

// Subthreshold endpoints sometimes survive as separate selected portions.
pub(crate) fn join(
    parts: Vec<StrokePart>,
    frame: &crate::Frame,
    limit: f64,
    filled: &mut Vec<[Point; 2]>,
    band: Option<&crate::guide::Band>,
) -> Vec<StrokePart> {
    let mut joined: Vec<StrokePart> = Vec::with_capacity(parts.len());
    for part in parts {
        if let Some(left) = joined.last_mut()
            && limit > 0.
        {
            let p = *left.points.last().expect("a traced part contains a vertex");
            let q = part.points[0];
            let [a, b] = [frame.to_axes(p), frame.to_axes(q)];
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            if dx >= 0.
                && dx.hypot(dy) <= limit + 1.
                && band.is_none_or(|band| band.permits_join(a, b))
            {
                filled.push([p, q]);
                left.points.extend(part.points);
                left.band.extend(part.band);
                continue;
            }
        }
        joined.push(part);
    }
    joined
}
