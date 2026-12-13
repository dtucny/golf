//! The `filter` attribute: a list of the filters GOLF defines.
//!
//! The validator and the renderer both read filters through this module, so
//! they agree on what is a filter and on which profile draws it exactly.

use crate::model::Profile;

/// One filter. Lengths are in canvas units; a colour is kept as written.
#[derive(Clone, Debug, PartialEq)]
pub enum Filter {
    /// `shadow(dx, dy, blur, colour)`.
    Shadow {
        dx: f64,
        dy: f64,
        blur: f64,
        colour: String,
    },
    /// `outline(width, colour)`.
    Outline { width: f64, colour: String },
    /// `blur(radius)`.
    Blur { radius: f64 },
    /// `backdrop(radius, colour)`.
    Backdrop { radius: f64, colour: String },
}

/// The largest shadow blur a `core` player must draw exactly, on a canvas of
/// this height: 1/90 of the height, which is 12 on a 1080-unit canvas.
pub fn core_blur_cap(canvas_height: f64) -> f64 {
    canvas_height / 90.0
}

impl Filter {
    /// Parses a `filter` attribute: one or more filters separated by white
    /// space, or `none`. The error says what is wrong, for a diagnostic.
    pub fn parse_list(text: &str) -> Result<Vec<Filter>, String> {
        let text = text.trim();
        if text == "none" {
            return Ok(Vec::new());
        }
        let mut filters = Vec::new();
        let mut rest = text;
        while !rest.is_empty() {
            let open = rest
                .find('(')
                .ok_or_else(|| format!("`{rest}` is not a filter"))?;
            // A colour may itself have brackets, as `rgb(0, 0, 0)` does.
            let mut depth = 0;
            let close = rest
                .char_indices()
                .skip_while(|(i, _)| *i < open)
                .find_map(|(i, c)| {
                    match c {
                        '(' => depth += 1,
                        ')' => depth -= 1,
                        _ => {}
                    }
                    (depth == 0).then_some(i)
                })
                .ok_or_else(|| format!("`{rest}` has no closing bracket"))?;
            filters.push(Filter::parse_one(
                rest[..open].trim(),
                &rest[open + 1..close],
            )?);
            rest = rest[close + 1..].trim_start();
        }
        if filters.is_empty() {
            return Err("the filter list is empty; write `none` for no filter".to_string());
        }
        Ok(filters)
    }

    fn parse_one(name: &str, args: &str) -> Result<Filter, String> {
        // The colour comes last and may contain commas, so it is not split.
        let split = |numbers: usize| -> Result<(Vec<f64>, String), String> {
            let parts: Vec<&str> = args.splitn(numbers + 1, ',').map(str::trim).collect();
            if parts.len() <= numbers || parts[numbers..].iter().any(|p| p.is_empty()) {
                return Err(format!("`{name}({args})` has too few arguments"));
            }
            let mut values = Vec::new();
            for part in &parts[..numbers] {
                match part.parse::<f64>() {
                    Ok(n) if n.is_finite() => values.push(n),
                    _ => return Err(format!("`{part}` in `{name}({args})` is not a number")),
                }
            }
            Ok((values, parts[numbers].to_string()))
        };
        let not_negative = |what: &str, n: f64| {
            if n < 0.0 {
                Err(format!("the {what} of `{name}({args})` is negative"))
            } else {
                Ok(n)
            }
        };
        match name {
            "shadow" => {
                let (n, colour) = split(3)?;
                Ok(Filter::Shadow {
                    dx: n[0],
                    dy: n[1],
                    blur: not_negative("blur", n[2])?,
                    colour,
                })
            }
            "outline" => {
                let (n, colour) = split(1)?;
                Ok(Filter::Outline {
                    width: not_negative("width", n[0])?,
                    colour,
                })
            }
            "backdrop" => {
                let (n, colour) = split(1)?;
                Ok(Filter::Backdrop {
                    radius: not_negative("radius", n[0])?,
                    colour,
                })
            }
            "blur" => match args.trim().parse::<f64>() {
                Ok(radius) if radius.is_finite() => Ok(Filter::Blur {
                    radius: not_negative("radius", radius)?,
                }),
                _ => Err(format!("`blur({args})` takes one number")),
            },
            _ => Err(format!(
                "`{name}` is not a filter; expected `shadow(dx, dy, blur, colour)`, \
                 `outline(width, colour)`, `blur(radius)` or `backdrop(radius, colour)`"
            )),
        }
    }

    /// The filter's name.
    pub fn name(&self) -> &'static str {
        match self {
            Filter::Shadow { .. } => "shadow",
            Filter::Outline { .. } => "outline",
            Filter::Blur { .. } => "blur",
            Filter::Backdrop { .. } => "backdrop",
        }
    }

    /// The lowest profile whose players must draw this filter as written, on
    /// a canvas of this height. A player of a lower profile draws
    /// [`Filter::fallback`] instead.
    pub fn profile(&self, canvas_height: f64) -> Profile {
        match self {
            Filter::Outline { .. } => Profile::Core,
            Filter::Shadow { blur, .. } if *blur <= core_blur_cap(canvas_height) => Profile::Core,
            Filter::Shadow { .. } => Profile::Vector,
            Filter::Blur { radius } if *radius == 0.0 => Profile::Core,
            Filter::Blur { .. } => Profile::Vector,
            // With no blur it reads nothing: it is the colour in the shape.
            Filter::Backdrop { radius, .. } if *radius == 0.0 => Profile::Core,
            Filter::Backdrop { .. } => Profile::Full,
        }
    }

    /// What a player of `profile` draws in place of this filter: the filter
    /// itself when the profile covers it, a lesser one when it does not, and
    /// `None` when the item is drawn without the filter.
    pub fn fallback(&self, profile: Profile, canvas_height: f64) -> Option<Filter> {
        if self.profile(canvas_height) <= profile {
            return Some(self.clone());
        }
        match self {
            // A shadow too soft for the player is drawn as soft as it can.
            Filter::Shadow { dx, dy, colour, .. } => Some(Filter::Shadow {
                dx: *dx,
                dy: *dy,
                blur: core_blur_cap(canvas_height),
                colour: colour.clone(),
            }),
            Filter::Blur { .. } => None,
            Filter::Outline { .. } => Some(self.clone()),
            // A player that cannot read the picture under the overlay leaves
            // it sharp and draws the colour alone.
            Filter::Backdrop { colour, .. } => Some(Filter::Backdrop {
                radius: 0.0,
                colour: colour.clone(),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_list() {
        assert_eq!(
            Filter::parse_list("outline(3, #000000) shadow(0, 4, 12, rgb(0, 0, 0))"),
            Ok(vec![
                Filter::Outline {
                    width: 3.0,
                    colour: "#000000".into()
                },
                Filter::Shadow {
                    dx: 0.0,
                    dy: 4.0,
                    blur: 12.0,
                    colour: "rgb(0, 0, 0)".into()
                },
            ])
        );
        assert_eq!(
            Filter::parse_list(" blur(8) "),
            Ok(vec![Filter::Blur { radius: 8.0 }])
        );
        assert_eq!(Filter::parse_list("none"), Ok(vec![]));
    }

    #[test]
    fn rejects_what_is_not_a_filter() {
        for (text, needle) in [
            ("glow(3)", "`glow` is not a filter"),
            ("blur(-1)", "negative"),
            ("blur(a)", "takes one number"),
            ("shadow(1, 2, #000)", "too few arguments"),
            ("shadow(1, 2, x, #000)", "`x` in"),
            ("outline(2)", "too few arguments"),
            ("outline(-2, #000)", "negative"),
            ("shadow(0, 0, 1, rgb(0, 0, 0)", "no closing bracket"),
            ("shadow", "is not a filter"),
            ("", "empty"),
        ] {
            let error = Filter::parse_list(text).unwrap_err();
            assert!(error.contains(needle), "{text}: {error}");
        }
    }

    #[test]
    fn profiles_follow_cost() {
        let shadow = |blur: f64| Filter::Shadow {
            dx: 0.0,
            dy: 4.0,
            blur,
            colour: "#000".into(),
        };
        assert_eq!(core_blur_cap(1080.0), 12.0);
        assert_eq!(shadow(0.0).profile(1080.0), Profile::Core);
        assert_eq!(shadow(12.0).profile(1080.0), Profile::Core);
        assert_eq!(shadow(12.5).profile(1080.0), Profile::Vector);
        // The cap follows the canvas, not the number.
        assert_eq!(shadow(24.0).profile(2160.0), Profile::Core);
        assert_eq!(
            Filter::Blur { radius: 4.0 }.profile(1080.0),
            Profile::Vector
        );

        assert_eq!(
            shadow(20.0).fallback(Profile::Core, 1080.0),
            Some(shadow(12.0))
        );
        assert_eq!(
            shadow(20.0).fallback(Profile::Vector, 1080.0),
            Some(shadow(20.0))
        );
        assert_eq!(
            Filter::Blur { radius: 4.0 }.fallback(Profile::Core, 1080.0),
            None
        );

        let frosted = |radius: f64| Filter::Backdrop {
            radius,
            colour: "#1E293B99".into(),
        };
        assert_eq!(
            Filter::parse_list("backdrop(20, #1E293B99)"),
            Ok(vec![frosted(20.0)])
        );
        assert_eq!(frosted(20.0).profile(1080.0), Profile::Full);
        assert_eq!(frosted(0.0).profile(1080.0), Profile::Core);
        assert_eq!(
            frosted(20.0).fallback(Profile::Vector, 1080.0),
            Some(frosted(0.0))
        );
        assert_eq!(
            frosted(20.0).fallback(Profile::Full, 1080.0),
            Some(frosted(20.0))
        );
    }
}
