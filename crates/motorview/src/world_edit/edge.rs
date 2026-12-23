//! REMASTER World Editor: the original world's edge (#791 phase 4, 12-world-fill 12.23.3). The magnet snaps ground
//! points onto it (the Ground tool's clicks, a ground handle's drag, an Edit Mesh G grab; Ctrl flips it while held), and
//! the Ground tool's "From edge" mode pulls a strip of ground out from a stretch of it: a start and an end on the edge,
//! then the width, and the strip opens in Edit Mesh with its outer row selected. Graph maths in `procgen::worldedge`; the
//! mouse is routed by `viewer.rs` (`fill_edge_hover`).

use super::mesh::{band, dot};
use super::*;
use crate::procgen::worldedge::{self as we, ChainPoint, EdgeAt, EdgeGraph};

/// How the Ground tool makes a piece: an outline of clicked points, or a strip from the world edge.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum GroundMode {
    #[default]
    Outline,
    FromEdge,
}

/// A From-edge strip being made: its start and end on the edge, the way between them (the chain, also the preview
/// while the end is still under the cursor) and the width.
#[derive(Default)]
pub(super) struct StripDraft {
    start: Option<EdgeAt>,
    end: Option<EdgeAt>,
    chain: Vec<ChainPoint>,
    width: f32,
}

/// The snap target and the edge under it (orange), the world edge drawn for From edge (dim red).
const SNAP: [f32; 4] = [1.0, 0.5, 0.05, 1.0];
const EDGE_SHOWN: [f32; 4] = [1.0, 0.2, 0.15, 0.9];
/// half-width of the hovered edge's band and of the drawn edge's, as shares of the eye distance (solid: a one-pixel line
/// is lost in a shot's downscale)
const SNAP_BAND_K: f32 = 0.0016;
const EDGE_BAND_K: f32 = 0.0008;
/// The strip's width before the mouse has moved, metres.
const STRIP_START_W: f32 = 10.0;

/// A Ground outline's clicked points as ground points: draped, or pinned where the magnet snapped them (`pins`, one per
/// point; a missing one is draped).
pub(super) fn outline_points(pts: &[Vec3], pins: &[Option<f32>]) -> Vec<crate::procgen::groundmesh::Point> {
    pts.iter().enumerate().map(|(i, v)| ([v.x, v.z], pins.get(i).copied().flatten())).collect()
}

impl WorldEdit {
    /// The Ground tool is armed in From edge mode.
    pub fn from_edge(&self) -> bool {
        self.armed() == Some(Kind::Ground) && self.ground_mode == GroundMode::FromEdge
    }

    /// The world edge's graph (every open edge of the original world, steep faces too), built from the scene the first
    /// time it is wanted (dropped when the scene changes).
    pub fn world_edges(&mut self, scene: &Scene) -> &EdgeGraph {
        self.world_edge.get_or_insert_with(|| {
            // without what the Remaster world replaces (water, the tree cards): their rims are not the world's edge
            let kept: Vec<crate::scene::Vertex> = scene.tris.as_chunks::<3>().0.iter().enumerate().filter(|(i, _)| !scene.hidden_by_remaster(*i)).flat_map(|(_, t)| *t).collect();
            let sided: Vec<([Vec3; 2], Vec3)> = fill::open_edges_sided(&kept, false).into_iter().map(|([a, b], o)| ([a * FLIP, b * FLIP], o * FLIP)).collect();
            EdgeGraph::new(&sided)
        })
    }

    /// The magnet applies now (its toggle, flipped while Ctrl is held): to a Ground outline's clicks, a ground handle's
    /// drag, an Edit Mesh grab on the ground plane. From edge always snaps until its end is set.
    pub fn snap_wanted(&self, ctrl: bool) -> bool {
        let magnet = self.magnet != ctrl;
        if self.from_edge() {
            return self.strip.end.is_none();
        }
        let ground_drag = self.drag.is_some() && self.sel.and_then(|s| self.file.pieces.get(s)).is_some_and(|p| matches!(p.shape, Shape::Ground { .. }));
        magnet && (self.armed() == Some(Kind::Ground) || ground_drag || self.mesh_plane_grab())
    }

    /// The mouse moved (or Ctrl changed): the snap target under the cursor when the magnet applies, the From-edge
    /// chain to it, or the strip's width once its end is set.
    /// The graph must be built (`world_edges`) for a snap.
    pub fn edge_hover(&mut self, project: &dyn Fn(Vec3) -> Option<(f32, f32)>, cursor: (f32, f32), ray: (Vec3, Vec3), ctrl: bool) {
        self.snap = None;
        if self.from_edge() && self.strip.end.is_some() {
            let y = self.strip.chain.iter().map(|c| c.0.y).sum::<f32>() / self.strip.chain.len().max(1) as f32;
            if let Some(hit) = mesh::plane_hit(y, ray) {
                self.strip.width = we::strip_width(&self.strip.chain, hit);
            }
            return;
        }
        if !self.snap_wanted(ctrl) {
            return;
        }
        let snap = self.world_edge.as_ref().and_then(|g| g.snap(project, cursor, ray, PICK_PX));
        self.snap = snap;
        if let (true, Some(a)) = (self.from_edge(), self.strip.start) {
            let chain = snap.and_then(|b| self.world_edge.as_ref()?.chain(a, b));
            self.strip.chain = chain.unwrap_or_default();
        }
    }

    /// The snap target: its place on the edge and the height a point snapped there is pinned at (`EDGE_SEAM` below).
    pub(super) fn snap_point(&self) -> Option<(Vec3, f32)> {
        let p = self.world_edge.as_ref()?.at(self.snap?);
        Some((p, p.y - we::EDGE_SEAM.get()))
    }

    /// A drawing click at `p`: a Ground outline's lands on the snap target, pinned there (`draw_pin`, kept beside the
    /// points).
    pub(super) fn push_point(&mut self, p: Vec3) {
        let snapped = self.snap_point().filter(|_| self.armed() == Some(Kind::Ground) && self.ground_mode == GroundMode::Outline);
        let Some((_, pts)) = &mut self.drawing else { return };
        self.draw_pin.resize(pts.len(), None);
        let (p, pin) = snapped.map_or((p, None), |(q, y)| (q.with_y(y), Some(y)));
        pts.push(p);
        self.draw_pin.push(pin);
        self.work_y = p.y;
    }

    /// The magnet on or off (the Ground strip's and the Edit mesh section's button, Shift+Tab in Edit Mesh).
    pub fn toggle_magnet(&mut self) {
        self.magnet ^= true;
        self.snap = None;
        self.note = if self.magnet { "magnet on: ground points snap to the world edge (Ctrl held: off)".into() } else { "magnet off (Ctrl held: on)".into() };
    }

    /// The Ground tool's mode (its strip's seg): drops a From-edge draft or the outline's points.
    pub fn set_ground_mode(&mut self, m: GroundMode) {
        if m == self.ground_mode {
            return;
        }
        self.ground_mode = m;
        (self.strip, self.snap) = (StripDraft::default(), None);
        self.draw_pin.clear();
        if let Some((Kind::Ground, pts)) = &mut self.drawing {
            pts.clear();
        }
        self.note = match m {
            GroundMode::Outline => "click points, Enter finishes, Backspace removes the last".into(),
            GroundMode::FromEdge => "From edge: click a start on the world edge (red), then an end".into(),
        };
    }

    /// LMB in From edge: the start, then the end (on the same chain), then the strip (with `texture`).
    pub(super) fn strip_click(&mut self, texture: String) {
        match (self.strip.start, self.strip.end) {
            (None, _) => match self.snap {
                Some(e) => {
                    self.strip.start = Some(e);
                    self.note = "From edge: now click the end on the same edge".into();
                }
                None => self.note = "click on the world edge (red): nothing there".into(),
            },
            (Some(a), None) => {
                let Some(b) = self.snap else {
                    self.note = "click the end on the world edge (red)".into();
                    return;
                };
                let Some(chain) = self.world_edge.as_ref().and_then(|g| g.chain(a, b)) else {
                    self.note = "that is not on the start's edge: the two must be joined along the world edge".into();
                    return;
                };
                (self.strip.end, self.strip.chain, self.strip.width) = (Some(b), chain, STRIP_START_W);
                self.snap = None;
                self.note = "From edge: move the mouse outward for the width, click to make the strip".into();
            }
            (Some(_), Some(_)) => self.strip_make(texture),
        }
    }

    /// Backspace in From edge: a step back (the end, else the start).
    pub(super) fn strip_back(&mut self) {
        if self.strip.end.take().is_none() {
            self.strip.start = None;
        }
        self.strip.chain.clear();
    }

    /// Enter / the last click in From edge: the strip becomes a ground piece (one undo step), selected and in Edit Mesh
    /// with its outer row selected, so G, Z lowers it.
    pub(super) fn strip_make(&mut self, texture: String) {
        if self.strip.end.is_none() || self.strip.chain.len() < 2 {
            self.note = "From edge: click a start and an end on the world edge first".into();
            return;
        }
        let (points, faces) = we::strip(&self.strip.chain, self.strip.width);
        let (n, quads, w) = (points.len() as u32 / 2, faces.len(), self.strip.width);
        self.commit();
        self.file.pieces.push(Piece { shape: Shape::Ground { points, faces }, texture, uv_scale: DEFAULT_UV, solid: false, surface: None });
        let s = self.file.pieces.len() - 1;
        (self.drawing, self.strip, self.snap) = (None, StripDraft::default(), None);
        self.sel = Some(s);
        self.mesh_open(s, (n..2 * n).collect());
        self.note = format!("added a ground strip {w:.1} m wide, {quads} quads: G, Z lowers its outer row");
    }

    /// A strip from game-space points `a` to `b`, each taken to the nearest world edge, `width` out (`--world-strip`).
    pub fn strip_between(&mut self, scene: &Scene, a: Vec3, b: Vec3, width: f32) -> Result<(), String> {
        let g = self.world_edges(scene);
        let (Some(ea), Some(eb)) = (g.nearest(a), g.nearest(b)) else { return Err("--world-strip: this world has no open edge".into()) };
        let chain = g.chain(ea, eb).ok_or("--world-strip: the edge points nearest the two are not joined along the world edge")?;
        if self.armed() != Some(Kind::Ground) {
            self.drawing = Some((Kind::Ground, Vec::new()));
        }
        self.ground_mode = GroundMode::FromEdge;
        self.strip = StripDraft { start: Some(ea), end: Some(eb), chain, width: width.clamp(we::STRIP_WIDTH.0, we::STRIP_WIDTH.1) };
        let texture = self.default_texture(scene);
        self.strip_make(texture);
        Ok(())
    }

    /// The world edge for the frame: in From edge every edge within `HOLE_RANGE`, the draft's start, chain and strip; with
    /// a snap target its edge and point.
    pub(super) fn edge_gizmos(&self, g: &mut Gizmos, eye: Vec3) {
        let Some(graph) = &self.world_edge else { return };
        if self.from_edge() {
            for k in 0..graph.edges.len() as u32 {
                let [a, b] = graph.seg(k);
                // by plan distance: a high view still shows the rim below it
                if (a - eye).with_y(0.0).length() < HOLE_RANGE {
                    band(g, a, b, eye, EDGE_BAND_K, EDGE_SHOWN);
                }
            }
            let c = &self.strip.chain;
            for w in c.windows(2) {
                band(g, w[0].0, w[1].0, eye, SNAP_BAND_K, SELECTED);
            }
            if let Some(p) = self.strip.start.map(|e| graph.at(e)) {
                dot(g, p, eye, p.distance(eye) * mesh::DOT_SEL_K, SNAP);
            }
            if self.strip.end.is_some() {
                let (pts, faces) = we::strip(c, self.strip.width);
                let at: Vec<Vec3> = pts.iter().map(|&([x, z], y)| Vec3::new(x, y.unwrap_or(0.0), z)).collect();
                for f in &faces {
                    let ring: Vec<Vec3> = f.iter().map(|&v| at[v as usize]).collect();
                    g.polyline(&ring, true, PENDING, true);
                }
                if let Some(&p) = at.get(at.len() / 2 + at.len() / 4) {
                    g.label(p, format!("{:.1} m", self.strip.width), PENDING);
                }
            }
        }
        if let Some(e) = self.snap {
            let [a, b] = graph.seg(e.edge);
            band(g, a, b, eye, SNAP_BAND_K, SNAP);
            let p = graph.at(e);
            dot(g, p, eye, p.distance(eye) * mesh::DOT_SEL_K, SNAP);
        }
    }

    /// The status bar's hint while the Ground tool is armed.
    pub(super) fn ground_hint(&self, points: usize) -> String {
        let mag = if self.magnet { "*MAGNET* " } else { "" };
        if self.ground_mode == GroundMode::Outline {
            return format!("*GROUND* {mag}{points} points [LMB] add [Enter] finish [Backspace] drop last [Shift] snap to a vertex [Ctrl] magnet [Esc] cancel");
        }
        match (self.strip.start, self.strip.end) {
            (None, _) => "*FROM EDGE* [LMB] the start on the world edge (red) [Esc] cancel".to_string(),
            (Some(_), None) => "*FROM EDGE* [LMB] the end on the same edge [Backspace] new start [Esc] cancel".to_string(),
            (Some(_), Some(_)) => format!("*FROM EDGE* {:.1} m: move out for the width [LMB][Enter] make the strip [Backspace] new end [Esc] cancel", self.strip.width),
        }
    }

    /// The Ground tool's options strip: Outline or From edge, the magnet, the points so far or the step.
    pub fn ground_ui(&mut self, ui: &mut Ui) {
        use glass_ui::{cap_label, ibtn, seg, vsep, SegOpt};
        let at = usize::from(self.ground_mode == GroundMode::FromEdge);
        let r = ui.scope(|ui| seg(ui, &[SegOpt { icon: "", text: "OUTLINE" }, SegOpt { icon: "", text: "FROM EDGE" }], at, None));
        r.response.on_hover_text("OUTLINE: click the ground's corners. FROM EDGE: a strip of ground pulled out from the original world's edge, to fill the void past it");
        if let Some(i) = r.inner {
            self.set_ground_mode(if i == 1 { GroundMode::FromEdge } else { GroundMode::Outline });
        }
        if ibtn(ui, ic::MAGNET, self.magnet).on_hover_text("magnet: points you place or move near the world edge snap onto it, 5 cm below it (Ctrl held flips it; Shift+Tab in Edit Mesh)").clicked() {
            self.toggle_magnet();
        }
        vsep(ui, 24.0);
        let step = match (self.ground_mode, self.strip.start, self.strip.end) {
            (GroundMode::Outline, ..) => {
                cap_label(ui, "points");
                self.points().to_string()
            }
            (_, None, _) => "click the start on the red edge".into(),
            (_, Some(_), None) => "click the end".into(),
            (_, Some(_), Some(_)) => format!("width {:.1} m: click to make it", self.strip.width),
        };
        ui.label(egui::RichText::new(step).font(egui::FontId::monospace(13.0)).color(crate::theme::WHITE));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An editor on a 40 x 40 m world square (its edge: four sides at height 3), the Ground tool armed in `mode`.
    fn editor(mode: GroundMode) -> WorldEdit {
        let c = [Vec3::new(0.0, 3.0, 0.0), Vec3::new(40.0, 3.0, 0.0), Vec3::new(40.0, 3.0, 40.0), Vec3::new(0.0, 3.0, 40.0)];
        let outs = [Vec3::NEG_Z, Vec3::X, Vec3::Z, Vec3::NEG_X];
        let g = EdgeGraph::new(&(0..4).map(|k| ([c[k], c[(k + 1) % 4]], outs[k])).collect::<Vec<_>>());
        WorldEdit { open: true, world_edge: Some(g), drawing: Some((Kind::Ground, Vec::new())), ground_mode: mode, ..Default::default() }
    }

    /// A top-down view, 10 px per metre.
    fn project(p: Vec3) -> Option<(f32, f32)> {
        Some((p.x * 10.0, p.z * 10.0))
    }

    /// The ray straight down at `(x, z)`.
    fn ray(x: f32, z: f32) -> (Vec3, Vec3) {
        (Vec3::new(x, 100.0, z), Vec3::NEG_Y)
    }

    fn hover(e: &mut WorldEdit, x: f32, z: f32, ctrl: bool) {
        e.edge_hover(&project, (x * 10.0, z * 10.0), ray(x, z), ctrl);
    }

    #[test]
    fn from_edge_makes_a_strip_in_edit_mesh_with_its_outer_row_selected() {
        let mut e = editor(GroundMode::FromEdge);
        let tex = || "grass".to_string();
        hover(&mut e, 20.0, 20.0, false);
        e.strip_click(tex());
        assert!(e.strip.start.is_none(), "the middle is not on the edge");
        hover(&mut e, 4.0, 0.3, false);
        e.strip_click(tex());
        hover(&mut e, 0.3, 20.0, false);
        assert_eq!(e.strip.chain.len(), 3, "round the corner at the origin: {:?}", e.strip.chain);
        e.strip_click(tex());
        // outward is -z / -x: 8 m out from the first side
        hover(&mut e, 2.0, -8.0, false);
        assert!((e.strip.width - 8.0).abs() < 1e-3, "{}", e.strip.width);
        // Backspace drops the end, the next click sets it again
        e.strip_back();
        assert!(e.strip.end.is_none() && e.strip.start.is_some());
        hover(&mut e, 0.3, 20.0, false);
        e.strip_click(tex());
        hover(&mut e, 2.0, -8.0, false);
        let undo = e.undo.len();
        e.strip_click(tex());
        assert_eq!(e.undo.len(), undo + 1, "one undo step");
        assert_eq!(e.file.pieces.len(), 1);
        assert_eq!(e.sel, Some(0));
        assert!(e.mesh_active() && e.drawing.is_none());
        let Shape::Ground { points, faces } = &e.file.pieces[0].shape else { panic!("a ground") };
        let n = points.len() / 2;
        assert_eq!(faces.len(), n - 1);
        assert!(points[..n].iter().all(|p| p.1.is_some_and(|y| (y - (3.0 - we::EDGE_SEAM.get())).abs() < 1e-5)), "the inner row is pinned below the edge: {points:?}");
        let sel = e.mesh_sel_verts();
        assert_eq!(sel, (n as u32..2 * n as u32).collect::<Vec<_>>(), "the outer row is selected");
    }

    #[test]
    fn the_magnet_pins_an_outline_click_and_ctrl_flips_it() {
        let mut e = editor(GroundMode::Outline);
        hover(&mut e, 10.0, 0.5, false);
        assert!(e.snap.is_none(), "the magnet is off");
        hover(&mut e, 10.0, 0.5, true);
        assert!(e.snap.is_some(), "Ctrl turns it on");
        e.toggle_magnet();
        hover(&mut e, 10.0, 0.5, true);
        assert!(e.snap.is_none(), "Ctrl turns it off again");
        for (x, z) in [(10.0, 0.5), (20.0, 15.0), (5.0, 15.0)] {
            hover(&mut e, x, z, false);
            e.push_point(Vec3::new(x, 0.0, z));
        }
        let Some((_, pts)) = &e.drawing else { panic!("still drawing") };
        let points = outline_points(pts, &e.draw_pin);
        assert_eq!(points[0], ([10.0, 0.0], Some(3.0 - we::EDGE_SEAM.get())), "snapped onto the edge and pinned");
        assert_eq!(points[1], ([20.0, 15.0], None), "away from the edge: draped");
    }

    #[test]
    fn a_grab_lands_its_nearest_point_on_the_edge() {
        let mut e = editor(GroundMode::Outline);
        e.drawing = None;
        e.file.pieces.push(Piece { shape: Shape::Ground { points: vec![([10.0, 10.0], None), ([20.0, 10.0], None), ([15.0, 20.0], None)], faces: Vec::new() }, texture: String::new(), uv_scale: 8.0, solid: false, surface: None });
        e.sel = Some(0);
        e.hill_crest = vec![(0, vec![1.0; 3])];
        e.mesh_open(0, vec![0, 1]);
        e.toggle_magnet();
        e.mesh_mouse(ray(10.0, 10.0));
        e.mesh_cmd(MeshCmd::Grab);
        // move 9.3 m towards -z: point 0 would be at z 0.7, the cursor is on the edge's side z = 0
        hover(&mut e, 10.0, 0.7, false);
        e.mesh_mouse(ray(10.0, 0.7));
        e.mesh_cmd(MeshCmd::Confirm);
        let Shape::Ground { points, .. } = &e.file.pieces[0].shape else { panic!("a ground") };
        assert!(points[0].0[1].abs() < 1e-3, "on the edge: {:?}", points[0]);
        assert_eq!(points[0].1, Some(3.0 - we::EDGE_SEAM.get()));
        assert!((points[1].0[1] - points[0].0[1]).abs() < 1e-3 && points[1].1.is_none(), "the other point moved alike, still draped: {:?}", points[1]);
    }
}
