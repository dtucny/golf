//! Colour spaces: how a document's colours and a video's samples map to the
//! linear light the renderer composites in.
//!
//! The draft names the spaces and fixes graphics white in HDR, but leaves
//! some of the mapping open. This renderer reads it as follows.
//!
//! - `colourSpace` names the space of the video the overlay is composited
//!   onto, and so of the renderer's output. Compositing happens in linear
//!   light with that space's primaries.
//! - The working unit is graphics white: an opaque `#FFFFFF` is 1.0.
//! - `srgb` (the default): colours and output both use the sRGB curve.
//! - `rec709`, `rec2020`: colours and output both use a 2.4 gamma (the
//!   BT.1886 display curve), so an opaque colour reaches a Rec. 709 output
//!   with its code values unchanged. For `rec2020` the colour is converted
//!   from Rec. 709 to Rec. 2020 primaries.
//! - `rec2020-pq`, `rec2020-hlg`: colours are sRGB, converted to Rec. 2020
//!   primaries, with white at `graphicsWhite` (203 cd/m² by default, as
//!   BT.2408 recommends). PQ is absolute. HLG is taken as scene light for a
//!   nominal 1000 cd/m² display, where 203 cd/m² is the 75% signal level.

use golf_core::Document;

/// One of the colour spaces a document may declare.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Srgb,
    Rec709,
    Rec2020,
    Rec2020Pq,
    Rec2020Hlg,
}

/// A document's colour space, with its graphics white.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColourSpace {
    pub encoding: Encoding,
    /// Luminance of graphics white in cd/m². Only HDR encodings use it.
    pub graphics_white: f32,
}

impl Default for ColourSpace {
    fn default() -> Self {
        ColourSpace::SRGB
    }
}

/// The sRGB transfer function, decoding: an encoded value in 0..=1 to linear.
pub fn srgb_to_linear(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

/// The sRGB transfer function, encoding: linear in 0..=1 to an encoded value.
pub fn linear_to_srgb(v: f32) -> f32 {
    if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

// SMPTE ST 2084 (PQ).
const PQ_M1: f32 = 2610.0 / 16384.0;
const PQ_M2: f32 = 2523.0 / 4096.0 * 128.0;
const PQ_C1: f32 = 3424.0 / 4096.0;
const PQ_C2: f32 = 2413.0 / 4096.0 * 32.0;
const PQ_C3: f32 = 2392.0 / 4096.0 * 32.0;

/// PQ signal in 0..=1 to luminance in cd/m².
fn pq_to_nits(signal: f32) -> f32 {
    let p = signal.max(0.0).powf(1.0 / PQ_M2);
    10000.0 * ((p - PQ_C1).max(0.0) / (PQ_C2 - PQ_C3 * p)).powf(1.0 / PQ_M1)
}

/// Luminance in cd/m² to PQ signal in 0..=1.
fn nits_to_pq(nits: f32) -> f32 {
    let y = (nits / 10000.0).clamp(0.0, 1.0).powf(PQ_M1);
    ((PQ_C1 + PQ_C2 * y) / (1.0 + PQ_C3 * y)).powf(PQ_M2)
}

// ARIB STD-B67 (HLG), as in BT.2100.
const HLG_A: f32 = 0.178_832_77;
const HLG_B: f32 = 0.284_668_92;
const HLG_C: f32 = 0.559_910_7;

/// HLG signal in 0..=1 to scene light in 0..=1.
fn hlg_to_scene(signal: f32) -> f32 {
    if signal <= 0.5 {
        signal * signal / 3.0
    } else {
        (((signal - HLG_C) / HLG_A).exp() + HLG_B) / 12.0
    }
}

/// Scene light in 0..=1 to HLG signal in 0..=1.
fn scene_to_hlg(scene: f32) -> f32 {
    let scene = scene.clamp(0.0, 1.0);
    if scene <= 1.0 / 12.0 {
        (3.0 * scene).sqrt()
    } else {
        HLG_A * (12.0 * scene - HLG_B).ln() + HLG_C
    }
}

/// Linear Rec. 709 to linear Rec. 2020 (BT.2087).
fn rec709_to_rec2020(c: [f32; 3]) -> [f32; 3] {
    [
        0.6274 * c[0] + 0.3293 * c[1] + 0.0433 * c[2],
        0.0691 * c[0] + 0.9195 * c[1] + 0.0114 * c[2],
        0.0164 * c[0] + 0.0880 * c[1] + 0.8956 * c[2],
    ]
}

impl ColourSpace {
    pub const SRGB: ColourSpace = ColourSpace {
        encoding: Encoding::Srgb,
        graphics_white: 203.0,
    };

    /// The space a document declares: its `colourSpace`, or sRGB, and its
    /// `graphicsWhite`, or 203 cd/m².
    pub fn of(doc: &Document) -> ColourSpace {
        let encoding = match doc.attr("colourSpace").map(str::trim) {
            Some("rec709") => Encoding::Rec709,
            Some("rec2020") => Encoding::Rec2020,
            Some("rec2020-pq") => Encoding::Rec2020Pq,
            Some("rec2020-hlg") => Encoding::Rec2020Hlg,
            _ => Encoding::Srgb,
        };
        let graphics_white = doc
            .attr("graphicsWhite")
            .and_then(|w| w.trim().parse::<f32>().ok())
            .filter(|w| w.is_finite() && *w > 0.0)
            .unwrap_or(203.0);
        ColourSpace {
            encoding,
            graphics_white,
        }
    }

    /// Whether the space is high dynamic range, and so needs more than
    /// eight bits a sample.
    pub fn is_hdr(self) -> bool {
        matches!(self.encoding, Encoding::Rec2020Pq | Encoding::Rec2020Hlg)
    }

    /// Scene light that an HLG display shows at graphics white.
    fn hlg_white(self) -> f32 {
        (self.graphics_white / 1000.0).powf(1.0 / 1.2)
    }

    /// An output or video sample in 0..=1 to linear light, where 1.0 is
    /// graphics white.
    pub fn decode(self, signal: f32) -> f32 {
        match self.encoding {
            Encoding::Srgb => srgb_to_linear(signal),
            Encoding::Rec709 | Encoding::Rec2020 => signal.max(0.0).powf(2.4),
            Encoding::Rec2020Pq => pq_to_nits(signal) / self.graphics_white,
            Encoding::Rec2020Hlg => hlg_to_scene(signal) / self.hlg_white(),
        }
    }

    /// Linear light to an output sample in 0..=1, clipping what the
    /// encoding cannot hold.
    pub fn encode(self, linear: f32) -> f32 {
        let linear = linear.max(0.0);
        match self.encoding {
            Encoding::Srgb => linear_to_srgb(linear.min(1.0)),
            Encoding::Rec709 | Encoding::Rec2020 => linear.min(1.0).powf(1.0 / 2.4),
            Encoding::Rec2020Pq => nits_to_pq(linear * self.graphics_white),
            Encoding::Rec2020Hlg => scene_to_hlg(linear * self.hlg_white()),
        }
    }

    /// A colour as the document writes it, straight alpha with every
    /// component in 0..=1, to premultiplied linear light in this space.
    pub fn graphics(self, c: [f32; 4]) -> [f32; 4] {
        let rgb = [c[0], c[1], c[2]].map(|v| v.clamp(0.0, 1.0));
        let linear = match self.encoding {
            Encoding::Srgb => rgb.map(srgb_to_linear),
            Encoding::Rec709 => rgb.map(|v| v.powf(2.4)),
            Encoding::Rec2020 => rec709_to_rec2020(rgb.map(|v| v.powf(2.4))),
            Encoding::Rec2020Pq | Encoding::Rec2020Hlg => {
                rec709_to_rec2020(rgb.map(srgb_to_linear))
            }
        };
        let a = c[3].clamp(0.0, 1.0);
        [linear[0] * a, linear[1] * a, linear[2] * a, a]
    }

    /// [`ColourSpace::graphics`] for an 8-bit colour.
    pub fn graphics8(self, c: [u8; 4]) -> [f32; 4] {
        self.graphics(c.map(|v| f32::from(v) / 255.0))
    }

    /// Relative luminance of a linear colour in this space's primaries.
    pub(crate) fn luminance(self, c: [f32; 3]) -> f32 {
        match self.encoding {
            Encoding::Srgb | Encoding::Rec709 => 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2],
            _ => 0.2627 * c[0] + 0.6780 * c[1] + 0.0593 * c[2],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn space(encoding: Encoding) -> ColourSpace {
        ColourSpace {
            encoding,
            graphics_white: 203.0,
        }
    }

    const ALL: [Encoding; 5] = [
        Encoding::Srgb,
        Encoding::Rec709,
        Encoding::Rec2020,
        Encoding::Rec2020Pq,
        Encoding::Rec2020Hlg,
    ];

    #[test]
    fn every_encoding_round_trips() {
        for encoding in ALL {
            let s = space(encoding);
            for i in 1..=20 {
                let signal = i as f32 / 20.0;
                let back = s.encode(s.decode(signal));
                assert!((back - signal).abs() < 2e-4, "{encoding:?} {signal} {back}");
            }
        }
    }

    #[test]
    fn graphics_white_is_one_in_every_space() {
        for encoding in ALL {
            let white = space(encoding).graphics8([255, 255, 255, 255]);
            for v in white {
                assert!((v - 1.0).abs() < 2e-3, "{encoding:?} {white:?}");
            }
        }
    }

    #[test]
    fn hdr_white_lands_where_bt2408_puts_it() {
        // 203 cd/m² is 58% PQ and 75% HLG.
        let pq = space(Encoding::Rec2020Pq).encode(1.0);
        assert!((pq - 0.5807).abs() < 1e-3, "{pq}");
        let hlg = space(Encoding::Rec2020Hlg).encode(1.0);
        assert!((hlg - 0.75).abs() < 2e-3, "{hlg}");
        // A brighter graphics white raises the signal.
        let bright = ColourSpace {
            encoding: Encoding::Rec2020Pq,
            graphics_white: 400.0,
        };
        assert!(bright.encode(1.0) > pq + 0.05);
        assert!((pq_to_nits(1.0) - 10000.0).abs() < 1.0);
    }

    #[test]
    fn opaque_colours_pass_through_rec709_unchanged() {
        let s = space(Encoding::Rec709);
        for code in [0u8, 1, 16, 128, 200, 255] {
            let linear = s.graphics8([code, code, code, 255])[0];
            assert_eq!((s.encode(linear) * 255.0).round() as u8, code);
        }
    }

    #[test]
    fn saturated_colours_stay_inside_rec2020() {
        let red = space(Encoding::Rec2020).graphics8([255, 0, 0, 255]);
        assert!(red[0] > 0.6 && red[1] > 0.05 && red[2] > 0.01, "{red:?}");
        assert!(red.iter().all(|v| *v <= 1.0));
    }
}
