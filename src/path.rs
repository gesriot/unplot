use crate::{Frame, TraceParams, profile::Run};

/// At each column the last state is the gap. Only backpointers need the whole history.
pub(crate) fn viterbi(columns: &[Vec<Run>], params: &TraceParams) -> Vec<Option<Run>> {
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
            next.push(best + run.mass.min(2.));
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
