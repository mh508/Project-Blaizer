//! REMASTER: drivable surfaces the world fill adds to a track (its pieces with a `Surface` word). They are not the
//! original's: a race without them runs exactly as before (`Race::set_ground` is never called in a Classic race).
//!
//! `solids` can only stop a car from the side; this is the other half, ground a car can stand on. A surface is a triangle
//! mesh whose faces answer the ray query as the track's own COL faces do (`motor_data::col::Tri`: the same skin, the same
//! edge tolerance), so `World::raycast` returns whichever is nearer and everything that asks the world (the wheels, the
//! hull, the props, the cameras) meets both alike. A steep face is a wall, a flat one a floor, one facing down a ceiling.
//!
//! What stays the track's own [design choice]: the centreline and with it the laps, the respawns and the wrong way sign,
//! the AI's line, the rain's water and shelter maps. So a road built here is one the player may take; the AI never does.
//!
//! The faces are tested in the mesh's order and an equal hit keeps the earlier one, so the same mesh gives the same bits
//! in a live race and its replay (`replay`, MHR5).

use glam::Vec3;
use motor_data::col::Tri;
use std::collections::HashMap;

use crate::world::RayHit;

/// Side of the flat grid's cells (m) [design choice: a car length and a bit, a wheel's query then reads one cell].
const CELL: f32 = 8.0;
/// A face or a segment over more cells than this along one axis is a mistake in the file (32 km).
const MAX_SPAN: i32 = 4096;
/// The most points, and the most faces, a mesh may have [design choice: far more than a track, and a replay stays small
/// enough to read].
pub const MAX_ELEMENTS: usize = 1 << 18;

/// The surfaces as data, game space: what the fill makes and a recording keeps.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mesh {
    /// the surface names in use (`Data/Material.mat`'s: asphalt, concrete, grass ...)
    pub surfaces: Vec<String>,
    pub points: Vec<Vec3>,
    /// three indices into `points` and one into `surfaces`; the face stops what comes from the side of
    /// `(p1 - p0) x (p2 - p0)`
    pub faces: Vec<([u32; 3], u8)>,
}

impl Mesh {
    pub fn is_empty(&self) -> bool {
        self.faces.is_empty()
    }

    /// Whether every index is in range and every point a number (a recording may be damaged).
    pub fn valid(&self) -> bool {
        self.points.len() <= MAX_ELEMENTS
            && self.faces.len() <= MAX_ELEMENTS
            && self.points.iter().all(|p| p.is_finite())
            && self.faces.iter().all(|&(c, s)| c.iter().all(|&i| (i as usize) < self.points.len()) && (s as usize) < self.surfaces.len())
    }
}

/// A race's surfaces, ready to be asked.
#[derive(Clone, Debug, Default)]
pub struct Ground {
    mesh: Mesh,
    /// per kept face its triangle and `World::materials` index
    tris: Vec<(Tri, usize)>,
    /// flat grid cell -> the faces over it, in order
    cells: HashMap<(i32, i32), Vec<u32>>,
    /// the box round it all
    lo: Vec3,
    hi: Vec3,
}

fn cell(v: f32) -> i32 {
    (v / CELL).floor() as i32
}

impl Ground {
    /// `materials`: per name of `mesh.surfaces` its index into `World::materials`. An invalid mesh is no ground; a face
    /// without an area is left out.
    pub fn new(mesh: Mesh, materials: Vec<usize>) -> Ground {
        if mesh.is_empty() {
            return Ground::default();
        }
        if !mesh.valid() || materials.len() < mesh.surfaces.len() {
            log::warn!(target: "phys", "the fill's surfaces are damaged or too many ({} points, {} faces): left out", mesh.points.len(), mesh.faces.len());
            return Ground::default();
        }
        let mut g = Ground { lo: Vec3::INFINITY, hi: Vec3::NEG_INFINITY, ..Ground::default() };
        for &(c, s) in &mesh.faces {
            let p = c.map(|i| mesh.points[i as usize]);
            let Some(tri) = Tri::new(p.map(|q| q.to_array())) else { continue };
            let (lo, hi) = (p[0].min(p[1]).min(p[2]), p[0].max(p[1]).max(p[2]));
            let (x0, x1, z0, z1) = (cell(lo.x - 0.1), cell(hi.x + 0.1), cell(lo.z - 0.1), cell(hi.z + 0.1));
            if x1 - x0 > MAX_SPAN || z1 - z0 > MAX_SPAN {
                continue;
            }
            let id = g.tris.len() as u32;
            for x in x0..=x1 {
                for z in z0..=z1 {
                    g.cells.entry((x, z)).or_default().push(id);
                }
            }
            g.tris.push((tri, materials[s as usize]));
            g.lo = g.lo.min(lo);
            g.hi = g.hi.max(hi);
        }
        g.mesh = mesh;
        g
    }

    pub fn is_empty(&self) -> bool {
        self.tris.is_empty()
    }

    /// The data it was made from, for the recorders.
    pub fn mesh(&self) -> &Mesh {
        &self.mesh
    }

    /// The nearest face the segment `a -> b` crosses before `best` (a fraction of it), from its front.
    pub fn raycast(&self, a: Vec3, b: Vec3, best: f32) -> Option<RayHit> {
        // (a hit point lies at most the 0.08 m skin off the segment)
        let (lo, hi) = (a.min(b) - Vec3::splat(0.1), a.max(b) + Vec3::splat(0.1));
        if self.is_empty() || a == b || !(lo.cmple(self.hi).all() && hi.cmpge(self.lo).all()) {
            return None;
        }
        let (lo, hi) = (lo.max(self.lo - Vec3::splat(CELL)), hi.min(self.hi + Vec3::splat(CELL)));
        let (pa, pb) = (a.to_array(), b.to_array());
        let mut hit: Option<(f32, [f32; 3], u32)> = None;
        for x in cell(lo.x)..=cell(hi.x) {
            for z in cell(lo.z)..=cell(hi.z) {
                for &id in self.cells.get(&(x, z)).into_iter().flatten() {
                    let nearest = hit.map_or(best, |h| h.0);
                    if let Some((t, p)) = self.tris[id as usize].0.hit(pa, pb, nearest) {
                        hit = Some((t, p, id));
                    }
                }
            }
        }
        let (t, p, id) = hit?;
        let (tri, material) = self.tris[id as usize];
        let [nx, ny, nz, d] = tri.plane;
        Some(RayHit { t, point: Vec3::from(p), normal: Vec3::new(nx, ny, nz), plane_d: d, material })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 20 m square floor at y = 1 (two triangles, facing up) and a wall 2 m high across it at x = 5, facing -x.
    fn yard() -> Ground {
        let v = |x: f32, y: f32, z: f32| Vec3::new(x, y, z);
        let points = vec![v(-10.0, 1.0, -10.0), v(-10.0, 1.0, 10.0), v(10.0, 1.0, 10.0), v(10.0, 1.0, -10.0), v(5.0, 1.0, -10.0), v(5.0, 3.0, -10.0), v(5.0, 3.0, 10.0), v(5.0, 1.0, 10.0)];
        let mut faces = vec![([0, 1, 2], 0), ([0, 2, 3], 0), ([4, 5, 6], 1), ([4, 6, 7], 1)];
        // the wall's front is the -x side
        let n = |f: &([u32; 3], u8), p: &[Vec3]| (p[f.0[1] as usize] - p[f.0[0] as usize]).cross(p[f.0[2] as usize] - p[f.0[0] as usize]);
        for f in &mut faces[2..] {
            if n(f, &points).x > 0.0 {
                f.0.swap(1, 2);
            }
        }
        assert!(n(&faces[0], &points).y > 0.0);
        Ground::new(Mesh { surfaces: vec!["asphalt".into(), "steel".into()], points, faces }, vec![4, 7])
    }

    #[test]
    fn a_floor_answers_from_above_only() {
        let g = yard();
        let h = g.raycast(Vec3::new(1.0, 3.0, 2.0), Vec3::new(1.0, -1.0, 2.0), f32::INFINITY).expect("the floor");
        assert!((h.t - 0.5).abs() < 1e-5 && h.normal == Vec3::Y && h.material == 4, "{h:?}");
        assert!((h.point - Vec3::new(1.0, 1.0, 2.0)).length() < 1e-5);
        assert!((h.normal.dot(h.point) + h.plane_d).abs() < 1e-5, "the plane goes through the hit");
        assert!(g.raycast(Vec3::new(1.0, -1.0, 2.0), Vec3::new(1.0, 3.0, 2.0), f32::INFINITY).is_none(), "from below");
        assert!(g.raycast(Vec3::new(11.0, 3.0, 2.0), Vec3::new(11.0, -1.0, 2.0), f32::INFINITY).is_none(), "beside it");
        assert!(g.raycast(Vec3::new(1.0, 3.0, 2.0), Vec3::new(1.0, 2.0, 2.0), f32::INFINITY).is_none(), "too short");
        assert!(g.raycast(Vec3::new(1.0, 3.0, 2.0), Vec3::new(1.0, -1.0, 2.0), 0.4).is_none(), "something nearer was hit");
    }

    #[test]
    fn a_seam_between_two_faces_has_no_gap() {
        let g = yard();
        for k in -99..100 {
            let p = Vec3::new(k as f32 * 0.1, 2.0, k as f32 * 0.1);
            assert!(g.raycast(p, p - Vec3::Y * 2.0, f32::INFINITY).is_some(), "a hole at {p}");
        }
    }

    #[test]
    fn a_wall_stops_its_front_and_the_nearer_face_wins() {
        let g = yard();
        let h = g.raycast(Vec3::new(-20.0, 2.0, 0.0), Vec3::new(20.0, 2.0, 0.0), f32::INFINITY).expect("the wall, over many cells");
        assert!((h.point.x - 5.0).abs() < 1e-4 && h.normal == Vec3::NEG_X && h.material == 7, "{h:?}");
        assert!(g.raycast(Vec3::new(20.0, 2.0, 0.0), Vec3::new(-20.0, 2.0, 0.0), f32::INFINITY).is_none(), "from behind");
        // down through the wall's top edge onto the floor: whichever comes first on the way
        let h = g.raycast(Vec3::new(4.0, 2.5, 0.0), Vec3::new(8.0, 0.0, 0.0), f32::INFINITY).expect("the wall first");
        assert_eq!(h.material, 7);
    }

    #[test]
    fn a_damaged_or_empty_mesh_is_no_ground() {
        assert!(Ground::new(Mesh::default(), Vec::new()).is_empty());
        let p = vec![Vec3::ZERO, Vec3::Z, Vec3::X];
        let mesh = |points: Vec<Vec3>, c: [u32; 3], s: u8| Mesh { surfaces: vec!["grass".into()], points, faces: vec![(c, s)] };
        assert!(!Ground::new(mesh(p.clone(), [0, 1, 2], 0), vec![0]).is_empty());
        assert!(Ground::new(mesh(p.clone(), [0, 1, 3], 0), vec![0]).is_empty(), "an index past the points");
        assert!(Ground::new(mesh(p.clone(), [0, 1, 2], 1), vec![0]).is_empty(), "a surface past the names");
        assert!(Ground::new(mesh(vec![Vec3::NAN, Vec3::Z, Vec3::X], [0, 1, 2], 0), vec![0]).is_empty(), "not a number");
        let flat = Ground::new(mesh(p, [0, 1, 1], 0), vec![0]);
        assert!(flat.is_empty() && flat.raycast(Vec3::Y, Vec3::NEG_Y, f32::INFINITY).is_none(), "no area");
    }
}
