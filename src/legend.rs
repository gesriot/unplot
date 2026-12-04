// An opaque legend has a closed light border. Disconnected ink enclosed by
// that border (a swatch or lettering) cannot establish a continuation.
use crate::region::Region;

struct Border {
    x: usize,
    end: usize,
    y: usize,
    shade: u8,
}

pub(crate) fn suppress(region: &Region<'_>, alpha: &mut [f32]) {
    let w = region.xs.len();
    let gray = |x: usize, y: usize| {
        let x = region.xs.start + x as u32;
        if !region.rows[y].contains(&x) {
            return 255;
        }
        let [r, g, b] = region.image.get_pixel(x, region.ys.start + y as u32).0;
        if r.max(g).max(b) - r.min(g).min(b) > 6 {
            255
        } else {
            g
        }
    };
    let mut borders: Vec<Border> = Vec::new();
    for y in 0..region.ys.len() {
        let mut x = 0;
        while x < w {
            let a = x;
            let shade = gray(x, y);
            x += 1;
            if !(90..=241).contains(&shade) {
                continue;
            }
            while x < w && gray(x, y).abs_diff(shade) <= 3 {
                x += 1;
            }
            // A swatch and its text need space; a grid line spans the plot.
            if x - a < 20 || (x - a) * 3 > w * 2 {
                continue;
            }
            let bottom = Border {
                x: a,
                end: x,
                y,
                shade,
            };
            for top in borders.iter().rev().take_while(|t| y - t.y <= x - a) {
                if y - top.y < 8
                    || a.abs_diff(top.x) > 3
                    || x.abs_diff(top.end) > 3
                    || shade.abs_diff(top.shade) > 14
                {
                    continue;
                }
                let has_side = |side: usize| {
                    (top.y + 2..y - 1)
                        .filter(|&row| {
                            (side.saturating_sub(4)..=(side + 4).min(w - 1))
                                .any(|col| gray(col, row).abs_diff(shade) < 17)
                        })
                        .count()
                        * 4
                        >= (y - top.y - 3) * 3
                };
                // A graph grid continues past the two corners of each cell.
                let extends = |row: usize| {
                    [a.checked_sub(7), x.checked_add(6)]
                        .into_iter()
                        .flatten()
                        .any(|col| col < w && gray(col, row).abs_diff(shade) < 7)
                };
                if !extends(top.y) && !extends(y) && has_side(a) && has_side(x - 1) {
                    remove_interior(alpha, w, top, &bottom);
                    break;
                }
            }
            borders.push(bottom);
        }
    }
}

fn remove_interior(alpha: &mut [f32], w: usize, top: &Border, bottom: &Border) {
    let x0 = top.x.min(bottom.x).saturating_sub(3);
    let x1 = (top.end.max(bottom.end) + 3).min(w);
    let y0 = top.y;
    let y1 = bottom.y;
    let width = x1 - x0;
    let mut seen = vec![false; width * (y1 - y0 + 1)];
    for y in y0 + 1..y1 {
        for x in x0 + 1..x1 - 1 {
            let index = (y - y0) * width + x - x0;
            if seen[index] || alpha[y * w + x] < 0.15 {
                continue;
            }
            let mut component = vec![(x, y)];
            seen[index] = true;
            let mut i = 0;
            let mut enclosed = true;
            while i < component.len() {
                let (x, y) = component[i];
                i += 1;
                if x <= x0 + 2 || x + 3 >= x1 || y == y0 || y == y1 {
                    enclosed = false;
                    continue;
                }
                for yy in y - 1..=y + 1 {
                    for xx in x - 1..=x + 1 {
                        let j = (yy - y0) * width + xx - x0;
                        if !seen[j] && alpha[yy * w + xx] >= 0.15 {
                            seen[j] = true;
                            component.push((xx, yy));
                        }
                    }
                }
            }
            if enclosed {
                for (x, y) in component {
                    alpha[y * w + x] = 0.;
                }
            }
        }
    }
}
