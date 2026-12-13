//! A scene that takes live updates: the document is prepared once, and each
//! frame is drawn from the document as the updates up to its time left it.

use golf_core::{Diagnostic, Live, Rational, Timeline, Update};

use crate::scene::{RenderError, Scene};

/// A [`Scene`] and the live updates received for its document.
pub struct LiveScene {
    live: Live,
    scene: Scene,
    /// The root `timeOffset`: document time is media time plus this.
    offset: Rational,
    /// [`Live::revision`] of the document `scene` holds.
    shown: (u64, usize),
}

impl LiveScene {
    /// Starts from a prepared scene, with no updates yet. Updates apply on
    /// top of the variant and language overrides the scene already chose.
    pub fn new(scene: Scene) -> LiveScene {
        let live = Live::new(scene.document().clone());
        let offset = Timeline::build(scene.document())
            .map(|t| t.offset())
            .unwrap_or(Rational::ZERO);
        let shown = live.revision(Rational::ZERO);
        LiveScene {
            live,
            scene,
            offset,
            shown,
        }
    }

    /// Takes an update. One with no `at` holds from the frame at `pts` on:
    /// the presentation time of the sample that carried it, or of the frame
    /// on screen when a host pushed it. An update that cannot be applied is
    /// refused whole and changes nothing.
    pub fn update(&mut self, update: Update, pts: Rational) -> Result<(), Diagnostic> {
        self.live.push(update, pts + self.offset)
    }

    /// How many updates are held.
    pub fn updates(&self) -> usize {
        self.live.len()
    }

    /// Makes [`LiveScene::scene`] the scene for the frame at `pts`. Returns
    /// whether that is a different document from the one it held: when it
    /// is, nothing kept from an earlier frame, such as a
    /// [`Scene::frame_key`] or a link area, says anything about this one.
    pub fn seek(&mut self, pts: Rational) -> Result<bool, RenderError> {
        let time = pts + self.offset;
        let revision = self.live.revision(time);
        if revision == self.shown {
            return Ok(false);
        }
        self.scene = self.scene.with_document(self.live.document_at(time))?;
        self.shown = revision;
        Ok(true)
    }

    /// The scene [`LiveScene::seek`] last chose.
    pub fn scene(&self) -> &Scene {
        &self.scene
    }
}
