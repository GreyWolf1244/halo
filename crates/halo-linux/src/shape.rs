//! Window shapes for the pill (X11 SHAPE regions are 1-bit rectangles).

/// Rows of a rounded rectangle as plain rectangles (for a 1-bit X shape):
/// each run of rows with the same corner inset becomes one rectangle.
pub fn rounded_rows(x: i32, y: i32, w: i32, h: i32, r: f64) -> Vec<(i32, i32, i32, i32)> {
    let mut out: Vec<(i32, i32, i32, i32)> = vec![];
    if w <= 0 || h <= 0 {
        return out;
    }
    let r = r.clamp(0.0, (w.min(h) as f64) / 2.0);
    let mut run: Option<(i32, i32, i32)> = None; // (inset, start row, rows)
    for j in 0..h {
        let yy = j as f64 + 0.5;
        let dy = if yy < r {
            r - yy
        } else if yy > h as f64 - r {
            yy - (h as f64 - r)
        } else {
            0.0
        };
        let inset = if dy > 0.0 { (r - (r * r - dy * dy).max(0.0).sqrt()).round() as i32 } else { 0 };
        match run {
            Some((i, s, n)) if i == inset => run = Some((i, s, n + 1)),
            _ => {
                if let Some((i, s, n)) = run {
                    out.push((x + i, y + s, (w - 2 * i).max(0), n));
                }
                run = Some((inset, j, 1));
            }
        }
    }
    if let Some((i, s, n)) = run {
        out.push((x + i, y + s, (w - 2 * i).max(0), n));
    }
    out.retain(|r| r.2 > 0 && r.3 > 0);
    out
}

#[cfg(test)]
mod tests {
    use super::rounded_rows;

    #[test]
    fn rounded_shape_covers_the_pill() {
        let rows = rounded_rows(0, 0, 100, 40, 20.0);
        let total: i32 = rows.iter().map(|r| r.3).sum();
        assert_eq!(total, 40, "every row is covered once");
        // Middle row spans the full width, top row is inset.
        assert!(rows.iter().any(|r| r.0 == 0 && r.2 == 100));
        assert!(rows[0].0 > 5);
        // Symmetric.
        assert_eq!(rows.first().unwrap().0, rows.last().unwrap().0);
        assert!(rounded_rows(0, 0, 0, 10, 4.0).is_empty());
        // Square corners: one rect.
        assert_eq!(rounded_rows(3, 4, 10, 10, 0.0), vec![(3, 4, 10, 10)]);
    }
}
