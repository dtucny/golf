//! A frame as a list of pieces for a graphics chip to composite, in place
//! of a finished picture.
//!
//! The processor still does what it is good at: shaping text and turning
//! outlines into coverage. Blurring, tinting, compositing and conversion to
//! the display's encoding, which are the same sum at every pixel, are left
//! to whoever carries out the plan. What a plan cannot express, such as a
//! blend mode, an outline or a corner pin, comes as a picture the reference
//! renderer has already drawn, so a plan always describes the whole frame.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use golf_core::{Element, ElementKind, Filter, Rational, Timeline};
use tiny_skia::{FillRule, Transform};

use super::{Frame, RenderError, Scene};
use crate::surface::{self, BlendMode, Bounds, Surface};
use crate::svg;

/// What to composite for one frame, in paint order.
#[derive(Clone, Debug, Default)]
pub struct Plan {
    pub nodes: Vec<Node>,
}

/// One piece of a frame.
#[derive(Clone, Debug)]
pub enum Node {
    /// A shape in one colour: the colour, premultiplied and in linear
    /// light, scaled by the tile's coverage.
    Mask { tile: Rc<Tile>, colour: [f32; 4] },
    /// A picture the reference renderer drew.
    Picture { tile: Rc<Tile> },
    /// Pieces drawn together on a surface of their own, then filtered in
    /// order, then composited with an opacity.
    Group {
        nodes: Vec<Node>,
        filters: Vec<PlanFilter>,
        opacity: f32,
    },
}

/// A rectangle of pixels placed on the frame. Two tiles with the same key
/// hold the same pixels at the same place, so whoever carries out a plan
/// can keep what it made of a tile from one frame to the next.
#[derive(Debug)]
pub struct Tile {
    pub key: u64,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub pixels: Pixels,
}

/// What a tile holds, row by row from the top.
#[derive(Debug)]
pub enum Pixels {
    /// One byte a pixel: how much of the pixel the shape covers.
    Coverage(Vec<u8>),
    /// Four bytes a pixel: red, green, blue and alpha, with straight alpha,
    /// encoded for the scene's colour space, as [`Surface::to_rgba`] gives.
    Rgba(Vec<u8>),
}

/// A filter a plan leaves to be carried out. Lengths are in output pixels.
#[derive(Clone, Debug, PartialEq)]
pub enum PlanFilter {
    /// The shape of the picture so far, moved by whole pixels and blurred,
    /// in one premultiplied linear colour, under the picture.
    Shadow {
        dx: i32,
        dy: i32,
        sigma_x: f32,
        sigma_y: f32,
        colour: [f32; 4],
    },
    /// The picture so far, blurred.
    Blur { sigma_x: f32, sigma_y: f32 },
}

/// What whoever carries out a plan can do.
#[derive(Clone, Copy, Debug)]
pub struct PlanOptions {
    /// The most samples one pass of a blur may take (see [`blur_passes`]).
    /// An element with a blur too wide for that comes as a finished
    /// picture.
    pub max_blur_samples: usize,
}

impl Default for PlanOptions {
    fn default() -> Self {
        PlanOptions {
            max_blur_samples: usize::MAX,
        }
    }
}

/// The weights of a blur along one axis, as the reference renderer sums
/// them, and how many of them come before the sample itself: output `x` is
/// the sum of `weights[i] * input[x + i - before]`.
pub fn blur_kernel(sigma: f32) -> (Vec<f32>, usize) {
    surface::blur_kernel(sigma)
}

/// The same blur as passes of no more than `most` samples each, to run one
/// after another, each as [`blur_kernel`] gives its weights: the fewest
/// passes the reference renderer's own steps go into. `None` when one of
/// those steps alone takes more than `most` samples.
pub fn blur_passes(sigma: f32, most: usize) -> Option<Vec<(Vec<f32>, usize)>> {
    surface::blur_passes(sigma, most)
}

/// Whether a blur can be had in passes as short as the options ask.
fn fits(sigma_x: f32, sigma_y: f32, options: &PlanOptions) -> bool {
    let most = options.max_blur_samples;
    blur_passes(sigma_x, most).is_some() && blur_passes(sigma_y, most).is_some()
}

impl Scene {
    /// The frame with this presentation timestamp as a plan: see the
    /// module's notes. HDR documents have no plan; draw those with
    /// [`Scene::render_onto`].
    pub fn plan(&self, pts: Rational, options: &PlanOptions) -> Result<Plan, RenderError> {
        if self.space.is_hdr() {
            return Err(RenderError::Document(
                "a plan is eight bits a sample, which an HDR document needs more than".to_string(),
            ));
        }
        let timeline = Timeline::build(&self.doc).map_err(RenderError::Timing)?;
        let frame = Frame::new(&timeline, pts);
        let now = {
            let mut cache = self.cache.borrow_mut();
            cache.frame += 1;
            cache.frame
        };
        let mut plan = Plan::default();
        for entry in timeline.entries().iter().filter(|e| e.depth == 0) {
            self.plan_element(&frame, entry.element, self.canvas, options, &mut plan.nodes)?;
        }
        // Tiles no piece of this frame used will not be asked for again
        // unless the picture comes back to exactly where it was.
        self.cache
            .borrow_mut()
            .tiles
            .retain(|_, (_, used)| *used == now);
        Ok(plan)
    }

    fn plan_element(
        &self,
        frame: &Frame,
        e: &Element,
        parent: Transform,
        options: &PlanOptions,
        out: &mut Vec<Node>,
    ) -> Result<(), RenderError> {
        if let Some(entry) = frame.entries.get(&std::ptr::from_ref(e)) {
            if !entry.interval.contains(frame.time) {
                return Ok(());
            }
        }
        let opacity = self
            .number(frame, e, "opacity")
            .unwrap_or(1.0)
            .clamp(0.0, 1.0);
        if opacity <= 0.0 {
            return Ok(());
        }
        let blend = self
            .value(frame, e, "blend")
            .and_then(|b| BlendMode::parse(&b))
            .unwrap_or(BlendMode::Normal);
        let (sx, sy) = self.canvas.get_scale();
        let (sx, sy) = (f64::from(sx), f64::from(sy));
        // As in the reference renderer, a filter list that does not parse
        // is no filter at all.
        let listed = self
            .value(frame, e, "filter")
            .and_then(|f| Filter::parse_list(&f).ok())
            .unwrap_or_default();
        let mut filters = Vec::new();
        let mut whole = self.pin(frame, e).is_some()
            || blend != BlendMode::Normal
            || self.mixes(e)
            || self.frosts(e);
        for filter in &listed {
            match filter {
                Filter::Shadow {
                    dx,
                    dy,
                    blur,
                    colour,
                } => {
                    let (sigma_x, sigma_y) = ((blur / 2.0 * sx) as f32, (blur / 2.0 * sy) as f32);
                    match svg::colour(colour) {
                        Some(colour) if fits(sigma_x, sigma_y, options) => {
                            filters.push(PlanFilter::Shadow {
                                dx: (dx * sx).round() as i32,
                                dy: (dy * sy).round() as i32,
                                sigma_x,
                                sigma_y,
                                colour: self.space.graphics8(colour),
                            });
                        }
                        _ => whole = true,
                    }
                }
                Filter::Blur { radius } => {
                    let (sigma_x, sigma_y) =
                        ((radius / 2.0 * sx) as f32, (radius / 2.0 * sy) as f32);
                    if fits(sigma_x, sigma_y, options) {
                        filters.push(PlanFilter::Blur { sigma_x, sigma_y });
                    } else {
                        whole = true;
                    }
                }
                Filter::Outline { .. } | Filter::Backdrop { .. } => whole = true,
            }
        }
        if whole {
            // The reference renderer draws the element, with everything
            // about it, as it would on an empty frame.
            let key = self.tile_key(frame, e, parent, false, 0);
            let tile = self.tile(key, || {
                let mut drawn = self.scratch();
                let result = self.element(frame, e, parent, &mut drawn, None);
                let tile = drawn.tile_rgba8(self.space);
                self.recycle(drawn);
                result.map(|()| tile)
            })?;
            out.extend(tile.map(|tile| Node::Picture { tile }));
            return Ok(());
        }

        let ts = self.placed(frame, e, parent);
        let mut nodes = Vec::new();
        match e.kind {
            ElementKind::Layer | ElementKind::Group => {
                for child in &e.children {
                    self.plan_element(frame, child, ts, options, &mut nodes)?;
                }
            }
            ElementKind::Text => self.plan_text(frame, e, ts, &mut nodes)?,
            ElementKind::Svg | ElementKind::Image => {
                let key = self.tile_key(frame, e, ts, true, 0);
                let tile = self.tile(key, || {
                    let mut drawn = self.scratch();
                    let result = self.content(frame, e, ts, &mut drawn, None);
                    let tile = drawn.tile_rgba8(self.space);
                    self.recycle(drawn);
                    result.map(|()| tile)
                })?;
                nodes.extend(tile.map(|tile| Node::Picture { tile }));
            }
            ElementKind::Use => {
                if let Some(def) = self.definition(e) {
                    let n = |name: &str| self.number(frame, e, name).unwrap_or(0.0);
                    let ts = ts.pre_translate(n("x"), n("y"));
                    self.plan_element(frame, def, ts, options, &mut nodes)?;
                }
            }
            _ => {}
        }
        if nodes.is_empty() {
            return Ok(());
        }
        if filters.is_empty() && opacity >= 1.0 {
            out.append(&mut nodes);
        } else {
            out.push(Node::Group {
                nodes,
                filters,
                opacity,
            });
        }
        Ok(())
    }

    /// A text item: its plate, if it has one, and its glyphs, each a shape
    /// in one colour.
    fn plan_text(
        &self,
        frame: &Frame,
        e: &Element,
        ts: Transform,
        out: &mut Vec<Node>,
    ) -> Result<(), RenderError> {
        let Some(set) = self.text_layout(frame, e)? else {
            return Ok(());
        };
        let x = self.number(frame, e, "x").unwrap_or(0.0);
        let y = self.number(frame, e, "y").unwrap_or(0.0);
        let ts = ts.pre_translate(x, y);
        let (width, height) = (self.width, self.height);
        let mut shape = |path: &tiny_skia::Path, colour: [u8; 4], part: u8| {
            let colour = self.space.graphics8(colour);
            if colour[3] <= 0.0 {
                return Ok(());
            }
            let key = self.tile_key(frame, e, ts, true, part);
            let tile = self.tile(key, || {
                Ok(
                    surface::coverage(path, ts, FillRule::Winding, width, height)
                        .map(|(bounds, coverage)| (bounds, Pixels::Coverage(coverage))),
                )
            })?;
            out.extend(tile.map(|tile| Node::Mask { tile, colour }));
            Ok(())
        };
        if let Some((path, colour)) = self.plate(frame, e, &set) {
            shape(&path, colour, 1)?;
        }
        if let Some(path) = &set.path {
            let fill = self
                .value(frame, e, "fill")
                .and_then(|c| svg::colour(&c))
                .unwrap_or([0, 0, 0, 255]);
            shape(path, fill, 2)?;
        }
        Ok(())
    }

    /// Identifies a tile: the element, where it is drawn, everything in it
    /// that can change, and which of the element's tiles it is. With
    /// `own`, the element's opacity, blend mode and pin are left out, as
    /// they are not part of the tile.
    fn tile_key(&self, frame: &Frame, e: &Element, ts: Transform, own: bool, part: u8) -> u64 {
        let mut hasher = DefaultHasher::new();
        std::ptr::from_ref(e).hash(&mut hasher);
        (own, part).hash(&mut hasher);
        for v in [ts.sx, ts.kx, ts.ky, ts.sy, ts.tx, ts.ty] {
            v.to_bits().hash(&mut hasher);
        }
        self.hash_changes(frame, e, own, &mut hasher);
        hasher.finish()
    }

    /// The tile with this key: the one kept from the last frame, or a new
    /// one made by `draw`, which gives nothing where nothing is drawn.
    fn tile(
        &self,
        key: u64,
        draw: impl FnOnce() -> Result<Option<(Bounds, Pixels)>, RenderError>,
    ) -> Result<Option<Rc<Tile>>, RenderError> {
        let now = self.cache.borrow().frame;
        if let Some((tile, used)) = self.cache.borrow_mut().tiles.get_mut(&key) {
            *used = now;
            return Ok(tile.clone());
        }
        let tile = draw()?.map(|(b, pixels)| {
            Rc::new(Tile {
                key,
                x: b.x0,
                y: b.y0,
                width: b.x1 - b.x0,
                height: b.y1 - b.y0,
                pixels,
            })
        });
        self.cache
            .borrow_mut()
            .tiles
            .insert(key, (tile.clone(), now));
        Ok(tile)
    }
}

impl Surface {
    /// What is drawn on the surface as a tile's pixels, if anything is.
    fn tile_rgba8(&self, space: crate::ColourSpace) -> Option<(Bounds, Pixels)> {
        let b = self.dirty()?;
        Some((b, Pixels::Rgba(self.rgba8_of(space, b))))
    }
}
