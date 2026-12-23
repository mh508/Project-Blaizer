//! Turn a track (and one car) from a user's install into GPU-ready vertex data.
//! Coordinates: the game is left-handed (x right, y up, z forward); we negate z.

use glam::{Vec2, Vec3};
use crate::loading::{Progress, Stage};
use crate::{procgen, texpack};
use motor_data::{aidat, cfg::Config, iff, myo, myw, pdi, tga};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub const TEX: u32 = 256; // every texture is resampled into a 256x256 array layer
/// 256 was enough before the scene objects; Olympos with a full grid needs a little more
pub const MAX_LAYERS: usize = 512;
/// REMASTER texture pack: layers of its array (colour and normal+roughness maps together)
pub const MAX_PACK_LAYERS: usize = 192;
/// REMASTER #669 the night glow array's layer limit (the device minimum lib.rs asks for)
pub const MAX_GLOW_LAYERS: usize = 256;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Vertex {
    pub pos: [f32; 3],
    pub uv: [f32; 2],
    pub color: [f32; 4],
    /// texture array layer, or -1 for untextured
    pub layer: f32,
    /// vertex normal (view space) for lit objects; the plane normal for pre-lit world geometry
    /// (only the dynamic lights use it there)
    pub normal: [f32; 3],
    /// 1 = gets the environment-map reflection (car body paint)
    pub env: f32,
}

/// REMASTER (09-remaster 9.14): `Vertex::env` of a retro-reflective road sign face
pub const RETRO_ENV: f32 = 8.0;
/// REMASTER (#136, 09-remaster 9.40/9.41): `Vertex::env` of a car body face painted in a Metallic zone.
/// Inside the paint band (0.5..2.5): Classic `vs_main` draws it as plain paint (1); `vs_remaster`
/// hands it to the paint finish model (fragment code 5).
pub const METALLIC_ENV: f32 = 2.0;
/// REMASTER (#351, 09-remaster 9.41): `Vertex::env` of a car body face painted in a Pearl zone, also inside
/// the paint band (fragment code 5.25). shader.wgsl `tag_finish` reads the three tags (1 gloss, 1.75, 2).
pub const PEARL_ENV: f32 = 1.75;
/// REMASTER (#770 phase 2): `Vertex::env` of a generated or imported car body's window glass (`Scene::remaster_cars` only),
/// inside the paint band as gloss (Classic `vs_main` and every finish reader take it as 1); `vs_remaster` hands it on as
/// fragment code 4.6 (Enhanced) / 1.25 (Reflection), so the rain's water beads know glass from paint (`car_glass`).
pub const CAR_GLASS_ENV: f32 = 1.25;
/// `Vertex::env` of an env-mapped scene-object polygon (Gouraud types 8/9 with flags & 0x60,
/// 05-formats "Env-mapped polygons"): the track's `EnvMapName` texture times the vertex light (CLASSIC: the D3D
/// env polygon, `0x4402f3` with `0x43ecfc`, #459; REMASTER: the software path's even light `0x42d044`)
pub const PROP_ENV: f32 = 9.0;
/// CLASSIC: `Vertex::env` of a lit object's non-Gouraud polygon (types 0..7) with flag 0x10. The D3D converter passes
/// the flag on untextured types only (`0x441146`): a scene object's such face is face colour x ObjectBrightness, unlit
/// (`0x44073d`, shader.wgsl `vs_main`); textured faces and car draws ignore the tag. `vs_remaster` treats it as 0.
pub const SELF_LIT_ENV: f32 = 10.0;
/// CHEAT tribute to tron (#320, `0x48e964`, 08 §8.14): in a Tron scene `Vertex::color.a` of every MYO triangle is
/// `TRON_CODE` plus its code (plain scenes keep alpha 1). Bits 0..2: the edge opposite corner k is an edge of the
/// polygon, outlined (a fan diagonal of a quad is not); `TRON_DARK`: untextured flat polygon, black fill; `TRON_KEYED`:
/// colour-keyed texture, blue x 0.25 and no outline. shader.wgsl `tron_shade` reads it.
pub const TRON_CODE: f32 = 2.0;
/// REMASTER Neon grid (#320, design choice): the track whose sky dome a Tron scene loads (Goldbridge), graded dark cyan
/// (shader `tron_dome`) like the Tron Legacy night sky. Classic keeps the original's black sky.
pub const TRON_SKY_TRACK: u32 = 8;
pub const TRON_DARK: u32 = 8;
pub const TRON_KEYED: u32 = 16;

/// The cheats that change how a race's scene is built (`load_progress`); default = none.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SceneCheat {
    /// lemmy / ace "Hell mode" (#316, `0x439e84`), ramlosa / h2o (#317): one WorldBrightness and ObjectBrightness for the
    /// whole scene (the world colours, the cars and props, `Scene::object_scale`); `None` = the track's own
    pub brightness: Option<[f32; 3]>,
    /// tribute to tron (#320): the MYO triangles carry their Tron code (`TRON_CODE`)
    pub tron: bool,
    /// REMASTER rain sky (#639): the race's weather, so the load decodes its sky photo (`sky::load_for`) and
    /// `Scene::set_weather` need not decode another; the rest of the weather is still `set_weather`'s
    pub weather: motor_sim::Weather,
}
/// Sign face textures [O: each is the one face polygon of its prop; Pilsg is also in the
/// NEOCITY, ATLANTIKA and RUHRSTADT world meshes]. Tagged by name: the data has no reflectivity
/// [design choice].
const RETRO_TEXTURES: [&str; 30] = [
    "_100m", "_200m", "_300m", "_vpil1", "_vpil2", "_vpil3", "arro2", "arro3", "arroc", "arrod", "krok", "krok2b", "pilsg", "pilsvrt", "lilapil", "_lilapil", "_mgulpil", "fetpil", "greenpil", "_moskylt", "redarow1", "redarow2", "closed2", "skyl3", "sky2b", "skyp", "skyc", "work", "skyl2", "skyl2d",
];

/// REMASTER the glass pane atlas (#626, assets/textures/glass, ambientCG Facade005, CC0, baked by tools/glass-bake): its
/// colour layer and its normal (rgb) + roughness (a) layer, read by `fs_remaster`'s glass branch. No 3DAccBrightness gain
/// (not the game's art, as the carbon fibre). None when a picture does not decode to 256².
fn glass_atlas() -> Option<[Vec<u8>; 2]> {
    let layer = |b: &[u8]| crate::ui::decode_rgba_png(b).filter(|(w, h, _)| (*w, *h) == (TEX, TEX)).map(|(_, _, px)| px);
    Some([layer(include_bytes!("../../../assets/textures/glass/colour.png"))?, layer(include_bytes!("../../../assets/textures/glass/normal_rough.png"))?])
}

/// REMASTER the fill material's texture names in a `.fill` (#725): the cliff rock and the scree gravel, the layers at
/// `Scene::cliff_layer` and the one after it. A track texture of the same name wins (procgen/fill.rs `mesh_pieces`).
pub const FILL_MATERIALS: [&str; 2] = ["CLIFF", "SCREE"];

/// REMASTER the cliff rock and the scree gravel (#725, assets/textures/cliff and scree, Poly Haven, CC0, baked by
/// re-notes/tools/cliff_tex.py): the 256² colour of each, their layers in the world array. The passes that do not read
/// the material (`fill_material`) draw them, and the World Editor's Match track averages the rock's. No 3DAccBrightness
/// gain (not the game's art, as the glass atlas). None when a picture does not decode to 256².
fn fill_base() -> Option<[Vec<u8>; 2]> {
    let layer = |b: &[u8]| crate::ui::decode_rgba_png(b).filter(|(w, h, _)| (*w, *h) == (TEX, TEX)).map(|(_, _, px)| px);
    Some([layer(include_bytes!("../../../assets/textures/cliff/base.png"))?, layer(include_bytes!("../../../assets/textures/scree/base.png"))?])
}

/// REMASTER the fill material's maps (#725, shader.wgsl `tex_mat`), 1024² each: the cliff rock's colour (a: its height)
/// and normal (rgb, OpenGL) + roughness (a), then the scree gravel's two. Decoded when a fill first needs them
/// (render.rs `ensure_fill_material`), not at every load.
pub fn fill_material() -> [&'static [u8]; 4] {
    [
        include_bytes!("../../../assets/textures/cliff/colour.png"),
        include_bytes!("../../../assets/textures/cliff/normal_rough.png"),
        include_bytes!("../../../assets/textures/scree/colour.png"),
        include_bytes!("../../../assets/textures/scree/normal_rough.png"),
    ]
}

/// REMASTER (#686): appends the street lamp model's colour layer to `scene.layers` (`Scene::lamp_layer`) and its emissive
/// map to the night glow array (`texpack::Pack::glow`, resized to the array's size; the array's size from the map when it
/// is the first glow map), mapped to that layer in `Pack::map`.
fn add_lamp_layer(scene: &mut Scene) {
    let Some(m) = procgen::streetlamp::model() else { return };
    let Some(colour) = m.colour.clone().filter(|_| scene.layers.len() < MAX_LAYERS) else {
        log::warn!(target: "render", "street lamp: no colour layer (the model has none or the layers are full)");
        return;
    };
    let layer = scene.layers.len();
    scene.layers.push(colour);
    scene.lamp_layer = Some(layer);
    let Some(glow) = m.glow.as_ref().filter(|_| scene.pack.glow.len() < MAX_GLOW_LAYERS) else { return };
    let pack = &mut scene.pack;
    if pack.glow.is_empty() {
        pack.glow_size = texpack::glow_size(glow.w.max(glow.h));
    }
    pack.glow.push(texpack::resize(glow, pack.glow_size, pack.glow_size).rgba);
    if pack.map.len() <= layer {
        pack.map.resize(layer + 1, [-1, -1, -1]);
    }
    pack.map[layer][2] = pack.glow.len() as i32 - 1;
    pack.counts[3] += 1;
}

fn is_retro(name: &str) -> bool {
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
    RETRO_TEXTURES.iter().any(|t| stem.eq_ignore_ascii_case(t))
}

/// REMASTER night versions (#444 phase 5, 09-remaster 9.48) [design choice]: world textures painted lit (windows, signs, lamps,
/// light panels) that glow at full brightness when a track is drawn darker than its own night (`render.rs` `Night::excess`).
/// One list for every track: the same picture is painted lit wherever it is used (`3floors`, `Takstart`, `_win9` are night
/// windows under OkkunSpeedway's day bake). Seed [M]: the light-split survey's self-lit textures (half or more of their
/// corners at 250+, tracks 1, 3, 7, 8) without the six that are not lights (`fulpel`, `Towred`, `Gulfons`, `Fas2`, `_hgw69`,
/// `_moskylt`), plus the window pictures lit at a part of their corners (`_win10`, `Towerwin`, `_win7`, `_win2`, `_win3`); stage B
/// added the day tracks' pictures painted lit, by eye from contact sheets (none on NolbyHills and Atlantika; a wall with a
/// small lamp or a painted beam on it stays out: the whole face would glow, `V3tun2`, Olympos' tunnel panels `Pattun`, `Pattun3`;
/// those and the day-painted fronts light only their painted parts, through the texture pack's `NAME_e.png`, #663).
const NIGHT_LIT_TEXTURES: &[&str] = &[
    // track 1 RedRock
    "Startwin", "Lamp2", "Takstart", "_win5", "Lamp1", "insiduu2", "insiduu1", "_tsl", "_gsn", "_outhous",
    // track 3 NeoCity
    "_olympus", "Winsug", "Sjukwin", "Nanowin", "Biolight", "Parkligt", "_biodrr", "_win10b", "Lampa1", "Ljus", "_win9", "3floors", "_marble3",
    "Skylt3", "_mp", "Orglamp", "_619club", "Biomeny", "Skylt", "Skylt2", "_glasdrr", "Sjuklog", "_plex2", "Hrinkfon", "_win8", "Hus1fet",
    "Fas3fet", "Hus1", "_win6", "_win7b", "Kisskiss", "Hus3v0", "_win4", "Nanogrej",
    // NeoCity's windows lit at a part of their corners
    "_win10", "Towerwin", "_win7", "_win2", "_win3",
    // track 5 OkkunSpeedway (by eye, #444 phase 5 stage B; its 3floors, Takstart and _win windows are NeoCity's above)
    "Vljus",
    // track 6 Olympos (by eye): a lamp's glow, a lamp panel, the tunnels' light strips (`_swin4b`, a stone wall with a
    // dark window, left the list when the pack's night glow map took over its window, #663)
    "lampa", "Plamp1", "Btuns", "Btuns3",
    // track 7 RuhrStadt
    "kai",
    // track 8 Goldbridge
    "Sybb2", "Dagiro2", "Sybb", "Dagiro1", "Btuns2", "Nicetun5",
];

/// REMASTER time of day (#745): the lamp heads among the night-lit textures. By day they go fully dark (`DAY_LIT_LAMP`)
/// while windows, signs and tunnel strips keep `DAY_LIT_GLASS`. By name, from the lists above; a lit picture that is not
/// a street lamp stays out.
const NIGHT_LAMP_TEXTURES: &[&str] = &["Lamp1", "Lamp2", "Lampa1", "Orglamp", "Parkligt", "lampa", "Plamp1"];

/// The spare normal byte (`Scene::world_normals`) of a texture painted lit: a window, sign or strip.
pub const LIT_WINDOW: i8 = 127;
/// The spare normal byte of a lit lamp head (#745). The shader reads a byte above 0.1 (of 127) as lit and one under 0.6 as a lamp.
pub const LIT_LAMP: i8 = 32;

fn is_night_lamp(name: &str) -> bool {
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
    NIGHT_LAMP_TEXTURES.iter().any(|t| stem.eq_ignore_ascii_case(t))
}

/// The spare normal byte for a texture: `LIT_LAMP`, `LIT_WINDOW` or 0.
pub(crate) fn night_lit_byte(name: &str) -> i8 {
    if is_night_lamp(name) {
        LIT_LAMP
    } else if is_night_lit(name) {
        LIT_WINDOW
    } else {
        0
    }
}

fn is_night_lit(name: &str) -> bool {
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
    NIGHT_LIT_TEXTURES.iter().any(|t| stem.eq_ignore_ascii_case(t))
}

/// Per-track lighting, fog and sky (Game/TrackN.trk + the MYW header).
/// Formulas: re-notes/05-formats.md "Rendering colour model".
#[derive(Clone, Copy, Debug)]
pub struct Look {
    /// CueColour / 255
    pub fog_colour: [f32; 3],
    /// CueStart: fog starts at this fraction of the view distance (0x439e84)
    pub fog_start: f32,
    /// ObjectAmbient
    pub object_ambient: [f32; 3],
    /// sun colour * intensity / 255 (MYW 0x44, 0x48)
    pub sun: [f32; 3],
    /// towards the sun, view space
    pub sun_dir: [f32; 3],
    pub specular: f32,
    /// LightIntensity: scales the MYW point lights (0x4353cc)
    pub light_intensity: f32,
    /// EnvMapName texture layer, if any
    pub env_layer: Option<usize>,
    /// CLASSIC Glenz (#549): the "Reflection map" and "Phong map" layers (`glenz_layers`), if the track has an env map
    pub glenz_layers: Option<[usize; 2]>,
    pub sky_top: [f32; 3],
    pub sky_bottom: [f32; 3],
    pub horizon: f32,
    /// REMASTER car lights: 0 on a bright track, 1 at night [design choice]. From the mean
    /// luma of the sky image (TopColour/BottomColour without one) as the player sees it:
    /// 1 - smoothstep(0.08, 0.30, luma). Mean sky lumas [O]: NeoCity 0.11, Goldbridge 0.18,
    /// RuhrStadt 0.20, RedRock 0.21, the others 0.43 and up. CueColour and the MYW sun don't
    /// tell night from sunset (Okkun's fog is near black under a bright sunset sky).
    pub darkness: f32,
    /// REMASTER Enhanced fog (17-fog-rework): the height the haze is thickest at, the 5th percentile of
    /// the world vertices' y [design choice]
    pub ground_y: f32,
    /// REMASTER this track's fog constants (`fog::load`: table + `remaster/fog/trackNN.fog`)
    pub fog: crate::render::FogTune,
    /// REMASTER this track's Dynamic sky recipe (#439, `sky_dyn::load`: table + `remaster/sky/trackNN.sky`)
    pub sky: crate::sky_dyn::Recipe,
    /// REMASTER time of day (#444 phase 7 stage C): the sky a night track blends to by day (`sky_dyn::day_default`)
    pub sky_day: crate::sky_dyn::Recipe,
    /// REMASTER time of day (#444 phase 8): the track's own tuning (`sky_dyn::time_tune`)
    pub time_tune: crate::sky_dyn::TimeTune,
    /// REMASTER time of day: the track's latitude, longitude and zone, which shape its sun's path (`sky_dyn::place`)
    pub place: crate::sky_dyn::Place,
    /// REMASTER rain (#201): this track's rain look when the race is wet (`Scene::set_weather`: table +
    /// `remaster/weather/trackNN.weather`), `None` in a dry race. Read by the Remaster paths only.
    pub weather: Option<crate::weather::WeatherLook>,
    /// REMASTER fog colour (17-fog-rework.md): the mean of the sky band's bottom 15 % of rows
    /// (BottomColour without a band), gamma 0..1
    pub horizon_band: [f32; 3],
}

/// REMASTER: how a generated car's halo follows its lamp's lit pattern (`procgen::lamps`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum HaloStrip {
    /// an ordinary halo
    #[default]
    None,
    /// one straight run of the pattern, of this half-width (m): drawn as a flat-ended bar along
    /// p0–p1 that cross-fades into the next one at a bend (`join`), no burst, no light, no flare
    Strip { width: f32, join: [bool; 2] },
    /// the record the strips came from: keeps the burst, the spot light and the flare, no glow
    Anchor,
}

/// One light halo (MYO/MYW halo record) ready to draw: endpoints in view space (car-local
/// for car meshes), colour 0..1, texture layer.
#[derive(Clone, Copy, Debug)]
pub struct HaloInst {
    pub p0: Vec3,
    pub p1: Vec3,
    pub rgb: [f32; 3],
    pub layer: f32,
    pub flags: u32,
    /// the record's index into the owner's `Halo` texture list: on cars 0 = headlights, 1 = tail
    /// lights, which the object renderer draws with their own kind (0x439134)
    pub texture: u32,
    /// CLASSIC (0x436763): the direction a directional halo shines in (car-local view space), ZERO =
    /// omnidirectional. Only set by the Classic car-light kinds (render.rs `classic_car_halo`).
    pub dir: Vec3,
    /// dominant colour of the halo texture, brightest channel 1 (tints its lens flare)
    pub tint: [f32; 3],
    /// extra pull towards the camera (metres): scene objects' halos sit inside their own mesh
    /// (the blinkers), so they are drawn in front of it [design choice]
    pub pull: f32,
    pub strip: HaloStrip,
    /// REMASTER the glow's size factor (`halo_quads`: both half-extents; 1 = as drawn before #687): a planted lamp's Halo size
    pub size: f32,
}

/// REMASTER (design choice, 09-remaster 9.38): the headlamps of a scene object whose MYO has no
/// headlight halo. Lamps are drawn and lit like a car's front lamps (`CarLightTune::head`).
#[derive(Clone, Debug, Default)]
pub struct PropLamps {
    /// the way the lamps shine, object-local view space
    pub forward: Vec3,
    /// short segments across each lamp, object-local view space, no strip, no direction
    pub lamps: Vec<HaloInst>,
}

/// REMASTER (design choice): scene objects that get headlamps: MYO file stem, forward axis in
/// game coordinates, lamp centres. `Je_spinn` (track 8's police spinner) [O: its cyan lamp faces,
/// flags 0x70, are MYO polygons 28 and 39, centred (+-1.30, 0.05, -3.66) on the front of the two
/// pods; D: the front is -z, `goldbridge_move.lws` moves it along local -z]. The other vehicle props
/// (track 3 `Hover`, track 8 `Je_cybenv`, track 5 `Je_cyheli2`, `AirShipnn`) have no lamp
/// geometry at the front [O: survey of every shipped MYO], so none is listed.
const PROP_HEADLAMPS: &[HeadlampDef] = &[HeadlampDef { name: "Je_spinn", forward: [0.0, 0.0, -1.0], lamps: &[[1.30, 0.05, -3.70], [-1.30, 0.05, -3.70]] }];

/// One `PROP_HEADLAMPS` entry
struct HeadlampDef {
    name: &'static str,
    forward: [f32; 3],
    lamps: &'static [[f32; 3]],
}
// Half the width (m) of a lamp's halo segment, its colour (cool white, like the cyan faces) and
// the car halo texture it uses
motor_tune::tunable! {
    /// Half the width of a lamp's halo segment.
    /// range: 0.01..1
    /// unit: m
    /// applies: reload
    /// area: Graphics/Lights
    PROP_LAMP_HALF: f32 = 0.1;
}
const PROP_LAMP_RGB: [f32; 3] = [0.85, 1.0, 0.98];
const PROP_LAMP_TEXTURE: &str = "Cars/Textures/halowhit.iff";

/// REMASTER lighthouse beacons (#676, 09-remaster 9.49) [design choice]: a lantern in a world object that sweeps light
/// beams round at night. Track, the MYW object's file offset (no beacon when the install's world has no object there), the
/// lantern's centre in game coordinates, the number of beams (evenly spread round) and their colour.
/// Atlantika's lighthouse [O: `Tracks/track4/ATLANTIKA.MYW` (and `Hardware/`) object +0x1dd6c, texture `Bo2.iff`: the
/// tower from y 13.03 to the shaft top 29.01, the gallery 33.14 to 35.65, the lantern's eight corners at y 38.26 round
/// (-521.13, -318.53), the roof's apex 39.22 over (-521.14, -318.53)]; the light at the middle of the lantern (y 37.0).
const BEACONS: &[BeaconDef] = &[BeaconDef { track: 4, object: 0x1dd6c, lantern: [-521.13, 37.0, -318.53], beams: 2, rgb: [1.0, 0.93, 0.78] }];

/// One `BEACONS` entry
struct BeaconDef {
    track: u32,
    object: usize,
    lantern: [f32; 3],
    beams: u32,
    rgb: [f32; 3],
}

/// REMASTER (#676): a lighthouse lantern of `BEACONS` found in the loaded world, view space.
#[derive(Clone, Debug)]
pub struct Beacon {
    pub pos: Vec3,
    pub beams: u32,
    pub rgb: [f32; 3],
    /// the lantern's glow on the halo page (`FxLayers::halo`), drawn at night with its flash (render.rs `beacon_glow`)
    pub halo: Option<HaloInst>,
}

/// A lantern's halo is drawn this far (m) towards the camera, out of the lantern's walls (radius about 2.4 m) [design choice].
const BEACON_HALO_PULL: f32 = 2.6;
/// Half the width (m) of a lantern's halo segment [design choice].
const BEACON_HALO_HALF: f32 = 0.6;

/// REMASTER (#676): the `BEACONS` of `track` whose object is in `world_objects` (the MYW offsets).
fn beacons(track: u32, world_objects: &[(std::ops::Range<usize>, usize)], halo: Option<(f32, [f32; 3])>) -> Vec<Beacon> {
    BEACONS
        .iter()
        .filter(|b| b.track == track && world_objects.iter().any(|o| o.1 == b.object))
        .map(|b| {
            let pos = Vec3::from(to_view(b.lantern));
            let peak = b.rgb.iter().copied().fold(1e-3, f32::max);
            let halo = halo.map(|(layer, tint)| HaloInst {
                p0: pos - Vec3::X * BEACON_HALO_HALF,
                p1: pos + Vec3::X * BEACON_HALO_HALF,
                rgb: b.rgb.map(|v| (v / peak).min(1.0)),
                layer,
                flags: 2,
                texture: 0,
                dir: Vec3::ZERO,
                tint,
                pull: BEACON_HALO_PULL,
                strip: HaloStrip::None,
                size: 1.0,
            });
            Beacon { pos, beams: b.beams, rgb: b.rgb, halo }
        })
        .collect()
}

/// REMASTER street lamp light [design choice, 11-dynamic-shadows.md]: a world halo turned into a
/// downward cone light. Position in view space, `range` from its height above the road.
#[derive(Clone, Copy, Debug)]
pub struct LampLight {
    pub pos: Vec3,
    pub range: f32,
    /// where the cone points (view space, unit): straight down for the original's lamps, a planted lamp's Tilt (#687)
    pub dir: Vec3,
    /// a planted lamp's cone, its outer half-angle (degrees, #687); None = the tune's (`LampLightTune::outer`)
    pub spread: Option<f32>,
    /// halo colour times its texture's tint
    pub rgb: [f32; 3],
    /// REMASTER planted lamp posts (#673): the light also lights the world and the grass. False for the original's lamps:
    /// their pools are baked in the world's vertex colours already.
    pub world: bool,
}

/// REMASTER planted street lamps (#673, 12-world-fill 12.17): the world fill's lamp posts as lights (`LampLight::world`) and
/// their heads' halos (drawn at night only).
#[derive(Clone, Debug, Default)]
pub struct FillLamps {
    pub lights: Vec<LampLight>,
    pub halos: Vec<HaloInst>,
}

/// A planted lamp's head halo: half its width across (m) [design choice].
const FILL_LAMP_HALO_HALF: f32 = 0.25;

/// A lamp's light range from its height above the ground (`LAMP_RANGE_*`).
pub(crate) fn lamp_range(up: f32) -> f32 {
    (up * LAMP_RANGE_PER_HEIGHT.get()).clamp(LAMP_RANGE_MIN.get(), LAMP_RANGE_MAX.get().max(LAMP_RANGE_MIN.get()))
}

impl Scene {
    /// Whether the Remaster world draw leaves world triangle `i` out in favour of something else: water the surface replaces,
    /// a tree card a model replaces. Stamps neither cut nor fit them. An object a hide box hides (#687, `fill_hide`) is not
    /// one of them [design choice, the user's pick: a stamp still copies it, so a building can be moved: stamp, copy, hide].
    pub fn hidden_by_remaster(&self, i: usize) -> bool {
        let at = |m: &[bool]| m.get(i).copied().unwrap_or(false);
        at(&self.water_hide) || at(&self.tree_hide)
    }

    /// REMASTER hide boxes (#687 phase 2, #699): the shown hide boxes `boxes`: the world triangles they hide (`fill_hide`)
    /// and the corners re-baked without the pool lights they take away (`hide_bake`).
    pub fn set_hide(&mut self, boxes: Vec<procgen::fill::HideBox>) {
        self.fill_hide = procgen::fill::hide_mask(&self.tris, &boxes);
        self.hide_bake = match &self.split {
            Some(sp) if !boxes.is_empty() && self.world_shares.len() == self.tris.len() => {
                sp.unpool(&self.tris, &self.world_shares, &procgen::fill::pool_off(&boxes, &sp.pools())).into_iter().map(|(i, k, b)| (i, (k, b))).collect()
            }
            _ => HashMap::new(),
        };
        self.hide_boxes = boxes;
        self.grass_cut = procgen::grass::cut(&self.grass, &self.grass_shares, &self.grass_src, self);
        // REMASTER RT emissive lights (#842): no light from a hidden surface
        let mut em = std::mem::take(&mut self.emitters);
        em.refresh(&self.tris, |t| self.hidden_by_remaster(t) || self.fill_hide.get(t).copied().unwrap_or(false));
        self.emitters = em;
    }

    /// World corner `i` as what the world fill shows copies it (#699): its colour and light (share bytes, `world_shares`,
    /// `lightsplit::NONE` without a split; #691 phase B its lift, `lift`), re-baked where a hidden pool reached it
    /// (`hide_bake`).
    pub fn corner(&self, i: usize) -> ([f32; 4], crate::lightsplit::CopyLight) {
        let mut c = self.tris[i].color;
        let mut share = if self.world_shares.len() == self.tris.len() { self.world_shares[i] } else { crate::lightsplit::NONE };
        if let Some(&(k, b)) = self.hide_bake.get(&(i as u32)) {
            (c[0], c[1], c[2]) = (c[0] * k[0], c[1] * k[1], c[2] * k[2]);
            share = b;
        }
        (c, crate::lightsplit::copy_light(share, self.lift(i)))
    }

    /// REMASTER unshade (#691): world corner `i`'s lift bytes (`world_lift`, `lightsplit::NO_LIFT` without), scaled with its
    /// colour where a hidden pool reached it (`hide_bake`, `lightsplit::scale_lift`).
    pub fn lift(&self, i: usize) -> [u8; 4] {
        let lift = self.world_lift.get(i).copied().unwrap_or(crate::lightsplit::NO_LIFT);
        match self.hide_bake.get(&(i as u32)) {
            Some(&(k, _)) => crate::lightsplit::scale_lift(lift, k),
            None => lift,
        }
    }

    /// REMASTER (#673): the lights and head halos of `lamps` (the fill's, `procgen::fill::lamps`); the halos use the halo
    /// page (`FxLayers::halo`), none without it.
    pub fn fill_lamps(&self, lamps: &[procgen::fill::Lamp]) -> FillLamps {
        let halo = self.fx.halo.map(|l| (l as f32, self.layers.get(l).map_or([1.0; 3], |px| dominant(px))));
        // the cone's range is the lamp's Range, or the height's when it has none [#687: a tilt leans the pool, the reach is the post's]
        let lights = lamps
            .iter()
            .map(|l| LampLight { pos: Vec3::from(to_view(l.head)), range: if l.beam.range > 0.0 { l.beam.range } else { lamp_range(l.height) }, dir: Vec3::from(to_view(l.dir)), spread: Some(l.beam.spread), rgb: l.rgb, world: true })
            .collect();
        let halos = halo
            .map(|(layer, tint)| {
                lamps
                    .iter()
                    .map(|l| {
                        let c = Vec3::from(to_view(l.head));
                        let peak = l.rgb.iter().copied().fold(1e-3, f32::max);
                        // the lamp's Halo (#687) scales the glow after the colour is brought to peak 1
                        HaloInst {
                            p0: c - Vec3::X * FILL_LAMP_HALO_HALF,
                            p1: c + Vec3::X * FILL_LAMP_HALO_HALF,
                            rgb: l.rgb.map(|v| (v / peak).min(1.0) * l.beam.halo),
                            layer,
                            flags: 2,
                            texture: 0,
                            dir: Vec3::ZERO,
                            tint,
                            pull: 0.3,
                            strip: HaloStrip::None,
                            size: l.beam.halo_size,
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        FillLamps { lights, halos }
    }
}

motor_tune::tunable! {
    /// Range of a lamp's light per metre of its height above the road.
    /// range: 0.5..6
    /// unit: m/m
    /// applies: reload
    /// area: Graphics/lamps
    LAMP_RANGE_PER_HEIGHT: f32 = 2.5;
    /// The shortest range a lamp's light reaches, however low the lamp hangs.
    /// range: 0..20
    /// unit: m
    /// applies: reload
    /// area: Graphics/lamps
    LAMP_RANGE_MIN: f32 = 6.0;
    /// The longest range a lamp's light reaches, however high the lamp hangs.
    /// range: 5..60
    /// unit: m
    /// applies: reload
    /// area: Graphics/lamps
    LAMP_RANGE_MAX: f32 = 25.0;
}

/// The lamp lights of a track: each world halo, merged with any other within 1.5 m (the survey,
/// `examples/lampaudit.rs`, found none to merge on the shipped tracks) [O].
fn lamp_lights(halos: &[HaloInst], heights: &Heights) -> Vec<LampLight> {
    let mut out: Vec<LampLight> = Vec::new();
    for h in halos {
        let pos = (h.p0 + h.p1) * 0.5;
        if out.iter().any(|l| l.pos.distance(pos) < 1.5) {
            continue;
        }
        // view space z is the game's negated
        let up = pos.y - heights.lowest(pos.x, -pos.z, 4.0).unwrap_or(pos.y);
        let range = if up > 0.5 { lamp_range(up) } else { 10.0 };
        out.push(LampLight { pos, range, dir: Vec3::NEG_Y, spread: None, rgb: [0, 1, 2].map(|k| h.rgb[k] * h.tint[k]), world: false });
    }
    out
}

pub struct SkyImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

pub struct Scene {
    pub tris: Vec<Vertex>,
    /// REMASTER world fill (12-world-fill): generated pieces from `remaster/fill/trackNN.fill`,
    /// world-style vertices drawn after the world. Kept out of `tris` so Classic, `world_objects`
    /// and picking are unchanged.
    pub fill: Vec<Vertex>,
    /// REMASTER light split (#444 phase 3): per `fill` vertex its shares (`FillMesh::shares`; #691 phase B with the lift)
    pub fill_shares: Vec<crate::lightsplit::CopyLight>,
    /// REMASTER water (procgen/water.rs): the surface meshes, per body the packed parameters,
    /// and per world triangle whether the Remaster world draw leaves it out (empty: none)
    pub water: Vec<Vertex>,
    /// REMASTER rain (#201 phase 2, procgen/road.rs): the world triangles on paved ground, drawn again wet over the road;
    /// empty in a dry race (`set_weather`)
    pub wet_road: Vec<Vertex>,
    /// #699: per `wet_road` triangle the world triangle it copies (`procgen::road::wet_road`)
    pub wet_src: Vec<u32>,
    pub water_params: Vec<[[f32; 4]; procgen::water::ROWS]>,
    pub water_hide: Vec<bool>,
    /// REMASTER the generated bed under the water (procgen/water.rs `Mesh::bed`)
    pub water_bed: Vec<Vertex>,
    /// REMASTER unshade (#691 phase B): per `water_bed` vertex its lift bytes (procgen/water.rs `Mesh::bed_lift`)
    pub water_bed_lift: Vec<[u8; 4]>,
    /// REMASTER glass curtain walls (procgen/glass.rs, #626): per style its packed rows (the faces carry the tag in `env`),
    /// and the layer of the pane atlas in `layers` (colour, then normal + roughness); None when it did not fit
    pub glass_params: Vec<[[f32; 4]; procgen::glass::ROWS]>,
    pub glass_layer: Option<usize>,
    /// the `env` the tagged triangles had before `glass::tag` (triangle index, its three corners), so the World
    /// Editor's `glass::retag` puts them back (#626 phase 2)
    pub glass_restore: Vec<(u32, [f32; 3])>,
    /// REMASTER frameless glass (#694): the motortex textures' styles (`texpack::glass`), tagged after the `.fill` ones
    /// (`glass::with_pack`) here and by the World Editor's re-tag
    pub pack_glass: Vec<procgen::glass::Style>,
    /// REMASTER tree models (procgen/trees.rs, #389): the pack models standing where the original's tree
    /// cards stood (world-style vertices, view space), and per world triangle whether it is a card they
    /// replace (empty: no trees)
    pub trees: Vec<Vertex>,
    pub tree_hide: Vec<bool>,
    /// REMASTER light split (#444 phase 3): per `trees` vertex its card's shares (`trees::Site::share`; #691
    /// phase B with the lift its colour takes, `trees::Site::lift`)
    pub tree_shares: Vec<crate::lightsplit::CopyLight>,
    /// REMASTER the original's tree cards (`trees::find`), every one found, swapped or not: the fill's placed
    /// models (#390) are lit and coloured like them
    pub tree_sites: Vec<procgen::trees::Site>,
    /// REMASTER clouds (#470): the fill's `Piece cloud` fog volumes, read by the Remaster fog shaders
    pub clouds: Vec<procgen::fill::Cloud>,
    /// REMASTER cover boxes (#649): the fill's `Piece cover` overrides of the shelter test (rain, sun shade), read by the
    /// shaders (`pack_covers`) and the lens drops / rain sound (`fill::cover_rain`). Shown only with the world fill.
    pub covers: Vec<procgen::fill::Cover>,
    /// REMASTER (#390): the layer of the tree pack's first image in `layers` (the pack's images follow it), for
    /// the cards' models and the fill's `Shape::Model`; None when the pack does not load or the layers are full
    pub tree_pack_layer: Option<usize>,
    /// REMASTER (#686): the street lamp model's colour layer in `layers` (its night glow in `pack`), for the fill's lamp
    /// posts; None when the model does not load or the layers are full (the posts are then drawn untextured)
    pub lamp_layer: Option<usize>,
    /// REMASTER cliff material (#725): the cliff rock's 256² colour layer in `layers`, the scree gravel's the next one
    /// (`FILL_MATERIALS`, `fill_base`); None when the pictures do not load or the layers are full
    pub cliff_layer: Option<usize>,
    /// REMASTER grass shells (procgen/grass.rs): the tagged world triangles and per body the
    /// packed parameters
    pub grass: Vec<Vertex>,
    /// REMASTER light split (#444 phase 3): per `grass` vertex the shares of the corner it copies (`grass::Mesh::shares`;
    /// #691 phase B with its lift)
    pub grass_shares: Vec<crate::lightsplit::CopyLight>,
    /// #699: per `grass` triangle the world triangle it copies (`grass::Mesh::src`)
    pub grass_src: Vec<u32>,
    /// REMASTER hide boxes (#699): the grass without the hidden objects, drawn with the world fill (`grass::Mesh::cut`);
    /// None when the hide touches no grass (`set_hide` keeps it with `fill_hide`)
    pub grass_cut: Option<procgen::grass::Cut>,
    pub grass_params: Vec<[[f32; 4]; procgen::grass::ROWS]>,
    /// REMASTER grass: the outline distance per pixel (the edge fade)
    pub grass_edge: Option<procgen::grass::EdgeMap>,
    pub lines: Vec<Vertex>,
    /// RGBA8, TEX x TEX per layer
    pub layers: Vec<Vec<u8>>,
    /// #528 per layer of `layers`: sampled clamp-to-edge (a polygon layer within one tile); missing = wrap
    pub layer_clamp: Vec<bool>,
    /// REMASTER the texture pack's layers and their ids per entry of `layers` (texpack.rs)
    pub pack: texpack::Pack,
    pub look: Look,
    pub sky_image: Option<SkyImage>,
    /// REMASTER sky dome HDRI of this track (`remaster/sky/trackNN.exr`, 09-remaster 9.32)
    pub hdri: Option<crate::sky::Hdri>,
    /// CHEAT tribute to tron (#320): loaded for it (`hdri` is then Goldbridge's, which the Neon grid keeps whatever the sky source)
    pub tron: bool,
    pub world_halos: Vec<HaloInst>,
    /// REMASTER street lamps as lights (from `world_halos`)
    pub lamps: Vec<LampLight>,
    /// REMASTER planted lamp posts of the world fill (#673), apart from `lamps`: they show only with the world fill
    pub fill_lamps: FillLamps,
    /// REMASTER hide boxes of the world fill (#687 phase 2, `procgen::fill::HideBox`), and per world triangle whether one of
    /// them hides it (`fill::hide_mask`; empty: none). Shown only with the world fill (`View::world_fill`).
    pub hide_boxes: Vec<procgen::fill::HideBox>,
    pub fill_hide: Vec<bool>,
    /// REMASTER hide boxes (#689, #699): the world corners a hidden pool light reaches, re-baked without it
    /// (`lightsplit::Split::unpool`): corner index → the factor its baked colour takes, its share bytes without the
    /// hidden pools. Read through `corner` by what copies world corners and shows only with the world fill (the cut
    /// worlds, the fill pieces); empty: none (`set_hide` keeps it with `fill_hide`).
    pub hide_bake: HashMap<u32, ([f32; 3], [u8; 8])>,
    /// REMASTER lighthouse lanterns (#676, `BEACONS`): their beams sweep round at night
    pub beacons: Vec<Beacon>,
    /// tyre smoke, grass, sparks and lens flare textures
    pub fx: FxLayers,
    /// per car mesh (same order as `cars`)
    pub car_halos: Vec<Vec<HaloInst>>,
    /// REMASTER the halos of `remaster_cars`' bodies where they moved (empty: the original's)
    pub remaster_car_halos: Vec<Vec<HaloInst>>,
    /// the track's MYW point lights, lit objects only (05-formats section 8)
    pub point_lights: PointLights,
    /// REMASTER RT emissive lights (#842): the world's lit surfaces as area lights, with their grid (`emitters.rs`); empty on
    /// a scene without a world
    pub emitters: crate::emitters::Emitters,
    pub view_distance: f32,
    pub start_pos: Vec3,
    pub start_dir: Vec3,
    /// meshes: car k is body `k * CAR_MESHES` followed by its 4 wheels (FL, FR, BR, BL),
    /// in car-local view space; wheels are centred on their own hub
    pub cars: Vec<Vec<Vertex>>,
    /// REMASTER generated car parts (09-remaster 9.20), parallel to `cars`: an empty mesh
    /// means "draw the original" (bodies, for now)
    pub remaster_cars: Vec<Vec<Vertex>>,
    /// REMASTER spoke blur discs (#77 phase 2, `procgen::rimblur`), parallel to `remaster_cars`: per wheel mesh
    /// of a generated spoke rim, the translucent disc the renderer fades in with the spin; empty: none
    pub wheel_discs: Vec<Vec<Vertex>>,
    /// REMASTER (#530): per car, how far its Remaster model is drawn below the Classic one, m at full
    /// size (`WheelFit::drop`; 0: not lowered). The renderer moves every mesh of the car down by it
    pub remaster_drop: Vec<f32>,
    /// CLASSIC car detail levels (05-formats "MYO"): per car, body `OBJ1`, `OBJ2` and `OBJ3` (`OBJ2` and
    /// `OBJ3` have the wheels built in; `OBJ3` is for the supercars / grem cheat); an empty mesh = missing, draw `OBJ0`
    pub car_lods: Vec<[Vec<Vertex>; 3]>,
    /// CLASSIC wheel spin-blur levels (0x40ca90, 05-formats "MYO"): per car, per wheel (FL, FR, BR, BL), the
    /// alloy's layer in `OBJ0` and the layers of the blurred alloys of `OBJ1..3` (the wheel objects differ only in
    /// that texture [O]); None: no blur (not found, or no room in the layer array)
    pub wheel_blur: Vec<[Option<[f32; 4]>; 4]>,
    /// per car: wheel centres at rest (car-local view space, for static display) and radius.
    /// The tyre bottoms stand `hubs.y - radius` above the model origin: the ground at rest
    /// (`CarParams::rest_ground` less `MODEL_OFFSET`, 6.4 cm on the Titan), as a race draws them
    pub wheel_hubs: Vec<([Vec3; 4], f32)>,
    /// per car: tyre half-width of each wheel mesh (m), for skid marks
    pub wheel_half_width: Vec<[f32; 4]>,
    /// REMASTER: the tread texture's layer (colour; normal + roughness follow), which the detailed
    /// skid marks sample; None when the layer array is full
    pub tyre_layer: Option<f32>,
    /// scene object meshes, object-local view space, in `motor_sim::props::Props::meshes` order,
    /// then the three `FINISH_EMBLEMS` (always present, empty when missing)
    pub props: Vec<Vec<Vertex>>,
    /// per `props` mesh: its light halos (object-local view space)
    pub prop_halos: Vec<Vec<HaloInst>>,
    /// REMASTER: per `props` mesh, its headlamps (`PROP_HEADLAMPS`; empty for most)
    pub prop_lamps: Vec<PropLamps>,
    /// Picking metadata (motorview's target overlay). Per MYW object: its triangles in `tris`
    /// (triangle indices) and its file offset, the object's only identifier.
    pub world_objects: Vec<(std::ops::Range<usize>, usize)>,
    /// per world triangle: index into `world_textures` (u32::MAX = untextured)
    pub world_tri_texture: Vec<u32>,
    /// REMASTER light split (#444 phase 2, `lightsplit::world_shares`): per `tris` vertex its directional and lamp share
    /// of the baked light as bytes; empty = no split for this track (the world draws as the bake)
    pub world_shares: Vec<[u8; 8]>,
    /// REMASTER local lights (#444 phase 4, `lightsplit::smooth_normals`): per `tris` vertex a smoothed normal for the
    /// dynamic lights, built with `world_shares` (empty without them); byte 3 is `LIT_WINDOW` (127) on a texture painted lit (#444
    /// phase 5, `is_night_lit`: it glows when the track is drawn darker than its own night), `LIT_LAMP` (32) on a lamp head
    /// (#745), else 0
    pub world_normals: Vec<[i8; 4]>,
    /// REMASTER unshade (#691, `lightsplit::Split::world_lift`): per `tris` vertex what its colour gains when the 1998
    /// authored shade goes (`[d r g b, sf]`), built with `world_shares` (empty without them)
    pub world_lift: Vec<[u8; 4]>,
    /// REMASTER light split (#444 phase 3): the track's model, for what is built after the load (the water bed); None = no
    /// split
    pub split: Option<crate::lightsplit::Split>,
    pub world_textures: Vec<String>,
    /// REMASTER editor lists: `world_textures` sorted case-insensitively, duplicates (by case) dropped
    pub world_textures_sorted: Vec<String>,
    /// per `props` mesh: the .lws object file stem (`<folder>/<stem>` for an added scene's, #756)
    pub prop_names: Vec<String>,
    /// REMASTER (#756) per `props` mesh (shorter: the emblems are false): an object of the track's added scene
    /// (`motor_sim::props::extra_scene`), drawn only when `View::world_fill`
    pub prop_extra: Vec<bool>,
    /// REMASTER (#757) per `props` mesh (empty in a lean scene): what it is to the Remaster swap of `PropSwap`
    pub prop_swap: Vec<PropSwap>,
    /// per car slot: `car_label` ("01 Kobra X3")
    pub car_names: Vec<String>,
    /// per car slot: the car file's own Colour1..3 (what CustomCarColours replaces)
    pub car_colours: Vec<[[u8; 3]; 3]>,
    /// REMASTER (#478) per car slot: what loading its model file found (None: the car has no file)
    pub car_models: Vec<Option<ModelCheck>>,
    /// the track's ObjectBrightness: the car face colours are emitted times it (`rgba_obj`)
    pub object_scale: [f32; 3],
    pub stats: String,
}

/// One MYW point light in view space. `scale` = LightIntensity * the record's intensity (can be
/// negative: it darkens).
#[derive(Clone, Copy, Debug)]
pub struct ViewLight {
    pub pos: Vec3,
    pub range: f32,
    pub rgb: [f32; 3],
    pub scale: f32,
}

/// The MYW point lights (section 8) and the per-cell lists that select them (0x439134 hands
/// the list of the object's cell to 0x4353cc). The lights of a cell are exactly those whose
/// range reaches its 19 m square [D, checked on all 8 tracks].
#[derive(Default, Clone)]
pub struct PointLights {
    pub lights: Vec<ViewLight>,
    cells: Vec<Vec<u16>>,
    grid: (usize, usize),
    /// bbox min x, z and the cell size (game coordinates)
    origin: [f32; 2],
    cell: [f32; 2],
}

impl PointLights {
    fn new(w: &myw::World, light_intensity: f32) -> Self {
        let lights = w
            .lights
            .iter()
            .map(|l| ViewLight { pos: Vec3::from(to_view(l.pos)), range: l.range, rgb: l.rgb, scale: l.intensity * light_intensity })
            .collect();
        PointLights {
            lights,
            cells: w.cell_lights.clone(),
            grid: (w.grid_w, w.grid_h),
            origin: [w.bbox_min[0], w.bbox_min[2]],
            cell: [w.cell_size[0] as f32, w.cell_size[1] as f32],
        }
    }

    /// Indices into `lights` for an object at `pos` (view space): its cell's list (empty
    /// outside the grid, as in the original).
    pub fn at(&self, pos: Vec3) -> &[u16] {
        let x = ((pos.x - self.origin[0]) / self.cell[0]).floor();
        let z = ((-pos.z - self.origin[1]) / self.cell[1]).floor();
        if x < 0.0 || z < 0.0 || x as usize >= self.grid.0 || z as usize >= self.grid.1 {
            return &[];
        }
        self.cells.get(z as usize * self.grid.0 + x as usize).map_or(&[], Vec::as_slice)
    }
}

/// CLASSIC podium emblems for places 1–3 (`info_FinishInit` 0x44b620) [O]. They follow the
/// .lws meshes in `Scene::props`, so place p is mesh `Props::meshes.len() + p − 1`
/// (`Session::finish_emblem`).
/// REMASTER (#757) a scene-object mesh in the swap of a shipped rigged model (`motor_sim::props::REPLACED`): Remaster
/// draws the `Part`s in place of a `Replaced` mesh, Classic only the original meshes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PropSwap {
    #[default]
    Kept,
    Replaced,
    Part,
}

pub const FINISH_EMBLEMS: [&str; 3] = ["Data/Finish/first.myo", "Data/Finish/second.myo", "Data/Finish/third.myo"];

type Res<T> = Result<T, String>;

fn read(root: &Path, rel: &str) -> Res<Vec<u8>> {
    motor_data::fs::read(root, rel)
}

fn config(root: &Path, rel: &str) -> Res<Config> {
    motor_data::fs::config(root, rel)
}

/// CLASSIC patch 3.0's Glenz maps per track 1..8 (9..16 are the reversed tracks, the same pair; `Game/TrackN.trk`
/// `EnvMapName` lines 2 and 3 of patch 3.0, 05-formats "Glenz car shading")
const GLENZ_MAPS: [&str; 8] = ["redrock", "nolby", "neocity", "atlantika", "speedway", "olympos", "ruhrstadt", "goldbridge"];

/// CLASSIC Glenz's two maps (3.1 `0x451b0c..0x451ca5`: the 2nd and 3rd `EnvMapName` lines, "Reflection map" and
/// "Phong map"). The 1998 `.trk` files repeat the env map three times, so then `Data/ref_<t>.iff` /
/// `Data/phong_<t>.iff` (copied from patch 3.0) by the track number, else the env map, as the 3.x exe would use
/// on a 1998 track [design choice, #549]. Loaded with the scene, after every other layer (so no index moves) and
/// within `room` (the tree pack's share stays free): the layer array is uploaded once, and Car shading switches
/// in the pause menu without a reload [design choice: not lazy; two 256² layers, none without the files].
fn glenz_layers(layers: &mut Layers, root: &Path, trk: &Config, track: u32, env: Option<usize>, room: usize) -> Option<[usize; 2]> {
    let env = env?;
    let lines: Vec<&str> = trk.all("EnvMapName").filter_map(|e| e.values.first().map(String::as_str)).collect();
    let t = GLENZ_MAPS.get((track.max(1) as usize - 1) % 8);
    let mut slot = |i: usize, kind: &str| {
        let own = lines.get(i).filter(|n| !lines.first().is_some_and(|f| f.eq_ignore_ascii_case(n))).map(|n| n.to_string());
        let rel = own.or_else(|| t.map(|t| format!("Data/{kind}_{t}.iff")))?;
        (layers.data.len() < room).then(|| layers.file(root, &rel)).flatten()
    };
    let r = slot(1, "ref").unwrap_or(env);
    Some([r, slot(2, "phong").unwrap_or(env)])
}

fn s(c: &Config, k: &str) -> Res<String> {
    c.get(k).and_then(|e| e.values.first().cloned()).ok_or_else(|| format!("config key {k} missing"))
}

fn fv(c: &Config, k: &str) -> Option<Vec<f32>> {
    c.get(k).map(|e| e.values.iter().filter_map(|v| v.parse().ok()).collect())
}

/// Texture library: every IFF in the track's PDI packs, looked up case-insensitively.
struct TexLib<'a> {
    packs: Vec<pdi::Pack<'a>>,
}

impl TexLib<'_> {
    fn decode(&self, name: &str) -> Option<iff::Image> {
        let base = name.rsplit(['\\', '/']).next().unwrap_or(name);
        self.packs.iter().find_map(|p| p.find(base).and_then(|e| p.bytes(e).ok()).and_then(|b| iff::decode(b).ok()))
    }
}

/// #528 a polygon with texel UVs `uv` (the UV bytes, sampled at +0.5 like the loader) stays within one tile of a
/// `w` x `h` texture, so its layer can clamp instead of wrap. False without UVs.
fn layer_fits(uv: &[[u8; 2]], w: u32, h: u32) -> bool {
    !uv.is_empty() && uv.iter().all(|t| (t[0] as u32) < w && (t[1] as u32) < h)
}

/// A polygon's UV bytes (`uv_off` into `uvbytes`, two per vertex); empty when it has none.
fn poly_uv(p: &myo::Polygon, uvbytes: &[u8]) -> Vec<[u8; 2]> {
    let Some(o) = p.uv_off else { return Vec::new() };
    (0..p.v.len()).map_while(|k| uvbytes.get(o as usize + 2 * k..o as usize + 2 * k + 2).map(|b| [b[0], b[1]])).collect()
}

/// Polygon flag bit 2: palette index 0 is see-through. Some worlds have it baked in; the
/// loader also sets it for textures in the track's `ZeroTransparent` list. The IFF BMHD transparent colour is not used by the game (every
/// texture has one, e.g. TRIROAD.IFF says 10).
const ZERO_TRANSPARENT: u8 = 4;

/// Bilinear resample to TEX x TEX RGBA, wrapping or (`clamp`) clamped at the edges.
/// `key`: the colour index drawn transparent (alpha 0), if any.
///
/// CLASSIC D3D Begin3D (0x482af4) sets TEXTUREMAG and TEXTUREMIN to D3DFILTER_LINEAR and leaves TEXTUREADDRESS at
/// WRAP [O], and the D3D texture is sampled at its own size, so a magnified 64x64 texture is smooth; the array layer is
/// TEX x TEX, so the upscale is bilinear here (#450; it was nearest, which left square stair steps on the chevron
/// arrows) and the Linear sampler does the rest. A layer of TEX x TEX is copied unchanged. APPROX [I]: RGB is weighted
/// by alpha so the key colour never bleeds into its neighbours, alpha interpolates, and `fs_main` cuts at 0.5 (the D3D
/// colour-key rule with filtering is not traced).
///
/// #528 `clamp`: the layer of polygons that stay within one tile (`layer_fits`, all but 8 of ~98,200 textured world
/// polygons [O]). Its edge texels do not blend the opposite edge, which put a faint line of the far edge's colour
/// where two polygons meet (TRIROAD.iff's white stripe at u = 127); the shaders sample it clamp-to-edge, so the mips
/// do not bleed either. The original samples at the texel centres without mips, so it shows no seam [D].
fn resample(img: &iff::Image, key: Option<u16>, clamp: bool) -> Vec<u8> {
    let (w, h) = (img.width as usize, img.height as usize);
    let src: Vec<[f32; 4]> = img
        .indices
        .iter()
        .map(|&i| {
            let c = img.palette.get(i as usize).copied().unwrap_or([255, 0, 255]);
            [c[0] as f32, c[1] as f32, c[2] as f32, if key == Some(i as u16) { 0.0 } else { 255.0 }]
        })
        .collect();
    let t = TEX as usize;
    // per output index: the two source indices and the weight of the second
    let taps = |n: usize| -> Vec<(usize, usize, f32)> {
        (0..t)
            .map(|o| {
                let f = (o as f32 + 0.5) * n as f32 / t as f32 - 0.5;
                let i0 = f.floor();
                let at = |i: isize| if clamp { i.clamp(0, n as isize - 1) as usize } else { i.rem_euclid(n as isize) as usize };
                (at(i0 as isize), at(i0 as isize + 1), f - i0)
            })
            .collect()
    };
    let (tx, ty) = (taps(w), taps(h));
    let mut out = vec![0u8; t * t * 4];
    for (y, &(y0, y1, fy)) in ty.iter().enumerate() {
        for (x, &(x0, x1, fx)) in tx.iter().enumerate() {
            let px = [(y0, x0, (1.0 - fy) * (1.0 - fx)), (y0, x1, (1.0 - fy) * fx), (y1, x0, fy * (1.0 - fx)), (y1, x1, fy * fx)];
            let (mut rgb, mut a) = ([0.0f32; 3], 0.0f32);
            for (sy, sx, wt) in px {
                let s = src[sy * w + sx];
                a += s[3] * wt;
                for k in 0..3 {
                    rgb[k] += s[k] * s[3] * wt;
                }
            }
            let o = (y * t + x) * 4;
            for k in 0..3 {
                // fully keyed neighbourhood (a == 0): the plain mix, so the key texels keep their colour (mip chains)
                out[o + k] = if a > 0.0 { (rgb[k] / a).round() as u8 } else { px.iter().map(|&(sy, sx, wt)| src[sy * w + sx][k] * wt).sum::<f32>().round() as u8 };
            }
            out[o + 3] = a.round() as u8;
        }
    }
    out
}

fn checker() -> Vec<u8> {
    let mut out = Vec::with_capacity((TEX * TEX * 4) as usize);
    for y in 0..TEX {
        for x in 0..TEX {
            let on = ((x / 32) + (y / 32)) % 2 == 0;
            out.extend_from_slice(if on { &[255, 0, 255, 255] } else { &[40, 0, 40, 255] });
        }
    }
    out
}

/// Maps texture names to array layers, decoding each once.
/// (texture name, zero-transparent, clamp) -> (layer, source width, source height)
type LayerMap = HashMap<(String, bool, bool), (usize, u32, u32)>;

struct Layers {
    by_name: LayerMap,
    /// lower-case texture name -> its source size (None: does not decode), so `get` can tell whether a
    /// polygon stays within one tile before it picks the layer (#528)
    sizes: HashMap<String, Option<(u32, u32)>>,
    /// #528 (clamp twin, wrap twin) of a texture used both ways: the second reuses the first's pack maps
    pack_alias: Vec<(usize, usize)>,
    data: Vec<Vec<u8>>,
    missing: usize,
    /// 3DAccBrightness: the texture loader 0x40fec4 scales every texel channel by this
    /// and clamps at 255 (0x4490d4) before upload
    gain: [f32; 3],
    /// lower-cased `ZeroTransparent` texture names from the .trk
    zero_transparent: Vec<String>,
    /// REMASTER texture pack (texpack.rs): the install and track to look in (None: no
    /// `remaster/textures`), the materials found per base layer, files that did not decode
    pack_dir: Option<(std::path::PathBuf, u32)>,
    pending: Vec<(usize, texpack::Material)>,
    pack_notes: Vec<String>,
    /// REMASTER World mapping (#521): the recipe's `NAME Mapping world` textures (upper-case stem ->
    /// `Density`), the base layers that use it (layer -> density, original width, height) and, for
    /// those without a Density, the texels-per-metre ratios of their polygon edges
    world_names: HashMap<String, Option<f32>>,
    world: HashMap<usize, (Option<f32>, u32, u32)>,
    world_ratios: HashMap<usize, Vec<f32>>,
    /// REMASTER night glow gain (#852): the recipe's `NAME GlowGain` textures (upper-case stem -> gain) and, per base layer
    /// whose pack material was found, its gain
    glow_gains: HashMap<String, f32>,
    glow_gain_layers: HashMap<usize, f32>,
}

/// REMASTER (#574): the brightness the generated rims' shape (spoke count and angle, the floor's rings) is read at:
/// Track1.trk's `3DAccBrightness` [O], so the same car has the same rims on every track. The colours stay the track's.
const RIM_SHAPE_GAIN: f32 = 1.5;

/// A track's `.trk` colour triple `k`, or `d`.
fn trk_rgb(trk: &Config, k: &str, d: [f32; 3]) -> [f32; 3] {
    match fv(trk, k) {
        Some(v) if v.len() >= 3 => [v[0], v[1], v[2]],
        _ => d,
    }
}

impl Layers {
    /// The track's layer set; `pack`: look in the REMASTER texture pack too.
    fn new(root: &Path, trk: &Config, track: u32, pack: bool) -> Layers {
        Layers {
            by_name: HashMap::new(),
            sizes: HashMap::new(),
            pack_alias: Vec::new(),
            data: Vec::new(),
            missing: 0,
            gain: trk_rgb(trk, "3DAccBrightness", [1.0; 3]),
            zero_transparent: trk.all("ZeroTransparent").filter_map(|e| e.values.first()).map(|v| v.to_ascii_lowercase()).collect(),
            pack_dir: motor_data::fs::find_ci(root, "remaster/textures").filter(|p| pack && p.is_dir()).map(|_| (root.to_path_buf(), track)),
            pending: Vec::new(),
            pack_notes: Vec::new(),
            world_names: if pack { texpack::mapping(root, track) } else { HashMap::new() },
            world: HashMap::new(),
            world_ratios: HashMap::new(),
            glow_gains: if pack { texpack::glow_gain(root, track) } else { HashMap::new() },
            glow_gain_layers: HashMap::new(),
        }
    }

    /// REMASTER World mapping (#521): one polygon of base layer `layer`, in the mesh's own units; adds its
    /// edges' texels per metre when the layer is World mapped without a Density (`measure.rs` in motortex:
    /// the same rule, edges over 0.5 m and 4 texels).
    fn measure(&mut self, layer: usize, p: &myo::Polygon, verts: &[[f32; 3]], uvbytes: &[u8]) {
        if !matches!(self.world.get(&layer), Some((None, ..))) {
            return;
        }
        let Some(uo) = p.uv_off else { return };
        let n = p.v.len();
        let r = self.world_ratios.entry(layer).or_default();
        for k in 0..n {
            let (a, b) = (p.v[k] as usize, p.v[(k + 1) % n] as usize);
            let (Some(&pa), Some(&pb)) = (verts.get(a), verts.get(b)) else { continue };
            let t = |k: usize| uvbytes.get(uo as usize + 2 * k..uo as usize + 2 * k + 2).map(|t| Vec2::new(t[0] as f32, t[1] as f32));
            let (Some(ta), Some(tb)) = (t(k), t((k + 1) % n)) else { continue };
            let (dw, dt) = (Vec3::from(pa).distance(Vec3::from(pb)), ta.distance(tb));
            if dw > 0.5 && dt > 4.0 {
                r.push(dt / dw);
            }
        }
    }

    /// REMASTER World mapping (#521): per base layer the (u, v) scale for `fs_remaster`, [0, 0] = own UVs.
    fn world_scales(&mut self) -> Vec<[f32; 2]> {
        let mut out = vec![[0.0; 2]; self.data.len()];
        for (&l, &(density, w, h)) in &self.world {
            let density = density.or_else(|| {
                let r = self.world_ratios.get_mut(&l)?;
                r.sort_by(f32::total_cmp);
                r.get(r.len() / 2).copied()
            });
            if let (Some(d), Some(o)) = (density, out.get_mut(l)) {
                *o = [d / w.max(1) as f32, d / h.max(1) as f32];
            }
        }
        out
    }

    /// The layer of texture `name` for a polygon with texel UVs `uv` (the UV bytes; empty: not a
    /// polygon's, which keeps the wrapping layer). A polygon that stays within one tile of the texture
    /// gets its clamped layer (`layer_fits`), one that repeats it the wrapping one (#528).
    fn get(&mut self, lib: &TexLib, name: &str, zero_transparent: bool, uv: &[[u8; 2]]) -> (usize, u32, u32) {
        let lower = name.to_ascii_lowercase();
        let zero_transparent = zero_transparent || self.zero_transparent.contains(&lower);
        let mut decoded = None;
        let size = match self.sizes.get(&lower) {
            Some(&s) => s,
            None => {
                decoded = lib.decode(name);
                let s = decoded.as_ref().map(|i| (i.width, i.height));
                self.sizes.insert(lower.clone(), s);
                s
            }
        };
        // REMASTER World mapping (#521) tiles the texture in world space: always the wrapping layer
        let world = self.world_names.contains_key(&texpack::stem(name).to_ascii_uppercase());
        let clamp = !world && size.is_some_and(|(w, h)| layer_fits(uv, w, h));
        let key = (lower, zero_transparent, clamp);
        if let Some(&v) = self.by_name.get(&key) {
            return v;
        }
        let twin = self.by_name.get(&(key.0.clone(), zero_transparent, !clamp)).map(|v| v.0);
        let v = if self.data.len() >= MAX_LAYERS {
            (0, TEX, TEX)
        } else {
            let (pix, w, h) = match decoded.or_else(|| size.and_then(|_| lib.decode(name))) {
                Some(img) => {
                    let mut pix = resample(&img, zero_transparent.then_some(0), clamp);
                    for px in pix.chunks_mut(4) {
                        for (c, g) in px.iter_mut().zip(self.gain) {
                            *c = (*c as f32 * g).min(255.0) as u8;
                        }
                    }
                    (pix, img.width, img.height)
                }
                None => {
                    self.missing += 1;
                    (checker(), TEX, TEX)
                }
            };
            self.data.push(pix);
            // REMASTER World mapping (#521)
            if let Some(&d) = self.world_names.get(&texpack::stem(name).to_ascii_uppercase()) {
                self.world.insert(self.data.len() - 1, (d, w, h));
            }
            // REMASTER texture pack: the user's maps for this texture, if any (a twin shares its maps)
            if let Some(t) = twin {
                self.pack_alias.push((self.data.len() - 1, t));
            } else if let Some((root, track)) = self.pack_dir.clone() {
                let m = texpack::find(&root, track, name, &mut self.pack_notes);
                if !m.is_empty() {
                    if let Some(&g) = self.glow_gains.get(&texpack::stem(name).to_ascii_uppercase()) {
                        self.glow_gain_layers.insert(self.data.len() - 1, g);
                    }
                    self.pending.push((self.data.len() - 1, m));
                }
            }
            (self.data.len() - 1, w, h)
        };
        self.by_name.insert(key, v);
        v
    }

    /// REMASTER texture pack: the found maps as layers of one size (the largest map's, 256..1024)
    /// with the per-layer ids. Colour gets the 3DAccBrightness gain like the original; a colour
    /// without alpha keeps the original's colour-key cut-out. Normals, roughness and the night glow
    /// (#663: light, not art, so no gain) are plain data. The glow maps go to an array of their own at
    /// `texpack::glow_size` (#669), outside the pack's layer limit and budget.
    fn finish_pack(&mut self) -> texpack::Pack {
        let pending = std::mem::take(&mut self.pending);
        let mut pack = texpack::Pack { notes: std::mem::take(&mut self.pack_notes), world: self.world_scales(), ..Default::default() };
        if pending.is_empty() {
            return pack;
        }
        let want: usize = pending.iter().map(|(_, m)| m.layers()).sum();
        let largest = pending.iter().flat_map(|(_, m)| [m.colour.as_ref(), m.normal.as_ref()]).flatten().map(|m| m.w.max(m.h)).max().unwrap_or(0);
        pack.size = texpack::layer_size(largest, want.min(MAX_PACK_LAYERS));
        pack.glow_size = texpack::glow_size(pending.iter().filter_map(|(_, m)| m.emissive.as_ref()).map(|m| m.w.max(m.h)).max().unwrap_or(0));
        pack.map = vec![[-1, -1, -1]; self.data.len()];
        let (size, glow_size) = (pack.size, pack.glow_size);
        // the materials whose layers fit (in order, up to the first that would pass the limit)
        let mut used = 0;
        let fit = pending.iter().take_while(|(_, m)| {
            used += m.layers();
            used <= MAX_PACK_LAYERS
        }).count();
        if fit < pending.len() {
            pack.notes.push("layer limit reached".into());
        }
        // #543 the resizes (0.8 s on one thread for RedRock's pack) side by side; pushed in the materials' order
        let (gain, data) = (self.gain, &self.data);
        let built = par_map(&pending[..fit], |(base, m)| {
            let colour = m.colour.as_ref().map(|c| {
                let mut px = texpack::resize(c, size, size).rgba;
                px.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p[..3].iter_mut().zip(gain).for_each(|(ch, g)| *ch = (*ch as f32 * g).min(255.0) as u8));
                if c.rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255) && data[*base].as_chunks::<4>().0.iter().any(|p| p[3] != 255) {
                    let orig = texpack::Map { w: TEX, h: TEX, rgba: data[*base].clone() };
                    let up = texpack::resize(&orig, size, size);
                    px.as_chunks_mut::<4>().0.iter_mut().zip(up.rgba.as_chunks::<4>().0.iter()).for_each(|(d, s)| d[3] = s[3]);
                }
                px
            });
            (colour, m.normal.as_ref().map(|n| texpack::resize(n, size, size).rgba), m.emissive.as_ref().map(|e| texpack::resize(e, glow_size, glow_size).rgba))
        });
        for ((base, m), (colour, normal, emissive)) in pending.iter().zip(built) {
            if let Some(px) = colour {
                pack.map[*base][0] = pack.layers.len() as i32;
                pack.layers.push(px);
                pack.counts[0] += 1;
            }
            if let Some(px) = normal {
                pack.map[*base][1] = pack.layers.len() as i32;
                pack.layers.push(px);
                pack.counts[1] += 1;
                pack.counts[2] += m.has_rough as usize;
            }
            if let Some(px) = emissive {
                if pack.glow.len() < MAX_GLOW_LAYERS {
                    pack.map[*base][2] = pack.glow.len() as i32;
                    if let Some(&g) = self.glow_gain_layers.get(base) {
                        pack.glow_gain.resize(pack.glow.len(), 1.0);
                        pack.glow_gain.push(g);
                    }
                    pack.glow.push(px);
                    pack.counts[3] += 1;
                } else if !pack.notes.iter().any(|n| n == "glow layer limit reached") {
                    pack.notes.push("glow layer limit reached".into());
                }
            }
        }
        for &(twin, first) in &self.pack_alias {
            if let (Some(&m), true) = (pack.map.get(first), twin < pack.map.len()) {
                pack.map[twin] = m;
            }
        }
        pack
    }

    /// REMASTER (#574): the texels of layer `layer` at `RIM_SHAPE_GAIN` instead of the track's gain, as `get` makes them.
    /// None when the track's gain already is that (read `data`), or the layer does not decode (a checker).
    fn shape_texels(&self, lib: &TexLib, layer: usize) -> Option<Vec<u8>> {
        if self.gain == [RIM_SHAPE_GAIN; 3] {
            return None;
        }
        let ((name, zero_transparent, clamp), _) = self.by_name.iter().find(|(_, v)| v.0 == layer)?;
        let img = lib.decode(name)?;
        let mut pix = resample(&img, zero_transparent.then_some(0), *clamp);
        pix.iter_mut().for_each(|c| *c = (*c as f32 * RIM_SHAPE_GAIN).min(255.0) as u8);
        Some(pix)
    }

    /// #528 per layer: true for a clamped layer (`get` with UVs within one tile), which the shaders
    /// sample with the clamp-to-edge samplers.
    fn clamp_flags(&self) -> Vec<bool> {
        let mut out = vec![false; self.data.len()];
        for (_, &(l, ..)) in self.by_name.iter().filter(|(k, _)| k.2) {
            if let Some(f) = out.get_mut(l) {
                *f = true;
            }
        }
        out
    }

    /// REMASTER the carbon fibre weave (9.22 phase 5, assets/textures/carbon, CC0): its colour
    /// layer, the next one holding its normal (rgb) and roughness (a), as `procgen::CARBON_ENV`
    /// reads them. No 3DAccBrightness gain: not the game's art. None when the array is full.
    fn carbon(&mut self) -> Option<f32> {
        self.asset_pair("carbon", include_bytes!("../../../assets/textures/carbon/colour.png"), include_bytes!("../../../assets/textures/carbon/normal_rough.png"))
    }

    /// REMASTER the tyre rubber (9.20, #529, assets/textures/tyre baked by tools/tyre-bake): four layers,
    /// the tread's colour and normal + roughness, then the sidewall atlas's colour and normal + roughness
    /// (`procgen::WheelSpec::tyre`, read with `procgen::TYRE_ENV`). None when the array is full.
    fn tyre(&mut self) -> Option<f32> {
        self.asset_layers(
            "tyre",
            &[
                include_bytes!("../../../assets/textures/tyre/tread.png"),
                include_bytes!("../../../assets/textures/tyre/tread_nr.png"),
                include_bytes!("../../../assets/textures/tyre/side.png"),
                include_bytes!("../../../assets/textures/tyre/side_nr.png"),
            ],
        )
    }

    /// Two embedded 256² layers (colour, normal + roughness) under `name`; the first layer's index.
    fn asset_pair(&mut self, name: &str, colour: &[u8], normal_rough: &[u8]) -> Option<f32> {
        self.asset_layers(name, &[colour, normal_rough])
    }

    /// Embedded 256² PNG layers, consecutive, under `name`; the first layer's index.
    fn asset_layers(&mut self, name: &str, pngs: &[&[u8]]) -> Option<f32> {
        let key = (format!("asset:{name}"), false, false);
        if let Some(&(l, _, _)) = self.by_name.get(&key) {
            return Some(l as f32);
        }
        if self.data.len() + pngs.len() > MAX_LAYERS {
            return None;
        }
        let decoded: Option<Vec<Vec<u8>>> = pngs.iter().map(|b| crate::ui::decode_rgba_png(b).filter(|(w, h, _)| (*w, *h) == (TEX, TEX)).map(|(_, _, px)| px)).collect();
        self.data.extend(decoded?);
        let l = self.data.len() - pngs.len();
        self.by_name.insert(key, (l, TEX, TEX));
        Some(l as f32)
    }

    /// REMASTER (#478): an imported car model's base colour image as one layer, cached under `key`. No
    /// 3DAccBrightness gain (not the game's art, as `carbon`) [design choice]. None when the array is full.
    fn image(&mut self, key: String, m: &texpack::Map) -> Option<f32> {
        let key = (key, false, false);
        if let Some(&(l, _, _)) = self.by_name.get(&key) {
            return Some(l as f32);
        }
        if self.data.len() >= MAX_LAYERS || m.w == 0 || m.h == 0 {
            return None;
        }
        self.data.push(texpack::resize(m, TEX, TEX).rgba);
        let l = self.data.len() - 1;
        self.by_name.insert(key, (l, m.w, m.h));
        Some(l as f32)
    }

    /// Layer for an IFF file outside the PDI packs (halo textures), or None if unreadable.
    fn file(&mut self, root: &Path, rel: &str) -> Option<usize> {
        let key = (format!("file:{}", rel.to_ascii_lowercase()), false, false);
        if let Some(&(l, _, _)) = self.by_name.get(&key) {
            return Some(l);
        }
        if self.data.len() >= MAX_LAYERS {
            return None;
        }
        let img = iff::decode(&read(root, rel).ok()?).ok()?;
        // the file's own colour key (masking 2: smoke frames, some halos)
        self.data.push(resample(&img, img.transparent, false));
        let l = self.data.len() - 1;
        self.by_name.insert(key, (l, img.width, img.height));
        Some(l)
    }

    /// Layers for a config's `Halo` lines, in order (halo records index this list).
    fn halo_list(&mut self, root: &Path, c: &Config) -> Vec<Option<usize>> {
        c.all("Halo").filter_map(|e| e.values.first()).map(|f| self.file(root, f)).collect()
    }
}

/// Texture layers of the particle and flare effects. The D3D build loads its own sets
/// (gfx_InitAnims 0x445c8c..0x445d69): `d3d\smoke\smoke%.2d.iff` x9, `d3d\grass\gras%.2d.iff`
/// x9 [O: path 0x4d39da], `d3d\sparks\spark%.2d.iff` x6 (11 files ship), and race load
/// 0x45e87c reads `data\hex.iff`, the flares of the software halo drawer (mode 1, 0x435bd2 [O];
/// REMASTER's hex flares). CLASSIC: the D3D GeometryEngineInit (0x43a963..0x43ab8d) builds the 256²
/// halo page from `data\halofix.iff` at (0, 0) and `data\hwhex.iff` at (128, 0) (halofix's palette,
/// which hwhex's own equals) [O]; every halo of the D3D list samples halofix (`halo`), its lens flares
/// hwhex (`hwhex`, 0x43d864).
#[derive(Clone, Debug, Default)]
pub struct FxLayers {
    pub smoke: Vec<usize>,
    pub grass: Vec<usize>,
    pub sparks: Vec<usize>,
    pub flare: Option<usize>,
    pub halo: Option<usize>,
    pub hwhex: Option<usize>,
}

impl FxLayers {
    fn load(root: &Path, layers: &mut Layers) -> FxLayers {
        let mut set = |fmt: &dyn Fn(usize) -> String, n: usize| -> Vec<usize> { (1..=n).filter_map(|i| layers.file(root, &fmt(i))).collect() };
        let smoke = set(&|i| format!("Data/d3d/smoke/smoke{i:02}.iff"), 9);
        let grass = set(&|i| format!("Data/d3d/grass/gras{i:02}.iff"), 9);
        let sparks = set(&|i| format!("Data/d3d/sparks/spark{i:02}.iff"), 6);
        let flare = layers.file(root, "Data/hex.iff");
        let (halo, hwhex) = (layers.file(root, "Data/halofix.iff"), layers.file(root, "Data/hwhex.iff"));
        FxLayers { smoke, grass, sparks, flare, halo, hwhex }
    }
}

/// Brightness-weighted mean colour of a texture, scaled so its brightest channel is 1.
fn dominant(px: &[u8]) -> [f32; 3] {
    let mut sum = [0.0f32; 3];
    for p in px.chunks(4) {
        let w = p[0].max(p[1]).max(p[2]) as f32;
        for c in 0..3 {
            sum[c] += p[c] as f32 * w;
        }
    }
    let m = sum[0].max(sum[1]).max(sum[2]);
    if m > 0.0 { sum.map(|c| c / m) } else { [1.0; 3] }
}

fn halo_insts(halos: &[myo::Halo], textures: &[Option<usize>]) -> Vec<HaloInst> {
    halos
        .iter()
        .filter(|h| h.flags & 2 != 0)
        .filter_map(|h| {
            let layer = (*textures.get(h.texture as usize)?)?;
            Some(HaloInst {
                p0: Vec3::from(to_view(h.p0)),
                p1: Vec3::from(to_view(h.p1)),
                rgb: h.rgb.map(|c| c as f32 / 255.0),
                layer: layer as f32,
                flags: h.flags,
                texture: h.texture,
                dir: Vec3::ZERO,
                tint: [1.0; 3],
                pull: 0.0,
                strip: HaloStrip::None,
                size: 1.0,
            })
        })
        .collect()
}

/// Colour byte times a per-channel brightness, as the D3D vertex colour (0..1, clamped).
pub(crate) fn rgba_f(c: [u8; 4], scale: [f32; 3]) -> [f32; 4] {
    let ch = |i: usize| (c[i] as f32 * scale[i] / 255.0).min(1.0);
    [ch(0), ch(1), ch(2), 1.0]
}

/// A lit object's face colour byte times ObjectBrightness, not clamped: the shaders clamp the final colour after the
/// object light, as `0x4302f8` does (face x ObjectBrightness x light). CLASSIC textured faces do not use it (shader.wgsl
/// `TEX_FACE`); REMASTER keeps it for every face. Every track ships ObjectBrightness 1, so it only
/// matters for ramlosa / h2o's (0.5, 1.0, 1.2) (#317).
pub(crate) fn rgba_obj(c: [u8; 4], scale: [f32; 3]) -> [f32; 4] {
    let ch = |i: usize| c[i] as f32 * scale[i] / 255.0;
    [ch(0), ch(1), ch(2), 1.0]
}

/// How a mesh is coloured: pre-lit world (vertex colour * WorldBrightness, 0x431708) or a
/// lit object (face colour * ObjectBrightness * per-vertex light, 0x4302f8).
type Normals<'a> = (&'a [[f32; 3]], &'a [[f32; 4]]);

struct Shade<'a> {
    scale: [f32; 3],
    /// vertex normals and planes, for lit objects
    normals: Option<Normals<'a>>,
    /// CHEAT tribute to tron (#320): write each triangle's Tron code into its alpha (`TRON_CODE`)
    tron: bool,
}

/// Append one polygon (triangle or quad, fan-triangulated).
#[allow(clippy::too_many_arguments)]
fn emit(
    out: &mut Vec<Vertex>,
    p: &myo::Polygon,
    verts: &[[f32; 3]],
    planes: &[[f32; 4]],
    uvbytes: &[u8],
    tex: Option<(&str, &mut Layers, &TexLib)>,
    xf: &dyn Fn([f32; 3]) -> [f32; 3],
    shade: &Shade,
) {
    let colour = if shade.normals.is_some() { rgba_obj } else { rgba_f };
    let cols: Vec<[f32; 4]> = (0..p.v.len()).map(|k| colour(*p.rgba.get(k).unwrap_or(&p.rgba[0]), shade.scale)).collect();
    let normal = |k: usize| -> [f32; 3] {
        // pre-lit world: the flat plane normal, used only by the dynamic lights
        let Some((vn, planes)) = shade.normals else { return planes.get(p.plane as usize).map_or([0.0; 3], |q| to_view([q[0], q[1], q[2]])) };
        let n = p.vn.get(k).and_then(|&i| vn.get(i as usize)).copied();
        let n = n.or_else(|| planes.get(p.plane as usize).map(|q| [q[0], q[1], q[2]])).unwrap_or([0.0, 1.0, 0.0]);
        to_view(n)
    };
    let (layer, tw, th) = match tex {
        Some((name, layers, lib)) => {
            let (l, w, h) = layers.get(lib, name, p.flags & ZERO_TRANSPARENT != 0, &poly_uv(p, uvbytes));
            layers.measure(l, p, verts, uvbytes);
            (l as f32, w as f32, h as f32)
        }
        None => (-1.0, 1.0, 1.0),
    };
    let uv = |k: usize| -> [f32; 2] {
        match p.uv_off {
            Some(o) if layer >= 0.0 => {
                let o = o as usize + 2 * k;
                let (u, v) = (*uvbytes.get(o).unwrap_or(&0) as f32, *uvbytes.get(o + 1).unwrap_or(&0) as f32);
                [(u + 0.5) / tw, (v + 0.5) / th]
            }
            _ => [0.0, 0.0],
        }
    };
    // Reflection mode (CarShading Reflection): car paint = the Gouraud polygons (types 8/9) with flags 0x60, which the
    // mesh loop sends to the env-map builders (0x4351e2); every car Gouraud polygon has 0x60 [O: all 10 cars]
    let lit = shade.normals.is_some();
    let env = if lit && matches!(p.ty, 8 | 9) {
        1.0
    } else if lit && p.flags & 0x10 != 0 {
        SELF_LIT_ENV
    } else {
        0.0
    };
    let vtx = |k: usize| Vertex { pos: xf(verts[p.v[k] as usize]), uv: uv(k), color: cols[k], layer, normal: normal(k), env };
    // The original skips a polygon unless the eye is on the front of its plane (0x405b28 from
    // the mesh loop 0x434ffc). Each triangle is wound counter-clockwise as seen from the
    // plane's front, so GPU back-face culling does the same test.
    let facing = planes.get(p.plane as usize).map(|q| Vec3::from(to_view([q[0], q[1], q[2]])));
    let n = p.v.len();
    for k in 1..n - 1 {
        let (a, b, c) = (vtx(0), vtx(k), vtx(k + 1));
        let (pa, pb, pc) = (Vec3::from(a.pos), Vec3::from(b.pos), Vec3::from(c.pos));
        let flip = facing.is_some_and(|n| (pb - pa).cross(pc - pa).dot(n) < 0.0);
        let mut tri = if flip { [a, c, b] } else { [a, b, c] };
        if shade.tron {
            let code = tron_code(p, layer >= 0.0, k, n, flip);
            tri.iter_mut().for_each(|v| v.color[3] = TRON_CODE + code as f32);
        }
        out.extend(tri);
    }
}

/// CHEAT tribute to tron (#320): the code (`TRON_CODE`) of fan triangle (v0, vk, vk+1) of an `n`-gon, wound
/// (v0, vk+1, vk) when `flip`. Its edge vk-vk+1 is always the polygon's; v0-vk only for the first triangle and
/// vk+1-v0 only for the last (the others are fan diagonals: `0x48c088` draws a quad's 4 sides, no diagonal).
/// Bit k = the edge opposite corner k. The list the original puts the polygon in decides the rest (08 §8.14):
/// untextured flat types 0/1/4/5 are filled black [I], colour-keyed textures are dimmed and not outlined [D].
fn tron_code(p: &myo::Polygon, textured: bool, k: usize, n: usize, flip: bool) -> u32 {
    if textured && p.flags & ZERO_TRANSPARENT != 0 {
        return TRON_KEYED;
    }
    let (first, last) = ((k == 1) as u32, (k + 1 == n - 1) as u32);
    let edges = 1 | if flip { first << 1 | last << 2 } else { last << 1 | first << 2 };
    let dark = if !textured && matches!(p.ty, 0 | 1 | 4 | 5) { TRON_DARK } else { 0 };
    edges | dark
}

fn to_view(v: [f32; 3]) -> [f32; 3] {
    [v[0], v[1], -v[2]]
}

/// Height lookup for points on the road: nearest world vertex in a 4 m grid.
struct Heights(HashMap<(i32, i32), Vec<[f32; 3]>>);

impl Heights {
    fn new(objs: &[myw::Object]) -> Self {
        let mut m: HashMap<(i32, i32), Vec<[f32; 3]>> = HashMap::new();
        for v in objs.iter().flat_map(|o| &o.vertices) {
            m.entry(((v[0] / 4.0).floor() as i32, (v[2] / 4.0).floor() as i32)).or_default().push(*v);
        }
        Heights(m)
    }
    /// Lowest vertex within `r` metres (at most 8) horizontally of (x, z): the ground under a
    /// lamp, where `at` would find the lamp's own mesh.
    fn lowest(&self, x: f32, z: f32, r: f32) -> Option<f32> {
        let (cx, cz) = ((x / 4.0).floor() as i32, (z / 4.0).floor() as i32);
        let n = (r / 4.0).ceil() as i32;
        let mut lo: Option<f32> = None;
        for dx in -n..=n {
            for dz in -n..=n {
                for v in self.0.get(&(cx + dx, cz + dz)).into_iter().flatten() {
                    if (v[0] - x).powi(2) + (v[2] - z).powi(2) <= r * r {
                        lo = Some(lo.map_or(v[1], |l: f32| l.min(v[1])));
                    }
                }
            }
        }
        lo
    }
    fn at(&self, x: f32, z: f32) -> f32 {
        let (cx, cz) = ((x / 4.0).floor() as i32, (z / 4.0).floor() as i32);
        let mut best = (f32::MAX, 0.0);
        for dx in -2..=2 {
            for dz in -2..=2 {
                for v in self.0.get(&(cx + dx, cz + dz)).into_iter().flatten() {
                    let d = (v[0] - x).powi(2) + (v[2] - z).powi(2);
                    if d < best.0 {
                        best = (d, v[1]);
                    }
                }
            }
        }
        best.1
    }
}

/// REMASTER (#136, #351) a paint zone's finish: Gloss is the original's paint, Metallic and Pearl are drawn by
/// Remaster only (shader.wgsl fragment code 5 / 5.25; Classic draws all three as plain paint).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Finish {
    #[default]
    Gloss,
    Metallic,
    Pearl,
}

impl Finish {
    /// The `Vertex::env` tag of a face painted in this finish; None for gloss (the paint's own tag 1).
    pub fn tag(self) -> Option<f32> {
        match self {
            Finish::Gloss => None,
            Finish::Metallic => Some(METALLIC_ENV),
            Finish::Pearl => Some(PEARL_ENV),
        }
    }
}

/// CustomCarColours of one car: CarColour1..3 and, REMASTER (#136, #351), each zone's finish.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CarPaint {
    pub colours: [[u8; 3]; 3],
    pub finish: [Finish; 3],
}

impl CarPaint {
    /// The original's paint: all three zones gloss.
    pub fn gloss(colours: [[u8; 3]; 3]) -> CarPaint {
        CarPaint { colours, finish: [Finish::Gloss; 3] }
    }
}

/// `paint`: CustomCarColours per car, as (index into `car_ids`, its paint).
pub fn load(root: &Path, track: u32, car_ids: &[u32], paint: &[(usize, CarPaint)]) -> Res<Scene> {
    load_parts(root, track, car_ids, paint, Parts::Full, SceneCheat::default(), None)
}

/// `load` on a worker thread (#335): reports the stage it is in to `progress` and stops with
/// `loading::CANCELLED` when the load is cancelled.
///
/// `cheat`: the name cheats that change how the scene is built (`SceneCheat`).
pub fn load_progress(root: &Path, track: u32, car_ids: &[u32], paint: &[(usize, CarPaint)], cheat: SceneCheat, progress: &Progress) -> Res<Scene> {
    load_parts(root, track, car_ids, paint, Parts::Full, cheat, Some(progress))
}

/// REMASTER (front end Main drive, 09-remaster 9.24): only what the hologram draws and its drive
/// uses: the world triangles (for `road_lines`, untextured) and the cars with their wheel hubs.
/// No world textures, halos, props, sky, lights or generated world (fill, water, grass); the
/// scene is not for drawing a world.
pub fn load_hologram(root: &Path, track: u32, car_ids: &[u32]) -> Res<Scene> {
    load_parts(root, track, car_ids, &[], Parts::Hologram, SceneCheat::default(), None)
}

/// REMASTER (modern menu garage, #571 phase 2 / #544): what the Car and Personal screens' studio preview reads:
/// the cars (meshes, layers, halos, wheel hubs), the AI line's start spot (the parked pose) and the track's look
/// (`darkness` from the sky image's luma, `fog_start`, `view_distance`). No world triangles, world textures, halos,
/// props, sky image, HDRI or generated world; the scene is not for drawing a world. Car layer indices differ from
/// `load`'s (no world textures before them), the texels are the same.
pub fn load_cars(root: &Path, track: u32, car_ids: &[u32]) -> Res<Scene> {
    load_parts(root, track, car_ids, &[], Parts::Cars(None), SceneCheat::default(), None)
}

/// REMASTER (#666): `load_cars` with only car `k` (index into `car_ids`) loaded, the modern menu's first scene: the
/// hologram shows the selected car while the whole scene follows. The other cars are the placeholders of a car that
/// did not load (no meshes), so every car keeps its index; car `k`'s meshes, wheel hubs and widths are `load_cars`'
/// (its layer numbers can differ: fewer layers before it).
pub fn load_cars_first(root: &Path, track: u32, car_ids: &[u32], k: usize) -> Res<Scene> {
    load_parts(root, track, car_ids, &[], Parts::Cars(Some(k)), SceneCheat::default(), None)
}

/// What `load_parts` builds.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Parts {
    Full,
    Hologram,
    /// `load_cars`; `Some(k)`: `load_cars_first`, only car `k` loaded
    Cars(Option<usize>),
}

fn load_parts(root: &Path, track: u32, car_ids: &[u32], paint: &[(usize, CarPaint)], parts: Parts, cheat: SceneCheat, progress: Option<&Progress>) -> Res<Scene> {
    let holo = parts == Parts::Hologram;
    let only = match parts {
        Parts::Cars(only) => only,
        _ => None,
    };
    // no world to draw: the hologram's and the menu garage's scenes (`load_hologram`, `load_cars`)
    let lean = parts != Parts::Full;
    if !lean {
        procgen::trees::warm(); // #543 the tree pack's parse beside the car bodies (needed below, `pack_layers`)
    }
    // #666: where a load's time goes (the lean menu scenes; debug lines)
    let t_start = std::time::Instant::now();
    Progress::report(progress, Stage::World, 0.0)?;
    let trk = config(root, &format!("Game/Track{track}.trk"))?;
    let base = s(&trk, "BasePath")?;
    let file = s(&trk, "FileName")?;
    let world_bytes = read(root, &format!("{base}/Hardware/{file}")).or_else(|_| read(root, &format!("{base}/{file}")))?;
    let world = myw::parse(&world_bytes).map_err(|e| format!("{file}: {e}"))?;

    let pack_bytes: Vec<Vec<u8>> = ["tex1.pdi", "tex2.pdi"].iter().filter_map(|n| read(root, &format!("{base}/Packed/{n}")).ok()).collect();
    let lib = TexLib { packs: pack_bytes.iter().filter_map(|b| pdi::parse(b).ok()).collect() };
    let rgb = |k: &str, d: [f32; 3]| trk_rgb(&trk, k, d);
    let mut layers = Layers::new(root, &trk, track, true);

    let mut tris = Vec::new();
    let mut world_objects = Vec::new();
    let mut world_tri_texture = Vec::new();
    // REMASTER light split (#444 phase 2): per `tris` vertex, whether its MYW bytes are all 250 or more (a self-lit window
    // or panel; `WorldBrightness` can clamp a stored colour to 1 that was not, so the bytes decide)
    let mut world_selflit: Vec<bool> = Vec::new();
    // REMASTER night versions (#444 phase 5): per `tris` vertex, whether its texture is painted lit (`is_night_lit`)
    let mut world_night_lit: Vec<i8> = Vec::new();
    let world_shade = Shade { scale: cheat.brightness.unwrap_or_else(|| rgb("WorldBrightness", [1.0; 3])), normals: None, tron: cheat.tron };
    // (the menu garage has no world triangles at all)
    for o in world.objects.iter().filter(|_| !matches!(parts, Parts::Cars(_))) {
        let first = tris.len() / 3;
        for p in &o.polygons {
            let tex = world.texture_name(p).filter(|_| !lean).map(|n| (n, &mut layers, &lib));
            let start = tris.len();
            let retro = tex.as_ref().is_some_and(|t| is_retro(t.0));
            let night_lit = tex.as_ref().map_or(0, |t| night_lit_byte(t.0));
            emit(&mut tris, p, &o.vertices, &o.planes, &o.uvbytes, tex, &to_view, &world_shade);
            if retro {
                tris[start..].iter_mut().for_each(|v| v.env = RETRO_ENV);
            }
            // (`emit` fans and may flip: the corner's bytes are found by its position, as the survey does)
            for v in &tris[start..] {
                let j = p.v.iter().position(|&k| o.vertices.get(k as usize).is_some_and(|w| to_view(*w) == v.pos));
                let b = j.and_then(|j| p.rgba.get(j)).unwrap_or(&p.rgba[0]);
                world_selflit.push(b[..3].iter().all(|&x| x >= 250));
            }
            world_night_lit.resize(tris.len(), night_lit);
            let ti = p.texref_off.and_then(|t| world.texrefs.get(t as usize / 12)).map_or(u32::MAX, |&t| t);
            world_tri_texture.resize(tris.len() / 3, ti);
        }
        world_objects.push((first..tris.len() / 3, o.offset));
    }
    let world_tris = tris.len() / 3;
    let track_halos = if lean { Vec::new() } else { layers.halo_list(root, &trk) };
    let env_layer = s(&trk, "EnvMapName").ok().filter(|_| !lean).and_then(|n| layers.file(root, &n));
    let mut world_halos = if lean { Vec::new() } else { halo_insts(&world.halos, &track_halos) };
    for h in &mut world_halos {
        h.tint = layers.data.get(h.layer as usize).map_or([1.0; 3], |px| dominant(px));
    }
    let fx = if lean { FxLayers::default() } else { FxLayers::load(root, &mut layers) };

    // AI racing line, lifted onto the road surface.
    let heights = if holo { Heights(HashMap::new()) } else { Heights::new(&world.objects) };
    let lamps = lamp_lights(&world_halos, &heights);
    let ai_rel = format!("{}/AI/ai.dat", s(&trk, "AITrackName").unwrap_or(base.clone()));
    let line = read(root, &ai_rel).ok().filter(|_| !holo).and_then(|b| aidat::parse(&b).ok());
    let mut lines = Vec::new();
    let (mut start_pos, mut start_dir) = (Vec3::ZERO, Vec3::NEG_Z);
    if let Some(l) = &line {
        let pts: Vec<[f32; 3]> = l.nodes.iter().map(|n| to_view([n.x, heights.at(n.x, n.z) + 0.3, n.z])).collect();
        for i in 0..pts.len() {
            let c = [1.0, 0.15, 0.1, 1.0];
            lines.push(Vertex { pos: pts[i], uv: [0.0; 2], color: c, layer: -1.0, normal: [0.0; 3], env: 0.0 });
            lines.push(Vertex { pos: pts[(i + 1) % pts.len()], uv: [0.0; 2], color: c, layer: -1.0, normal: [0.0; 3], env: 0.0 });
        }
        if let Some(n) = l.nodes.first() {
            start_pos = Vec3::from(pts[0]);
            start_dir = Vec3::from(to_view(n.dir)).normalize_or(Vec3::NEG_Z);
        }
    }

    // Cars: body LOD0 and 4 wheels as separate meshes, each drawn with its own transform.
    let mut cars = Vec::new();
    let mut remaster_cars = Vec::new();
    let mut wheel_discs = Vec::new();
    let mut remaster_drop = Vec::new();
    let mut car_lods = Vec::new();
    // CLASSIC (0x40ca90): per car, per wheel, the textured polygons of the blurred levels (layers found last)
    let mut blur_polys: Vec<[Vec<BlurPoly>; 4]> = Vec::new();
    let mut car_halos = Vec::new();
    let mut remaster_car_halos = Vec::new();
    let mut wheel_hubs = Vec::new();
    let mut wheel_half_width = Vec::new();
    let mut notes = Vec::new();
    let mut car_names = Vec::new();
    let mut car_models: Vec<Option<ModelCheck>> = Vec::new();
    let mut car_colours = Vec::new();
    // REMASTER: (car index, index of its note, job) of the generated bodies, run after the loop
    let mut body_jobs: Vec<(usize, usize, BodyJob)> = Vec::new();
    let object_scale = cheat.brightness.unwrap_or_else(|| rgb("ObjectBrightness", [1.0; 3]));
    let t_cars = std::time::Instant::now();
    for (k, &id) in car_ids.iter().enumerate() {
        Progress::report(progress, Stage::Cars, k as f32 / car_ids.len().max(1) as f32)?;
        let t_car = std::time::Instant::now();
        let mut halos = Vec::new();
        // REMASTER (#478): the halos of an imported car's lamps (empty: the original's)
        let mut imported_halos = Vec::new();
        let colours = paint.iter().find(|p| p.0 == k).map(|p| p.1);
        // REMASTER (#666): `load_cars_first` reads none of the other cars' files: their slots are a failed car's
        let skip = only.is_some_and(|o| o != k);
        let cfg = if skip { None } else { config(root, &format!("Game/car{id:02}.car")).ok() };
        car_colours.push(cfg.as_ref().map_or([[0; 3]; 3], own_colours));
        blur_polys.push(std::array::from_fn(|i| cfg.as_ref().map_or_else(Vec::new, |c| wheel_blur_polys(root, c, i))));
        let label = car_label(id, &cfg.as_ref().and_then(|c| c.get("CarName").map(|e| e.values.join(" "))).unwrap_or_default());
        let built = if skip { Err("not loaded yet (selected car first, #666)".into()) } else { build_car(root, id, &mut halos, &mut layers, &lib, object_scale, colours, cheat.tron) };
        match built {
            Ok((meshes, mut generated, hubs, mut n, job, lods, fit, mut discs)) => {
                // REMASTER (#530): the generated wheels inside the original octagons, the car lowered by
                // the gap; not for a car whose model file brings wheels (those are fitted to the radius)
                let mut drop = fit.drop;
                // REMASTER (#478): a model file's body wins over the recipe, its wheels over the
                // generated ones corner by corner, its lamps carry the halos
                let livery = colours.unwrap_or_else(|| CarPaint::gloss(cfg.as_ref().map_or([[0; 3]; 3], own_colours)));
                let (imp, check) = imported_car(root, id, &meshes[0], hubs, livery, &halos, &mut layers, object_scale);
                car_models.push(check);
                match imp {
                    Some(imp) => {
                        let from_file: Vec<&str> = imp.wheels.iter().zip(procgen::carmodel::WHEEL_NODES).filter(|(w, _)| w.is_some()).map(|(_, n)| &n["wheel_".len()..]).collect();
                        if !from_file.is_empty() {
                            drop = 0.0;
                        }
                        generated[0] = imp.body;
                        for ((g, d), w) in generated[1..].iter_mut().zip(&mut discs).zip(imp.wheels) {
                            if let Some(w) = w {
                                *g = w;
                                d.clear(); // a model file's wheel has no spoke disc
                            }
                        }
                        let wheel_tris: usize = generated[1..].iter().map(|w| w.len() / 3).sum();
                        let file = if from_file.is_empty() { String::new() } else { format!(" ({} from the file)", from_file.join(" ")) };
                        let mut note = imp.note;
                        if (generated[0].len() + 3 * wheel_tris) / 3 > procgen::carmodel::CAR_TRI_BUDGET {
                            note += &format!(", over the {} triangle budget", procgen::carmodel::CAR_TRI_BUDGET);
                        }
                        n = format!("{label} (imported body {} tris, wheels {wheel_tris}{file}{note})", generated[0].len() / 3);
                        imported_halos = imp.halos;
                    }
                    // the generated body's budget goes into the note once the body is built
                    None => {
                        // REMASTER (#478): `--car-source original` draws the MYO model: no recipe job
                        if let Some(job) = job.filter(|_| procgen::carmodel::source() != procgen::carmodel::CarSource::Original) {
                            body_jobs.push((k, notes.len(), job));
                        }
                    }
                }
                if drop > 0.0 {
                    for ((w, d), k) in generated[1..].iter_mut().zip(&mut discs).zip(fit.k) {
                        procgen::fit_wheel(w, k);
                        procgen::fit_wheel(d, k);
                    }
                }
                remaster_drop.push(drop);
                car_names.push(label);
                notes.push(n);
                cars.extend(meshes);
                remaster_cars.extend(generated);
                wheel_discs.push(Vec::new());
                wheel_discs.extend(discs);
                car_lods.push(lods);
                wheel_hubs.push((hubs.0, hubs.1));
                wheel_half_width.push(hubs.2);
            }
            Err(e) => {
                notes.push(format!("car{id:02} not shown: {e}"));
                car_models.push(None);
                car_names.push(label);
                cars.extend((0..CAR_MESHES).map(|_| Vec::new()));
                remaster_cars.extend((0..CAR_MESHES).map(|_| Vec::new()));
                wheel_discs.extend((0..CAR_MESHES).map(|_| Vec::new()));
                remaster_drop.push(0.0);
                car_lods.push([Vec::new(), Vec::new(), Vec::new()]);
                wheel_hubs.push(([Vec3::ZERO; 4], 0.35));
                wheel_half_width.push([0.15; 4]);
            }
        }
        car_halos.push(halos);
        car_halos.extend((1..CAR_MESHES).map(|_| Vec::new()));
        remaster_car_halos.push(imported_halos);
        remaster_car_halos.extend((1..CAR_MESHES).map(|_| Vec::new()));
        log::trace!(target: "render", "scene load: car {id:02} meshes and textures {:.1} ms", t_car.elapsed().as_secs_f32() * 1000.0);
    }
    let t_bodies = std::time::Instant::now();
    // REMASTER: the generated bodies, several cars at once (09-remaster 9.22)
    let owners: Vec<(usize, usize)> = body_jobs.iter().map(|j| (j.0, j.1)).collect();
    let jobs: Vec<BodyJob> = body_jobs.into_iter().map(|j| j.2).collect();
    for ((k, note), (job, verts, strips)) in owners.into_iter().zip(run_bodies(jobs)) {
        let at = k * CAR_MESHES;
        // REMASTER: the generated body's budget in the stats line
        let body_tris = verts.len() / 3;
        let wheel_tris: usize = remaster_cars[at + 1..at + CAR_MESHES].iter().map(|w| w.len() / 3).sum();
        // REMASTER (#77 phase 2): the spoke blur discs, translucent, drawn only while the wheels spin
        let disc_tris: usize = wheel_discs[at + 1..at + CAR_MESHES].iter().map(|w| w.len() / 3).sum();
        let discs = if disc_tris > 0 { format!(" + blur discs {disc_tris}") } else { String::new() };
        if body_tris > 0 {
            // REMASTER (#292): the hand fixes, and the ones that no longer match
            let fixes = match &job.fixed {
                Some(r) if r.total > 0 => format!(", {}", r.summary()),
                _ => String::new(),
            };
            for f in job.fixed.iter().flat_map(|r| &r.stale) {
                log::warn!(target: "data", "{}: stale body fix {f}", car_names[k]);
            }
            // #215: where the body's triangles go
            let tally = job.tally.as_ref().map(|t| format!("; {}", t.summary())).unwrap_or_default();
            notes[note] = format!("{} (generated body {body_tris} tris{tally}, wheels {wheel_tris}{discs}{fixes})", car_names[k]);
        }
        remaster_car_halos[at] = job.halos(&car_halos[at], &strips);
        remaster_cars[at] = verts;
    }

    let t_rest = std::time::Instant::now();
    // Scene objects (SceneName): lit like cars [I: the object renderer 0x4302f8 is assumed];
    // their env-mapped polygons (flags 0x60) take the EnvMapName layer (`PROP_ENV`).
    Progress::report(progress, Stage::Scene, 0.0)?;
    let prop_list = if lean {
        Default::default()
    } else {
        motor_sim::props::Props::load(root, &trk).unwrap_or_else(|e| {
            notes.push(format!("scene not loaded: {e}"));
            Default::default()
        })
    };
    let (mut props, mut prop_halos, mut prop_lamps) = (Vec::new(), Vec::new(), Vec::new());
    // REMASTER (#756): a mesh an added scene borrows from another track names its textures in that track's packs
    let embedded = |b: &str| b.eq_ignore_ascii_case(motor_sim::props::EMBEDDED_DIR);
    let borrowed: Vec<&str> = prop_list.meshes.iter().map(|pm| pm.base.as_str()).filter(|b| !b.eq_ignore_ascii_case(&base) && !embedded(b)).fold(Vec::new(), |mut v, b| {
        if !v.iter().any(|x: &&str| x.eq_ignore_ascii_case(b)) {
            v.push(b);
        }
        v
    });
    let borrowed_bytes: Vec<Vec<Vec<u8>>> = borrowed.iter().filter(|_| !lean).map(|b| ["tex1.pdi", "tex2.pdi"].iter().filter_map(|n| read(root, &format!("{b}/Packed/{n}")).ok()).collect()).collect();
    let borrowed_libs: Vec<TexLib> = borrowed_bytes.iter().map(|packs| TexLib { packs: packs.iter().filter_map(|b| pdi::parse(b).ok()).collect() }).collect();
    let lib_of = |b: &str| borrowed.iter().position(|x| x.eq_ignore_ascii_case(b)).and_then(|i| borrowed_libs.get(i)).unwrap_or(&lib);
    let prop_files = prop_list.meshes.iter().map(|pm| (format!("{}/Objects/{}.myo", pm.base, pm.name), lib_of(&pm.base), embedded(&pm.base)));
    for (file, lib, shipped) in prop_files.chain(FINISH_EMBLEMS.map(|f| (String::from(f), &lib, false))).filter(|_| !lean) {
        let (mut tris, mut halos) = (Vec::new(), Vec::new());
        if shipped {
            // REMASTER (#756 phase 3): a model that ships with the game (`prop_models`), not read from the install
            let stem = Path::new(&file).file_stem().and_then(|s| s.to_str()).unwrap_or_default();
            tris = crate::prop_models::tris(stem, object_scale).unwrap_or_default();
            if tris.is_empty() {
                notes.push(format!("scene model {stem} missing"));
            }
        } else if let Ok(m) = read(root, &file).and_then(|b| myo::parse(&b).map_err(|e| e.to_string())) {
            let shade = Shade { scale: object_scale, normals: Some((&m.vnormals, &m.planes)), tron: cheat.tron };
            for p in &m.polygons {
                let tex = m.texture(p).map(|(n, _)| (n, &mut layers, lib));
                let start = tris.len();
                let retro = tex.as_ref().is_some_and(|t| is_retro(t.0));
                emit(&mut tris, p, &m.vertices, &m.planes, &m.uvbytes, tex, &to_view, &shade);
                if retro {
                    tris[start..].iter_mut().for_each(|v| v.env = RETRO_ENV);
                } else if matches!(p.ty, 8 | 9) && p.flags & 0x60 != 0 {
                    // CLASSIC: scene objects take the env-map path whatever the car shading
                    // (`0x4351a3`: object +0xac is 0, 0x47ab49)
                    tris[start..].iter_mut().for_each(|v| v.env = PROP_ENV);
                }
            }
            // the blinkers' glow: a halo record indexing the track's `Halo` list, like the
            // world's (blinkers0 → Haloyell, blinkers3 → Halored on track 8)
            halos = halo_insts(&m.halos, &track_halos);
            for h in &mut halos {
                h.pull = m.radius;
                // the dynamic light's colour
                h.tint = layers.data.get(h.layer as usize).map_or([1.0; 3], |px| dominant(px));
            }
        }
        tris.iter_mut().filter(|v| v.env != RETRO_ENV && v.env != PROP_ENV && v.env != SELF_LIT_ENV).for_each(|v| v.env = 0.0);
        // REMASTER headlamps
        let stem = Path::new(&file).file_stem().and_then(|s| s.to_str()).unwrap_or_default();
        let lamps = PROP_HEADLAMPS.iter().find(|d| d.name.eq_ignore_ascii_case(stem)).and_then(|d| {
            let layer = layers.file(root, PROP_LAMP_TEXTURE)?;
            let tint = layers.data.get(layer).map_or([1.0; 3], |px| dominant(px));
            let lamps = d
                .lamps
                .iter()
                .map(|c| HaloInst {
                    p0: Vec3::from(to_view([c[0] - PROP_LAMP_HALF.get(), c[1], c[2]])),
                    p1: Vec3::from(to_view([c[0] + PROP_LAMP_HALF.get(), c[1], c[2]])),
                    rgb: PROP_LAMP_RGB,
                    layer: layer as f32,
                    flags: 2,
                    texture: 0,
                    dir: Vec3::ZERO,
                    tint,
                    pull: 0.2,
                    strip: HaloStrip::None,
                    size: 1.0,
                })
                .collect();
            Some(PropLamps { forward: Vec3::from(to_view(d.forward)).normalize_or_zero(), lamps })
        });
        prop_lamps.push(lamps.unwrap_or_default());
        props.push(tris);
        prop_halos.push(halos);
    }
    // REMASTER (#757): the part meshes of the shipped rigged models after the emblems (so no number moves), one set per
    // replaced mesh in `prop_list.meshes` order, which `Session::prop_models` poses
    let mut prop_swap: Vec<PropSwap> = Vec::new();
    let mut rig_names = Vec::new();
    if !lean {
        prop_swap = prop_list.meshes.iter().map(|m| if m.rig.is_some_and(|r| crate::prop_models::rig_part_count(r) > 0) { PropSwap::Replaced } else { PropSwap::Kept }).collect();
        prop_swap.extend(FINISH_EMBLEMS.map(|_| PropSwap::Kept));
        for rig in prop_list.meshes.iter().filter_map(|m| m.rig) {
            let parts = crate::prop_models::rig_parts(rig, object_scale);
            if parts.is_empty() {
                notes.push(format!("scene model {rig} missing"));
            }
            for (k, tris) in parts.into_iter().enumerate() {
                props.push(tris);
                prop_halos.push(Vec::new());
                prop_lamps.push(PropLamps::default());
                prop_swap.push(PropSwap::Part);
                rig_names.push(format!("{rig}/{k}"));
            }
        }
    }
    let car_note = notes.join(", ");

    let byte3 = |v: [f32; 3]| v.map(|x| (x / 255.0).clamp(0.0, 1.0));
    let l = world.light;
    let mut look = Look {
        fog_colour: byte3(rgb("CueColour", [128.0; 3])),
        fog_start: fv(&trk, "CueStart").and_then(|v| v.first().copied()).unwrap_or(0.2),
        object_ambient: rgb("ObjectAmbient", [0.5; 3]),
        sun: l.sun.map(|c| c as f32 * l.sun_intensity / 255.0),
        sun_dir: to_view(Vec3::from(l.sun_dir).normalize_or(Vec3::Y).into()),
        specular: fv(&trk, "SpecularFactor").and_then(|v| v.first().copied()).unwrap_or(2.0),
        light_intensity: fv(&trk, "LightIntensity").and_then(|v| v.first().copied()).unwrap_or(1.0),
        env_layer,
        glenz_layers: None,
        sky_top: byte3(rgb("TopColour", [64.0, 96.0, 160.0])),
        sky_bottom: byte3(rgb("BottomColour", [160.0; 3])),
        horizon: fv(&trk, "Horizon").and_then(|v| v.first().copied()).unwrap_or(0.25),
        darkness: 0.0,
        ground_y: 0.0,
        fog: crate::fog::load(root, track),
        sky: crate::sky_dyn::load(root, track),
        sky_day: crate::sky_dyn::day_default(track),
        time_tune: crate::sky_dyn::time_tune(track),
        place: crate::sky_dyn::place(track),
        weather: None,
        horizon_band: [0.0; 3],
    };
    let sky_image = s(&trk, "BackgroundName").ok().filter(|_| !holo).and_then(|n| read(root, &n).ok()).and_then(|b| tga::decode(&b).ok()).map(|i| SkyImage {
        width: i.width,
        height: i.height,
        rgba: i.rgba,
    });
    let luma = |c: [f32; 3]| 0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2];
    let sky_luma = match &sky_image {
        Some(i) if !i.rgba.is_empty() => i.rgba.as_chunks::<4>().0.iter().map(|p| luma([p[0], p[1], p[2]].map(|c| c as f32 / 255.0))).sum::<f32>() / (i.rgba.len() / 4) as f32,
        _ => (luma(look.sky_top) + luma(look.sky_bottom)) / 2.0,
    };
    let t = ((sky_luma - 0.08) / (0.30 - 0.08)).clamp(0.0, 1.0);
    look.darkness = 1.0 - t * t * (3.0 - 2.0 * t);
    look.horizon_band = match &sky_image {
        Some(i) if i.height > 0 && !i.rgba.is_empty() => {
            let rows = (i.height as usize * 85 / 100).min(i.height as usize - 1)..i.height as usize;
            let px = &i.rgba[rows.start * i.width as usize * 4..rows.end * i.width as usize * 4];
            let n = (px.len() / 4).max(1) as f32;
            let mut s = [0f32; 3];
            for p in px.as_chunks::<4>().0 {
                for k in 0..3 {
                    s[k] += p[k] as f32 / 255.0;
                }
            }
            s.map(|c| c / n)
        }
        _ => look.sky_bottom,
    };
    if !tris.is_empty() {
        let mut ys: Vec<f32> = tris.iter().map(|v| v.pos[1]).collect();
        let k = ys.len() / 20;
        look.ground_y = *ys.select_nth_unstable_by(k, f32::total_cmp).1;
    }
    let name = trk.get("TrackName").map(|e| e.values.join(" ")).unwrap_or_default();
    // CLASSIC (0x40ca90): the blurred alloys' layers, after every other texture of the track and leaving room for the
    // tree pack's (#390), so they never push anything out [design choice]
    // (a hologram or menu garage load has no tree pack to leave room for, and must not parse it on the main thread: #571)
    let room = MAX_LAYERS.saturating_sub(if lean { 0 } else { procgen::trees::pack_layer_count() });
    let wheel_blur: Vec<[Option<[f32; 4]>; 4]> = blur_polys.iter().map(|w| w.each_ref().map(|p| blur_layers(&mut layers, &lib, p, room))).collect();
    let pack = layers.finish_pack();
    let stats = format!(
        "track {track} '{name}': {} cells, {world_tris} world tris, {} scene objects, {} textures ({} missing), {} AI nodes; {car_note}",
        world.objects.len(),
        prop_list.props.len(),
        layers.data.len(),
        layers.missing,
        line.as_ref().map_or(0, |l| l.nodes.len()),
    ) + &pack.stats();
    if layers.data.is_empty() {
        layers.data.push(checker());
    }
    let tyre_layer = layers.tyre();
    look.glenz_layers = if lean { None } else { glenz_layers(&mut layers, root, &trk, track, env_layer, room) };
    let split = if lean { None } else { crate::lightsplit::Split::of(track, &tris, &world.lights) };
    let world_shares = split.as_ref().map_or_else(Vec::new, |sp| sp.world(&tris, &world_selflit));
    // (#691 round 3: the shadow polygons are told from toned decals by the textures' mean texels)
    let world_lift = split.as_ref().map_or_else(Vec::new, |sp| {
        let started = std::time::Instant::now();
        let lift = sp.world_lift(&tris, &world_selflit, &world_tri_texture, &crate::lightsplit::layer_means(&layers.data));
        log::info!(target: "render", "track {track}: unshade lift built in {:.0} ms", started.elapsed().as_secs_f64() * 1e3);
        lift
    });
    let mut world_normals = if world_shares.is_empty() { Vec::new() } else { crate::lightsplit::world_normals(&tris) };
    // REMASTER night versions (#444 phase 5): a corner of a texture painted lit carries `LIT_WINDOW` in the normal's spare
    // byte, a lamp head `LIT_LAMP` (#745)
    for (n, &lit) in world_normals.iter_mut().zip(&world_night_lit).filter(|(_, lit)| **lit != 0) {
        n[3] = lit;
    }
    let mut scene = Scene {
        world_shares,
        world_lift,
        world_normals,
        split,
        tris,
        fill: Vec::new(),
        fill_shares: Vec::new(),
        tree_shares: Vec::new(),
        grass_shares: Vec::new(),
        grass_src: Vec::new(),
        grass_cut: None,
        clouds: Vec::new(),
        covers: Vec::new(),
        water: Vec::new(),
        wet_road: Vec::new(),
        wet_src: Vec::new(),
        water_params: Vec::new(),
        water_hide: Vec::new(),
        trees: Vec::new(),
        tree_hide: Vec::new(),
        tree_sites: Vec::new(),
        tree_pack_layer: None,
        lamp_layer: None,
        cliff_layer: None,
        water_bed: Vec::new(),
        water_bed_lift: Vec::new(),
        glass_params: Vec::new(),
        glass_layer: None,
        glass_restore: Vec::new(),
        pack_glass: Vec::new(),
        grass: Vec::new(),
        grass_params: Vec::new(),
        grass_edge: None,
        lines,
        layer_clamp: layers.clamp_flags(),
        layers: layers.data,
        pack,
        look,
        sky_image,
        // CHEAT tribute to tron, REMASTER Neon grid (#320): Goldbridge's night sky, graded cyan by the dome shader
        hdri: if lean { None } else { if cheat.tron { crate::sky::load(root, TRON_SKY_TRACK) } else { crate::sky::load_for(root, track, cheat.weather) } },
        tron: cheat.tron,
        world_halos,
        lamps,
        fill_lamps: FillLamps::default(),
        hide_boxes: Vec::new(),
        fill_hide: Vec::new(),
        hide_bake: HashMap::new(),
        beacons: Vec::new(),
        fx,
        car_halos,
        remaster_car_halos,
        point_lights: if lean { PointLights::default() } else { PointLights::new(&world, look.light_intensity) },
        emitters: crate::emitters::Emitters::default(),
        view_distance: fv(&trk, "ViewDistance").and_then(|v| v.first().copied()).unwrap_or(180.0),
        start_pos,
        start_dir,
        cars,
        remaster_cars,
        wheel_discs,
        remaster_drop,
        car_lods,
        wheel_blur,
        wheel_hubs,
        wheel_half_width,
        tyre_layer,
        props,
        prop_halos,
        prop_lamps,
        world_objects,
        world_tri_texture,
        world_textures: world.texnames.clone(),
        world_textures_sorted: sorted_names(&world.texnames),
        // (#756: a borrowed mesh is named by its folder too, which keeps it out of the World Editor's objects)
        prop_names: prop_list.meshes.iter().map(|m| if m.extra { format!("{}/{}", m.base, m.name) } else { m.name.clone() }).chain(["first", "second", "third"].map(String::from)).chain(rig_names).collect(),
        prop_extra: prop_list.meshes.iter().map(|m| m.extra).collect(),
        prop_swap,
        car_names,
        car_colours,
        car_models,
        object_scale,
        stats,
    };
    if let Some(h) = &scene.hdri {
        let sd = scene.look.sun_dir;
        scene.stats.push_str(&format!(
            "; sky HDRI {}x{}, its sun az {:.0} el {:.0} deg, the track's sun az {:.0} el {:.0} deg",
            h.width,
            h.height,
            h.sun_azimuth.to_degrees(),
            h.sun_elevation.to_degrees(),
            sd[0].atan2(-sd[2]).to_degrees(),
            sd[1].clamp(-1.0, 1.0).asin().to_degrees()
        ));
    }
    if lean {
        let ms = |from: std::time::Instant, to: std::time::Instant| (to - from).as_secs_f32() * 1000.0;
        let t_end = std::time::Instant::now();
        log::debug!(
            target: "render",
            "scene load ({}, {} cars): world {:.0} ms, car meshes and textures {:.0} ms, generated bodies {:.0} ms, rest {:.0} ms, total {:.0} ms",
            if holo { "hologram" } else if only.is_some() { "menu cars, selected car first" } else { "menu cars" },
            car_ids.len(),
            ms(t_start, t_cars),
            ms(t_cars, t_bodies),
            ms(t_bodies, t_rest),
            ms(t_rest, t_end),
            ms(t_start, t_end)
        );
    }
    if holo {
        scene.stats.push_str("; hologram scene");
        return Ok(scene);
    }
    if matches!(parts, Parts::Cars(_)) {
        // the sky image only gave `look` its darkness and horizon band
        scene.sky_image = None;
        scene.stats.push_str("; menu garage scene (cars only)");
        return Ok(scene);
    }
    Progress::report(progress, Stage::Remaster, 0.0)?;
    // REMASTER RT emissive lights (#842): the lit surfaces, while the self-lit corners are known (the grid is finished by
    // `set_hide` below)
    scene.emitters = crate::emitters::build(&scene, &world_selflit);
    log::info!(target: "render", "track {track}: emitters built in {:.0} ms", scene.emitters.build_ms);
    // REMASTER lighthouse beacons (#676)
    let halo = scene.fx.halo.map(|l| (l as f32, scene.layers.get(l).map_or([1.0; 3], |px| dominant(px))));
    scene.beacons = beacons(track, &scene.world_objects, halo);
    if !scene.beacons.is_empty() {
        scene.stats.push_str(&format!("; {} lighthouse beacon(s)", scene.beacons.len()));
    }
    let fill = procgen::fill::load(root, track);
    if !fill.water.is_empty() {
        let w = procgen::water::build(&fill.water, &scene);
        scene.stats.push_str(&format!("; water {} bodies, {} tris, bed {} tris", w.params.len(), w.verts.len() / 3, w.bed.len() / 3));
        (scene.water, scene.water_params, scene.water_hide, scene.water_bed, scene.water_bed_lift) = (w.verts, w.params, w.hide, w.bed, w.bed_lift);
    }
    Progress::report(progress, Stage::Remaster, 0.4)?;
    // REMASTER (#390): the tree pack's textures, on every track, so the fill and the World Editor can place
    // models anywhere (layers are uploaded once; Classic never samples them)
    let pack_layers = procgen::trees::pack_layers();
    if !pack_layers.is_empty() && scene.layers.len() + pack_layers.len() <= MAX_LAYERS {
        scene.tree_pack_layer = Some(scene.layers.len());
        scene.layers.extend(pack_layers);
    }
    // REMASTER glass curtain walls (#626): the pane atlas on every track, after the tree pack so no other layer moves, so
    // the World Editor can paint glass anywhere (phase 2) [design choice]; the styles' faces tagged (Classic ignores the
    // tag: `vs_main` reads no env above 10.5 on a textured face)
    match glass_atlas().filter(|a| scene.layers.len() + a.len() <= MAX_LAYERS) {
        Some(a) => {
            scene.glass_layer = Some(scene.layers.len());
            scene.layers.extend(a);
            // REMASTER frameless glass (#694): the motortex textures after the `.fill` styles
            scene.pack_glass = texpack::glass(root, track);
            let styles = procgen::glass::with_pack(&fill.glass, &scene.pack_glass);
            if !styles.is_empty() {
                let (params, n) = procgen::glass::tag(&styles, &mut scene);
                scene.stats.push_str(&format!("; glass {} styles, {n} tris", params.len()));
                scene.glass_params = params;
            }
        }
        None => log::warn!(target: "render", "glass: the pane atlas does not load or the layers are full"),
    }
    // REMASTER street lamp model (#686): its colour layer on every track, after the glass atlas so no other layer moves,
    // so the World Editor can plant lamps anywhere; its emissive map is that layer's night glow (#663), the lit panel
    add_lamp_layer(&mut scene);
    // REMASTER cliff material (#725): the rock's and the gravel's base layers on every track, after the lamp's so no other
    // layer moves, so the World Editor can draw cliffs anywhere [design choice]; their names join the editor's list
    match fill_base().filter(|a| scene.layers.len() + a.len() <= MAX_LAYERS) {
        Some(a) => {
            scene.cliff_layer = Some(scene.layers.len());
            scene.layers.extend(a);
            for name in FILL_MATERIALS {
                if !scene.world_textures_sorted.iter().any(|n| n.split('.').next().is_some_and(|s| s.eq_ignore_ascii_case(name))) {
                    scene.world_textures_sorted.push(name.to_string());
                }
            }
            scene.world_textures_sorted = sorted_names(&scene.world_textures_sorted);
        }
        None => log::warn!(target: "render", "cliff material: the base layers do not load or the layers are full"),
    }
    // REMASTER tree models (#389): the cards of the world's trees (before the fill: its models match them)
    let swap = procgen::trees::find(&scene.tris, &scene.world_shares, &scene.world_lift, &scene.world_objects, &scene.world_tri_texture, &scene.world_textures);
    scene.tree_sites = swap.sites.clone();
    scene.clouds = procgen::fill::clouds(&fill);
    scene.covers = procgen::fill::covers_where(&fill, &|_| true);
    if !scene.covers.is_empty() {
        scene.stats.push_str(&format!("; {} cover boxes", scene.covers.len()));
    }
    // REMASTER planted lamp posts (#673)
    let lamps = procgen::fill::lamps(&fill);
    if !lamps.is_empty() {
        scene.fill_lamps = scene.fill_lamps(&lamps);
        scene.stats.push_str(&format!("; {} lamp posts", lamps.len()));
    }
    if !scene.clouds.is_empty() {
        scene.stats.push_str(&format!("; {} clouds", scene.clouds.len()));
    }
    // REMASTER tree models (#389): the models in place of the cards
    if let (false, Some(first)) = (swap.sites.is_empty(), scene.tree_pack_layer) {
        let m = procgen::trees::mesh(&swap.sites, &scene.look, &scene.layers, first);
        if m.verts.is_empty() {
            scene.stats.push_str(&format!("; {} tree cards kept (no models)", swap.sites.len()));
        } else {
            scene.stats.push_str(&format!("; trees {} as models ({} tris)", swap.sites.len(), m.verts.len() / 3));
            (scene.trees, scene.tree_shares, scene.tree_hide) = (m.verts, m.shares, swap.hide);
        }
    } else if !swap.sites.is_empty() {
        scene.stats.push_str(&format!("; {} tree cards kept (no models)", swap.sites.len()));
    }
    // REMASTER hide boxes (#687 phase 2): the world triangles they hide (stamps still copy them: `hidden_by_remaster`)
    scene.set_hide(procgen::fill::hides_where(&fill, &|_| true));
    if !scene.hide_boxes.is_empty() {
        scene.stats.push_str(&format!("; {} hide boxes ({} tris)", scene.hide_boxes.len(), scene.fill_hide.iter().filter(|&&h| h).count()));
    }
    if !scene.emitters.patches.is_empty() {
        scene.stats.push_str(&format!("; {}", scene.emitters.summary()));
    }
    // after the tree models: a fill's stamps (#466) leave out the cards they replace (`tree_hide`)
    if !fill.pieces.is_empty() {
        (scene.fill, scene.fill_shares) = procgen::fill::mesh(&fill, &scene);
        scene.stats.push_str(&format!("; world fill {}, {} tris", crate::world_edit::pieces_text(fill.pieces.len()), scene.fill.len() / 3));
    }
    // REMASTER grass: the fill's bodies, else the built-in rule (`Grass none` turns it off);
    // after the fill so its ground pieces can join
    Progress::report(progress, Stage::Remaster, 0.7)?;
    let grass_bodies = procgen::grass::track_bodies(&fill, &scene.world_textures);
    if !grass_bodies.is_empty() {
        let m = procgen::grass::build(&grass_bodies, &scene, &scene.fill, &scene.fill_shares);
        let per: Vec<String> = m.counts.iter().map(|(n, c)| format!("{n} {c}")).collect();
        let edge = m.edge.as_ref().map_or(String::new(), |e| format!(", edge map {}x{} at {} m", e.size[0], e.size[1], e.texel));
        scene.stats.push_str(&format!("; grass {} bodies ({} tris, {} drawn{edge})", m.params.len(), per.join(", "), m.verts.len() / 3));
        scene.grass_cut = m.cut(&scene);
        (scene.grass, scene.grass_shares, scene.grass_src, scene.grass_params, scene.grass_edge) = (m.verts, m.shares, m.src, m.params, m.edge);
    }
    Ok(scene)
}

/// CustomCarColours (`0x47b9c4`, called once per car at race load `0x45f36e`) [O]: Gouraud
/// polygons (types 8, 9) with flags & 0x60 whose face RGB equals the car file's ColourK get
/// CarColourK. The three tests run in order on the updated colour, as in the original. The
/// original walks the body object chain (+0xd4); the wheels are not painted [I].
pub fn repaint(m: &mut myo::Mesh, from: [[u8; 3]; 3], to: [[u8; 3]; 3]) {
    for p in m.polygons.iter_mut().filter(|p| matches!(p.ty, 8 | 9) && p.flags & 0x60 != 0) {
        for (f, t) in from.iter().zip(&to) {
            if p.rgba[0][..3] == f[..] {
                p.rgba[0][..3].copy_from_slice(t);
            }
        }
    }
}

/// REMASTER (#136, #351): per polygon, the finish of the zone of `to` whose colour `repaint` gives it: the zone of the
/// last of its in-order tests that matched (Gloss for a face outside every zone).
fn finish_faces(m: &myo::Mesh, from: [[u8; 3]; 3], to: CarPaint) -> Vec<Finish> {
    m.polygons
        .iter()
        .map(|p| {
            if !matches!(p.ty, 8 | 9) || p.flags & 0x60 == 0 {
                return Finish::Gloss;
            }
            let mut rgb = [p.rgba[0][0], p.rgba[0][1], p.rgba[0][2]];
            let mut zone = None;
            for (k, (f, t)) in from.iter().zip(&to.colours).enumerate() {
                if rgb == *f {
                    (rgb, zone) = (*t, Some(k));
                }
            }
            zone.map_or(Finish::Gloss, |k| to.finish[k])
        })
        .collect()
}

/// The paint zones `repaint` finds on a body: whether any face it tests has the colour ColourK.
fn zones_of(m: &myo::Mesh, own: [[u8; 3]; 3]) -> [bool; 3] {
    let faces: Vec<&[u8]> = m.polygons.iter().filter(|p| matches!(p.ty, 8 | 9) && p.flags & 0x60 != 0).map(|p| &p.rgba[0][..3]).collect();
    own.map(|c| faces.iter().any(|f| *f == c))
}

/// The paint zones car `id` has (08-missing-features 8.5 [O]: on the shipped cars only the Kobra X3,
/// Adder Mk2 and ASC II have a third); all three when the body cannot be read.
pub fn paint_zones(root: &Path, id: u32) -> [bool; 3] {
    body_myo(root, id).map_or([true; 3], |(m, c)| zones_of(&m, own_colours(&c)))
}

/// The bounding sphere of car `id`'s body (the MYO header's centre, in mesh space, and radius; m),
/// to frame the car in a menu preview; a 2.4 m sphere round the origin when the body cannot be read.
pub fn body_sphere(root: &Path, id: u32) -> ([f32; 3], f32) {
    body_myo(root, id).map_or(([0.0, 0.7, 0.0], 2.4), |(m, _)| (to_view(m.center), m.radius))
}

/// REMASTER menu car preview: the body's footprint on the ground plane, view space: (centre x, centre z, half
/// extent x, half extent z) of its vertices' box (the Car screen's floor and contact shadow).
pub fn body_footprint(root: &Path, id: u32) -> [f32; 4] {
    let Ok((m, _)) = body_myo(root, id) else { return [0.0, 0.0, 1.0, 2.2] };
    let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
    for v in &m.vertices {
        let q = to_view(*v);
        for (k, a) in [q[0], q[2]].into_iter().enumerate() {
            lo[k] = lo[k].min(a);
            hi[k] = hi[k].max(a);
        }
    }
    if lo[0] > hi[0] {
        return [0.0, 0.0, 1.0, 2.2];
    }
    [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5, (hi[0] - lo[0]) * 0.5, (hi[1] - lo[1]) * 0.5]
}

/// Car `id`'s body (`{FileName}0.MYO`) and its car file.
fn body_myo(root: &Path, id: u32) -> Res<(myo::Mesh, Config)> {
    let c = config(root, &format!("Game/car{id:02}.car"))?;
    let m = myo::parse(&read(root, &format!("{}0.MYO", s(&c, "FileName")?))?).map_err(|e| e.to_string())?;
    Ok((m, c))
}

/// The car file's Colour1..3 of car `id` (the stock paint), as `own_colours`; black when the file is missing.
pub fn car_colours(root: &Path, id: u32) -> [[u8; 3]; 3] {
    config(root, &format!("Game/car{id:02}.car")).map_or([[0; 3]; 3], |c| own_colours(&c))
}

/// The car file's Colour1..3: the face colours CustomCarColours replaces.
fn own_colours(c: &Config) -> [[u8; 3]; 3] {
    ["Colour1", "Colour2", "Colour3"].map(|k| match fv(c, k) {
        Some(v) if v.len() >= 3 => [v[0] as u8, v[1] as u8, v[2] as u8],
        _ => [0; 3],
    })
}

/// Meshes per car: body + 4 wheels.
pub const CAR_MESHES: usize = 5;
/// The wheel objects sit at PhyWheel x times this (0x40cb59, 0x4cf3a3 = 1.25).
pub const WHEEL_X_SCALE: f32 = 1.25;

/// Body LOD0 and its 4 wheels (FL, FR, BR, BL) in car-local view space; wheel meshes are
/// left centred on their own origin. Returns the meshes, the REMASTER generated ones in the
/// same order (empty: none), the wheel hubs and radius, and the REMASTER wheel fit (`WheelFit`).
///
/// Rest placement for static display (the garage): the game's wheel position
/// (0x40cb46: PhyWheel x * 1.25, y and z from PhyWheel, plus suspension travel) with the hub
/// at the wheel radius above the model's ground plane. In races `drive::Session` places the
/// wheels from the live suspension.
/// meshes, generated meshes, (hubs, radius, half-widths), stats name, body job, CLASSIC body LODs, wheel fit,
/// REMASTER spoke blur discs of the generated wheels (FL, FR, BR, BL; empty: none, #77 phase 2)
type CarMeshes = (Vec<Vec<Vertex>>, Vec<Vec<Vertex>>, ([Vec3; 4], f32, [f32; 4]), String, Option<BodyJob>, [Vec<Vertex>; 3], WheelFit, [Vec<Vertex>; 4]);

/// REMASTER (#530): how the generated wheels fit inside the original ones. [O] Every original wheel
/// (`*_V?/H?_OBJ0.MYO`, all 14 cars) is an octagon, its corners at 0°, 45°, ... (radius 0.3535 m, the
/// ASC II's 0.332 m), and `wheel_size` takes the corner radius; a round wheel that big bulges past the
/// flat edges. [design choice] The generated wheel shrinks to the octagon's inscribed radius
/// (`procgen::fit_wheel`), and the Remaster car is drawn lower by the gap so the tyres stay on the road
/// (`Scene::remaster_drop`); hubs, radius and physics stay the original's.
#[derive(Clone, Copy, Debug)]
pub struct WheelFit {
    /// per wheel (FL, FR, BR, BL): inscribed / corner radius (1: no wheel)
    pub k: [f32; 4],
    /// the four wheels' corner minus inscribed radius, averaged, m. [design choice] The mean: on the
    /// cars with an off-axle octagon one wheel's gap is 7 mm bigger (its original floats above the
    /// road), so the smallest would leave the other three hovering; this way none is off by more than
    /// about 7 mm
    pub drop: f32,
}

impl Scene {
    /// REMASTER rain (#201): the race on `track` is `w`. A wet race takes the track's rain look (`weather::load`), a dry
    /// one none: the scene as loaded. Call it before the scene goes to the GPU (`Gpu::load` copies the look). The sky photo
    /// follows the weather (#639, `sky::pick`; `Gpu::set_weather` takes it up after the load). A wet race also picks the wet road out of the world (`procgen::road`, phase 2) from `world`'s paved faces (none without a world).
    pub fn set_weather(&mut self, root: &Path, track: u32, w: motor_sim::Weather, world: Option<&motor_sim::world::World>) {
        self.look.weather = crate::weather::look(root, track, w);
        // REMASTER rain sky (#639): the weather's photo (`sky::pick`), decoded only when it is another file (the Tron
        // grid keeps Goldbridge's)
        if let Some(p) = crate::sky::pick(root, track, w).filter(|_| !self.tron) {
            if !self.hdri.as_mut().is_some_and(|h| h.retune(&p)) {
                self.hdri = crate::sky::load_pick(&p).or_else(|| crate::sky::load(root, track));
            }
        }
        (self.wet_road, self.wet_src) = if let Some(world) = world.filter(|_| w.wet()) { Self::wet_road_of(&self.tris, world) } else { Default::default() };
    }

    /// REMASTER rain: the wet road of this scene whatever its weather is now, kept by the game (which frees the scene
    /// after the upload) so `makeitrain` can wet a dry race later (`Gpu::set_weather_parts`).
    pub fn wet_kit(&self, world: &motor_sim::world::World) -> WetKit {
        let (road, src) = Self::wet_road_of(&self.tris, world);
        WetKit { cut: procgen::road::cut(&road, &src, |t| self.fill_hide.get(t).copied().unwrap_or(false)), road }
    }

    /// The wet race's `WetKit` as this scene holds it (`wet_road`, `wet_cut`).
    pub fn wet_kit_now(&self) -> WetKit {
        WetKit { road: self.wet_road.clone(), cut: self.wet_cut() }
    }

    /// REMASTER hide boxes (#699): the wet road without the copies of what `fill_hide` hides, drawn with the world fill;
    /// None when it hides none of them (the whole `wet_road` is drawn).
    pub fn wet_cut(&self) -> Option<Vec<Vertex>> {
        procgen::road::cut(&self.wet_road, &self.wet_src, |t| self.fill_hide.get(t).copied().unwrap_or(false))
    }

    fn wet_road_of(tris: &[Vertex], world: &motor_sim::world::World) -> (Vec<Vertex>, Vec<u32>) {
        let t0 = std::time::Instant::now();
        let r = procgen::road::wet_road_of(tris, world);
        log::debug!(target: "render", "wet road: {} of {} world triangles in {:.1} ms", r.0.len() / 3, tris.len() / 3, t0.elapsed().as_secs_f32() * 1000.0);
        r
    }

    /// DEBUG: the highest world-mesh surface under view-space (x, z) that is not above `y_top` (a brute-force
    /// scan of `tris`, for checks and `--dump`, not for a frame).
    pub fn ground_y(&self, x: f32, z: f32, y_top: f32) -> Option<f32> {
        let p = Vec2::new(x, z);
        let mut best: Option<f32> = None;
        for t in self.tris.as_chunks::<3>().0 {
            let [a, b, c] = [0, 1, 2].map(|i| Vec3::from(t[i].pos));
            let (a2, b2, c2) = (Vec2::new(a.x, a.z), Vec2::new(b.x, b.z), Vec2::new(c.x, c.z));
            let d = (b2 - a2).perp_dot(c2 - a2);
            if d.abs() < 1e-9 {
                continue;
            }
            let (u, v) = ((p - a2).perp_dot(c2 - a2) / d, (b2 - a2).perp_dot(p - a2) / d);
            if u < 0.0 || v < 0.0 || u + v > 1.0 {
                continue;
            }
            let y = a.y + u * (b.y - a.y) + v * (c.y - a.y);
            if y <= y_top && best.is_none_or(|m| y > m) {
                best = Some(y);
            }
        }
        best
    }
}

/// The wet-road mesh (`Scene::wet_road`), kept apart from the scene.
#[derive(Clone, Default)]
pub struct WetKit {
    pub road: Vec<Vertex>,
    /// #699: the road without a hide box's hidden objects, drawn with the world fill (`Scene::wet_cut`; None: no cut)
    pub cut: Option<Vec<Vertex>>,
}

/// REMASTER (#530): a generated car's model matrix moved straight down in world space by `drop` (m at full
/// size) times the matrix's size (the car-size cheat). Shared by the renderer (`GpuScene::lowered`) and the
/// tyre check (`Session::tyre_gaps`), so what is measured is what is drawn.
pub fn remaster_lowered(m: glam::Mat4, drop: f32) -> glam::Mat4 {
    if drop > 0.0 { glam::Mat4::from_translation(Vec3::new(0.0, -drop * m.x_axis.truncate().length(), 0.0)) * m } else { m }
}

#[allow(clippy::too_many_arguments)]
fn build_car(
    root: &Path,
    car: u32,
    halos: &mut Vec<HaloInst>,
    layers: &mut Layers,
    lib: &TexLib,
    scale: [f32; 3],
    paint: Option<CarPaint>,
    tron: bool,
) -> Res<CarMeshes> {
    let c = config(root, &format!("Game/car{car:02}.car"))?;
    let body = s(&c, "FileName")?;
    let halo_tex = layers.halo_list(root, &c);
    let mut body_mesh = myo::parse(&read(root, &format!("{body}0.MYO"))?).map_err(|e| format!("{body}: {e}"))?;
    // REMASTER: the part tags the generator keys on are the original face colours, before
    // CustomCarColours repaints them (the Titan's trim, Colour2, is what its intakes and carbon
    // bumper are cut from)
    let tags: Vec<[u8; 3]> = body_mesh.polygons.iter().map(|p| [p.rgba[0][0], p.rgba[0][1], p.rgba[0][2]]).collect();
    // REMASTER (#136, #351): the finish of each painted face, found before the repaint
    let finish = |m: &myo::Mesh| paint.map_or(Vec::new(), |p| finish_faces(m, own_colours(&c), p));
    let body_finish = finish(&body_mesh);
    if let Some(to) = paint {
        repaint(&mut body_mesh, own_colours(&c), to.colours);
    }
    *halos = halo_insts(&body_mesh.halos, &halo_tex);
    // `finish`: per polygon, its paint finish (empty: all gloss)
    let emit_mesh = |m: &myo::Mesh, finish: &[Finish], layers: &mut Layers| -> Vec<Vertex> {
        let mut tris = Vec::new();
        let shade = Shade { scale, normals: Some((&m.vnormals, &m.planes)), tron };
        for (i, p) in m.polygons.iter().enumerate() {
            let tex = m.texture(p).map(|(n, _)| (n, &mut *layers, lib));
            let start = tris.len();
            emit(&mut tris, p, &m.vertices, &m.planes, &m.uvbytes, tex, &to_view, &shade);
            if let Some(tag) = finish.get(i).and_then(|f| f.tag()) {
                tris[start..].iter_mut().for_each(|v| v.env = tag);
            }
        }
        tris
    };
    let mut meshes = vec![emit_mesh(&body_mesh, &body_finish, layers)];
    // REMASTER: the body refined from the MYO cage (09-remaster 9.22), after the repaint; built
    // once the wheel hubs are known (the arches are rounded round them)
    let mut generated = vec![Vec::new()];
    let mut hubs = [Vec3::ZERO; 4];
    let mut half_widths = [0.15; 4];
    let mut radius = 0.35;
    let mut fit = WheelFit { k: [1.0; 4], drop: 0.0 };
    let mut discs: [Vec<Vertex>; 4] = Default::default();
    let mut gaps = Vec::new();
    // the ground at rest, above the model origin: the wheels hang from the physics origin
    // (`MODEL_OFFSET` below the model's), so the tyres stand this far up the model's y
    let ground_y = motor_sim::car::CarParams::from_config(&c).map(|p| p.rest_ground(motor_sim::world::GRAVITY.get()) - motor_sim::car::MODEL_OFFSET.get()).unwrap_or(0.0);
    let wheel_keys = ["PhyWheelFL", "PhyWheelFR", "PhyWheelBR", "PhyWheelBL"];
    for (i, key) in wheel_keys.iter().enumerate() {
        let (Some(m), Some(p)) = (wheel_myo(root, &c, i), fv(&c, key).filter(|p| p.len() >= 3)) else {
            meshes.push(Vec::new());
            generated.push(Vec::new());
            continue;
        };
        let (r, half_w) = wheel_size(&m);
        fit.k[i] = wheel_inradius(&m) / r.max(1e-6);
        gaps.push(r * (1.0 - fit.k[i]));
        radius = r;
        half_widths[i] = half_w;
        hubs[i] = Vec3::from(to_view([p[0] * WHEEL_X_SCALE, r + ground_y, p[2]]));
        meshes.push(emit_mesh(&m, &[], layers));
        // REMASTER: the generated wheel at the measured size, with this wheel's alloy
        let (face, side) = wheel_face(&m, layers, lib, scale, i);
        let tyre = layers.tyre();
        // REMASTER: a rim file from `rimshop` (<install>/remaster/rims/carNN.rim) or the built-in
        let rim = procgen::rimfile::load(root, car).zip(face).map(|(style, f)| {
            let px = &layers.data[f.layer as usize];
            let shape = layers.shape_texels(lib, f.layer as usize);
            let look = procgen::analyse(r, &|y, z| texel(shape.as_deref().unwrap_or(px), f.fit, y, z), &|y, z| texel(px, f.fit, y, z), Some(style.spokes));
            procgen::Rim { style, look }
        });
        let spec = procgen::WheelSpec { radius: r, half_width: half_w, side, face, rim, scale, tyre };
        let wheel = procgen::wheel(&spec);
        // REMASTER (#77 phase 2): the spoke rim's blur disc
        discs[i] = procgen::rimblur::blur_disc(&spec, &wheel);
        generated.push(wheel);
    }
    // REMASTER: the body recipe's job; `load_parts` builds the cars' bodies side by side (`run_bodies`)
    // CLASSIC detail levels OBJ1, OBJ2 (0x40b888): painted like OBJ0 (the original's painter walks the
    // chain, 0x47b9c4); halos come from OBJ0, the records are identical on all four levels [O]
    let lods = [1, 2, 3].map(|i| {
        let mut m = read(root, &format!("{body}{i}.MYO")).ok().and_then(|b| myo::parse(&b).ok())?;
        let lod_finish = finish(&m);
        if let Some(to) = paint {
            repaint(&mut m, own_colours(&c), to.colours);
        }
        Some(emit_mesh(&m, &lod_finish, layers))
    });
    let lods = lods.map(Option::unwrap_or_default);
    fit.drop = (gaps.iter().sum::<f32>() / gaps.len().max(1) as f32).max(0.0);
    // REMASTER (#533): the arches are cut round the drawn tyre, the fitted wheel's mean radius (the
    // same mean as the drop, so the gap over the tyre stays the recipe's `arch_clearance`)
    let tyre = radius - fit.drop;
    let job = procgen::bodyfile::load(root, car).map(|st| BodyJob::prepare(&body_mesh, &tags, &body_finish, st, procgen::bodyfix::load(root, car), &hubs, (radius, tyre), layers, lib, scale));
    let name = format!("car{car:02} '{}'", c.get("CarName").map(|e| e.values.join(" ")).unwrap_or_default());
    Ok((meshes, generated, (hubs, radius, half_widths), name, job, lods, fit, discs))
}

/// REMASTER (#478) what a car's model file gives: its body, the wheels it has, its lamps' halos.
struct ImportedCar {
    body: Vec<Vertex>,
    /// FL, FR, BR, BL centred on their hubs as `build_car`'s; None: the generated wheel stays
    wheels: [Option<Vec<Vertex>>; 4],
    /// for `Scene::remaster_car_halos` (empty: the original's)
    halos: Vec<HaloInst>,
    /// for the stats line: `, hub error 0.4 mm` and the warnings
    note: String,
}

/// REMASTER (#478): what loading a car's model file found, for motorview's Model file section and
/// `--check-model`. Made whenever the file exists, also when `carmodel::source` leaves it unused.
#[derive(Clone, Debug, Default)]
pub struct ModelCheck {
    pub path: PathBuf,
    /// the file did not load or fit (the recipe takes over); everything below is then empty
    pub error: Option<String>,
    pub body_tris: usize,
    pub wheel_tris: usize,
    /// model units to metres
    pub scale: f32,
    /// the largest miss of a wheel node from its hub, mm; None: fitted to the original body's box
    pub hub_err_mm: Option<f32>,
    /// FL, FR, BR, BL: the file has a wheel mesh there
    pub wheels_from_file: [bool; 4],
    /// lamp spots found (`carmodel::lamps`)
    pub lamps: usize,
    /// material names no rule knows (not `rubber` or `trim_*`, which the contract names): they keep their base colour
    pub plain_materials: Vec<String>,
    /// the fit's, the wheels', the loader's and the lamps' warnings, and the triangle budget's
    pub warnings: Vec<String>,
}

impl ModelCheck {
    /// One fact per line, for `--check-model`.
    pub fn lines(&self) -> Vec<String> {
        let mut out = vec![format!("file: {}", self.path.display())];
        if let Some(e) = &self.error {
            out.push(format!("error: {e}"));
            return out;
        }
        out.push(format!("triangles: body {}, wheels {}", self.body_tris, self.wheel_tris));
        out.push(format!("scale: {:.5} (model units to metres)", self.scale));
        out.push(match self.hub_err_mm {
            Some(e) => format!("fit: wheel nodes, hub error {e:.1} mm"),
            None => "fit: the original body's box (no usable wheel nodes)".into(),
        });
        let have: Vec<&str> = self.wheels_from_file.iter().zip(procgen::carmodel::WHEEL_NODES).filter(|(h, _)| **h).map(|(_, n)| &n["wheel_".len()..]).collect();
        out.push(format!("wheels from the file: {}", if have.is_empty() { "none (generated ones)".to_string() } else { have.join(" ") }));
        out.push(format!("lamps: {}", self.lamps));
        if !self.plain_materials.is_empty() {
            out.push(format!("plain materials (base colour only): {}", self.plain_materials.join(", ")));
        }
        out.extend(self.warnings.iter().map(|w| format!("warning: {w}")));
        out
    }
}

/// REMASTER (#478): car `car` from its model (`procgen::carmodel::origin`: a file or the built-in one), fitted to the wheel hubs of
/// `wheels` (`build_car`'s hubs, radius, half-widths; else to `body`, the original OBJ0 mesh's box),
/// painted in `livery`, its lamps' halos made from the car's own `halos`.
/// - no model: (None, None)
/// - it does not load (reported; the recipe takes over): (None, the check with its error)
/// - `carmodel::source` is not Imported: (None, the check): the file is read for the check only
/// - else: (the car, the check)
#[allow(clippy::too_many_arguments)]
fn imported_car(root: &Path, car: u32, body: &[Vertex], wheels: ([Vec3; 4], f32, [f32; 4]), livery: CarPaint, halos: &[HaloInst], layers: &mut Layers, scale: [f32; 3]) -> (Option<ImportedCar>, Option<ModelCheck>) {
    use procgen::carmodel;
    let (hubs, radius, half_widths) = wheels;
    let Some(origin) = carmodel::origin(root, car) else { return (None, None) };
    let path = origin.label(car);
    let failed = |e: String| {
        log::warn!(target: "data", "{}: {e}", path.display());
        (None, Some(ModelCheck { path: path.clone(), error: Some(e), ..Default::default() }))
    };
    let model = match origin.load() {
        Ok(m) => m,
        Err(e) => return failed(e),
    };
    let body_box = body.iter().map(|v| Vec3::from(v.pos)).fold(None, |b: Option<(Vec3, Vec3)>, p| Some(b.map_or((p, p), |(lo, hi)| (lo.min(p), hi.max(p)))));
    let fit = match carmodel::fit(&model, &hubs, body_box) {
        Ok(f) => f,
        Err(e) => return failed(e),
    };
    let use_it = carmodel::source() == carmodel::CarSource::Imported;
    let paint = carmodel::Paint { colours: livery.colours.map(|c| rgba_obj([c[0], c[1], c[2], 255], scale)), env: livery.finish.map(|f| f.tag().unwrap_or(1.0)) };
    // not used: the layers stay as without the file
    let layer_of: Vec<Option<f32>> = if use_it { model.images.iter().enumerate().map(|(i, m)| layers.image(format!("glb:car{car:02}:{i}"), m)).collect() } else { Vec::new() };
    let layer = |i: usize| layer_of.get(i).copied().flatten();
    let verts = carmodel::vertices(&model, &fit, &paint, scale, &layer);
    let mut warnings = fit.warnings.clone();
    // a corner the car has no wheel at keeps nothing
    let wheels: [Option<Vec<Vertex>>; 4] = std::array::from_fn(|i| {
        let sim = carmodel::SimWheel { radius, half_width: half_widths[i] };
        let (v, w) = carmodel::wheel(&model, &fit, i, sim, &paint, scale, &layer).filter(|_| hubs[i] != Vec3::ZERO)?;
        warnings.extend(w);
        Some(v)
    });
    let spots = carmodel::lamps(&model, &fit);
    let (halos, lamp_notes) = imported_halos(&spots, halos);
    let mut note = fit.hub_err.map_or_else(|| ", fitted to the original body's box".to_string(), |e| format!(", hub error {:.1} mm", e * 1000.0));
    warnings.extend(model.notes.iter().chain(&lamp_notes).cloned());
    for w in &warnings {
        log::warn!(target: "data", "{}: {w}", path.display());
        note += &format!(", {w}");
    }
    let wheel_tris: usize = wheels.iter().flatten().map(|w| w.len() / 3).sum();
    let body_tris = verts.len() / 3;
    let mut check_warnings = warnings;
    if body_tris + wheel_tris > carmodel::CAR_TRI_BUDGET {
        check_warnings.push(format!("over the {} triangle budget", carmodel::CAR_TRI_BUDGET));
    }
    let check = ModelCheck {
        path: path.clone(),
        error: None,
        body_tris,
        wheel_tris,
        scale: fit.scale,
        hub_err_mm: fit.hub_err.map(|e| e * 1000.0),
        wheels_from_file: std::array::from_fn(|i| wheels[i].is_some()),
        lamps: spots.len(),
        plain_materials: model.plain_materials.iter().filter(|n| !carmodel::expected_plain(n)).cloned().collect(),
        warnings: check_warnings,
    };
    if !use_it {
        return (None, Some(check));
    }
    log::info!(target: "data", "car{car:02}: model from {}", path.display());
    (Some(ImportedCar { body: verts, wheels, halos, note }), Some(check))
}

/// REMASTER (#478): the halos of an imported car: per group (front, rear: view z of the middle, as the
/// renderer splits them), one at each of its lamps when the file has some, else the car's own. A lamp's
/// halo is the nearest own halo of its group, moved onto the lamp's centre and laid along x (keeps its
/// texture, colour and length, so it looks as before) [design choice]. Empty when no lamp moved one.
fn imported_halos(lamps: &[procgen::carmodel::LampSpot], own: &[HaloInst]) -> (Vec<HaloInst>, Vec<String>) {
    use procgen::carmodel::Lamp;
    let mid = |h: &HaloInst| (h.p0 + h.p1) * 0.5;
    let (mut out, mut notes, mut any) = (Vec::new(), Vec::new(), false);
    for (rear, name) in [(false, "front"), (true, "rear")] {
        let group: Vec<&HaloInst> = own.iter().filter(|h| (mid(h).z > 0.0) == rear).collect();
        let spots: Vec<_> = lamps.iter().filter(|l| (l.kind != Lamp::Front) == rear).collect();
        let moved: Vec<HaloInst> = spots
            .iter()
            .filter_map(|l| {
                let t = group.iter().min_by(|a, b| mid(a).distance(l.centre).total_cmp(&mid(b).distance(l.centre)))?;
                let half = Vec3::X * (t.p1 - t.p0).length() * 0.5;
                Some(HaloInst { p0: l.centre - half, p1: l.centre + half, strip: HaloStrip::None, ..**t })
            })
            .collect();
        if !spots.is_empty() && moved.is_empty() {
            notes.push(format!("{name} lamps without a {name} halo of the car's to copy: the car's own stay"));
        }
        if moved.is_empty() {
            out.extend(group.into_iter().copied());
        } else {
            any = true;
            out.extend(moved);
        }
    }
    if !any {
        out.clear();
    }
    (out, notes)
}

/// Wheel `i`'s (FL, FR, BR, BL) LOD0 mesh of a car file.
fn wheel_myo(root: &Path, c: &Config, i: usize) -> Option<myo::Mesh> {
    wheel_level(root, c, i, 0)
}

/// Wheel `i`'s object at spin-blur `level` (`<prefix>0..3.MYO`, 0x40ca90).
fn wheel_level(root: &Path, c: &Config, i: usize, level: usize) -> Option<myo::Mesh> {
    let prefix = c.get(&format!("Wheel{}", i + 1)).and_then(|w| w.values.first().cloned())?;
    read(root, &format!("{prefix}{level}.MYO")).ok().and_then(|b| myo::parse(&b).ok())
}

/// A textured polygon of a wheel's `OBJ0`: its texture, the same polygon's texture in `OBJ1..3`, its
/// ZeroTransparent flag and texel UVs (the same in every level).
type BlurPoly = (String, [String; 3], bool, Vec<[u8; 2]>);

/// CLASSIC (0x40ca90): the textured polygons of wheel `i`'s blur levels. [O] `OBJ1..3` differ from `OBJ0` only in
/// the alloy's name (`1alg0.iff` -> `1alg1..3.iff`); anything else (a missing level, another polygon count or a
/// polygon textured in one level only) gives none, so that wheel does not blur.
fn wheel_blur_polys(root: &Path, c: &Config, i: usize) -> Vec<BlurPoly> {
    let (Some(m0), Some(m1), Some(m2), Some(m3)) = (wheel_level(root, c, i, 0), wheel_level(root, c, i, 1), wheel_level(root, c, i, 2), wheel_level(root, c, i, 3)) else {
        return Vec::new();
    };
    let levels = [&m1, &m2, &m3];
    if levels.iter().any(|m| m.polygons.len() != m0.polygons.len()) {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (k, p) in m0.polygons.iter().enumerate() {
        let names = levels.map(|m| m.texture(&m.polygons[k]).map(|(n, _)| n.to_string()));
        match (m0.texture(p), names) {
            (Some((n0, _)), [Some(a), Some(b), Some(c)]) => out.push((n0.to_string(), [a, b, c], p.flags & ZERO_TRANSPARENT != 0, poly_uv(p, &m0.uvbytes))),
            (None, [None, None, None]) => {}
            _ => return Vec::new(),
        }
    }
    out
}

/// CLASSIC (0x40ca90): a wheel's `[OBJ0 alloy, OBJ1, OBJ2, OBJ3]` layers from its `wheel_blur_polys`, the same
/// lookups as the drawn polygons' (#528 clamp or wrap twin). None when the wheel has no textured polygon, its
/// polygons do not agree on one swap (the renderer swaps one layer), or the array would grow past `room`.
fn blur_layers(layers: &mut Layers, lib: &TexLib, polys: &[BlurPoly], room: usize) -> Option<[f32; 4]> {
    let mut swap: Option<[usize; 4]> = None;
    for (n0, names, zt, uv) in polys {
        if layers.data.len() + names.len() > room {
            return None;
        }
        let from = layers.get(lib, n0, *zt, uv).0;
        let [a, b, c] = names.each_ref().map(|n| layers.get(lib, n, *zt, uv).0);
        let s = [from, a, b, c];
        if swap.is_some_and(|w| w != s) {
            return None;
        }
        swap = Some(s);
    }
    swap.map(|s| s.map(|l| l as f32))
}

/// A wheel mesh's radius (largest y) and tyre half-width (largest |x|).
fn wheel_size(m: &myo::Mesh) -> (f32, f32) {
    (m.vertices.iter().map(|v| v[1]).fold(0.0, f32::max), m.vertices.iter().map(|v| v[0].abs()).fold(0.0, f32::max))
}

/// REMASTER (#530): the radius of the largest circle inside a wheel mesh's outline (seen along the axle),
/// round the outline's own centre: its rim vertices (over half the largest distance from the axle) in
/// angle order, the nearest of the edges between them to the middle of their box. The original octagons:
/// the corner radius times cos 22.5°. [O] A few are a regular octagon off the axle (`addermk2_hf_obj`,
/// `kobrax4_hf_obj`: 7.4 mm up; `ascii_hf_obj`, `asciii_hf_obj`: 6.9 mm forward); round their centre they
/// get the same size as the car's other wheels.
fn wheel_inradius(m: &myo::Mesh) -> f32 {
    let yz: Vec<Vec2> = m.vertices.iter().map(|v| Vec2::new(v[1], v[2])).collect();
    let far = yz.iter().map(|p| p.length()).fold(0.0, f32::max);
    let rim: Vec<Vec2> = yz.into_iter().filter(|p| p.length() > 0.5 * far).collect();
    let (lo, hi) = rim.iter().fold((Vec2::splat(f32::MAX), Vec2::splat(f32::MIN)), |(lo, hi), p| (lo.min(*p), hi.max(*p)));
    let mut rim: Vec<Vec2> = rim.iter().map(|p| *p - (lo + hi) * 0.5).collect();
    rim.sort_by(|a, b| a.y.atan2(a.x).total_cmp(&b.y.atan2(b.x)));
    rim.dedup_by(|a, b| a.distance(*b) < 1e-4);
    if rim.len() < 3 {
        return far;
    }
    (0..rim.len())
        .map(|i| {
            let (a, b) = (rim[i], rim[(i + 1) % rim.len()]);
            let d = b - a;
            if d.length() < 1e-6 { a.length() } else { a.perp_dot(d).abs() / d.length() }
        })
        .fold(far, f32::min)
}

/// REMASTER rimshop's car preview (#337 phase 5): one car without its track's world, its four
/// wheels kept as inputs so a rim style can be fitted to them again and again (`wheels`).
pub struct ShowroomCar {
    /// the car file's CarName
    pub name: String,
    /// the original body (OBJ0), car-local view space, unpainted
    pub body: Vec<Vertex>,
    /// the generated body (`remaster/cars/carNN.body`), lowered as in a race; empty without a recipe
    pub generated: Vec<Vertex>,
    /// RGBA8, TEX x TEX per layer (`Vertex::layer` indexes it)
    pub layers: Vec<Vec<u8>>,
    /// REMASTER (#574): the wheel face layers' texels at `RIM_SHAPE_GAIN`, where the track's gain differs (layer -> texels)
    pub shape: HashMap<usize, Vec<u8>>,
    /// wheel centres at rest, as `Scene::wheel_hubs`
    pub hubs: [Vec3; 4],
    /// FL, FR, BR, BL; None where the car has no such wheel
    pub wheels: [Option<ShowroomWheel>; 4],
    /// the original body's light halos (car-local view space)
    pub halos: Vec<HaloInst>,
    /// REMASTER (#478): what loading the car's model file found (None: no file)
    pub model: Option<ModelCheck>,
}

/// What `build_car` feeds `procgen::wheel` for one wheel, less the rim style.
#[derive(Clone, Copy, Debug)]
pub struct ShowroomWheel {
    pub radius: f32,
    pub half_width: f32,
    pub side: f32,
    pub face: Option<procgen::WheelFace>,
    pub tyre: Option<f32>,
    pub scale: [f32; 3],
    /// REMASTER (#530): `WheelFit::k`, applied after `procgen::wheel`
    pub fit: f32,
}

impl ShowroomCar {
    /// The four generated wheels with `style`, each moved to its hub. As `build_car`: the spoke angle
    /// and the colours are read off the car's alloy texture; a wheel without a face gets no rim.
    pub fn wheels(&self, style: &procgen::RimStyle) -> Vec<Vertex> {
        let mut out = Vec::new();
        for (w, hub) in self.wheels.iter().zip(self.hubs) {
            let Some(w) = w else { continue };
            let rim = w.face.map(|f| {
                let px = &self.layers[f.layer as usize];
                let shape = self.shape.get(&(f.layer as usize)).unwrap_or(px);
                let look = procgen::analyse(w.radius, &|y, z| texel(shape, f.fit, y, z), &|y, z| texel(px, f.fit, y, z), Some(style.spokes));
                procgen::Rim { style: style.clone(), look }
            });
            let spec = procgen::WheelSpec { radius: w.radius, half_width: w.half_width, side: w.side, face: w.face, rim, scale: w.scale, tyre: w.tyre };
            let mut verts = procgen::wheel(&spec);
            procgen::fit_wheel(&mut verts, w.fit);
            out.extend(verts.into_iter().map(|mut v| {
                v.pos = (Vec3::from(v.pos) + hub).to_array();
                v
            }));
        }
        out
    }
}

/// The one way a car is named in motorview (#433): its number and the game's own name, `01 Kobra X3` (the number alone
/// when the file has no name). The top bar's car list shows the same.
pub fn car_label(id: u32, name: &str) -> String {
    if name.is_empty() {
        format!("{id:02}")
    } else {
        format!("{id:02} {name}")
    }
}

/// A car file's CarName ("carNN" when unreadable).
pub fn car_name(root: &Path, car: u32) -> String {
    config(root, &format!("Game/car{car:02}.car")).ok().and_then(|c| c.get("CarName").map(|e| e.values.join(" "))).unwrap_or_else(|| format!("car{car:02}"))
}

/// REMASTER rimshop's car preview (#337 phase 5): car `car` with the textures of `track`'s packs
/// (the cars' art ships in every track's packs; the game's Car screen uses track 1), its
/// ObjectBrightness and 3DAccBrightness, no world. Original textures only (no texture pack).
pub fn load_showroom(root: &Path, track: u32, car: u32) -> Res<ShowroomCar> {
    with_car_textures(root, track, |lib, layers, scale| {
        let mut halos = Vec::new();
        let (mut meshes, _, (hubs, radius, half_widths), _, job, _, fit, _) = build_car(root, car, &mut halos, layers, lib, scale, None, false)?;
        let c = config(root, &format!("Game/car{car:02}.car"))?;
        // REMASTER (#478): a model file's body wins over the recipe (rimshop edits the generated wheels: those stay)
        let (imp, model) = imported_car(root, car, &meshes[0], (hubs, radius, half_widths), CarPaint::gloss(own_colours(&c)), &halos, layers, scale);
        let generated = match imp {
            Some(imp) => imp.body,
            None => job.filter(|_| procgen::carmodel::source() != procgen::carmodel::CarSource::Original).map(|j| run_bodies(vec![j]).swap_remove(0).1).unwrap_or_default(),
        };
        let mut shape = HashMap::new();
        let wheels = std::array::from_fn(|i| {
            let m = wheel_myo(root, &c, i).filter(|_| hubs[i] != Vec3::ZERO)?;
            let (radius, half_width) = wheel_size(&m);
            // the layers are cached by name: the same indices as build_car's
            let (face, side) = wheel_face(&m, layers, lib, scale, i);
            if let Some(f) = face.filter(|f| !shape.contains_key(&(f.layer as usize))) {
                if let Some(t) = layers.shape_texels(lib, f.layer as usize) {
                    shape.insert(f.layer as usize, t);
                }
            }
            Some(ShowroomWheel { radius, half_width, side, face, tyre: layers.tyre(), scale, fit: fit.k[i] })
        });
        if layers.data.is_empty() {
            layers.data.push(checker());
        }
        Ok(ShowroomCar { name: car_name(root, car), body: std::mem::take(&mut meshes[0]), generated, layers: std::mem::take(&mut layers.data), shape, hubs, wheels, halos, model })
    })
}

/// `f` with the texture packs of `track` (the cars' art ships in every track's packs), their
/// layers and the track's ObjectBrightness: a car built without its world.
fn with_car_textures<R>(root: &Path, track: u32, f: impl FnOnce(&TexLib, &mut Layers, [f32; 3]) -> Res<R>) -> Res<R> {
    let trk = config(root, &format!("Game/Track{track}.trk"))?;
    let base = s(&trk, "BasePath")?;
    let pack_bytes: Vec<Vec<u8>> = ["tex1.pdi", "tex2.pdi"].iter().filter_map(|n| read(root, &format!("{base}/Packed/{n}")).ok()).collect();
    let lib = TexLib { packs: pack_bytes.iter().filter_map(|b| pdi::parse(b).ok()).collect() };
    let mut layers = Layers::new(root, &trk, track, false);
    let scale = trk_rgb(&trk, "ObjectBrightness", [1.0; 3]);
    f(&lib, &mut layers, scale)
}

/// REMASTER (#292): a car's generated body for the OBJ export (`procgen::bodyobj`).
pub struct BodyExport {
    /// the car file's CarName
    pub name: String,
    /// car-local view space at the MYO body's height: the recipe's ride-height `drop` is left
    /// out, so a hand fix keyed to a position survives a changed drop
    pub verts: Vec<Vertex>,
    pub parts: BodyParts,
    /// #540: the texture layers `Vertex::layer` points into, RGBA `TEX` x `TEX`
    pub layers: Vec<Vec<u8>>,
}

/// REMASTER (#292): the parts of a generated body, one per triangle.
#[derive(Default)]
pub struct BodyParts {
    /// `<class>_<r>_<g>_<b>` for the refined cage's faces (`part_name`), else the added part
    /// (`lamps`, `vents`, `splitter`, `wing`, `fins`, `exhaust`)
    pub names: Vec<String>,
    /// per triangle, an index into `names`
    pub tri: Vec<u16>,
}

impl BodyParts {
    fn id(&mut self, name: String) -> u16 {
        match self.names.iter().position(|n| *n == name) {
            Some(i) => i as u16,
            None => {
                self.names.push(name);
                (self.names.len() - 1) as u16
            }
        }
    }

    /// the next `verts / 3` triangles are part `name`
    fn add(&mut self, name: &str, verts: usize) {
        if verts > 0 {
            let i = self.id(name.to_string());
            self.tri.extend(std::iter::repeat_n(i, verts / 3));
        }
    }
}

/// REMASTER (#292): the part of a refined cage face, by what the recipe made of it, and its
/// colour tag as the recipes write it (`r,g,b` before the repaint).
fn part_name(f: &procgen::body::Face, st: &procgen::body::BodyStyle) -> String {
    let class = if f.env == procgen::CARBON_ENV {
        "carbon"
    } else if st.glass.as_ref().is_some_and(|g| g.rgb == f.rgb) {
        "glass"
    } else if f.rgb == procgen::body::RUBBER_RGB {
        "rubber"
    } else if st.mirror_glass == Some(f.rgb) {
        "mirror"
    } else if st.lamps.iter().any(|l| l.housing.rgb == f.rgb) {
        "lamp"
    } else if st.vents.iter().any(|v| v.housing.rgb == f.rgb) {
        "vent"
    } else if (0.5..2.5).contains(&f.env) {
        // the paint band of `Vertex::env` (gloss 1, pearl 1.75, metallic 2)
        "paint"
    } else {
        "trim"
    };
    format!("{class}_{}_{}_{}", f.rgb[0], f.rgb[1], f.rgb[2])
}

/// REMASTER (#292): car `car`'s generated body and its parts, built as the game builds it (the
/// recipe from `bodyfile`, live or `--cars-dir` included) with `track`'s textures, which leave
/// the shape alone. An error if the car has no recipe.
pub fn export_body(root: &Path, track: u32, car: u32) -> Res<BodyExport> {
    with_car_textures(root, track, |lib, layers, scale| {
        let (.., job, _, _, _) = build_car(root, car, &mut Vec::new(), layers, lib, scale, None, false)?;
        let mut job = job.ok_or_else(|| format!("car {car} has no body recipe (remaster/cars/car{car:02}.body)"))?;
        let (verts, _, parts) = job.run_parts(false);
        Ok(BodyExport { name: car_name(root, car), verts, parts, layers: std::mem::take(&mut layers.data) })
    })
}

/// REMASTER (09-remaster 9.22): a car's body refined from the MYO cage after the repaint, its
/// lamps, vents, splitter and exhausts, at the lowered ride height. Built once the wheel hubs are
/// known: the arches are rounded round them. `prepare` takes what needs the texture layers (in
/// the car's turn, so the layer order stays); `run` is pure geometry and takes most of a car's
/// load time, so `run_bodies` does several cars at once.
struct BodyJob {
    faces: Vec<procgen::body::Face>,
    st: procgen::body::BodyStyle,
    game_hubs: Vec<[f32; 3]>,
    /// the original wheel's radius (the arch tunnels' search)
    radius: f32,
    /// REMASTER (#533): the drawn (fitted, #530) tyre's radius, which the arches are cut round
    tyre: f32,
    carbon: Option<f32>,
    segs: Vec<procgen::lamps::HaloSeg>,
    /// the cage's halo records' ends (game space), which the lit strips refer to
    halo_src: Vec<([f32; 3], [f32; 3])>,
    /// REMASTER (#292): the car's hand fixes (`procgen::bodyfix`), applied by `run_parts` as drawn
    fixes: Vec<procgen::bodyfix::Fix>,
    /// what the fixes did at the last `run_parts` as drawn
    fixed: Option<procgen::bodyfix::Report>,
    /// #215: where the triangles of the last `run_parts` came from
    tally: Option<BodyTally>,
}

/// #215 phase 0: a generated body's triangles by origin: the refined cage's (`stats`), and the
/// parts added after it (`extras`, in build order: lamps, vents, splitter, wing, fins, exhaust)
#[derive(Clone, Debug, Default)]
struct BodyTally {
    stats: procgen::body::BodyStats,
    extras: Vec<(&'static str, usize)>,
}

impl BodyTally {
    /// `lattice 60312, plain 4410, ...` for the stats line
    fn summary(&self) -> String {
        let s = &self.stats;
        let mut t = format!("lattice {} (graded flat {}), plain faces {}, bevel strips {}, corner fans {} (smooth zones {} of these), merged away {}", s.lattice, s.graded, s.plain, s.strips, s.fans, s.zone, s.dropped);
        for (name, n) in self.extras.iter().filter(|e| e.1 > 0) {
            t += &format!(", {name} {n}");
        }
        t
    }
}

impl BodyJob {
    /// `tags`: the cage polygons' original RGBs (before CustomCarColours), which mark the parts;
    /// `finish`: per polygon, its paint finish (#136, #351; empty: all gloss).
    #[allow(clippy::too_many_arguments)]
    fn prepare(body_mesh: &myo::Mesh, tags: &[[u8; 3]], finish: &[Finish], st: procgen::body::BodyStyle, fixes: Vec<procgen::bodyfix::Fix>, hubs: &[Vec3; 4], (radius, tyre): (f32, f32), layers: &mut Layers, lib: &TexLib, scale: [f32; 3]) -> BodyJob {
        let mut faces = cage_faces(body_mesh, tags, layers, lib, scale);
        faces.iter_mut().zip(finish).for_each(|(f, fin)| {
            if let Some(tag) = fin.tag() {
                f.env = tag;
            }
        });
        procgen::body::drop_repeats(&mut faces);
        // REMASTER (#177): the generator works with the cage's mirror plane on x = 0 (`centre`,
        // [O] the Avalanche's is x +3 mm); `run` moves the result back. `halo_src` stays where it
        // was: `halos` finds the car's records by it.
        let left = |mut p: [f32; 3]| {
            p[0] -= st.centre;
            p
        };
        faces.iter_mut().for_each(|f| f.pts.iter_mut().for_each(|p| *p = left(*p)));
        let game_hubs = hubs.iter().filter(|h| **h != Vec3::ZERO).map(|h| left(to_view(h.to_array()))).collect();
        let carbon = if st.uses_carbon() { layers.carbon() } else { None };
        let segs = body_mesh.halos.iter().map(|h| procgen::lamps::HaloSeg { p0: left(h.p0), p1: left(h.p1), rgb: h.rgb }).collect();
        let halo_src = body_mesh.halos.iter().map(|h| (h.p0, h.p1)).collect();
        BodyJob { faces, st, game_hubs, radius, tyre, carbon, segs, halo_src, fixes, fixed: None, tally: None }
    }

    /// The body's triangles and the lit patterns' strips.
    fn run(&mut self) -> (Vec<Vertex>, Vec<procgen::lamps::LampStrip>) {
        let (verts, strips, _) = self.run_parts(true);
        (verts, strips)
    }

    /// `run`, and each triangle's part (#292); `as_drawn`: at the recipe's ride height and with
    /// the car's hand fixes (`procgen::bodyfix`), else at the MYO body's height and unfixed (the
    /// OBJ export: Blender's Basis is the raw shape, the add-on applies the `.fix` itself).
    fn run_parts(&mut self, as_drawn: bool) -> (Vec<Vertex>, Vec<procgen::lamps::LampStrip>, BodyParts) {
        let (faces, st, carbon) = (&mut self.faces, &self.st, self.carbon);
        procgen::cuts::mirror_copies(faces, &st.mirror_copies);
        // the slices before the pushes: a face cut first and moved then bends only at the cut (the
        // ASC's tail: the red corners' inner strips become the side walls of the set-back centre)
        procgen::cuts::slice(faces, &st.slices);
        procgen::cuts::push(faces, &st.pushes);
        if let Some(rgb) = st.mirror_glass {
            faces.iter_mut().filter(|f| f.rgb == rgb).for_each(|f| f.env = procgen::METAL_ENV);
        }
        procgen::body::round_arches(faces, &self.game_hubs, self.radius, self.tyre, st);
        // REMASTER (#174 phase 4): before the curved zones, which leave its faces alone (they
        // carry their own `smooth_deg`), and with the deck still flat under the struts. After
        // the arches (#177 phase 3): [O] the Avalanche's wing sits 8-11 cm over its deck, its
        // loft's undersides 0.63 m from the rear hubs and facing them, and its 244 faces
        // outnumbered the arch tunnel's 6 black ones, so the arch took the wing for its tunnel
        // and stayed angular.
        procgen::aero::foils(faces, &st.foils);
        // REMASTER (#388): after the arches (the channel stays inside the tunnels' walls), before
        // the curved zones, which then round the cut rear bumper like the rest of it
        procgen::diffuser::diffusers(faces, &st.diffusers);
        procgen::smooth::smooth(faces, &self.game_hubs, self.tyre, st);
        // after the arches: the plates' undersides over a wheel would pass for arch ceilings
        procgen::cuts::thicken(faces, &st.thickens);
        procgen::cuts::chamfer(faces, &st.chamfers);
        procgen::cuts::panels(faces, &st.panels);
        procgen::cuts::paint(faces, &st.paints);
        if let Some(l) = carbon {
            procgen::cuts::carbon(faces, &st.carbon, l);
        }
        if let Some(g) = &st.glass {
            procgen::body::inset_glass(faces, g, &st.flat_glass);
            // REMASTER (#770 phase 2): the panes tagged as glass (gloss to everything but the rain's beads)
            faces.iter_mut().filter(|f| f.rgb == g.rgb && (0.5..1.5).contains(&f.env)).for_each(|f| f.env = CAR_GLASS_ENV);
        }
        for l in &st.lamps {
            procgen::body::inset_glass(faces, &l.housing, &[]);
            procgen::lamps::housing_floor(faces, l);
        }
        let recessed = procgen::vents::recess(faces, &st.vents);
        let faces: &[procgen::body::Face] = faces;
        let mut parts = BodyParts::default();
        // per triangle the part of its face, named once per face
        let mut label = |faces: &[procgen::body::Face], src: Vec<usize>| {
            let mut ids: HashMap<usize, u16> = HashMap::new();
            let tri = src.into_iter().map(|f| *ids.entry(f).or_insert_with(|| parts.id(part_name(&faces[f], st)))).collect();
            parts.tri = tri;
        };
        let (mut out, stats) = if st.refine > 0.0 || !st.warps.is_empty() {
            // REMASTER (#388): the bulges carry the refine's cut points, so they come after it
            let mut cage = if st.refine > 0.0 { procgen::smooth::refine_adaptive(faces, st.refine, st.refine_seams, procgen::smooth::Adaptive::of(st).as_ref()) } else { faces.to_vec() };
            procgen::cuts::warp(&mut cage, &st.warps);
            let (out, src, s) = procgen::body::body_parts_stats(&cage, st);
            label(&cage, src);
            (out, s)
        } else {
            let (out, src, s) = procgen::body::body_parts_stats(faces, st);
            label(faces, src);
            (out, s)
        };
        let body_len = out.len();
        let mut extras: Vec<(&'static str, usize)> = Vec::new();
        let mut extra = |out: &mut Vec<Vertex>, name: &'static str, v: Vec<Vertex>| {
            parts.add(name, v.len());
            extras.push((name, v.len() / 3));
            out.extend(v);
        };
        let (lit, mut strips) = procgen::lamps::lamps(faces, &self.segs, &st.lamps);
        extra(&mut out, "lamps", lit);
        extra(&mut out, "vents", procgen::vents::vents(faces, &st.vents, &recessed));
        if let Some(s) = &st.splitter {
            extra(&mut out, "splitter", procgen::aero::splitter(s, carbon));
        }
        if let Some(w) = &st.wing {
            extra(&mut out, "wing", procgen::aero::wing(w, faces, carbon));
        }
        if let Some(f) = &st.fins {
            extra(&mut out, "fins", procgen::aero::fins(f, faces, carbon));
        }
        if let Some(e) = &st.exhaust {
            extra(&mut out, "exhaust", procgen::exhaust::exhausts(e));
        }
        self.tally = Some(BodyTally { stats, extras });
        // REMASTER: the added parts and the lit strips were built from the unwarped cage; they
        // follow the body through the warps, a pure function of position (`cuts::warp_point`;
        // the Serpent's tail lamps sit in its rear bulge). View space here, game z negated.
        if !st.warps.is_empty() {
            for v in &mut out[body_len..] {
                let g = procgen::cuts::warp_point([v.pos[0], v.pos[1], -v.pos[2]], &st.warps);
                v.pos = [g[0], g[1], -g[2]];
            }
            for ls in &mut strips {
                ls.p0 = procgen::cuts::warp_point(ls.p0, &st.warps);
                ls.p1 = procgen::cuts::warp_point(ls.p1, &st.warps);
            }
        }
        // the lower ride height: the body and its lights, not the wheels; and the mirror plane
        // back where the cage has it (`prepare`)
        for v in &mut out {
            v.pos[0] += self.st.centre;
        }
        // REMASTER (#292): the hand fixes, in the frame the Blender add-on saw: the cage's mirror
        // plane back, the ride-height drop not yet taken
        if as_drawn {
            self.fixed = Some(procgen::bodyfix::apply(&mut out, &self.fixes));
        }
        let down = if as_drawn { self.st.drop } else { 0.0 };
        for v in &mut out {
            v.pos[1] -= down;
        }
        let strips = strips
            .into_iter()
            .map(|mut ls| {
                ls.p0[0] += self.st.centre;
                ls.p1[0] += self.st.centre;
                ls
            })
            .collect();
        (out, strips, parts)
    }

    /// The halos of the generated body: the car's, lowered with it, and the lit patterns' strips,
    /// which replace the record they came from as the glow [design choice].
    fn halos(&self, halos: &[HaloInst], strips: &[procgen::lamps::LampStrip]) -> Vec<HaloInst> {
        let down = |p: Vec3| p - Vec3::Y * self.st.drop;
        let mut out: Vec<HaloInst> = halos.iter().map(|h| HaloInst { p0: down(h.p0), p1: down(h.p1), ..*h }).collect();
        let n_car = out.len();
        for ls in strips {
            let src = self.halo_src[ls.halo];
            let (a, b) = (Vec3::from(to_view(src.0)), Vec3::from(to_view(src.1)));
            let Some(h) = out.iter_mut().find(|h| h.p0 == down(a) && h.p1 == down(b)) else { continue };
            h.strip = HaloStrip::Anchor;
            let strip = HaloInst { p0: down(Vec3::from(to_view(ls.p0))), p1: down(Vec3::from(to_view(ls.p1))), strip: HaloStrip::Strip { width: ls.width, join: ls.join }, ..*h };
            out.push(strip);
        }
        // REMASTER: the car's own halos follow the body through the warps like the lit parts
        // (`run_parts`); the cage is warped with its mirror plane on x = 0 (`centre`). The
        // strips were warped there already.
        if !self.st.warps.is_empty() {
            let bend = |p: Vec3| {
                let g = procgen::cuts::warp_point([p.x - self.st.centre, p.y, -p.z], &self.st.warps);
                down(Vec3::new(g[0] + self.st.centre, g[1], -g[2]))
            };
            for (h, raw) in out[..n_car].iter_mut().zip(halos) {
                h.p0 = bend(raw.p0);
                h.p1 = bend(raw.p1);
            }
        }
        out
    }
}

/// `f` over `items` on all cores but one, the results in the items' order whatever the thread timing
/// (`run_bodies`' scheme for borrowed items).
pub(crate) fn par_map<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    use std::sync::{atomic::{AtomicUsize, Ordering}, Mutex};
    let out: Vec<Mutex<Option<R>>> = items.iter().map(|_| Mutex::new(None)).collect();
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).saturating_sub(1).clamp(1, items.len().max(1));
    let next = AtomicUsize::new(0);
    let work = || loop {
        let i = next.fetch_add(1, Ordering::Relaxed);
        let Some(item) = items.get(i) else { break };
        *out[i].lock().unwrap() = Some(f(item));
    };
    if threads == 1 {
        work();
    } else {
        std::thread::scope(|sc| {
            for _ in 0..threads {
                sc.spawn(work);
            }
        });
    }
    out.into_iter().map(|m| m.into_inner().unwrap().expect("every item ran")).collect()
}

/// `BodyJob::run` for every job, on all cores but one (the thread that asked keeps working).
/// The results come back in the jobs' order whatever the thread timing.
fn run_bodies(jobs: Vec<BodyJob>) -> Vec<(BodyJob, Vec<Vertex>, Vec<procgen::lamps::LampStrip>)> {
    use std::sync::{atomic::{AtomicUsize, Ordering}, Mutex};
    type Slot = (BodyJob, Option<(Vec<Vertex>, Vec<procgen::lamps::LampStrip>)>);
    let slots: Vec<Mutex<Slot>> = jobs.into_iter().map(|j| Mutex::new((j, None))).collect();
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).saturating_sub(1).clamp(1, slots.len().max(1));
    let next = AtomicUsize::new(0);
    let work = || loop {
        let i = next.fetch_add(1, Ordering::Relaxed);
        let Some(slot) = slots.get(i) else { break };
        let mut g = slot.lock().unwrap();
        let t0 = std::time::Instant::now();
        let out = g.0.run();
        log::trace!(target: "render", "body job {i} of {} ({threads} threads): {:.1} ms", slots.len(), t0.elapsed().as_secs_f32() * 1000.0);
        g.1 = Some(out);
    };
    if threads == 1 {
        work();
    } else {
        std::thread::scope(|sc| {
            for _ in 0..threads {
                sc.spawn(work);
            }
        });
    }
    slots
        .into_iter()
        .map(|m| {
            let (job, out) = m.into_inner().unwrap();
            let (verts, strips) = out.expect("every body job ran");
            (job, verts, strips)
        })
        .collect()
}

/// REMASTER (09-remaster 9.22): the MYO body's polygons as `procgen::body` faces, coloured,
/// textured and env-tagged like `emit` draws them. `tags` are the polygons' original RGBs (before
/// CustomCarColours), which mark the parts; the colours are the painted ones.
fn cage_faces(m: &myo::Mesh, tags: &[[u8; 3]], layers: &mut Layers, lib: &TexLib, scale: [f32; 3]) -> Vec<procgen::body::Face> {
    m.polygons
        .iter()
        .zip(tags)
        .map(|(p, &tag)| {
            let (layer, tw, th) = match m.texture(p) {
                Some((name, _)) => {
                    let (l, w, h) = layers.get(lib, name, p.flags & ZERO_TRANSPARENT != 0, &poly_uv(p, &m.uvbytes));
                    (l as f32, w as f32, h as f32)
                }
                None => (-1.0, 1.0, 1.0),
            };
            let uv = (0..p.v.len())
                .map(|k| match p.uv_off {
                    Some(o) if layer >= 0.0 => {
                        let o = o as usize + 2 * k;
                        let (u, v) = (*m.uvbytes.get(o).unwrap_or(&0) as f32, *m.uvbytes.get(o + 1).unwrap_or(&0) as f32);
                        [(u + 0.5) / tw, (v + 0.5) / th]
                    }
                    _ => [0.0, 0.0],
                })
                .collect();
            procgen::body::Face {
                pts: p.v.iter().map(|&i| m.vertices[i as usize]).collect(),
                normal: m.planes.get(p.plane as usize).map_or([0.0, 1.0, 0.0], |q| [q[0], q[1], q[2]]),
                colour: (0..p.v.len()).map(|k| rgba_obj(*p.rgba.get(k).unwrap_or(&p.rgba[0]), scale)).collect(),
                uv,
                layer,
                env: if matches!(p.ty, 8 | 9) { 1.0 } else { 0.0 },
                rgb: tag,
                smooth_deg: 0.0,
                remesh: 0.0,
            }
        })
        .collect()
}

/// REMASTER: the colour (0..1) of texture layer `px` at point (y, z) of an original wheel's
/// face, through the face's uv fit (nearest texel of the resampled layer).
fn texel(px: &[u8], fit: [[f32; 3]; 2], y: f32, z: f32) -> [f32; 3] {
    let at = |f: [f32; 3]| ((f[0] * y + f[1] * z + f[2]).clamp(0.0, 1.0) * (TEX - 1) as f32).round() as usize;
    let o = (at(fit[1]) * TEX as usize + at(fit[0])) * 4;
    [0, 1, 2].map(|i| px[o + i] as f32 / 255.0)
}

/// REMASTER (09-remaster 9.20): the original wheel's rim face for `procgen::wheel`. [O] Each
/// MYO wheel is an octagonal prism whose rim side is a shallow cone of 8 textured triangles
/// (the alloy, e.g. 1alg0.iff, face colour 94) and whose other faces are flat (1, 1, 1). The
/// rim is on the textured side: -x on the left wheels (vf, vb), +x on the right (hf, hb).
/// Returns the face (texture layer, uv fit, colours) and the rim side.
fn wheel_face(m: &myo::Mesh, layers: &mut Layers, lib: &TexLib, scale: [f32; 3], wheel: usize) -> (Option<procgen::WheelFace>, f32) {
    let mut samples = Vec::new();
    let (mut side, mut found) = (0.0, None);
    for p in &m.polygons {
        let Some((name, uv)) = m.texture(p) else { continue };
        let (layer, tw, th) = layers.get(lib, name, p.flags & ZERO_TRANSPARENT != 0, &poly_uv(p, &m.uvbytes));
        found.get_or_insert((layer, p.rgba[0]));
        let mut poly = Vec::new();
        for (&vi, t) in p.v.iter().zip(&uv) {
            let v = m.vertices[vi as usize];
            side += v[0];
            poly.push(([v[1], v[2]], [t[0] / tw as f32, t[1] / th as f32]));
        }
        samples.push(poly);
    }
    // FL, BL are on the left
    let side = if side != 0.0 { side.signum() } else if matches!(wheel, 0 | 3) { -1.0 } else { 1.0 };
    // one map the polygons agree on: some wheels have half their face mapped mirrored (#356)
    let (Some((layer, face_rgba)), Some(fit)) = (found, procgen::fit_face_consensus(&samples)) else { return (None, side) };
    let colour = rgba_obj(face_rgba, scale);
    // the lip: the texture's mean around the rim's bright outer ring (0.85 of the wheel radius)
    let r = m.vertices.iter().map(|v| v[1]).fold(0.0, f32::max);
    let px = &layers.data[layer];
    let mut sum = [0.0f32; 3];
    const N: usize = 64;
    for k in 0..N {
        let (s, c) = (k as f32 / N as f32 * std::f32::consts::TAU).sin_cos();
        for (s, b) in sum.iter_mut().zip(texel(px, fit, 0.85 * r * s, 0.85 * r * c)) {
            *s += b / N as f32;
        }
    }
    let lip = [colour[0] * sum[0], colour[1] * sum[1], colour[2] * sum[2], 1.0];
    (Some(procgen::WheelFace { layer: layer as f32, fit, colour, lip }), side)
}

// Hologram line strength of the road surface (alpha; the car's edges are 0.20)
motor_tune::tunable! {
    /// Hologram line strength of the road surface (alpha; the car's edges are 0.20).
    /// range: 0..1
    /// applies: reload
    /// area: Graphics/View
    HOLO_ROAD_LINE: f32 = 0.35;
}
// the road's triangles are cut down to this edge length (m) so the lines show the car's speed
motor_tune::tunable! {
    /// The hologram road's triangles are cut down to this edge length so the lines show the car's speed.
    /// range: 0.5..20
    /// unit: m
    /// applies: reload
    /// area: Graphics/View
    HOLO_ROAD_CELL: f32 = 3.0;
}

/// REMASTER (front end Main drive, 09-remaster 9.24): the road surface's outline as a line
/// list: the upward-facing world triangles whose COL surface is `asphalt` (no kerbs, walls,
/// grass), cut into cells of at most `HOLO_ROAD_CELL` by bisecting the longest edge (the
/// original strips are long, a few lines would not show motion). Shared edges are drawn once,
/// and the diagonal of a quad (the longest edge of both coplanar triangles) is dropped
/// [design choice]. `tris` are view-space triangles (game z negated).
/// The lines come in the order their edges were first met (a hash order differs per process, and the blended
/// lines round differently in a few pixels: #785).
/// Per COL material (`World::materials`): is it the road surface (`asphalt`).
pub fn asphalt_materials(world: &motor_sim::world::World) -> Vec<bool> {
    world.materials.iter().map(|m| m.name.eq_ignore_ascii_case("asphalt")).collect()
}

pub fn road_lines(tris: &[Vertex], world: &motor_sim::world::World) -> Vec<Vertex> {
    use std::collections::HashMap;
    struct Edge {
        ends: [Vec3; 2],
        uses: u32,
        /// uses as a triangle's longest edge
        longest: u32,
        /// normal of the first triangle
        normal: Vec3,
    }
    let flip = Vec3::new(1.0, 1.0, -1.0);
    let asphalt = asphalt_materials(world);
    // quantised endpoints (1 cm) -> the edge's key
    let q = |p: Vec3| [(p.x * 100.0).round() as i32, (p.y * 100.0).round() as i32, (p.z * 100.0).round() as i32];
    let mut edges: Vec<Edge> = Vec::new();
    let mut index: HashMap<([i32; 3], [i32; 3]), usize> = HashMap::new();
    let mut add = |p: [Vec3; 3], n: Vec3| {
        let len: [f32; 3] = std::array::from_fn(|k| p[k].distance(p[(k + 1) % 3]));
        let longest = (0..3).max_by(|&a, &b| len[a].total_cmp(&len[b])).unwrap();
        for k in 0..3 {
            let (a, b) = (q(p[k]), q(p[(k + 1) % 3]));
            let key = if a < b { (a, b) } else { (b, a) };
            let i = *index.entry(key).or_insert_with(|| {
                edges.push(Edge { ends: [p[k], p[(k + 1) % 3]], uses: 0, longest: 0, normal: n });
                edges.len() - 1
            });
            let e = &mut edges[i];
            e.uses += 1;
            e.longest += (k == longest) as u32;
            if e.uses == 2 && e.normal.dot(n) < 0.99 {
                e.longest = 0; // a fold: a real edge
            }
        }
    };
    for t in tris.as_chunks::<3>().0 {
        let p: [Vec3; 3] = std::array::from_fn(|k| Vec3::from(t[k].pos) * flip);
        let n = (p[1] - p[0]).cross(p[2] - p[0]).normalize_or_zero();
        if n.y.abs() < 0.7 {
            continue;
        }
        // the road under the centroid: asphalt within 0.3 m of the triangle
        let c = (p[0] + p[1] + p[2]) / 3.0;
        let hit = world.raycast(c + Vec3::Y * 0.5, c - Vec3::Y * 0.5);
        if !hit.is_some_and(|h| asphalt.get(h.material).copied().unwrap_or(false) && (h.point.y - c.y).abs() < 0.3) {
            continue;
        }
        let mut todo = vec![(p, 0u32)];
        while let Some((p, depth)) = todo.pop() {
            let len: [f32; 3] = std::array::from_fn(|k| p[k].distance(p[(k + 1) % 3]));
            let l = (0..3).max_by(|&a, &b| len[a].total_cmp(&len[b])).unwrap();
            if len[l] <= HOLO_ROAD_CELL.get() || depth >= 14 {
                add(p, n);
            } else {
                // bisect the longest edge a-b at m, c the opposite corner
                let (a, b, c) = (p[l], p[(l + 1) % 3], p[(l + 2) % 3]);
                let m = (a + b) * 0.5;
                todo.extend([([a, m, c], depth + 1), ([m, b, c], depth + 1)]);
            }
        }
    }
    let colour = [1.0, 1.0, 1.0, HOLO_ROAD_LINE.get()];
    let vertex = |p: Vec3| Vertex { pos: (p * flip).to_array(), uv: [0.0; 2], color: colour, layer: -1.0, normal: [0.0; 3], env: 0.0 };
    let mut out = Vec::with_capacity(edges.len() * 2);
    for e in edges {
        if e.uses == 2 && e.longest == 2 {
            continue;
        }
        out.extend(e.ends.map(vertex));
    }
    out
}

/// Texture names sorted case-insensitively, one per name (the MYW lists repeat names in other case).
pub fn sorted_names(names: &[String]) -> Vec<String> {
    let mut v: Vec<String> = names.to_vec();
    v.sort_by_key(|n| n.to_lowercase());
    v.dedup_by_key(|n| n.to_lowercase());
    v
}

#[cfg(test)]
mod sort_tests {
    #[test]
    fn sorted_names_ignore_case_and_dedupe() {
        let n = ["b.iff", "_Rost.IFF", "A.iff", "_rost.iff", "a.IFF"].map(String::from);
        assert_eq!(super::sorted_names(&n), ["_Rost.IFF", "A.iff", "b.iff"]);
    }

    /// #444 phase 5: the night-lit list matches a stem in any case, with or without `.iff`, and nothing longer
    #[test]
    fn night_lit_names_ignore_case_and_extension() {
        use super::is_night_lit;
        assert!(is_night_lit("3floors.iff") && is_night_lit("3FLOORS.IFF") && is_night_lit("takstart") && is_night_lit("_Win9.iff"));
        assert!(!is_night_lit("Triroad.iff") && !is_night_lit("_win99.iff") && !is_night_lit("fulpel.iff") && !is_night_lit(""));
    }

    /// #745: a lamp head's spare byte is `LIT_LAMP`, any other lit picture `LIT_WINDOW`, the rest 0; every lamp is also lit
    #[test]
    fn lamp_heads_have_their_own_lit_byte() {
        use super::{is_night_lit, night_lit_byte, LIT_LAMP, LIT_WINDOW, NIGHT_LAMP_TEXTURES};
        assert_eq!(night_lit_byte("Lamp1.iff"), LIT_LAMP);
        assert_eq!(night_lit_byte("ORGLAMP"), LIT_LAMP);
        assert_eq!(night_lit_byte("_win9.iff"), LIT_WINDOW);
        assert_eq!(night_lit_byte("Btuns"), LIT_WINDOW);
        assert_eq!(night_lit_byte("Triroad.iff"), 0);
        assert!(NIGHT_LAMP_TEXTURES.iter().all(|t| is_night_lit(t)));
        // the shader reads above 0.1 as lit and under 0.6 as a lamp (of 127)
        assert!(f32::from(LIT_LAMP) / 127.0 > 0.1 && f32::from(LIT_LAMP) / 127.0 < 0.6 && f32::from(LIT_WINDOW) / 127.0 > 0.6);
    }

    /// #666: `load_cars_first` holds car `k` as `load_cars` does (its layer numbers aside: fewer layers before it) and
    /// the other cars as empty slots with the placeholder wheels. Skipped without the install.
    #[test]
    fn first_scene_holds_the_selected_car() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../installed_game");
        if !root.join("Game").exists() {
            eprintln!("skipped: no installed_game next to the workspace");
            return;
        }
        let ids: Vec<u32> = (1..=10).collect();
        let full = super::load_cars(&root, 1, &ids).unwrap();
        let no_layer = |v: &[super::Vertex]| v.iter().map(|v| (v.pos, v.uv, v.color, v.normal, v.env)).collect::<Vec<_>>();
        for k in [0, 3] {
            let first = super::load_cars_first(&root, 1, &ids, k).unwrap();
            assert_eq!((first.cars.len(), first.remaster_cars.len(), first.wheel_hubs.len()), (full.cars.len(), full.remaster_cars.len(), full.wheel_hubs.len()));
            for (c, (a, b)) in first.wheel_hubs.iter().zip(&full.wheel_hubs).enumerate() {
                if c == k {
                    assert_eq!((a, first.wheel_half_width[c]), (b, full.wheel_half_width[c]), "car {c} wheels");
                } else {
                    assert_eq!((*a, first.wheel_half_width[c]), (([glam::Vec3::ZERO; 4], 0.35), [0.15; 4]), "car {c} placeholder");
                }
            }
            for m in 0..full.cars.len() {
                let mine = m / super::CAR_MESHES == k;
                for (a, b) in [(&first.cars[m], &full.cars[m]), (&first.remaster_cars[m], &full.remaster_cars[m])] {
                    if mine {
                        assert!(!b.is_empty() || m % super::CAR_MESHES != 0, "mesh {m} of car {k} empty in load_cars");
                        assert_eq!(no_layer(a), no_layer(b), "mesh {m}");
                        if k == 0 {
                            assert!(a.iter().zip(b.iter()).all(|(a, b)| a.layer == b.layer), "mesh {m} layers");
                        }
                    } else {
                        assert!(a.is_empty(), "mesh {m} not empty");
                    }
                }
            }
        }
    }

    /// 08-missing-features 8.5: only the Kobra X3, Adder Mk2 and ASC II have a third paint zone. Skipped
    /// without the install.
    #[test]
    fn third_zone_on_three_cars() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../installed_game");
        if !root.join("Game").exists() {
            eprintln!("skipped: no installed_game next to the workspace");
            return;
        }
        let third: Vec<u32> = (1..=10).filter(|&id| super::paint_zones(&root, id)[2]).collect();
        assert_eq!(third, [1, 2, 5]);
        assert!((1..=10).all(|id| super::paint_zones(&root, id)[..2] == [true, true]));
    }

    /// #136, #351: a Metallic or Pearl zone tags only the faces `repaint` gives that zone's colour, the last of its
    /// in-order tests deciding; gloss tags none. Skipped without the install.
    #[test]
    fn metallic_faces_follow_the_repaint() {
        use super::Finish::{Gloss, Metallic, Pearl};
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../installed_game");
        if !root.join("Game").exists() {
            eprintln!("skipped: no installed_game next to the workspace");
            return;
        }
        let (m, c) = super::body_myo(&root, 1).unwrap();
        let own = super::own_colours(&c);
        let painted = |k: usize| m.polygons.iter().filter(|p| matches!(p.ty, 8 | 9) && p.flags & 0x60 != 0 && p.rgba[0][..3] == own[k][..]).count();
        let tagged = |paint: super::CarPaint, f: super::Finish| super::finish_faces(&m, own, paint).iter().filter(|&&t| t == f).count();
        let to = [[10, 20, 30], [40, 50, 60], [70, 80, 90]];
        assert_eq!(tagged(super::CarPaint::gloss(to), Metallic) + tagged(super::CarPaint::gloss(to), Pearl), 0);
        assert!(painted(0) > 0 && painted(1) > 0);
        assert_eq!(tagged(super::CarPaint { colours: to, finish: [Metallic, Gloss, Gloss] }, Metallic), painted(0));
        assert_eq!(tagged(super::CarPaint { colours: to, finish: [Gloss, Pearl, Gloss] }, Pearl), painted(1));
        // zone 1 painted in zone 2's stock colour: the second test repaints those faces too, so they take zone 2's finish
        let chain = super::CarPaint { colours: [own[1], to[1], to[2]], finish: [Gloss, Metallic, Gloss] };
        assert_eq!(tagged(chain, Metallic), painted(0) + painted(1));
        // mixed zones: each face carries its own zone's finish, and the three tags are distinct and inside the paint band
        let mixed = super::CarPaint { colours: to, finish: [Metallic, Pearl, Gloss] };
        assert_eq!((tagged(mixed, Metallic), tagged(mixed, Pearl)), (painted(0), painted(1)));
        let tags = [Gloss.tag(), Metallic.tag(), Pearl.tag()];
        assert_eq!(tags, [None, Some(super::METALLIC_ENV), Some(super::PEARL_ENV)]);
        assert!(tags.iter().flatten().all(|t| (0.5..2.5).contains(t)) && super::PEARL_ENV != super::METALLIC_ENV);
    }

    /// CLASSIC wheel spin blur (#77, 0x40ca90): every installed car's four wheels find their blurred alloys, one
    /// swap each from the drawn alloy to three other layers. [O] The SuperBee (car 14, patch 3.0) ships four identical
    /// wheel levels: no blur. Skipped without the install.
    #[test]
    fn every_wheel_has_blur_levels() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../installed_game");
        if !root.join("Game").exists() {
            eprintln!("skipped: no installed_game next to the workspace");
            return;
        }
        let cars: Vec<u32> = (1..=14).filter(|id| root.join(format!("Game/car{id:02}.car")).exists()).collect();
        assert!(cars.len() >= 10);
        super::with_car_textures(&root, 2, |lib, layers, _| {
            for &id in &cars {
                let c = super::config(&root, &format!("Game/car{id:02}.car"))?;
                for i in 0..4 {
                    let polys = super::wheel_blur_polys(&root, &c, i);
                    if id == 14 {
                        assert!(polys.iter().all(|p| p.1.iter().all(|n| *n == p.0)), "car14 wheel {i}: levels differ");
                        continue;
                    }
                    assert!(!polys.is_empty(), "car{id:02} wheel {i}: no blur levels");
                    let l = super::blur_layers(layers, lib, &polys, super::MAX_LAYERS).unwrap_or_else(|| panic!("car{id:02} wheel {i}: no single swap"));
                    assert!(l[1] != l[0] && l[2] != l[1] && l[3] != l[2] && l[3] != l[0], "car{id:02} wheel {i}: {l:?}");
                }
            }
            Ok(())
        })
        .unwrap();
    }

    /// REMASTER spoke blur disc (#77 phase 2): every car with a rim file builds a disc on all four wheels, inside the
    /// wheel and light (at most 500 triangles each; 432-480 on the installed rims); the cars without one build none. Skipped without the install.
    #[test]
    fn rim_cars_have_blur_discs() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../installed_game");
        if !root.join("Game").exists() {
            eprintln!("skipped: no installed_game next to the workspace");
            return;
        }
        let cars: Vec<u32> = (1..=14).filter(|id| root.join(format!("Game/car{id:02}.car")).exists()).collect();
        super::with_car_textures(&root, 2, |lib, layers, scale| {
            for &id in &cars {
                let (.., discs) = super::build_car(&root, id, &mut Vec::new(), layers, lib, scale, None, false)?;
                let rim = super::procgen::rimfile::load(&root, id).is_some();
                for (i, d) in discs.iter().enumerate() {
                    assert_eq!(!d.is_empty(), rim, "car{id:02} wheel {i}: disc {} tris, rim file {rim}", d.len() / 3);
                    assert!(d.len() / 3 <= 500, "car{id:02} wheel {i}: {} tris", d.len() / 3);
                }
            }
            Ok(())
        })
        .unwrap();
    }

    /// rimshop's car preview (#337 phase 5): every car loads without its world, and each fitted wheel
    /// keeps the original's width and fits inside its octagon round its hub (#530). Skipped without the install.
    #[test]
    fn showroom_cars_load() {
        use glam::Vec3;
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../installed_game");
        if !root.join("Game").exists() {
            eprintln!("skipped: no installed_game next to the workspace");
            return;
        }
        for id in motor_data::fs::car_ids(&root) {
            let car = super::load_showroom(&root, 1, id).unwrap();
            assert!(!car.body.is_empty() && !car.name.is_empty(), "car {id}");
            assert!(car.body.iter().chain(&car.generated).all(|v| v.layer < car.layers.len() as f32), "car {id}: layer out of range");
            let style = crate::procgen::RimStyle::default();
            for (i, (w, hub)) in car.wheels.iter().zip(car.hubs).enumerate() {
                let w = w.as_ref().unwrap_or_else(|| panic!("car {id} wheel {i}"));
                let alone = super::ShowroomCar { wheels: std::array::from_fn(|k| (k == i).then_some(*w)), name: String::new(), body: Vec::new(), generated: Vec::new(), layers: car.layers.clone(), shape: car.shape.clone(), hubs: car.hubs, halos: Vec::new(), model: None };
                let v = alone.wheels(&style);
                let (lo, hi) = v.iter().fold((Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)), |(lo, hi), v| (lo.min(v.pos.into()), hi.max(v.pos.into())));
                // #530: inside the original octagon (cos 22.5° = 0.924 for a regular one)
                assert!((0.9..0.935).contains(&w.fit), "car {id} wheel {i}: fit {}", w.fit);
                let want = Vec3::new(w.half_width, w.radius * w.fit, w.radius * w.fit);
                assert!((hi - hub - want).abs().max_element() < 1e-3 && (lo - hub + want).abs().max_element() < 1e-3, "car {id} wheel {i}: {lo}..{hi} round {hub}");
            }
        }
    }

    /// #574: a car's generated wheels have the same geometry on every track (positions and normals; the colours follow the
    /// track's brightness)
    #[test]
    fn generated_wheels_do_not_depend_on_the_track() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../installed_game");
        if !root.join("Game").exists() {
            eprintln!("skipped: no installed_game next to the workspace");
            return;
        }
        for id in motor_data::fs::car_ids(&root) {
            let style = crate::procgen::rim_style(id).unwrap_or_default();
            let geometry = |track: u32| -> Vec<([f32; 3], [f32; 3])> { super::load_showroom(&root, track, id).unwrap().wheels(&style).iter().map(|v| (v.pos, v.normal)).collect() };
            let base = geometry(1);
            for track in 2..=8 {
                assert!(geometry(track) == base, "car {id}: the wheels of track {track} differ from track 1's");
            }
        }
    }
}

#[cfg(test)]
mod tron_tests {
    use super::*;

    fn poly(ty: u8, n: usize, flags: u8) -> myo::Polygon {
        myo::Polygon { ty, flags, plane: 0, rgba: vec![[255, 255, 255, 255]], v: (0..n as u16).collect(), normal: None, vn: Vec::new(), uv_off: None, texref_off: None }
    }

    /// The outlined edges of `p`'s triangles, as sorted pairs of polygon vertex indices.
    fn outlined(p: &myo::Polygon, verts: &[[f32; 3]], plane: [f32; 4]) -> (Vec<(usize, usize)>, Vec<u32>) {
        let mut out = Vec::new();
        let shade = Shade { scale: [1.0; 3], normals: None, tron: true };
        emit(&mut out, p, verts, &[plane], &[], None, &to_view, &shade);
        let of = |v: &Vertex| verts.iter().position(|q| to_view(*q) == v.pos).unwrap();
        let (mut edges, mut codes) = (Vec::new(), Vec::new());
        for t in out.as_chunks::<3>().0 {
            let code = (t[0].color[3] - TRON_CODE) as u32;
            assert!(t.iter().all(|v| v.color[3] == t[0].color[3]), "one code per triangle");
            codes.push(code);
            for k in 0..3 {
                if code & 1 << k != 0 {
                    let (a, b) = (of(&t[(k + 1) % 3]), of(&t[(k + 2) % 3]));
                    edges.push((a.min(b), a.max(b)));
                }
            }
        }
        edges.sort();
        (edges, codes)
    }

    #[test]
    fn quads_are_outlined_without_their_diagonal() {
        let quad = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 0.0, 1.0], [0.0, 0.0, 1.0]];
        // both windings against the plane (the second triangle order is flipped by `emit`)
        for plane in [[0.0, 1.0, 0.0, 0.0], [0.0, -1.0, 0.0, 0.0]] {
            let (edges, codes) = outlined(&poly(3, 4, 0), &quad, plane);
            assert_eq!(edges, vec![(0, 1), (0, 3), (1, 2), (2, 3)], "plane {plane:?}");
            assert!(codes.iter().all(|c| c & TRON_DARK == 0));
        }
        let (edges, _) = outlined(&poly(0, 3, 0), &quad[..3], [0.0, 1.0, 0.0, 0.0]);
        assert_eq!(edges, vec![(0, 1), (0, 2), (1, 2)]);
    }

    #[test]
    fn flat_untextured_is_dark_and_plain_scenes_keep_alpha() {
        let quad = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 0.0, 1.0], [0.0, 0.0, 1.0]];
        let (_, codes) = outlined(&poly(1, 4, 0), &quad, [0.0, 1.0, 0.0, 0.0]);
        assert!(codes.iter().all(|c| c & TRON_DARK != 0));
        let (_, codes) = outlined(&poly(9, 4, 0), &quad, [0.0, 1.0, 0.0, 0.0]);
        assert!(codes.iter().all(|c| c & TRON_DARK == 0), "Gouraud polygons are lit blue");
        let mut out = Vec::new();
        emit(&mut out, &poly(1, 4, 0), &quad, &[[0.0, 1.0, 0.0, 0.0]], &[], None, &to_view, &Shade { scale: [1.0; 3], normals: None, tron: false });
        assert!(out.iter().all(|v| v.color[3] == 1.0));
    }

    /// #459: a lit non-Gouraud polygon with flag 0x10 is tagged `SELF_LIT_ENV` (untextured too: the D3D converter
    /// draws a scene object's such face unlit); a Gouraud one keeps the paint tag
    #[test]
    fn flag_0x10_tags_lit_flat_polygons() {
        let quad = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 0.0, 1.0], [0.0, 0.0, 1.0]];
        let planes = [[0.0, 1.0, 0.0, 0.0]];
        let lit = Shade { scale: [1.0; 3], normals: Some((&[], &planes)), tron: false };
        let env = |ty, flags, shade: &Shade| {
            let mut out = Vec::new();
            emit(&mut out, &poly(ty, 4, flags), &quad, &planes, &[], None, &to_view, shade);
            out[0].env
        };
        assert_eq!(env(1, 0x10, &lit), SELF_LIT_ENV);
        assert_eq!(env(1, 0, &lit), 0.0);
        assert_eq!(env(9, 0x10, &lit), 1.0);
        assert_eq!(env(1, 0x10, &Shade { scale: [1.0; 3], normals: None, tron: false }), 0.0, "the pre-lit world is untagged");
    }
}

#[cfg(test)]
mod resample_tests {
    use super::*;

    fn img(w: u32, h: u32, indices: Vec<u8>, palette: Vec<[u8; 3]>) -> iff::Image {
        iff::Image { width: w, height: h, planes: 8, indices, palette, transparent: None }
    }

    #[test]
    fn full_size_texture_is_copied_unchanged() {
        let n = (TEX * TEX) as usize;
        let palette: Vec<[u8; 3]> = (0..=255u8).map(|i| [i, 255 - i, i / 2]).collect();
        let indices: Vec<u8> = (0..n).map(|i| (i * 7 % 256) as u8).collect();
        let out = resample(&img(TEX, TEX, indices.clone(), palette.clone()), None, false);
        for (i, &ix) in indices.iter().enumerate() {
            let c = palette[ix as usize];
            assert_eq!(out[i * 4..i * 4 + 4], [c[0], c[1], c[2], 255], "texel {i}");
        }
    }

    #[test]
    fn upscale_is_a_smooth_ramp_that_wraps() {
        // 2x2: black | white on both rows; 256 wide -> each source texel covers 128 columns
        let out = resample(&img(2, 2, vec![0, 1, 0, 1], vec![[0, 0, 0], [255, 255, 255]]), None, false);
        let at = |x: usize| out[x * 4];
        assert!(at(64) <= 2, "centre of the black texel: {}", at(64));
        assert!(at(192) >= 253, "centre of the white texel: {}", at(192));
        assert!((at(128) as i32 - 128).abs() <= 2, "midway between: {}", at(128));
        assert!(at(100) < at(110) && at(110) < at(120), "monotonic");
        // wrap: column 0 blends white (left neighbour across the edge) with black
        assert!(at(0) > 0 && at(255) > at(0), "wraps: {} {}", at(0), at(255));
    }

    #[test]
    fn clamped_upscale_keeps_the_far_edge_out() {
        // #528 128 wide, column 0 bright (TRIROAD.iff's edge stripe), the rest dark: the last layer column is the
        // dark edge texel itself when clamped, and blends the bright stripe in when it wraps
        let (w, h) = (128u32, 4u32);
        let indices: Vec<u8> = (0..w * h).map(|i| (i % w == 0) as u8).collect();
        let im = img(w, h, indices, vec![[45, 45, 45], [120, 120, 120]]);
        let (c, wr) = (resample(&im, None, true), resample(&im, None, false));
        let last = (TEX as usize - 1) * 4;
        assert_eq!(c[last..last + 3], [45, 45, 45], "clamped: no stripe at the far edge");
        assert!(wr[last] > 45, "wrapping: the stripe bleeds in ({})", wr[last]);
        // away from the edges both modes agree
        assert_eq!(c[128 * 4..128 * 4 + 4], wr[128 * 4..128 * 4 + 4]);
    }

    #[test]
    fn a_polygon_fits_one_tile_up_to_the_last_texel() {
        assert!(layer_fits(&[[0, 0], [127, 127]], 128, 128));
        assert!(!layer_fits(&[[0, 0], [128, 10]], 128, 128));
        assert!(!layer_fits(&[[0, 64]], 128, 64));
        assert!(!layer_fits(&[], 128, 128));
    }

    #[test]
    fn key_colour_does_not_bleed_and_alpha_crosses_half_midway() {
        let mut im = img(2, 2, vec![0, 1, 0, 1], vec![[255, 0, 255], [10, 20, 30]]);
        im.transparent = Some(0);
        let out = resample(&im, Some(0), false);
        let px = |x: usize| &out[x * 4..x * 4 + 4];
        assert!(px(64)[3] <= 2, "keyed centre {}", px(64)[3]);
        assert!(px(192)[3] >= 253 && px(192)[..3] == [10, 20, 30], "opaque centre {:?}", px(192));
        // between the two texels the visible colour stays the opaque texel's, never magenta
        assert_eq!(px(150)[..3], [10, 20, 30]);
        assert!(px(100)[3] < 128 && px(156)[3] > 128, "alpha {} {}", px(100)[3], px(156)[3]);
        // a fully keyed texel keeps the key colour (its alpha is 0 only well inside the keyed block; here 2x2 never has one)
        assert!(px(10)[3] < 128);
    }
}

#[cfg(test)]
mod beacon_tests {
    use super::*;

    /// #676: a beacon only on its track and only when the world has its object; the lantern in view space (z negated).
    #[test]
    fn beacons_need_their_object() {
        let world = [(0..10, 0x100), (10..20, 0x1dd6c)];
        let b = beacons(4, &world, None);
        assert_eq!(b.len(), 1);
        assert_eq!(b[0].pos, Vec3::new(-521.13, 37.0, 318.53));
        assert!(b[0].halo.is_none());
        assert!(beacons(3, &world, None).is_empty());
        assert!(beacons(4, &world[..1], None).is_empty());
        let h = beacons(4, &world, Some((5.0, [1.0; 3])));
        assert_eq!(h[0].halo.map(|h| h.layer), Some(5.0));
    }
}
