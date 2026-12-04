// An opaque legend has a closed light border. Disconnected ink enclosed by
// that border (a swatch or lettering) cannot establish a continuation.
use crate::region::Region;

const BORDER_TONE: std::ops::RangeInclusive<u8> = 90..=241; // Light gray borders are distinct from paper and dark lettering.
const BORDER_VARIATION: u8 = 3; // Small intensity changes preserve a continuous border.
const MIN_BOX_HEIGHT: usize = 8; // The two borders enclose at least a text line.
const CORNER: usize = 3; // Rounded corners displace the ends of the two borders.
const INTERIOR_INK: f32 = 0.15; // Visible coverage connects a swatch to the surrounding curve.
struct Border {
    x: usize,
    end: usize,
    y: usize,
}

pub(crate) fn suppress(region: &Region<'_>, alpha: &mut [f32]) {
    let w = region.xs.len();
    let gray = |x: usize, y: usize| {
        let x = region.xs.start + x as u32;
        if !region.rows[y].contains(&x) {
            return 255;
        }
        region.image.get_pixel(x, region.ys.start + y as u32).0[1]
    };
    let max_border = w * 2 / 3; // A legend leaves at least one third of the plot exposed.
    let mut borders: Vec<Border> = Vec::new();
    for y in 0..region.ys.len() {
        let mut x = 0;
        while x < w {
            let a = x;
            let shade = gray(x, y);
            x += 1;
            if !BORDER_TONE.contains(&shade) {
                continue;
            }
            while x < w && gray(x, y).abs_diff(shade) <= BORDER_VARIATION {
                x += 1;
            }
            // A swatch and its text need space; a grid line spans the plot.
            if x - a < MIN_BOX_HEIGHT || x - a > max_border {
                continue;
            }
            let bottom = Border { x: a, end: x, y };
            for top in borders.iter().rev().take_while(|t| y - t.y <= x - a) {
                if y - top.y < MIN_BOX_HEIGHT
                    || a.abs_diff(top.x) > CORNER
                    || x.abs_diff(top.end) > CORNER
                {
                    continue;
                }
                const BEYOND: usize = 7; // A ruling continues several pixels past the corner of a cell.
                const TONE_DRIFT: u8 = 7; // Beyond a corner a ruling retains its core shade.
                let extends = |row: usize| {
                    [a.checked_sub(BEYOND), x.checked_add(BEYOND - 1)]
                        .into_iter()
                        .flatten()
                        .any(|col| col < w && gray(col, row).abs_diff(shade) < TONE_DRIFT)
                };
                if !extends(top.y) && !extends(y) {
                    remove_interior(alpha, w, top, &bottom);
                    break;
                }
            }
            borders.push(bottom);
        }
    }
}

fn remove_interior(alpha: &mut [f32], w: usize, top: &Border, bottom: &Border) {
    let x0 = top.x.min(bottom.x).saturating_sub(CORNER);
    let x1 = (top.end.max(bottom.end) + CORNER).min(w);
    let y0 = top.y;
    let y1 = bottom.y;
    let width = x1 - x0;
    let mut exposed = vec![false; width * (y1 - y0 + 1)];
    let mut pending = Vec::new();
    for y in y0..=y1 {
        for x in x0..x1 {
            if (x < x0 + CORNER || x + CORNER >= x1 || y == y0 || y == y1)
                && alpha[y * w + x] >= INTERIOR_INK
            {
                exposed[(y - y0) * width + x - x0] = true;
                pending.push((x, y));
            }
        }
    }
    while let Some((x, y)) = pending.pop() {
        for yy in y.saturating_sub(1).max(y0)..=(y + 1).min(y1) {
            for xx in x.saturating_sub(1).max(x0)..(x + 2).min(x1) {
                let visited = &mut exposed[(yy - y0) * width + xx - x0];
                if !*visited && alpha[yy * w + xx] >= INTERIOR_INK {
                    *visited = true;
                    pending.push((xx, yy));
                }
            }
        }
    }
    for y in y0 + 1..y1 {
        for x in x0 + 1..x1 - 1 {
            if !exposed[(y - y0) * width + x - x0] && alpha[y * w + x] >= INTERIOR_INK {
                alpha[y * w + x] = 0.;
            }
        }
    }
}
