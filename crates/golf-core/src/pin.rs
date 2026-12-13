//! The corner pin: the `pin` and `pinBox` attributes.

/// Reads `pin`: the four points an element's box is pinned to, as eight
/// numbers separated by white space or commas. The points are the places of
/// the box's top-left, top-right, bottom-right and bottom-left corners, in
/// that order.
pub fn pin_points(text: &str) -> Option<[(f64, f64); 4]> {
    let n = numbers::<8>(text)?;
    Some([(n[0], n[1]), (n[2], n[3]), (n[4], n[5]), (n[6], n[7])])
}

/// Reads `pinBox`: `x y width height`, with a width and height above zero.
pub fn pin_box(text: &str) -> Option<[f64; 4]> {
    numbers::<4>(text).filter(|b| b[2] > 0.0 && b[3] > 0.0)
}

fn numbers<const N: usize>(text: &str) -> Option<[f64; N]> {
    let mut out = [0.0; N];
    let mut parts = text
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|p| !p.is_empty());
    for slot in &mut out {
        *slot = parts.next()?.parse().ok().filter(|n: &f64| n.is_finite())?;
    }
    parts.next().is_none().then_some(out)
}

/// Whether four points, in order, are the corners of a convex shape with
/// some area: every corner turns the same way. A pin to anything else, a
/// bow tie or a line, has no picture.
pub fn pin_is_convex(points: &[(f64, f64); 4]) -> bool {
    let turn = |i: usize| {
        let (a, b, c) = (points[i], points[(i + 1) % 4], points[(i + 2) % 4]);
        (b.0 - a.0) * (c.1 - b.1) - (b.1 - a.1) * (c.0 - b.0)
    };
    let turns = [turn(0), turn(1), turn(2), turn(3)];
    turns.iter().all(|t| *t > 0.0) || turns.iter().all(|t| *t < 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_points_and_boxes() {
        assert_eq!(
            pin_points("0 0 10,0 10 5, 0 5"),
            Some([(0.0, 0.0), (10.0, 0.0), (10.0, 5.0), (0.0, 5.0)])
        );
        assert_eq!(pin_points("0 0 10 0 10 5 0"), None);
        assert_eq!(pin_points("0 0 10 0 10 5 0 5 1"), None);
        assert_eq!(pin_points("0 0 10 0 10 5 0 NaN"), None);
        assert_eq!(pin_box("1 2 30 40"), Some([1.0, 2.0, 30.0, 40.0]));
        assert_eq!(pin_box("1 2 0 40"), None);
        assert_eq!(pin_box("1 2 30"), None);
    }

    #[test]
    fn tells_a_convex_pin_from_a_bow_tie() {
        let square = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)];
        assert!(pin_is_convex(&square));
        // Seen from behind, the corners run the other way round.
        let mirrored = [(10.0, 0.0), (0.0, 0.0), (0.0, 10.0), (10.0, 10.0)];
        assert!(pin_is_convex(&mirrored));
        let bow_tie = [(0.0, 0.0), (10.0, 0.0), (0.0, 10.0), (10.0, 10.0)];
        assert!(!pin_is_convex(&bow_tie));
        let line = [(0.0, 0.0), (10.0, 0.0), (20.0, 0.0), (30.0, 0.0)];
        assert!(!pin_is_convex(&line));
        let dart = [(0.0, 0.0), (10.0, 0.0), (2.0, 2.0), (0.0, 10.0)];
        assert!(!pin_is_convex(&dart));
    }
}
