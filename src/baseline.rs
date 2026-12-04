use crate::RgbImage;

/// Average the matching pixel centers in each column of the area's bounding box.
pub fn trace_baseline(image: &RgbImage, area: &[[f64; 2]; 4], line: [u8; 3]) -> Vec<Vec<[f64; 2]>> {
    let bounds = |axis: usize, limit: u32| {
        let min = area.iter().map(|p| p[axis]).fold(f64::INFINITY, f64::min);
        let max = area
            .iter()
            .map(|p| p[axis])
            .fold(f64::NEG_INFINITY, f64::max);
        let first = (min - 0.5).ceil() as u32;
        let end = ((max - 0.5).floor() + 1.0) as u32;
        first.min(limit)..end.min(limit)
    };
    let xs = bounds(0, image.width());
    let ys = bounds(1, image.height());
    if xs.is_empty() || ys.is_empty() {
        return Vec::new();
    }
    let mut bins = vec![[0u64; 4]; 4096];
    for y in ys.clone() {
        for x in xs.clone() {
            let [r, g, b] = image.get_pixel(x, y).0.map(usize::from);
            let bin = &mut bins[(r >> 4) * 256 + (g >> 4) * 16 + (b >> 4)];
            bin[0] += 1;
            bin[1] += r as u64;
            bin[2] += g as u64;
            bin[3] += b as u64;
        }
    }
    let [count, r, g, b] = *bins
        .iter()
        .max_by_key(|bin| bin[0])
        .expect("histogram has 4096 bins");
    let distance2 = |rgb: [f64; 3]| {
        rgb.iter()
            .zip(line)
            .map(|(a, b)| (a - f64::from(b)).powi(2))
            .sum::<f64>()
    };
    let threshold2 = distance2([r, g, b].map(|v| v as f64 / count as f64)) / 4.0;
    let mut parts = Vec::new();
    let mut part = Vec::new();
    for x in xs {
        let mut count = 0;
        let mut sum = 0u64;
        for y in ys.clone() {
            if distance2(image.get_pixel(x, y).0.map(f64::from)) < threshold2 {
                count += 1u32;
                sum += u64::from(y);
            }
        }
        if count > 0 {
            part.push([f64::from(x) + 0.5, sum as f64 / f64::from(count) + 0.5]);
        } else if !part.is_empty() {
            parts.push(std::mem::take(&mut part));
        }
    }
    if !part.is_empty() {
        parts.push(part);
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgb;

    #[test]
    fn horizontal_centers_and_gap() {
        let blue = [0, 0, 255];
        let mut image = RgbImage::from_pixel(6, 8, Rgb([255; 3]));
        for x in 0..6 {
            for y in 3..5 {
                image.put_pixel(x, y, Rgb(blue));
            }
        }
        let area = [[0., 0.], [6., 0.], [6., 8.], [0., 8.]];
        let expected: Vec<_> = (0..6).map(|x| [f64::from(x) + 0.5, 4.]).collect();
        assert_eq!(trace_baseline(&image, &area, blue), [expected.as_slice()]);
        for y in 3..5 {
            image.put_pixel(2, y, Rgb([255; 3]));
        }
        assert_eq!(
            trace_baseline(&image, &area, blue),
            [&expected[..2], &expected[3..]]
        );
    }
}
