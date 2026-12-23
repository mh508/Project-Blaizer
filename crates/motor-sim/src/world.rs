//! Static world for the simulation: track collision mesh + surface materials.

use glam::Vec3;
use motor_data::cfg::Config;
use motor_data::col::{self, Collision};
use motor_data::fs;
use std::path::Path;

/// One `Data/Material.mat` entry (parser 0x47c0f8; defaults are the code's own).
#[derive(Debug, Clone)]
pub struct Material {
    pub name: String,
    pub spin_speed_limit: f32,
    pub spin_rot_limit: f32,
    pub x_spin: f32,
    pub x_nospin: f32,
    pub z_spin: f32,
    pub z_nospin: f32,
    pub rot_spin: f32,
    pub rot_nospin: f32,
    pub spin_turn_reduce: f32,
    pub nospin_turn_reduce: f32,
    pub bumpy: f32,
    /// SpinWheelLimit (+0x4c) / NoSpinWheelLimit (+0x50): the wheelspin threshold of the surface
    /// while the rear tyres spin / grip (03-physics 3.2, P[0x35])
    pub spin_wheel_limit: f32,
    pub nospin_wheel_limit: f32,
    /// ContactAnimID (+0x370): the tyre effect on this surface (1 smoke, 2 grass, 3 dirt,
    /// 4 steel, only with a cheat flag); 0 none. Read by 0x47de93.
    pub contact_anim: u32,
    /// SparkAnimID (+0x36c): 1 = hull contacts throw sparks (0x481401)
    pub spark_anim: u32,
    /// SkidMark (+0x378): the kind of tyre mark the surface takes (1 asphalt, 2 concrete, 3 grass,
    /// 4 gravel); 0 none. The mark code only handles 1..=4 (jump table 0x446634, read at 0x446705) [O].
    pub skid_mark: u32,
    /// SlideType (+0x374, loader 0x47ca85): 1 = a slide plays `slide1.wav` and ends with the
    /// `slidee1/2` tail instead of the SndSlide loop (asphalt only; 07-audio 7.2)
    pub slide_type: u32,
    /// Snd* lines: kind (lower-case key without "snd", e.g. "slide", "hardimpulse") ->
    /// sample, volume, pitch. Format: `SndX sample loop priority volume pitch loopstart loopend`.
    pub sounds: Vec<(String, MatSound)>,
    /// Rain (#201, our design): a paved surface that loses grip in a wet race (`PAVED`, set by `World::load`)
    pub paved: bool,
}

/// Rain (#201, our design): the surfaces a wet race makes slippery, by `MaterialName` (grass, gravel and the rest keep
/// their grip) [design choice].
pub const PAVED: [&str; 4] = ["asphalt", "concrete", "sidewalk", "kerbing"];

#[derive(Debug, Clone)]
pub struct MatSound {
    pub sample: String,
    pub looping: bool,
    /// the record's priority (+0x10): SndContact's picks the sound surface among the wheels (0x484126)
    pub priority: f32,
    pub volume: f32,
    pub pitch: f32,
    /// the `loopstart loopend` fields: the patch 3.0 driver reads them as frames cut from the
    /// sample's head and tail (0x4b0a8c, 07-audio "Patch 3.0 car sound update", #503)
    pub trim: (usize, usize),
}

impl Material {
    pub fn sound(&self, kind: &str) -> Option<&MatSound> {
        self.sounds.iter().find(|(k, _)| k == kind).map(|(_, s)| s)
    }

    /// Soft ground: grass, gravel, a gravel trap, rock (the tyre effects 2 and 3). What the Rivals practice counts as off
    /// the road and the racing line keeps off (#587).
    pub fn soft(&self) -> bool {
        matches!(self.contact_anim, 2 | 3)
    }

    /// RIVALS (#577 phase 8): what a driver has to know of this surface to tell how its car answers the wheel on it
    /// while it grips (`CarParams::handling`).
    pub fn surface(&self) -> Surface {
        Surface { turn: self.nospin_turn_reduce, yaw_keep: self.rot_nospin, side_keep: self.x_nospin, slide_speed: self.spin_speed_limit, side_rate: 1.0 }
    }

    /// Rain (#640): `surface` as a wet race drives it: a paved surface slides sooner (`WET_SLIDE`) and loses its sideways
    /// speed at `WET_LATERAL` of the dry rate, as `Car::grip` does with all wheels on it; the rest stays dry.
    pub fn wet_surface(&self) -> Surface {
        let mut s = self.surface();
        if self.paved {
            s.slide_speed *= crate::car::WET_SLIDE.get();
            s.side_rate = crate::car::WET_LATERAL.get();
        }
        s
    }
}

impl Surface {
    /// Rain (#736): the surface `t` of the way from `self` to `to` (0 = `self`, 1 = `to`).
    pub fn mix(self, to: Surface, t: f32) -> Surface {
        let m = |a: f32, b: f32| a + (b - a) * t;
        Surface { turn: m(self.turn, to.turn), yaw_keep: m(self.yaw_keep, to.yaw_keep), side_keep: m(self.side_keep, to.side_keep), slide_speed: m(self.slide_speed, to.slide_speed), side_rate: m(self.side_rate, to.side_rate) }
    }

    /// CHEAT greatscott (ours): this surface as a hovering car drives it (`Car::grip`): it slides at `HOVER_SLIDE` of
    /// the sideways speed and loses that speed at `HOVER_LATERAL` of the rate.
    pub fn hovering(mut self) -> Surface {
        self.slide_speed *= crate::car::HOVER_SLIDE.get();
        self.side_rate *= crate::car::HOVER_LATERAL.get();
        self
    }
}

/// RIVALS (#577 phase 8): a surface as the car step reads it (0x47d68a.., `Car::grip`): the factor on the steering
/// force, what is left of a gripping car's yaw rate and sideways speed after a second (before the car's grip scales),
/// and the sideways speed at which it starts to slide (before its scale).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Surface {
    pub turn: f32,
    pub yaw_keep: f32,
    pub side_keep: f32,
    pub slide_speed: f32,
    /// Rain (#640): the share of the dry rate at which the sideways speed goes (the exponent on `side_keep`'s per-second
    /// retention, `WET_LATERAL` on a wet paved surface); 1 dry
    pub side_rate: f32,
}

impl Surface {
    /// The mean of some wheels' surfaces (the car step averages its wheels' the same way); `None` of none.
    pub fn mean(of: impl Iterator<Item = Surface>) -> Option<Surface> {
        let (mut n, mut s) = (0.0f32, Surface { turn: 0.0, yaw_keep: 0.0, side_keep: 0.0, slide_speed: 0.0, side_rate: 0.0 });
        for o in of {
            n += 1.0;
            (s.turn, s.yaw_keep, s.side_keep, s.slide_speed) = (s.turn + o.turn, s.yaw_keep + o.yaw_keep, s.side_keep + o.side_keep, s.slide_speed + o.slide_speed);
            s.side_rate += o.side_rate;
        }
        (n > 0.0).then(|| Surface { turn: s.turn / n, yaw_keep: s.yaw_keep / n, side_keep: s.side_keep / n, slide_speed: s.slide_speed / n, side_rate: s.side_rate / n })
    }
}

impl Default for Material {
    fn default() -> Self {
        Material {
            name: "default".into(),
            spin_speed_limit: 7.0,
            spin_rot_limit: 26000.0,
            x_spin: 0.2,
            x_nospin: 0.000555,
            z_spin: 0.796714,
            z_nospin: 0.858086,
            rot_spin: 0.010429,
            rot_nospin: 7e-6,
            spin_turn_reduce: 0.9,
            nospin_turn_reduce: 1.0,
            bumpy: 0.0,
            spin_wheel_limit: 2000.0,
            nospin_wheel_limit: 3000.0,
            contact_anim: 0,
            spark_anim: 0,
            skid_mark: 0,
            slide_type: 0,
            sounds: Vec::new(),
            paved: false,
        }
    }
}

pub fn parse_materials(c: &Config) -> Vec<Material> {
    let mut out: Vec<Material> = Vec::new();
    for e in &c.entries {
        let k = e.key.to_ascii_lowercase();
        if k == "materialname" {
            out.push(Material { name: e.values.first().cloned().unwrap_or_default(), ..Default::default() });
            continue;
        }
        if let (Some(kind), Some(m)) = (k.strip_prefix("snd"), out.last_mut()) {
            let f = |i: usize| e.f32(i).unwrap_or(0.0);
            let (ls, le) = (f(5) as usize, f(6) as usize);
            m.sounds.push((
                kind.to_string(),
                MatSound {
                    sample: e.values.first().cloned().unwrap_or_default(),
                    looping: f(1) != 0.0,
                    priority: f(2),
                    volume: f(3),
                    pitch: f(4),
                    trim: (ls, le),
                },
            ));
            continue;
        }
        let (Some(m), Some(v)) = (out.last_mut(), e.f32(0)) else { continue };
        match k.as_str() {
            "spinspeedlimit" => m.spin_speed_limit = v,
            "spinrotlimit" => m.spin_rot_limit = v,
            "xspinfriction" => m.x_spin = v,
            "xnospinfriction" => m.x_nospin = v,
            "zspinfriction" => m.z_spin = v,
            "znospinfriction" => m.z_nospin = v,
            "rotspinfriction" => m.rot_spin = v,
            "rotnospinfriction" => m.rot_nospin = v,
            "spinturnreduce" => m.spin_turn_reduce = v,
            "nospinturnreduce" => m.nospin_turn_reduce = v,
            "bumpy" => m.bumpy = v,
            "spinwheellimit" => m.spin_wheel_limit = v,
            "nospinwheellimit" => m.nospin_wheel_limit = v,
            "contactanimid" => m.contact_anim = v as u32,
            "sparkanimid" => m.spark_anim = v as u32,
            "skidmark" => m.skid_mark = v as u32,
            "slidetype" => m.slide_type = v as u32,
            _ => {}
        }
    }
    out
}

/// The patch 3.0 `Snd*` lines of `Data/Material.mat`, built into the game (#503; the file is never shipped).
const SOUNDS_P30: &str = include_str!("../../../assets/audio/material_snd_p30.txt");

/// The tyre and hit sounds are patch 3.0's whatever the install's file says: each material of the built-in
/// table takes its `Snd*` lines (07-audio "Patch 3.0 car sound update"). Materials the table lacks keep theirs.
fn apply_p30_sounds(materials: &mut [Material]) {
    for p30 in parse_materials(&Config::parse(SOUNDS_P30.as_bytes())) {
        if let Some(m) = materials.iter_mut().find(|m| m.name.eq_ignore_ascii_case(&p30.name)) {
            m.sounds = p30.sounds;
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct RayHit {
    /// fraction along the query segment
    pub t: f32,
    pub point: Vec3,
    pub normal: Vec3,
    /// the face's plane constant (`normal . p + d = 0`), kept for `World::plane_hit`
    pub plane_d: f32,
    /// index into `World::materials`
    pub material: usize,
}

pub struct World {
    pub col: Collision,
    pub materials: Vec<Material>,
    /// COL face material index (.SRF order) -> index into `materials`
    surface: Vec<usize>,
    /// `GRAVITY` normally, half with the low-gravity flag (0x4814ac)
    pub gravity: f32,
    /// Rain (#201): the race is wet, so the `paved` surfaces lose grip (`Car::grip`); set by `Race::set_weather`
    pub wet: bool,
    /// CHEAT greatscott (ours, 08 §8.14): the cars hover, so every surface grips less (`Car::grip`); set by
    /// `Race::set_hover`
    pub hover: bool,
    /// REMASTER (#687 phase 3): the boxes where the walls are not solid (`Race::set_solids`); empty in a Classic race
    pub cuts: crate::solids::Cuts,
    /// REMASTER: the world fill's own drivable surfaces (`Race::set_ground`); empty in a Classic race
    pub ground: crate::ground::Ground,
    /// Rain (#736): the track's road under cover (the shipped map, `Shelter::for_track`)
    pub shelter: crate::shelter::Shelter,
    /// Rain (#736): a wet race grips as dry where `shelter` says the road is covered (`Car::grip`). On from the load;
    /// a recording made before #736 turns it off (`Race::set_shelter_grip`), so it replays as it was driven.
    pub shelter_grip: bool,
    /// Rain (#744): where the rain water collects and runs on the paved road (`WaterMap`); built when the race first
    /// turns wet (`Race::set_weather` / `switch_weather`), `None` in a race that was never wet. Shared (`Arc`) so a
    /// frame can hand it to the renderer without a copy (#744 phase 2).
    pub water: Option<std::sync::Arc<crate::water::WaterMap>>,
    /// Rain (#744): the water standing in `water`'s basins now, stepped from the race clock (`Race::step_water`); empty
    /// while the race has no map. Part of the race's snapshot.
    pub water_state: crate::water::WaterState,
    /// Rain (#744 phase 3): puddles drag the car and make its tyres float (`Car::grip`). On from the load; a recording
    /// made before it turns it off (`Race::set_water_drag`), so it replays as it was driven.
    pub water_drag: bool,
}

motor_tune::tunable! {
    /// The game's gravity (0x4814ac) [O]. A race takes it when the track loads.
    /// range: 1..40
    /// unit: m/s²
    /// applies: restart
    pub GRAVITY: f32 = 15.81;
}

impl World {
    pub fn load(root: &Path, track: u32) -> Result<World, String> {
        let trk = fs::config(root, &format!("Game/Track{track}.trk"))?;
        let get = |k: &str| trk.get(k).and_then(|e| e.values.first().cloned()).ok_or(format!("Track{track}.trk: no {k}"));
        let col = col::parse(&fs::read(root, &get("CollisionName")?)?).map_err(|e| e.to_string())?;
        let mut materials = parse_materials(&fs::config(root, "Data/Material.mat")?);
        apply_p30_sounds(&mut materials);
        let srf = fs::config(root, &get("MaterialsName")?)?;
        let mut surface = Vec::new();
        for e in srf.all("Material") {
            let name = e.values.first().cloned().unwrap_or_default();
            let idx = materials.iter().position(|m| m.name.eq_ignore_ascii_case(&name)).unwrap_or_else(|| {
                materials.push(Material { name: name.clone(), ..Default::default() });
                materials.len() - 1
            });
            surface.push(idx);
        }
        if materials.is_empty() {
            materials.push(Material::default());
        }
        for m in &mut materials {
            m.paved = PAVED.iter().any(|p| m.name.eq_ignore_ascii_case(p));
        }
        Ok(World { col, materials, surface, gravity: GRAVITY.get(), wet: false, hover: false, cuts: Default::default(), ground: Default::default(), shelter: crate::shelter::Shelter::for_track(track), shelter_grip: true, water: None, water_state: Default::default(), water_drag: true })
    }

    /// The segment `a -> b` against the track (`Collision::raycast`). REMASTER (#687 phase 3): near a cut, a wall face
    /// the cut takes (`Cuts::skips`) is passed through (`Collision::raycast_skip`); without cuts nearby the query is the
    /// original's. REMASTER: the world fill's surfaces (`ground`) answer when they are nearer; without any the query is
    /// the track's alone.
    pub fn raycast(&self, a: Vec3, b: Vec3) -> Option<RayHit> {
        let track = self.track_raycast(a, b);
        if self.ground.is_empty() {
            return track;
        }
        self.ground.raycast(a, b, track.as_ref().map_or(f32::INFINITY, |h| h.t)).or(track)
    }

    fn track_raycast(&self, a: Vec3, b: Vec3) -> Option<RayHit> {
        // a hit point lies at most the 0.08 m skin off the segment
        let h = if self.cuts.near(a, b, 0.1) {
            self.col.raycast_skip(a.to_array(), b.to_array(), |h| self.cuts.skips(Vec3::from(h.point), Vec3::from(h.normal)))?
        } else {
            // CLASSIC 0x416840
            self.col.raycast(a.to_array(), b.to_array())?
        };
        Some(RayHit {
            t: h.t,
            point: Vec3::from(h.point),
            normal: Vec3::from(h.normal),
            plane_d: h.d,
            material: self.surface.get(h.material as usize).copied().unwrap_or(0),
        })
    }

    /// Re-test a segment against the plane of an earlier hit (0x416480, see `Collision::plane_hit`).
    pub fn plane_hit(normal: Vec3, d: f32, a: Vec3, b: Vec3) -> Option<f32> {
        Collision::plane_hit(normal.to_array(), d, a.to_array(), b.to_array())
    }

    /// `materials` index of a COL face material (.SRF order).
    pub fn material_of(&self, face_material: u16) -> usize {
        self.surface.get(face_material as usize).copied().unwrap_or(0)
    }

    /// REMASTER: take `mesh` as the world fill's surfaces, its surface names looked up in `materials` (an unknown name
    /// drives as asphalt, with a warning). An empty mesh takes them away.
    pub fn set_ground(&mut self, mesh: crate::ground::Mesh) {
        let find = |n: &str| self.materials.iter().position(|m| m.name.eq_ignore_ascii_case(n));
        let ids = mesh.surfaces.iter().map(|n| find(n).unwrap_or_else(|| {
            log::warn!(target: "phys", "fill surface '{n}' is not in Data/Material.mat: taken as asphalt");
            find("asphalt").unwrap_or(0)
        })).collect();
        self.ground = crate::ground::Ground::new(mesh, ids);
    }

    /// Ground height under (x, z), searching from `y_top` downwards.
    pub fn ground(&self, x: f32, z: f32, y_top: f32) -> Option<f32> {
        self.raycast(Vec3::new(x, y_top, z), Vec3::new(x, y_top - 200.0, z)).map(|h| h.point.y)
    }
}
