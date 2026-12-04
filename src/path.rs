use crate::{Frame, TraceParams, profile::Run};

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
                if next.iter().any(upright) {
                    if paired >= MIN_BOX_SIDE {
                        boxes.push((left, left + dx + 1, lo, hi));
                        break;
                    }
                    if dx <= CORNER_COLUMNS {
                        continue;
                    }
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
) -> Vec<Option<Run>> {
    let mut history = Vec::with_capacity(columns.len());
    let mut previous: &[Run] = &[];
    let mut scores = vec![0.];
    for current in columns {
        let gap = previous.len();
        let mut parents = Vec::with_capacity(current.len() + 1);
        let mut next = Vec::with_capacity(current.len() + 1);
        for run in current {
            let mut best = scores[gap] - params.gap_open;
            let mut parent = gap;
            for (i, old) in previous.iter().enumerate() {
                let separation = (old.start - run.end).max(run.start - old.end).max(0.);
                let score = scores[i] - params.jump_penalty * separation;
                if score > best {
                    (best, parent) = (score, i);
                }
            }
            // Saturate the reward so a tall glyph cannot buy a long jump.
            let strength = f64::from((run.peak / typical_peak).min(1.));
            next.push(best + run.mass.min(2.) * (0.5 + 0.5 * strength));
            parents.push(parent);
        }
        let (mut best, mut parent) = (scores[gap], gap);
        for (i, &score) in scores[..gap].iter().enumerate() {
            if score - params.gap_open > best {
                (best, parent) = (score - params.gap_open, i);
            }
        }
        next.push(best - params.gap_penalty);
        parents.push(parent);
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

pub(crate) fn polylines(
    selected: &[Option<Run>],
    first: i64,
    lattice: &Frame,
    width: f64,
) -> Vec<Vec<[f64; 2]>> {
    let mut parts = Vec::new();
    let mut part = Vec::new();
    let mut previous_t: Option<f64> = None;
    for (i, run) in selected.iter().enumerate() {
        let Some(run) = run else {
            if !part.is_empty() {
                parts.push(std::mem::take(&mut part));
            }
            previous_t = None;
            continue;
        };
        let s = first as f64 + i as f64;
        let end = if run.hi - run.lo > (2.5 * width + 1.).max(3.) {
            let mut a = run.lo + width / 2.;
            let mut b = run.hi - width / 2.;
            let reverse = if let Some(last) = previous_t {
                (b - last).abs() < (a - last).abs()
            } else {
                selected
                    .get(i + 1)
                    .and_then(|run| *run)
                    .is_some_and(|r| (a - r.center).abs() < (b - r.center).abs())
            };
            if reverse {
                std::mem::swap(&mut a, &mut b);
            }
            part.push(lattice.to_pixel([s, a]));
            b
        } else {
            run.center
        };
        part.push(lattice.to_pixel([s, end]));
        previous_t = Some(end);
    }
    if !part.is_empty() {
        parts.push(part);
    }
    parts
}
