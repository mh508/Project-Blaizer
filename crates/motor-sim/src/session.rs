//! A complete race: track, grid, cars, bots, countdown, progress and standings.

use crate::ai::{GameAi, Temper, Traffic};
use crate::racecraft::Character;
use crate::body::{self, Hull};
use crate::car::{self, Car, CarParams, Input, Telemetry};
use crate::netcar::{self, NetCar, NetSample};
use crate::props::Props;
use crate::race::{Centreline, Grid, Progress};
use crate::world::World;
use glam::Vec3;
use motor_data::{aidat, cfg, fs};
use std::path::Path;

/// Pre-race before GO, seconds: the 6 s start fly-by, then "3", "2", "1" of `COUNT_DIGIT` each
/// ("!32.wav" ... "GO!.wav"). GO = race clock base + 12000 ms (0x45a42b), 08 §8.16 [O].
pub const COUNTDOWN: f32 = 12.0;
/// Seconds each countdown digit shows (windows 0x45e3c7..0x45e64f).
pub const COUNT_DIGIT: f32 = 2.0;
/// Seconds of the countdown that are the digits (the rest is the fly-by).
pub const COUNT_DIGITS_S: f32 = 3.0 * COUNT_DIGIT;
motor_tune::tunable! {
    /// Reset a car that has had too few wheels down this long (0x40d854, 0x4cf4a3) [O]: fewer than
    /// 2, or 2 that are not the wheels of one side; the time holds with a side pair and clears with 3 or 4.
    /// range: 1..60
    /// unit: s
    RESET_AFTER: f32 = 8.0;
    /// Reset a car that has touched the world upside down (c[0xa4], up.y < -0.5) for this long in
    /// total since it last had 3 wheels down (0x40d854, 0x4cf49b) [O], #368.
    /// range: 0.5..60
    /// unit: s
    FLIP_RESET_AFTER: f32 = 2.0;
    /// The AI stuck reset (after `RESET_AFTER` of backing up) waits while the car is within this
    /// distance of the camera: the original squares it, 22500 = 150² (0x40d9d3, 0x4cf4b3) [O], #369. Ours measures to
    /// the human's car [I]. 0 resets after 8 s wherever the car is.
    /// range: 0..1000
    /// unit: m
    AI_RESET_HIDDEN: f32 = 150.0;
    /// RIVALS (#593, design choice): a Rivals car that gets no further along the lap than `AI_LOST_M` for this long is put
    /// back on the road, under the same out-of-sight wait as the stuck reset. Catches a car shuttling against a wall
    /// off the road: it backs up, drives at the wall again at 75 km/h and so never stays 8 s in the back-up state the
    /// original's stuck reset needs.
    /// range: 3..120
    /// unit: s
    AI_LOST_AFTER: f32 = 10.0;
    /// RIVALS (#593): the lap distance a car must gain over its furthest point to count as getting somewhere.
    /// range: 1..100
    /// unit: m
    AI_LOST_M: f32 = 10.0;
}

/// The timer part of the reset check `0x40d854`, once per frame: `wheel_s` (c[0xc4]) and `flip_s`
/// (c[0xc0]) after this frame; `reset_due` says whether they reset the car. `wheels` = on ground FL, FR, BR, BL
/// (P+0x134..0x140), `flip` = c[0xa4] (`Car::flip_contact`). The frame time is capped at 0.5 s.
// CLASSIC 0x40d854
pub fn reset_timers(wheel_s: f32, flip_s: f32, wheels: [bool; 4], flip: bool, dt: f32) -> (f32, f32) {
    let dt = if dt > 0.5 { 0.5 } else { dt };
    let mut flip_s = flip_s;
    if flip {
        flip_s += dt;
    }
    if flip_s > FLIP_RESET_AFTER.get() {
        return (wheel_s, flip_s);
    }
    let n = wheels.iter().filter(|&&w| w).count();
    let side_pair = (wheels[0] && wheels[3]) || (wheels[1] && wheels[2]); // FL+BL, FR+BR (0x40d8d9..0x40d8f7)
    let mut wheel_s = wheel_s;
    if n < 2 || (n == 2 && !side_pair) {
        wheel_s += dt;
    }
    if n > 2 {
        (wheel_s, flip_s) = (0.0, 0.0);
    }
    (wheel_s, flip_s)
}

/// 0x40d854 returns 0 (reset) when either timer is past its limit.
pub fn reset_due(wheel_s: f32, flip_s: f32) -> bool {
    flip_s > FLIP_RESET_AFTER.get() || wheel_s > RESET_AFTER.get()
}

/// The AI stuck timer of `0x40d854` (c[0xbc] armed flag, c[0xf8] time), once per frame: disarmed above 15 m/s, armed
/// by the back-up manoeuvre (two separate ifs, so a car that is fast and reversing re-arms at once), then counting
/// frame time capped at 0.5 s (0x40d97c). `None` = not armed.
// CLASSIC 0x40d937..0x40d982
pub fn stuck_timer(stuck: Option<f32>, fast: bool, reversing: bool, dt: f32) -> Option<f32> {
    let mut stuck = if fast { None } else { stuck };
    if reversing && stuck.is_none() {
        stuck = Some(0.0);
    }
    stuck.map(|t| t + dt.min(0.5))
}

/// Does the stuck timer reset the car? Past `RESET_AFTER` the original resets only when the car's centreline point
/// is more than `AI_RESET_HIDDEN` from the camera (0x40d9d3); until then the test repeats every frame. `dist` = that
/// distance, `None` = no camera (the all-AI test benches): reset.
// CLASSIC 0x40d98c..0x40d9de
pub fn stuck_due(stuck: Option<f32>, dist: Option<f32>) -> bool {
    stuck.is_some_and(|t| t > RESET_AFTER.get()) && dist.is_none_or(|d| d * d > AI_RESET_HIDDEN.get().powi(2))
}

/// RIVALS (#593): the "gets nowhere" timer, once per frame. `lost` = (the furthest lap distance reached, seconds since it
/// last moved on by `AI_LOST_M`), `m` = the lap distance now. Backing up or driving to and fro within the margin does not
/// clear it; a lap distance that has jumped back (a respawn, a new lap's wrap) restarts it from the new place.
pub fn lost_timer(lost: (f32, f32), m: f32, dt: f32) -> (f32, f32) {
    let (best, secs) = lost;
    if !best.is_finite() || m > best + AI_LOST_M.get() || m < best - 1000.0 {
        (m, 0.0)
    } else {
        (best, secs + dt.min(0.5))
    }
}

/// A driver from League/Profiles/*.adp (or the human player).
#[derive(Debug, Clone, Default)]
pub struct Driver {
    /// PlayerName
    pub name: String,
    /// PlayerNick
    pub nick: String,
    /// PlayerPicture, a 90x56 grayscale TGA in League/Profiles/Gfx (Game/player.tga for you)
    pub picture: String,
    /// PlayerColour (RGB 0..255): minimap marker, nameplate and split-list colour
    pub colour: [u8; 3],
    /// CarColour1..3 of the driver record (+0x712c99..): what the painter 0x47b9c4 turns the car
    /// file's Colour1..3 into at race load (0x45f36e). None: the car keeps its own paint.
    pub car_colours: Option<[[u8; 3]; 3]>,
    pub temper: Temper,
    /// The profile's aggression (0..1) under either spelling of the key, `Aggressiveness` or the shipped files'
    /// `Aggressivness`; `None` when it has neither. Only Rivals reads it (`racecraft::Character::for_driver`): `temper.aggression`
    /// keeps the original's quirk (the parser looks for the first spelling only, so every shipped driver sits at 0.5).
    pub aggression_raw: Option<f32>,
    /// CHEAT avenger / zx (0x412aa4, #322): the minimap draws this racer's dot as a ninja. Set by the caller
    /// once per race (`cheats::ninja_marker`), never saved, not in recordings.
    pub ninja_marker: bool,
}

pub struct Racer {
    pub car_id: u32,
    pub driver: Driver,
    /// c[0xc4]: seconds with too few wheels down (`reset_timers`, 0x40d854: reset after 8 s)
    pub airborne_s: f32,
    /// c[0xc0]: seconds upside down against the world (`reset_timers`, 0x40d854: reset after 2 s)
    pub flip_s: f32,
    /// AI stuck timer (0x40d854 +0xbc/+0xf8): armed by the reverse manoeuvre, cleared above
    /// 15 m/s, reset after 8 s when the car is more than `AI_RESET_HIDDEN` from the human (`stuck_timer`, `stuck_due`)
    stuck: Option<f32>,
    /// RIVALS (#593): the furthest lap distance and the seconds since it last advanced (`lost_timer`)
    lost: (f32, f32),
    pub car: Car,
    pub progress: Progress,
    /// the game AI; for the human player it only tracks position (traffic data for others)
    pub ai: GameAi,
    pub human: bool,
    /// unscaled gear tops / acc force, for the rubber band and the start spread (`scale_power`)
    base_gear_top: Vec<f32>,
    base_acc: f32,
    pub telemetry: Telemetry,
    /// this frame's brake input (0..1), for the brake lights
    pub brake: f32,
    /// a car posed from outside (Ghost mode's recorded cars, `demo::drive_remote`): no physics step,
    /// no collisions, no respawn, in the original a remote network car (driver type `car+0x1c` = 1, copied to `c[0x8c]`;
    /// the world step skips its body, 0x481040) [O].
    /// Its lap progress still runs.
    pub remote: bool,
    /// a network car (#7, `Race::load_net`): `remote`, posed by the race itself from its owner's samples every substep
    pub net: Option<NetCar>,
    /// how often `Race::respawn` moved this car (a network car's samples carry it: a change is a teleport)
    pub respawns: u32,
    /// network races: the net time (`Race::net_clock_ms`) until which this car passes through the others (its respawn)
    ghost_until_ms: f64,
    /// #578, a weekly run (our design): the grid slot has no driver (an empty seat, or a run of another week). Not
    /// drawn, heard or shown anywhere eliminated cars are not (`absent`); `netplay` drops its samples
    pub vacant: bool,
}

/// What a racer changes while the race runs (rewind; the rest of `Racer` is fixed at load).
#[derive(Clone)]
struct RacerState {
    airborne_s: f32,
    flip_s: f32,
    stuck: Option<f32>,
    lost: (f32, f32),
    car: Car,
    progress: Progress,
    ai: crate::ai::AiState,
    telemetry: Telemetry,
    brake: f32,
}

/// The race's moving state at one instant (`Race::snapshot`): motorview's rewind.
#[derive(Clone)]
pub struct Snapshot {
    racers: Vec<RacerState>,
    countdown: f32,
    clock_ms: f64,
    ai_vector: [f32; 11],
    props: crate::props::PropState,
    acc: f32,
    prev: Vec<ViewPose>,
    last_dt: f32,
    water: crate::water::WaterState,
}

/// Which AI parameter row of the .trk a race uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiRow {
    /// AI1..AI3 by difficulty
    Difficulty(Difficulty),
    /// AID0..AID3: league races use the human's division (0x458ecf)
    Division(u32),
}

/// Difficulty: index into AI1..AI3 of the .trk. `Beginner` is ours (not in the original): the
/// Easy row slowed down by `beginner_row`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Difficulty {
    Easy = 0,
    Medium = 1,
    Hard = 2,
    Beginner = 3,
}

impl Difficulty {
    /// `beginner` / `easy` / `medium` / `hard`, any case (the command-line word).
    pub fn parse(s: &str) -> Option<Difficulty> {
        match s.trim().to_ascii_lowercase().as_str() {
            "beginner" => Some(Difficulty::Beginner),
            "easy" => Some(Difficulty::Easy),
            "medium" => Some(Difficulty::Medium),
            "hard" => Some(Difficulty::Hard),
            _ => None,
        }
    }
}

/// How the AI cars drive (#577, our design, not in the original). `Classic` is the original's driver (`GameAi::drive`,
/// 0x407800) exactly; `Rivals` adds the racecraft layer (`racecraft.rs`: drivers with a character) on top of it. A
/// gameplay setting, not a render one: F9 / Remaster does not touch it. Saved as `AiStyle classic|rivals`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AiStyle {
    #[default]
    Classic,
    Rivals,
}

impl AiStyle {
    /// The settings.cfg / command-line word.
    pub fn name(self) -> &'static str {
        match self {
            AiStyle::Classic => "classic",
            AiStyle::Rivals => "rivals",
        }
    }

    /// The label in the menus.
    pub fn label(self) -> &'static str {
        match self {
            AiStyle::Classic => "Classic",
            AiStyle::Rivals => "Rivals",
        }
    }

    /// `classic` / `rivals`, any case.
    pub fn parse(s: &str) -> Option<AiStyle> {
        match s.trim().to_ascii_lowercase().as_str() {
            "classic" => Some(AiStyle::Classic),
            "rivals" => Some(AiStyle::Rivals),
            _ => None,
        }
    }

    /// The other one (the menu's switch).
    pub fn toggled(self) -> AiStyle {
        match self {
            AiStyle::Classic => AiStyle::Rivals,
            AiStyle::Rivals => AiStyle::Classic,
        }
    }
}

/// The race's weather (#201, our design, not in the original). `Rain` makes the paved surfaces slippery (`World::wet`,
/// `Car::grip`); the Remaster picture and the rain sound follow it. A race is dry unless it is rolled or asked wet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Weather {
    #[default]
    Dry,
    /// Light rain (#201 phase 4d): the same wet grip as `Rain`; only the picture and the sound are lighter.
    LightRain,
    /// Heavy rain: the storm.
    Rain,
}

impl Weather {
    /// The command-line / file word.
    pub fn name(self) -> &'static str {
        match self {
            Weather::Dry => "dry",
            Weather::LightRain => "light",
            Weather::Rain => "rain",
        }
    }

    /// The label in the menus.
    pub fn label(self) -> &'static str {
        match self {
            Weather::Dry => "Dry",
            Weather::LightRain => "Light rain",
            Weather::Rain => "Heavy rain",
        }
    }

    /// `dry` / `light` / `rain`, any case.
    pub fn parse(s: &str) -> Option<Weather> {
        match s.trim().to_ascii_lowercase().as_str() {
            "dry" => Some(Weather::Dry),
            "light" => Some(Weather::LightRain),
            "rain" | "wet" | "heavy" => Some(Weather::Rain),
            _ => None,
        }
    }

    pub fn wet(self) -> bool {
        self != Weather::Dry
    }
}

/// Race rules. `Elimination` is our design (Knockout mode, not in the original): laps = cars - 1
/// and the last car over the line at the end of each lap is out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Rules {
    #[default]
    Normal,
    Elimination,
}

pub struct Race {
    /// the track's number (`Game/TrackN.trk`)
    pub track: u32,
    pub world: World,
    pub line: Centreline,
    pub ai_line: aidat::RacingLine,
    /// RIVALS (#577 phase 5): ai.dat's own line. `ai_line` is the line the cars follow: this one under Classic, the
    /// racing line made from it under Rivals (`set_ai_style`, `raceline::optimise`)
    ai_file_line: aidat::RacingLine,
    pub racers: Vec<Racer>,
    pub laps: u32,
    pub rules: Rules,
    /// seconds left before GO
    pub countdown: f32,
    /// race clock in ms since GO
    pub clock_ms: f64,
    /// dev/test hook (headless `--autopilot`): the human's car is driven by the AI
    pub autopilot: bool,
    /// `AIGoalWheel` of the .trk (TrackDef+0x143c): the steering of a finished AI car (`finished_input`), 0 if missing
    pub goal_wheel: f32,
    /// #609 (design choice, cine): scripted stops, a car braked to a halt at a point of the lap (`Stop`, `Race::set_stop`)
    pub stops: Vec<Stop>,
    /// The AI start spread of the first 7 s after GO (`start_spread`, #481); on in every race. Off only as a dev hook
    /// (`aicompare --no-start-spread`, the before / after check).
    pub start_spread: bool,
    grid: Grid,
    /// active AI parameter vector (0x74e890)
    pub ai_vector: [f32; 11],
    /// scene objects (SceneName): animated scenery and props
    pub props: Props,
    /// REMASTER (#674): the world fill's static solids (`set_solids`); empty in a Classic race
    solids: crate::solids::Solids,
    /// the track's goal camera (eye, look-at point), game space
    pub goal_camera: Option<(Vec3, Vec3)>,
    /// the TV camera's stations (`CameraSplineName`); empty if the track has none
    pub tv_camera: Vec<crate::tvcam::TvKey>,
    /// the start fly-by's eye splines (`StartSpline1/2`)
    pub start_camera: crate::startcam::StartCamera,
    /// CHEAT gulliver: the size of every car and the feel of the human's (1.0 = the original;
    /// `set_car_scale`)
    pub car_scale: (f32, f32),
    /// the original's driver/team name cheat of this race (`cheats::NameCheat::of`, 08 §8.14); set by
    /// the caller when the race is handed over, rebuilt for every race, never saved, not in snapshots
    pub name_cheat: Option<crate::cheats::NameCheat>,
    /// diagnosis (aicompare, #381): the other cars collide with the remote cars too. A remote car is posed from outside
    /// every frame, so it pushes the others and keeps its recorded motion. Off in the game (Ghost mode's cars are ghosts)
    pub solid_remote: bool,
    /// #560: a network car knocks the props too (our copy of them; props are not synced). #578: off in a weekly run,
    /// whose other cars are ghosts of other runs (design choice)
    pub remote_props: bool,
    /// the spring length and rate factors the cars are at (demon / grem, #313; (1, 1) = as loaded)
    susp: (f32, f32),
    /// design choice (#374): the fixed physics tick in seconds (`set_fixed_tick`); `None` steps once per rendered
    /// frame like the original (0x4814ac), whose damper then follows the frame rate
    tick_s: Option<f32>,
    /// the same tick as `set_fixed_tick` was given it, in Hz (`fixed_hz`: the replay header keeps it exactly)
    tick_hz: Option<f32>,
    /// real time stepped on the fixed tick minus the frames' time, seconds, in (-tick, 0] after a frame: the ticks run
    /// up to the frame's end and the view is drawn `-acc` before the latest tick
    acc: f32,
    /// the cars' view poses at the start of the latest tick (`view_pose`); empty = the current poses
    prev: Vec<ViewPose>,
    /// how many ticks the latest `step_as` ran (the variable path: always 1)
    ticks_last_frame: u32,
    /// the latest frame's length on the per-frame path, real seconds (its start poses are `prev`)
    last_dt: f32,
    /// motorview cine (#423): how far the drawn moment lies before the end of the latest frame, real seconds
    /// (`set_view_lead`); 0 outside the cine tool, cleared by every step
    view_lead: f32,
    /// a network race (#7, `load_net`): one local car, the others network cars
    net: bool,
    /// RIVALS (phase 5): `ai_line` is the racing line
    ai_line_racing: bool,
    /// RIVALS (phase 6): the track's alternative routes, each as the racing line a car follows on it (`set_routes`;
    /// none under Classic, on a track without, or with `routes::ROUTES` off)
    pub ai_routes: Vec<crate::ai::RouteLine>,
    /// the racing line as solved and the obstacles it was solved round (the routes' lines are made from them), and the
    /// main line's practice table
    ai_solved: Option<crate::raceline::Solved>,
    /// #587: the file's line on its paved road (`paved_line`), as the racing line was solved on it: the routes are
    /// spliced into it, so that away from a route its line comes back to the main one
    ai_road: Option<aidat::RacingLine>,
    ai_obstacles: Vec<crate::raceline::Obstacle>,
    /// RIVALS (#582): where the practising cars fly (the track's flights file): the racing line runs straight there
    ai_flights: Vec<crate::flights::Zone>,
    ai_caps: Option<Vec<f32>>,
    /// RIVALS (#577): how the AI cars drive, set by `set_ai_style` (Classic until then); a recording keeps it
    ai_style: AiStyle,
    /// RIVALS (#593): a car that gets nowhere is put back (`lost_timer`); the practice benches turn it off
    lost_reset: bool,
    /// Rain (#744 phase 4): where the AI drivers read the water on their lines (`ai_water`): per line (the main one,
    /// then the routes'), three points per node, on the node and `AI_WATER_BAND` either side across (about the wheels);
    /// empty until needed
    ai_water_pts: Vec<Vec<[Vec3; 3]>>,
    /// Rain (#744 phase 4): the water step whose depths the drivers have (`None` inside: none, the water is off);
    /// `None` = hand them again at the next step
    ai_water_sent: Option<Option<u32>>,
    /// RIVALS: the corner speed of the track's Hard level (AI3) over this race's level: the room an attacker has to push
    /// (`GameAi::set_headroom`)
    ai_headroom: f32,
    /// RIVALS (#617): the same for the track's Easy row: where a row between Easy and Hard sits (`levels::driven`)
    ai_easy: f32,
    /// RIVALS (#618): the AI row of the race (the League final is `AiRow::Division(0)`)
    ai_row: AiRow,
    /// RIVALS (#618): the car model the final's AI is paced against when no human drives (a bench, `set_pace_car`)
    pace_car: Option<u32>,
    /// diagnosis (`motorrace --stats`, #577): car-vs-car contacts since the race was built, one per pair per touch (the
    /// hulls overlap after a substep in which they did not). Not in snapshots, no effect on the sim
    pub car_contacts: u32,
    /// the wet race's strength (#201 phase 4d): `Rain` or `LightRain`; read only while `world.wet`
    light_rain: bool,
    /// the pairs whose hulls overlapped after the last substep, a bit per pair (`pair_bit`)
    touching: u128,
}

/// What the renderer draws of a car, between two physics ticks (`Race::view_pose`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewPose {
    pub pos: Vec3,
    pub rot: glam::Mat3,
    pub wheel_ext: [f32; 4],
    pub steer_smooth: f32,
}

impl ViewPose {
    pub fn of(car: &Car) -> ViewPose {
        ViewPose { pos: car.pos, rot: car.rot, wheel_ext: car.wheel_ext, steer_smooth: car.steer_smooth }
    }

    /// `self` at t = 0, `b` at t = 1: positions, wheels and steering lerped, the rotation slerped.
    pub fn lerp(&self, b: &ViewPose, t: f32) -> ViewPose {
        let (qa, qb) = (glam::Quat::from_mat3(&self.rot), glam::Quat::from_mat3(&b.rot));
        ViewPose {
            pos: self.pos.lerp(b.pos, t),
            rot: glam::Mat3::from_quat(qa.slerp(qb, t)),
            wheel_ext: std::array::from_fn(|i| self.wheel_ext[i] + (b.wheel_ext[i] - self.wheel_ext[i]) * t),
            steer_smooth: self.steer_smooth + (b.steer_smooth - self.steer_smooth) * t,
        }
    }
}

motor_tune::tunable! {
    /// Design choice (#374): the fixed physics tick of the game, ticks per second. 60 Hz is the game's per-frame
    /// stepping at 60 fps exactly; the damper keeps its 1/90 s scaling (`SUSP_DAMP_REF_H3`), the original's ~30 fps feel.
    /// range: 30..240
    /// unit: Hz
    /// applies: restart
    pub PHYSICS_HZ: f32 = 60.0;
}

motor_tune::tunable! {
    /// CHEAT gulliver (ours, 08 §8.14): the cars' size while the cheat is on. A race takes it when the cheat is set.
    /// range: 0.05..1
    /// applies: restart
    pub GULLIVER_SCALE: f32 = 0.2;
    /// CHEAT gulliver: the human's car turns, rolls and pitches like a car of this size
    /// (`CarParams::scaled`; 1.0 = the full-size response, `GULLIVER_SCALE` = a car scaled for real)
    /// [design choice]. AI cars keep 1.0: the game's AI steers for the full-size response, and at
    /// 0.6 its races took 10-35 % longer with resets (motorrace, #140).
    /// range: 0.05..1
    /// applies: restart
    pub GULLIVER_FEEL: f32 = 0.6;
}

/// The AI parameter vector of a race (04 §4.3): the .trk's AI1..AI3 by difficulty, or AID0..AID3
/// by division; the defaults from 0x4210xx fill what the file leaves out.
pub fn ai_vector(trk: &cfg::Config, row: AiRow) -> [f32; 11] {
    let key = match row {
        AiRow::Difficulty(Difficulty::Easy | Difficulty::Beginner) => "AI1".to_string(),
        AiRow::Difficulty(Difficulty::Medium) => "AI2".to_string(),
        AiRow::Difficulty(Difficulty::Hard) => "AI3".to_string(),
        AiRow::Division(n) => format!("AID{}", n.min(3)),
    };
    let mut v = [7.0, 0.0, 7.0, 0.0, 10.0, 1.0, 0.95, 1.0, 3.0, 18.0, 0.0];
    if let Some(e) = trk.get(&key) {
        for (k, x) in v.iter_mut().enumerate() {
            if let Some(y) = e.f32(k) {
                *x = y;
            }
        }
    }
    if row == AiRow::Difficulty(Difficulty::Beginner) {
        beginner_row(&mut v);
    }
    v
}

// Beginner level [design choice, ours]: the track's Easy row with the corner speed law and the
// corner target speed scaled down (`a[8]`, `a[9]`) and the car's speed / acceleration levels
// blended towards weak ones (`a[0..4]`, the blend of 0x40ccc0); the rubber band and the grip and
// brake terms stay as on Easy. The AI cars are about `BEGINNER_*` slower per lap than Easy
// (motorrace, 04 §4.3). A race takes these when it is built.
motor_tune::tunable! {
    /// Beginner level [design choice]: the factor on the corner speed law (`a[8]`).
    /// range: 0.2..1
    /// applies: restart
    BEGINNER_CORNER_GRIP: f32 = 0.55;
    /// Beginner level [design choice]: the factor on the corner target speed (`a[9]`).
    /// range: 0.2..1
    /// applies: restart
    BEGINNER_CORNER_BASE: f32 = 0.75;
    /// Beginner level [design choice]: the speed level the cars are blended towards (`a[0]`).
    /// range: 0..10
    /// applies: restart
    BEGINNER_SPEED_LEVEL: f32 = 3.0;
    /// Beginner level [design choice]: how far the speed level is blended towards `BEGINNER_SPEED_LEVEL` (`a[1]`).
    /// range: 0..1
    /// applies: restart
    BEGINNER_SPEED_BLEND: f32 = 0.7;
    /// Beginner level [design choice]: the acceleration level the cars are blended towards (`a[2]`).
    /// range: 0..10
    /// applies: restart
    BEGINNER_ACC_LEVEL: f32 = 3.0;
    /// Beginner level [design choice]: how far the acceleration level is blended towards `BEGINNER_ACC_LEVEL` (`a[3]`).
    /// range: 0..1
    /// applies: restart
    BEGINNER_ACC_BLEND: f32 = 0.7;
}

fn beginner_row(v: &mut [f32; 11]) {
    (v[0], v[1]) = (BEGINNER_SPEED_LEVEL.get(), BEGINNER_SPEED_BLEND.get());
    (v[2], v[3]) = (BEGINNER_ACC_LEVEL.get(), BEGINNER_ACC_BLEND.get());
    v[8] *= BEGINNER_CORNER_GRIP.get();
    v[9] *= BEGINNER_CORNER_BASE.get();
}

fn first_value(c: &cfg::Config, k: &str) -> Result<String, String> {
    c.get(k).and_then(|e| e.values.first().cloned()).ok_or(format!("track file: no {k}"))
}

impl Race {
    /// The moving state (cars, AI, progress, scene objects, clocks); the world is not part of it.
    pub fn snapshot(&self) -> Snapshot {
        let racers = self
            .racers
            .iter()
            .map(|r| RacerState { airborne_s: r.airborne_s, flip_s: r.flip_s, stuck: r.stuck, lost: r.lost, car: r.car.clone(), progress: r.progress.clone(), ai: r.ai.state(), telemetry: r.telemetry, brake: r.brake })
            .collect();
        Snapshot { racers, countdown: self.countdown, clock_ms: self.clock_ms, ai_vector: self.ai_vector, props: self.props.state(), acc: self.acc, prev: self.prev.clone(), last_dt: self.last_dt, water: self.world.water_state.clone() }
    }

    /// Go back to a snapshot of this race. The cars keep the race's current size (`car_scale`).
    pub fn restore(&mut self, s: &Snapshot) {
        let g = self.world.gravity;
        let (scale, feel) = self.car_scale;
        for (r, d) in self.racers.iter_mut().zip(&s.racers) {
            (r.airborne_s, r.flip_s, r.stuck, r.lost, r.car, r.progress, r.telemetry, r.brake) = (d.airborne_s, d.flip_s, d.stuck, d.lost, d.car.clone(), d.progress.clone(), d.telemetry, d.brake);
            r.ai.set_state(&d.ai);
            let feel = if r.human { feel } else { 1.0 };
            if !r.remote && (r.car.p.scale, r.car.p.feel) != (scale, feel) {
                r.car.rescale(scale, feel, g);
            }
        }
        (self.countdown, self.clock_ms, self.ai_vector) = (s.countdown, s.clock_ms, s.ai_vector);
        self.props.set_state(&s.props);
        (self.acc, self.prev, self.last_dt, self.view_lead) = (s.acc, s.prev.clone(), s.last_dt, 0.0);
        self.world.water_state = s.water.clone();
        // (the drivers' water follows the water's: handed again at the next step)
        self.ai_water_sent = None;
    }

    /// `cars[i]` goes to grid slot `i`; `player` is the slot driven by the caller (or none).
    pub fn load(root: &Path, track: u32, cars: &[u32], player: Option<usize>, laps: Option<u32>) -> Result<Race, String> {
        Self::load_with(root, track, cars, player, laps, Difficulty::Medium)
    }

    pub fn load_with(root: &Path, track: u32, cars: &[u32], player: Option<usize>, laps: Option<u32>, difficulty: Difficulty) -> Result<Race, String> {
        Self::load_field(root, track, cars, player, laps, AiRow::Difficulty(difficulty), None)
    }

    /// `drivers[i]` drives slot `i` (None: the profiles in file order, as before).
    pub fn load_field(root: &Path, track: u32, cars: &[u32], player: Option<usize>, laps: Option<u32>, row: AiRow, drivers: Option<&[Driver]>) -> Result<Race, String> {
        Self::load_inner(root, track, cars, player, laps, row, drivers, false)
    }

    /// A network race (#7): slot `me` is the local human car, every other slot a network car (`Racer::net`), posed from
    /// its owner's samples (`push_net_sample`) and solid to the local car. `drivers[i]` names slot `i` (the local
    /// slot keeps the player's driver, as in `load_field`). The AI row only sets up the cars' traffic tracking.
    /// Scene objects listed in `props::NET_REMOVED` are left out (#706).
    pub fn load_net(root: &Path, track: u32, cars: &[u32], me: usize, laps: Option<u32>, drivers: Option<&[Driver]>) -> Result<Race, String> {
        Self::load_net_row(root, track, cars, me, laps, AiRow::Difficulty(Difficulty::Medium), drivers)
    }

    /// `load_net` on the AI row `row` (#818): the row also sets how fast the local car drives under `autopilot`
    /// (`ai_level`, `GameAi`'s vector), which a network bot (motornetbot `--difficulty`) needs.
    pub fn load_net_row(root: &Path, track: u32, cars: &[u32], me: usize, laps: Option<u32>, row: AiRow, drivers: Option<&[Driver]>) -> Result<Race, String> {
        Self::load_inner(root, track, cars, Some(me), laps, row, drivers, true)
    }

    #[allow(clippy::too_many_arguments)]
    fn load_inner(root: &Path, track: u32, cars: &[u32], player: Option<usize>, laps: Option<u32>, row: AiRow, drivers: Option<&[Driver]>, net: bool) -> Result<Race, String> {
        let trk = fs::config(root, &format!("Game/Track{track}.trk"))?;
        let world = World::load(root, track)?;
        let line = crate::race::load_centreline(root, &trk)?;
        let ai_line = aidat::parse(&fs::read(root, &format!("{}/AI/ai.dat", first_value(&trk, "AITrackName")?))?).map_err(|e| e.to_string())?;
        let grid = match trk.get("StartGrid").map(|e| (e.f32(0), e.f32(1), e.f32(2), e.f32(3))) {
            Some((Some(row), Some(goal), Some(space), Some(tint))) => Grid { row, goal, space, tint },
            _ => Grid::default(),
        };
        let laps = laps.unwrap_or_else(|| trk.get("Laps").and_then(|e| e.i64(0)).unwrap_or(3) as u32);
        let ai_vector = ai_vector(&trk, row);
        // RIVALS: corner speed goes with the root of AI[8] (`GameAi::target`)
        let hard_a8 = self::ai_vector(&trk, AiRow::Difficulty(Difficulty::Hard))[8];
        let ai_headroom = (hard_a8 / ai_vector[8].max(1e-3)).sqrt();
        let ai_easy = (hard_a8 / self::ai_vector(&trk, AiRow::Difficulty(Difficulty::Easy))[8].max(1e-3)).sqrt();
        let goal_wheel = trk.get("AIGoalWheel").and_then(|e| e.f32(0)).unwrap_or(0.0);
        let profiles = if drivers.is_none() { load_drivers(root) } else { Vec::new() };
        let mut racers = Vec::new();
        for (slot, &id) in cars.iter().enumerate() {
            let cfg = fs::config(root, &format!("Game/car{id:02}.car"))?;
            let human = Some(slot) == player;
            // a network car is another player's: the human car's parameters and hull (`ai_driver` off: the roof points)
            let netcar = net && !human;
            let mut params = if human || netcar { CarParams::from_config(&cfg)? } else { CarParams::for_ai(&cfg, &ai_vector)? };
            // the car's hull for contacts with props; the box over its corners stays when the file is missing
            if let Some(h) = cfg.get("CollisionName").and_then(|e| e.values.first()).and_then(|n| fs::read(root, n).ok()).and_then(|b| motor_data::col::parse(&b).ok()) {
                params.hull = Hull::from_col(&h);
            }
            // CLASSIC 0x409033 / 0x409039: the traffic size A+0x44 / A+0x48 comes from the table at 0x4a7db0, 2.1 x 4.4
            // for every slot, not from the car file's Width / Length [O, #379]
            let (width, length) = (crate::ai::TRAFFIC_WIDTH.get(), crate::ai::TRAFFIC_LENGTH.get());
            let driver = if human {
                Driver { name: "Player".into(), nick: "You".into(), picture: "Game/player.tga".into(), colour: [60, 100, 255], car_colours: None, temper: Temper::default(), aggression_raw: None, ninja_marker: false }
            } else if let Some(d) = drivers {
                d.get(slot).cloned().unwrap_or_default()
            } else {
                profiles.get(slot % profiles.len().max(1)).cloned().unwrap_or_default()
            };
            let ai = GameAi::new(&ai_line, &ai_vector, params.mass, driver.temper, slot, width, length);
            let (base_gear_top, base_acc) = (params.gear_top.clone(), params.acc_force);
            let net_car = netcar.then(|| NetCar::new(params.ride_height()));
            let mut car = Car::new(params, Vec3::ZERO, Vec3::Z);
            car.ai_driver = !human && !netcar;
            let progress = Progress::new(&line, laps, Vec3::ZERO);
            racers.push(Racer { car_id: id, driver, airborne_s: 0.0, flip_s: 0.0, stuck: None, lost: (f32::NAN, 0.0), car, progress, ai, human, base_gear_top, base_acc, telemetry: Telemetry::default(), brake: 0.0, remote: netcar, net: net_car, respawns: 0, ghost_until_ms: f64::NEG_INFINITY, vacant: false });
        }
        let mut props = Props::load(root, &trk)?;
        if net {
            props.drop_for_net(track);
        }
        // `GoalCamera x y z lx ly lz`: eye and look-at point (TrackDef +0x1440) [O]
        let goal_camera = trk.get("GoalCamera").and_then(|e| {
            let v: Option<Vec<f32>> = (0..6).map(|i| e.f32(i)).collect();
            v.map(|v| (Vec3::new(v[0], v[1], v[2]), Vec3::new(v[3], v[4], v[5])))
        });
        // `CameraSplineName`: the TV camera's motion (TrackDef +0x908 → +0x1d90, 0x45ea6d) [O], or the user's override (#424)
        let tv_camera = crate::tvcam::load(root, track, &trk);
        // `BasePath\StartSpline1/2`: the grid-to-start fly-by motions (TrackDef +0x1108 / +0x1208, 0x45ea6d) [O]
        let start_spline = |k: &str| {
            let path = format!("{}\\{}", first_value(&trk, "BasePath").ok()?, first_value(&trk, k).ok()?);
            let t = motor_data::tbl::load(&fs::read(root, &path).ok()?, None).ok()?;
            cfg::parse_lwmo(&t.data).ok()
        };
        let start_camera = crate::startcam::StartCamera::new(start_spline("StartSpline1"), start_spline("StartSpline2"));
        let mut race = Race { track, world, line, ai_file_line: ai_line.clone(), ai_line, racers, laps, rules: Rules::Normal, countdown: COUNTDOWN, clock_ms: 0.0, autopilot: false, start_spread: true, goal_wheel, stops: Vec::new(), grid, ai_vector, props, solids: crate::solids::Solids::default(), goal_camera, tv_camera, start_camera, car_scale: (1.0, 1.0), name_cheat: None, solid_remote: net, remote_props: true, susp: (1.0, 1.0), tick_s: None, tick_hz: None, acc: 0.0, prev: Vec::new(), ticks_last_frame: 0, last_dt: 0.0, view_lead: 0.0, net, ai_style: AiStyle::Classic, lost_reset: true, ai_water_pts: Vec::new(), ai_water_sent: None, ai_line_racing: false, ai_routes: Vec::new(), ai_solved: None, ai_road: None, ai_obstacles: Vec::new(), ai_flights: Vec::new(), ai_caps: None, ai_headroom, ai_easy, ai_row: row, pace_car: None, car_contacts: 0, touching: 0, light_rain: false };
        race.restart();
        Ok(race)
    }

    /// RIVALS (#593): put back a Rivals car that gets nowhere along the lap (`AI_LOST_AFTER`); on by default. The practice
    /// benches turn it off: they keep their own bookkeeping of a car that is put back.
    pub fn set_lost_reset(&mut self, on: bool) {
        self.lost_reset = on;
    }

    /// Rain (#201): the race's weather. Call it right after the race is built, before the other setters and the first
    /// step. `Dry` is the race as loaded and touches nothing (a dry race is bit-identical to one that never called it);
    /// `Rain` wets the world and runs the grid drop (`restart`) again, so the cars settle on wet grip exactly as a restart
    /// and a replay of the race do. A network race takes the weather the server sent with its grid (#638: every game
    /// drives the same); only `switch_weather` refuses one.
    pub fn set_weather(&mut self, w: Weather) {
        self.light_rain = w == Weather::LightRain;
        if w.wet() == self.world.wet {
            return;
        }
        self.world.wet = w.wet();
        if self.world.wet {
            self.ensure_water();
        }
        self.ai_weather();
        self.restart();
    }

    /// REMASTER (#674): the race's static solids (the world fill's lamp posts and `Solid` pieces), locked for the race:
    /// call it right after the race is built (after `set_weather`, before `set_rules` / `set_ai_style`). A network race
    /// takes none (no agreement on the list yet, #677). A solid over a grid slot is left out with a warning (a car must
    /// not start inside one). When the Rivals line is solved already it is solved again round them. An empty list is
    /// the race as loaded: nothing of the race changes.
    ///
    /// REMASTER (#687 phase 3): the `Solid::Cut`s in the list go to `World::cuts` (the track's walls in them stop
    /// counting; no grid test: a cut never takes the floor).
    pub fn set_solids(&mut self, list: Vec<crate::solids::Solid>) {
        if self.net {
            return;
        }
        let (cuts, list): (Vec<_>, Vec<_>) = list.into_iter().partition(crate::solids::Solid::is_cut);
        self.world.cuts = crate::solids::Cuts::new(cuts);
        let spawns: Vec<(Vec3, f32)> = (0..self.racers.len()).map(|i| (self.grid_spawn(i).0, self.racers[i].car.p.radius())).collect();
        let all = crate::solids::Solids::new(list);
        let mut kept = Vec::new();
        for (i, s) in all.list().iter().enumerate() {
            if let Some(&(p, _)) = spawns.iter().find(|&&(p, r)| all.near(p, r + 1.0, 3.0).contains(&i)) {
                log::warn!(target: "phys", "solid {i} stands over a grid slot at ({:.1}, {:.1}, {:.1}): left out", p.x, p.y, p.z);
            } else {
                kept.push(*s);
            }
        }
        self.solids = crate::solids::Solids::new(kept);
        if self.ai_line_racing {
            self.ai_line_racing = false;
            self.set_ai_style(self.ai_style);
        }
    }

    /// REMASTER: the world fill's drivable surfaces (its pieces with a `Surface`), for the whole race: call it with
    /// `set_solids`, before `set_ai_style`. The cars' wheels and hulls meet them as they meet the track's own faces. The
    /// racing line, the laps and the respawns stay the track's. A network race takes none, as with `set_solids`: every
    /// player's game would have to agree on them. An empty mesh is the race as loaded.
    pub fn set_ground(&mut self, mesh: crate::ground::Mesh) {
        if !self.net {
            self.world.set_ground(mesh);
        }
    }

    /// The fill's surfaces the race drives on (`set_ground`), for the recorders.
    pub fn ground(&self) -> &crate::ground::Mesh {
        self.world.ground.mesh()
    }

    /// The race's static solids (`set_solids`) and then its cuts, for the recorders.
    pub fn solids(&self) -> Vec<crate::solids::Solid> {
        self.solids.list().iter().chain(self.world.cuts.list()).copied().collect()
    }

    /// Rain (#201 phase 4d): change the weather of the running race without a restart (motorview's F11 switch); the grip
    /// is the same in light and heavy rain.
    pub fn switch_weather(&mut self, w: Weather) {
        if self.net {
            return;
        }
        self.light_rain = w == Weather::LightRain;
        if w.wet() != self.world.wet {
            self.world.wet = w.wet();
            if self.world.wet && self.world.water.is_none() {
                // the rain starts now: the road is dry until it does
                self.ensure_water();
                self.world.water_state = self.world.water.as_ref().map(|m| m.empty_state(self.water_ticks_now())).unwrap_or_default();
            }
            self.ai_weather();
        }
    }

    /// Rain (#744): build the track's water map if the race has none yet (once per race: it is the same all race long).
    fn ensure_water(&mut self) {
        if self.world.water.is_none() {
            self.world.water = Some(std::sync::Arc::new(crate::water::WaterMap::build(&self.world)));
        }
    }

    /// Rain (#744): the water at the race's init: what `WATER_WARMUP` minutes of the race's rain left (none in a dry
    /// race), for a race with a water map.
    fn reset_water(&mut self) {
        let rate = self.water_rate();
        self.world.water_state = self.world.water.as_ref().map(|m| m.warm_state(rate)).unwrap_or_default();
    }

    /// The rain falling on the race now (m/s; `water::rain_rate`).
    fn water_rate(&self) -> f32 {
        crate::water::rain_rate(self.world.wet, self.light_rain)
    }

    /// The water steps due at the race clock (`since_init_s`).
    fn water_ticks_now(&self) -> u32 {
        (self.since_init_s() / crate::water::WATER_TICK.get().max(0.01)).floor() as u32
    }

    /// Rain (#744): step the water up to the race clock, `WATER_TICK` at a time (nothing in a race without a map).
    fn step_water(&mut self) {
        let (due, tick, rate) = (self.water_ticks_now(), crate::water::WATER_TICK.get().max(0.01), crate::water::rain_rate(self.world.wet, self.light_rain));
        let w = &mut self.world;
        let Some(map) = &w.water else { return };
        while w.water_state.ticks < due {
            map.step(&mut w.water_state, rate, tick);
            w.water_state.ticks += 1;
        }
    }

    /// Rain (#744): the track's water map and the race's water on it; `None` while the race was never wet.
    pub fn water(&self) -> Option<(&crate::water::WaterMap, &crate::water::WaterState)> {
        self.world.water.as_deref().map(|m| (m, &self.world.water_state))
    }

    /// Rain (#744): how deep the water stands on the road at `p` (m; `WaterMap::depth_at`); 0 without a map.
    pub fn water_depth_at(&self, p: Vec3) -> f32 {
        self.world.water.as_ref().map_or(0.0, |m| m.depth_at(&self.world.water_state, p))
    }

    /// Rain (#744): the water running over the road at `p` (`WaterMap::flow_at`); none without a map.
    pub fn water_flow_at(&self, p: Vec3) -> (glam::Vec2, f32) {
        self.world.water.as_ref().map_or((glam::Vec2::ZERO, 0.0), |m| m.flow_at(&self.world.water_state, p))
    }

    /// Rain (#736): whether a wet race grips as dry on the road under cover (`World::shelter_grip`; on from the load).
    /// A recording made before #736 turns it off (`Recording::load_race`), motorrace `--no-shelter` for a comparison.
    /// Call it before the first step.
    pub fn set_shelter_grip(&mut self, on: bool) {
        if self.world.shelter_grip == on {
            return;
        }
        self.world.shelter_grip = on;
        // (the drivers plan on the grip the race has)
        if self.world.wet {
            self.ai_weather();
        }
    }

    /// Rain (#744 phase 3): whether the puddles drag the cars and make their tyres float (`World::water_drag`; on from
    /// the load). A recording made before it turns it off (`Recording::load_race`), motorrace `--no-water` for a
    /// comparison. Call it before the first step.
    pub fn set_water_drag(&mut self, on: bool) {
        self.world.water_drag = on;
        self.ai_water_sent = None;
    }

    /// Rain (#640): every AI driver plans on the world's grip, wet or dry (`GameAi::set_weather`; a network car's AI
    /// only tracks the line).
    fn ai_weather(&mut self) {
        for r in self.racers.iter_mut().filter(|r| r.net.is_none()) {
            r.ai.set_weather(self.world.wet, self.world.hover, &self.world.materials);
        }
        self.ai_cover();
    }

    /// Rain (#736): where the AI's lines are under cover, for the drivers' plan (`GameAi::set_cover`): nothing unless the
    /// race is wet and grips as dry there. The ground under the line is walked from the first grid slot, so a call in the
    /// middle of a race reads the same road as one at the start.
    fn ai_cover(&mut self) {
        let on = self.world.wet && self.world.shelter_grip && !self.world.shelter.is_empty();
        let (main, routes) = if on && !self.racers.is_empty() {
            let ground = self.ai_main_ground();
            (self.open_along(&self.ai_line, &ground), self.ai_routes.iter().map(|r| self.open_along(&r.line, &r.ground)).collect::<Vec<_>>())
        } else {
            (Vec::new(), Vec::new())
        };
        for r in self.racers.iter_mut().filter(|r| r.net.is_none()) {
            r.ai.set_cover(&main, &routes);
        }
        // #744: the cover took the drivers' water with it (and the lines may be new)
        (self.ai_water_pts, self.ai_water_sent) = (Vec::new(), None);
    }

    /// Rain (#736): the ground under the AI's main line, walked from the first grid slot, so a call in the middle of a
    /// race reads the same road as one at the start.
    fn ai_main_ground(&self) -> Vec<f32> {
        if self.racers.is_empty() {
            return Vec::new();
        }
        let spawn = self.grid_spawn(0).0;
        let d2 = |k: usize| (self.ai_line.nodes[k].x - spawn.x).powi(2) + (self.ai_line.nodes[k].z - spawn.z).powi(2);
        let start = (0..self.ai_line.nodes.len()).min_by(|&a, &b| d2(a).total_cmp(&d2(b))).unwrap_or(0);
        self.ground_walk(&self.ai_line, start, spawn.y)
    }

    /// Rain (#744 phase 4): hand the AI drivers the water on their lines (`GameAi::set_water`) when the water has stepped
    /// since they last had it, and nothing more while the puddles do not drag (`World::water_drag`), the race is dry or
    /// the cars hover. A function of the water's state only, so a rewind hands the same.
    fn ai_water(&mut self) {
        let w = &self.world;
        let on = w.wet && w.water_drag && !w.hover && w.water.is_some() && crate::ai::AI_WATER_FLOAT.get() > 0.0;
        let key = on.then_some(w.water_state.ticks);
        if self.ai_water_sent == Some(key) {
            return;
        }
        self.ai_water_sent = Some(key);
        if on && self.ai_water_pts.is_empty() {
            let main = self.ai_main_ground();
            let pts = std::iter::once(water_points(&self.ai_line, &main)).chain(self.ai_routes.iter().map(|r| water_points(&r.line, &r.ground))).collect();
            self.ai_water_pts = pts;
        }
        // the float a tyre would have at full speed (the car's law, `Car::water_under`), the mean of the three points: the
        // car's grip goes with the mean float of its wheels
        let (map, state) = (self.world.water.as_deref(), &self.world.water_state);
        let (lo, hi) = (crate::car::WATER_FLOAT_DEPTH_LO.get(), crate::car::WATER_FLOAT_DEPTH_HI.get());
        let float = |d: f32| if d > 0.0 { crate::car::smoothstep(lo, hi, d) } else { 0.0 };
        let lines: Vec<Vec<f32>> = match map.filter(|_| on) {
            Some(map) => self.ai_water_pts.iter().map(|pts| pts.iter().map(|p| p.iter().map(|&q| float(map.depth_at(state, q))).sum::<f32>() / 3.0).collect()).collect(),
            None => Vec::new(),
        };
        let (main, routes) = lines.split_first().map_or((&[][..], &[][..]), |(m, r)| (m.as_slice(), r));
        for r in self.racers.iter_mut().filter(|r| r.net.is_none()) {
            r.ai.set_water(main, routes);
        }
    }

    /// Rain (#736): how open to the sky the road under every node of `line` is (`Shelter::open_at` at the `ground` height
    /// under it, `ground_under`); empty where the two do not match.
    pub fn open_along(&self, line: &aidat::RacingLine, ground: &[f32]) -> Vec<f32> {
        if ground.len() != line.nodes.len() {
            return Vec::new();
        }
        line.nodes.iter().zip(ground).map(|(q, &y)| self.world.shelter.open_at(Vec3::new(q.x, y, q.z))).collect()
    }

    /// The race's weather (`set_weather`).
    pub fn weather(&self) -> Weather {
        if self.world.wet {
            if self.light_rain {
                Weather::LightRain
            } else {
                Weather::Rain
            }
        } else {
            Weather::Dry
        }
    }

    /// RIVALS (#577): the AI cars drive in `style` from now on; call it right after the race is built, before the first
    /// step. `Classic` is the original's driver and the default. A network car only tracks the line and keeps the
    /// original code in either style; so does the human's car while a player drives it. Each car's character comes from
    /// its driver (`Character::for_driver`).
    pub fn set_ai_style(&mut self, style: AiStyle) {
        // RIVALS (phase 5): every car (the human's and a network car's trackers too: one frame for all offsets and
        // lanes) follows the racing line; back under Classic, the file's. Nothing is touched when the line stays
        let racing = style == AiStyle::Rivals && crate::raceline::LINE_BLEND.get() > 0.0;
        if racing != (self.ai_style == AiStyle::Rivals && self.ai_line_racing) {
            // the scene's rigid bodies (cones, sign boards) as they stand at the start: the line keeps clear of them
            let obstacles: Vec<crate::raceline::Obstacle> = self
                .props
                .props
                .iter()
                .filter(|p| matches!(p.kind, crate::props::Kind::Body { .. }))
                .map(|p| {
                    let m = &self.props.meshes[p.mesh];
                    let half = 0.5 * ((m.max.x - m.min.x) * p.pose.scale.x.abs()).max((m.max.z - m.min.z) * p.pose.scale.z.abs());
                    crate::raceline::Obstacle { x: p.pose.pos.x, z: p.pose.pos.z, radius: half }
                })
                // REMASTER (#674): and the fill's static solids
                .chain(self.solids.obstacles())
                .collect();
            // RIVALS (#582): where the practising cars fly, when the file is this ai.dat's: the line runs straight there
            let flights = if racing { crate::flights::text(self.track).and_then(|t| crate::flights::parse(&t, &self.ai_file_line)).unwrap_or_default() } else { Vec::new() };
            // #587: on the file's road where it is paved (`paved_line`); the file's line itself stays as it is (the
            // flights and the routes are keyed to it)
            let road = racing.then(|| self.paved_line());
            let solved = road.as_ref().and_then(|road| crate::raceline::solved(road, &obstacles, &flights));
            let line = solved.as_ref().map_or_else(|| self.ai_file_line.clone(), crate::raceline::Solved::line);
            // RIVALS (phase 8): the ground under the racing line, for the flights the drivers foresee
            let ground = if racing { self.ground_under(&line) } else { Vec::new() };
            let lift = crate::ai::lift_speeds(&line, &ground);
            // #599: the walls beside it, for the edge guard
            let walls = if racing { self.walls_beside(&line, &ground) } else { Vec::new() };
            for r in &mut self.racers {
                r.ai.set_line(&line, !racing);
                r.ai.set_ground(&ground, &lift);
                r.ai.set_walls(&walls);
            }
            self.ai_line = line;
            (self.ai_solved, self.ai_road, self.ai_obstacles, self.ai_flights, self.ai_caps) = (solved, road, obstacles, flights, None);
            // the track's practice table, when it is this line's (`practice`): every car its own (#583)
            let table = crate::practice::shipped(self.track).filter(|_| racing && crate::practice::PRACTICE.get() > 0.0);
            let accepted = table.is_some_and(|t| self.set_practice_table(t));
            if table.is_some() && !accepted && !self.solids.is_empty() {
                log::warn!(target: "ai", "the fill's solids narrow the road: the line moved and the track's practice table no longer fits it");
            }
            if !accepted {
                for r in &mut self.racers {
                    r.ai.set_caps(None);
                }
            }
            // RIVALS (phase 6): the track's alternative routes and what practice found on them
            let known = crate::routes::ROUTES.get() > 0.0;
            self.load_routes(crate::routes::shipped(self.track).filter(|_| racing && known), crate::practice::shipped_routes(self.track));
        }
        self.ai_line_racing = racing;
        self.ai_style = style;
        // (the human's car too: it only tracks the line while a player drives it, but under `autopilot` its AI drives,
        // and on the racing line the original's driver, whose steering is scaled to the file's radii, sits on the kerb)
        let level = self.ai_level();
        let handicap: Vec<f32> = self.racers.iter().map(|r| self.final_handicap(r.car_id)).collect();
        for (r, handicap) in self.racers.iter_mut().zip(handicap).filter(|(r, _)| r.net.is_none()) {
            r.ai.set_style(style, Character::for_driver(&r.driver));
            // RIVALS (#617): what this race's AI row drives of the practised speeds, and how far a driver's form drops
            // below it (Classic reads neither); #618: in the League final a car quicker than the player's drives
            // slower by the part of its edge that the final takes away
            r.ai.set_headroom(level.headroom * handicap);
            r.ai.set_form(level.form);
        }
        // RIVALS (phase 8): the track's surfaces, for the driver's model of its car; #640: on the race's grip
        self.ai_weather();
    }

    /// RIVALS (#618; the benches, never the game): pace the final's AI against this car model as if it were the
    /// player's (levelpace has no human). Call it before `set_ai_style`.
    pub fn set_pace_car(&mut self, car: Option<u32>) {
        self.pace_car = car;
    }

    /// RIVALS (#618, design choice): the factor on the headroom of a car of model `car` in the League final. The final's
    /// AI drives a Serpent the player cannot pick (the league car screen leaves it out), so on the practised laps
    /// (`practice::laps`) a car quicker than the player's car keeps `levels::FINAL_EDGE` of its lead. 1 for any other
    /// race, for a track without a practice table and for a car without a practised lap.
    fn final_handicap(&self, car: u32) -> f32 {
        let pace = self.pace_car.or_else(|| self.racers.iter().find(|r| r.human).map(|r| r.car_id)).filter(|_| self.ai_row == AiRow::Division(0));
        let Some(pace) = pace.filter(|_| self.ai_caps.is_some()) else { return 1.0 };
        let Some(laps) = crate::practice::shipped(self.track).map(crate::practice::laps) else { return 1.0 };
        let lap = |id: u32| laps.iter().find(|l| l.0 == id).map(|l| l.1);
        match (lap(car), lap(pace)) {
            (Some(own), Some(theirs)) if car != pace => crate::levels::final_headroom(own, theirs, crate::levels::FINAL_EDGE.get()),
            _ => 1.0,
        }
    }

    /// RIVALS (#617): what this race's AI row drives on this track: the track's Hard level (`levels::hard`, times the
    /// tunables `HARD_SHARE` and `FORM_SCALE`) taken to the row (`levels::driven`).
    pub fn ai_level(&self) -> crate::levels::Driven {
        let hard = crate::levels::hard(self.track);
        let hard = crate::levels::Level { share: hard.share * crate::racecraft::HARD_SHARE.get(), form: hard.form * crate::levels::FORM_SCALE.get() };
        crate::levels::driven(self.ai_headroom, self.ai_easy, hard)
    }

    /// RIVALS (#577 phase 6): the track's alternative routes from `routes` (a routes file, `routes::parse`) with what
    /// practice found on them in `table` (`practice::parse_routes`); `None`, or a text for another ai.dat: no routes.
    /// Each route becomes a racing line of its own (`raceline::route_line`): the main line but round the route. A
    /// route's speeds are the main table's with its own rows over them; one without a practised gain is known to the
    /// cars but never chosen (the practice bench forces it, `GameAi::route_force`). A race calls this with the embedded
    /// files (`set_ai_style`); returns the number of routes.
    pub fn set_routes(&mut self, routes: Option<&str>, table: Option<&str>) -> usize {
        let n = self.load_routes(routes, table);
        // #736: the new routes' lines under cover
        self.ai_cover();
        n
    }

    /// `set_routes` for `set_ai_style`, which hands the drivers their cover afterwards.
    fn load_routes(&mut self, routes: Option<&str>, table: Option<&str>) -> usize {
        self.ai_routes.clear();
        let mut list = routes.and_then(|t| crate::routes::parse(t, &self.ai_file_line)).unwrap_or_default();
        list.sort_by_key(|r| r.from);
        list.truncate(16);
        let tables = table.map(crate::practice::parse_routes).unwrap_or_default();
        // every route by itself, then every run of routes that follow each other closely as one way through
        let mut ways: Vec<(crate::routes::Route, u32)> = list.iter().enumerate().map(|(k, r)| (r.clone(), 1u32 << k)).collect();
        for a in 0..list.len() {
            for b in a + 1..list.len() {
                if list[b].from.saturating_sub(list[b - 1].range().end) >= crate::routes::CHAIN_GAP {
                    break;
                }
                let parts: Vec<&crate::routes::Route> = list[a..=b].iter().collect();
                if let Some(c) = crate::routes::chain(self.ai_road.as_ref().unwrap_or(&self.ai_file_line), &parts) {
                    ways.push((c, (a..=b).fold(0, |m, k| m | 1 << k)));
                }
            }
        }
        if let Some(solved) = self.ai_solved.as_ref() {
            for (r, parts) in &ways {
                let variant = crate::routes::splice(self.ai_road.as_ref().unwrap_or(&self.ai_file_line), r);
                let Some((line, _, _)) = crate::raceline::route_line(solved, &variant, &self.ai_obstacles, r.range()) else { continue };
                let Some((from, to)) = crate::routes::differing(&self.ai_line, &line) else { continue };
                let mut soft = vec![false; line.nodes.len()];
                for (k, q) in r.nodes.iter().enumerate() {
                    if let Some(s) = soft.get_mut(r.from + k) {
                        *s = q.soft;
                    }
                }
                // what practice found, when it was on this very line
                let found = tables.iter().find(|t| t.name == r.name && t.line == crate::practice::checksum(&line));
                let mut caps = self.ai_caps.clone();
                if let Some(t) = found {
                    let c = caps.get_or_insert_with(|| vec![f32::MAX; line.nodes.len()]);
                    for &(node, v) in &t.caps {
                        if let Some(slot) = c.get_mut(node) {
                            *slot = v;
                        }
                    }
                }
                let ground = self.ground_under(&line);
                let lift = crate::ai::lift_speeds(&line, &ground);
                self.ai_routes.push(crate::ai::RouteLine { name: r.name.clone(), line, from, to, caps, rows: found.map_or_else(Vec::new, |t| t.caps.clone()), gain: found.map_or(0.0, |t| t.gain), own: found.map_or_else(Vec::new, |t| t.cars.clone()), soft, parts: *parts, ground, lift });
            }
        }
        for r in &mut self.racers {
            r.ai.set_routes(&self.ai_routes, r.car_id);
        }
        self.ai_routes.len()
    }

    /// RIVALS (phase 8): the ground's height under every node of `line` (the collision mesh's), followed round the ring
    /// from the first car's node and height, each node's looked for from `GROUND_ABOVE` over the last one's: the road
    /// the cars are on, not a bridge over it. A node with no ground under it keeps the last height.
    /// RIVALS (#587): ai.dat's line with its road cut to where the paving ends (`raceline::paved`): the ground beside each
    /// node probed from above, near the height of the ground under the node (`ground_under`).
    pub fn paved_line(&self) -> aidat::RacingLine {
        let line = &self.ai_file_line;
        let ground = self.ground_under(line);
        crate::raceline::paved(line, |k, x, z| ground.get(k).is_some_and(|&y| self.soft_ground(y, x, z)))
    }

    /// RIVALS (#586): for every node of `line`, whether the ground `half` m to its left and to its right is soft, probed as
    /// `paved_line` probes it (a check that the racing line keeps its wheels off the grass: `motorrace --line`).
    pub fn soft_beside(&self, line: &aidat::RacingLine, half: f32) -> Vec<[bool; 2]> {
        let ground = self.ground_under(line);
        line.nodes
            .iter()
            .zip(&ground)
            .map(|(q, &y)| {
                let g = q.dir[0].hypot(q.dir[2]).max(1e-6);
                let (rx, rz) = (q.dir[2] / g * half, -q.dir[0] / g * half);
                [self.soft_ground(y, q.x - rx, q.z - rz), self.soft_ground(y, q.x + rx, q.z + rz)]
            })
            .collect()
    }

    /// RIVALS (#599): for every node of `line`, how far the first wall stands to its left and to its right (m, `f32::MAX`
    /// = none within `WALL_REACH`): a ray across the road `WALL_HEIGHT` above the ground under the node (`ground`) that
    /// hits a face steeper than 60 degrees. Ground rising first (a bank) ends the look: no wall.
    pub fn walls_beside(&self, line: &aidat::RacingLine, ground: &[f32]) -> Vec<[f32; 2]> {
        const WALL_REACH: f32 = 15.0;
        const WALL_HEIGHT: f32 = 0.5;
        line.nodes
            .iter()
            .zip(ground)
            .map(|(q, &y)| {
                let g = q.dir[0].hypot(q.dir[2]).max(1e-6);
                let (rx, rz) = (q.dir[2] / g, -q.dir[0] / g);
                let from = Vec3::new(q.x, y + WALL_HEIGHT, q.z);
                let wall = |s: f32| {
                    let to = from + Vec3::new(rx * s, 0.0, rz * s) * WALL_REACH;
                    self.world.raycast(from, to).filter(|h| h.normal.y.abs() < 0.5).map_or(f32::MAX, |h| h.t * WALL_REACH)
                };
                [wall(-1.0), wall(1.0)]
            })
            .collect()
    }

    /// #587: the ground at (x, z), looked for from just above the height `y` of the road nearby, is soft (`Material::soft`)
    fn soft_ground(&self, y: f32, x: f32, z: f32) -> bool {
        const ABOVE: f32 = 1.5;
        const DOWN: f32 = 8.0;
        let top = Vec3::new(x, y + ABOVE, z);
        self.world.raycast(top, top - Vec3::Y * DOWN).is_some_and(|h| h.normal.y >= 0.5 && self.world.materials.get(h.material).is_some_and(crate::world::Material::soft))
    }

    /// The ground under every node of `line`, walked round the ring from the first racer's node (its car's height first).
    /// Each node's ground is looked for from `GROUND_ABOVE` over the last one's; a hit more than `MAX_RISE` above it is
    /// not the road (the road climbs 0.28 m at most between two nodes on the eight tracks [O]) but what spans it, so the
    /// ground is looked for again from `MAX_RISE` over the last height, under that.
    /// #620 [O]: on NeoCity nodes 2683-2720 the first cast climbed onto the surface over the road (a 3 m step up, an 8.5 m
    /// drop back), so the drivers foresaw a 4 s flight that never happened, kept their hands still, left the road and
    /// practised caps of 140 km/h onto a straight. A hit within `MAX_RISE` is kept as it was, to the bit.
    pub fn ground_under(&self, line: &aidat::RacingLine) -> Vec<f32> {
        let Some(first) = self.racers.first().filter(|_| !line.nodes.is_empty()) else { return Vec::new() };
        self.ground_walk(line, first.ai.node().min(line.nodes.len() - 1), first.car.pos.y)
    }

    /// `ground_under` from node `start`, whose road is at about the height `y`.
    fn ground_walk(&self, line: &aidat::RacingLine, start: usize, mut y: f32) -> Vec<f32> {
        const GROUND_ABOVE: f32 = 3.0;
        const MAX_RISE: f32 = 1.0;
        let n = line.nodes.len();
        let mut out = vec![0.0; n];
        for d in 0..n {
            let k = (start + d) % n;
            let q = &line.nodes[k];
            let high = self.world.ground(q.x, q.z, y + GROUND_ABOVE);
            y = high.filter(|&h| h <= y + MAX_RISE).or_else(|| self.world.ground(q.x, q.z, y + MAX_RISE)).or(high).unwrap_or(y);
            out[k] = y;
        }
        out
    }

    /// RIVALS (#582): the flights the racing line was solved with (`flights`; none under Classic or without a file).
    pub fn ai_flights(&self) -> &[crate::flights::Zone] {
        &self.ai_flights
    }

    /// ai.dat's own line (the cars follow `ai_line`: under Rivals the racing line made from this one).
    pub fn ai_file_line(&self) -> &aidat::RacingLine {
        &self.ai_file_line
    }

    /// RIVALS (phase 6): the main line's practice table as the cars drive it (`None`: the corner speed law).
    pub fn ai_caps(&self) -> Option<&[f32]> {
        self.ai_caps.as_deref()
    }

    /// RIVALS (#583): the practice table `text` (`practice::format`) for the cars: each car model its own section, a car
    /// with none the shared table (also `ai_caps`). False, and nothing changed, when the text is not a table for
    /// `ai_line`. A race takes its track's embedded table by itself (`set_ai_style`); call `set_routes` after it.
    pub fn set_practice_table(&mut self, text: &str) -> bool {
        let Some(shared) = crate::practice::parse(text, &self.ai_line) else { return false };
        // per car model: its own table, and (#592) how near the grip's limit it was alone on it
        struct Own {
            car: u32,
            caps: Option<Vec<f32>>,
            slip: Option<Vec<f32>>,
        }
        let mut own: Vec<Own> = Vec::new();
        for r in &mut self.racers {
            let k = match own.iter().position(|o| o.car == r.car_id) {
                Some(k) => k,
                None => {
                    let (caps, slip) = (crate::practice::parse_car(text, &self.ai_line, r.car_id), crate::practice::parse_slip(text, &self.ai_line, Some(r.car_id)));
                    own.push(Own { car: r.car_id, caps, slip });
                    own.len() - 1
                }
            };
            r.ai.set_caps(Some(own[k].caps.as_deref().unwrap_or(&shared)));
            r.ai.set_slip(own[k].slip.as_deref());
        }
        self.ai_caps = Some(shared);
        true
    }

    /// RIVALS (phase 5): every car drives with these practice caps (one speed per node of `ai_line`): the practice
    /// bench's (`practice::drive`); a race takes its track's table by itself (`set_ai_style`).
    pub fn set_practice_caps(&mut self, caps: &[f32]) {
        for r in &mut self.racers {
            r.ai.set_caps(Some(caps));
        }
    }

    /// The name the screens show for slot `i` (#577 phase 4): under Rivals an AI car's driver goes by the first name the
    /// character table gives it (`racecraft::shown_nick`); the human, a network car and every car under Classic keep the
    /// nick. The driver record itself keeps the nick (saves, League files and replays find drivers by it).
    pub fn shown_nick(&self, i: usize) -> &str {
        let r = &self.racers[i];
        if r.human || r.net.is_some() {
            &r.driver.nick
        } else {
            crate::racecraft::shown_nick(&r.driver.nick, self.ai_style)
        }
    }

    /// The full name for slot `i`: an AI driver that goes by a Rivals first name shows that alone (it has no surname),
    /// everyone else its PlayerName.
    pub fn shown_name(&self, i: usize) -> &str {
        let r = &self.racers[i];
        match self.shown_nick(i) {
            n if n != r.driver.nick => n,
            _ => &r.driver.name,
        }
    }

    /// How the AI cars drive (`set_ai_style`).
    pub fn ai_style(&self) -> AiStyle {
        self.ai_style
    }

    /// The AI row of the race (a difficulty, or a League division; the final is `Division(0)`).
    pub fn ai_row(&self) -> AiRow {
        self.ai_row
    }

    /// Switch the rules (Knockout: one lap fewer than cars) and put everyone back on the grid.
    pub fn set_rules(&mut self, rules: Rules) {
        self.rules = rules;
        if rules == Rules::Elimination {
            self.laps = (self.racers.len() as u32).saturating_sub(1).max(1);
        }
        self.restart();
    }

    /// Everyone back to the grid, clock reset.
    pub fn restart(&mut self) {
        for slot in 0..self.racers.len() {
            let (p, dir) = self.grid_spawn(slot);
            self.racers[slot].car.place(p, dir);
        }
        self.first_frame();
        for r in self.racers.iter_mut() {
            r.progress = Progress::new(&self.line, self.laps, r.car.pos);
            r.ai.reset(&r.car);
            r.ai.rearm_launch();
        }
        self.countdown = COUNTDOWN;
        self.clock_ms = 0.0;
        self.props.reset();
        (self.acc, self.ticks_last_frame, self.last_dt, self.view_lead) = (0.0, 0, 0.0, 0.0);
        self.prev.clear();
        self.reset_water();
    }

    /// Where `restart` places slot `slot`'s body and its forward direction: the model origin at the grid slot's
    /// centreline height, the car drops onto its springs from there (#531).
    pub fn grid_spawn(&self, slot: usize) -> (Vec3, Vec3) {
        let (p, dir) = self.grid.slot(&self.line, slot);
        (Vec3::new(p.x, p.y - self.racers[slot].car.p.ride_height(), p.z), dir)
    }

    /// CLASSIC (#532): the race's first frame. The frame-time clamp (0x45a210) makes it the full 1 s (every trace starts
    /// with `dt` 1 [O]), so the first `sim_step` runs the substeps of a 1 s frame (10 of 0.04 s: 0.4 s of the grid drop) before
    /// the first picture. Only the cars step, in their grid hold with no input: the countdown does not count the frame
    /// (GO is 12.0 s after the trace's first row [O]), and the race clock, the props' clock and the AI are untouched
    /// [I: the original's props run the frame too; they stand still on the grid]. Remote cars are the network's.
    /// `restart` runs it; public for the `gridrest` probe, which places the field itself.
    pub fn first_frame(&mut self) {
        let hold = Input { hold: true, ..Default::default() };
        for r in self.racers.iter_mut().filter(|r| !r.remote) {
            r.car.begin_frame();
        }
        for h in car::substeps(1.0) {
            for r in self.racers.iter_mut().filter(|r| !r.remote) {
                r.telemetry = r.car.substep(h, hold, &self.world);
            }
            self.world_step(h);
        }
    }

    pub fn started(&self) -> bool {
        self.countdown <= 0.0
    }

    /// Seconds since the race init while the pre-race runs (0 at the start, `COUNTDOWN` at GO).
    pub fn pre_race_s(&self) -> f32 {
        (COUNTDOWN - self.countdown).max(0.0)
    }

    /// Seconds since the race init, the pre-race included: `pre_race_s` before GO, `COUNTDOWN` + the race clock after it
    /// (the Tron scroller's timer `0x758ca8`, reset at `0x48bd18`; #320).
    pub fn since_init_s(&self) -> f32 {
        if self.started() {
            COUNTDOWN + (self.clock_ms.max(0.0) / 1000.0) as f32
        } else {
            self.pre_race_s()
        }
    }

    /// The lit countdown digit (3, 2, 1) and the seconds since it lit; `None` during the fly-by
    /// and after GO (windows 0x45e3c7..0x45e64f).
    pub fn count_digit(&self) -> Option<(u32, f32)> {
        if self.countdown <= 0.0 || self.countdown > COUNT_DIGITS_S {
            return None;
        }
        let n = (self.countdown / COUNT_DIGIT).ceil().clamp(1.0, 3.0);
        Some((n as u32, n * COUNT_DIGIT - self.countdown))
    }

    /// The start fly-by's eye (game space) while it runs: `None` from the "1" on.
    pub fn start_eye(&self) -> Option<Vec3> {
        if self.started() {
            return None;
        }
        self.start_camera.eye(self.pre_race_s())
    }

    /// Jump the fly-by to the "3" (our design, #216: the original has no skip).
    pub fn skip_intro(&mut self) {
        self.countdown = self.countdown.min(COUNT_DIGITS_S);
    }

    /// #609: brake the car in `slot` to a halt at the point of the lap nearest `at` (game space), as `stop_input`
    /// tells; the car steers as the AI does. A second call for the slot replaces the first.
    pub fn set_stop(&mut self, slot: usize, at: Vec3, decel: f32) {
        let arc = self.line.arc_smooth(at, None);
        self.stops.retain(|s| s.slot != slot);
        self.stops.push(Stop { slot, arc, decel });
    }

    pub fn step(&mut self, dt: f32, player: Input) {
        self.step_as(dt, player, None);
    }

    /// `step` with the caller's input driving slot `hand` instead of the human's car (DEBUG, #60:
    /// motorview drives any followed car by hand; design choice). The AI keeps tracking that car
    /// but its input is dropped, and the human's car coasts. `None` = the human car, as `step`.
    pub fn step_as(&mut self, dt: f32, player: Input, hand: Option<usize>) {
        self.view_lead = 0.0;
        let Some(h) = self.tick_s else {
            // the frame's start poses: `view_pose` draws between them and its end when a cine sets a view lead (#423)
            self.capture_prev();
            self.last_dt = dt;
            self.step_once(dt, player, hand, true);
            self.ticks_last_frame = 1;
            return;
        };
        // design choice (#374): the fixed tick from a time accumulator. A tick is `h` of sim time; under the
        // ramlosa / h2o cheat the sim runs slower than the clock, so a tick then takes more real time. The ticks run up
        // to the frame's end (`acc` ends in (-tick, 0]): the view is drawn between the last two ticks at most one tick
        // behind, and a frame that ends on a tick (60 fps at 60 Hz) draws that tick exactly, as the per-frame path does.
        self.acc += dt;
        let mut n = 0;
        // the tolerance absorbs rounding (two frames of 1/120 s make one tick of 1/60 s)
        while self.acc > h * 1e-4 {
            let real = self.tick_real(h);
            if n == car::MAX_STEPS.get() as u32 {
                // a frame too long to catch up (a hitch, a debugger): drop the backlog, keep the phase
                log::debug!(target: "phys", "step clamp: a frame of {dt:.3} s needs more than {} ticks, the backlog is dropped", car::MAX_STEPS.get());
                self.acc = self.acc.rem_euclid(real) - real;
                break;
            }
            self.capture_prev();
            self.step_once(real, player, hand, n == 0);
            self.acc -= real;
            n += 1;
        }
        self.ticks_last_frame = n;
    }

    /// The fixed tick (#374): `Some(hz)` steps the physics at `hz` ticks per second whatever the frame rate and
    /// interpolates the view poses (`view_pose`); `None` (the default) steps once per frame, the original's way.
    pub fn set_fixed_tick(&mut self, hz: Option<f32>) {
        self.tick_hz = hz.filter(|&hz| hz > 0.0);
        self.tick_s = self.tick_hz.map(|hz| 1.0 / hz);
        (self.acc, self.view_lead) = (0.0, 0.0);
        self.prev.clear();
    }

    /// The fixed tick's rate as it was set, `None` on the per-frame path (the replay header's `tick_hz`).
    pub fn fixed_hz(&self) -> Option<f32> {
        self.tick_hz
    }

    /// The fixed tick's length in sim seconds, `None` on the per-frame path.
    pub fn fixed_tick(&self) -> Option<f32> {
        self.tick_s
    }

    /// How many physics ticks the latest `step_as` ran: 0 on a frame between two ticks (the cars' contact flags
    /// are then still the last tick's: fire one-shot effects only when this is > 0). Always 1 per frame without
    /// the fixed tick.
    pub fn ticks_last_frame(&self) -> u32 {
        self.ticks_last_frame
    }

    /// motorview cine (#423, design choice): draw the cars `lead` real seconds before the end of the latest frame, so
    /// a recording stepped frame by frame past the video clock is drawn at the clock (pose resampling). Clamped to the
    /// previous tick (fixed tick) or the latest frame's start (per-frame path); the next step clears it.
    pub fn set_view_lead(&mut self, lead: f32) {
        self.view_lead = lead.max(0.0);
    }

    /// How far the view is between the previous tick (0) and the latest (1): 1 without the fixed tick and on a frame
    /// that ends on a tick. On the per-frame path: between the latest frame's start and end when a view lead is set,
    /// else 1.
    pub fn alpha(&self) -> f32 {
        match self.tick_s {
            Some(h) => (1.0 + (self.acc - self.view_lead) / self.tick_real(h)).clamp(0.0, 1.0),
            None if self.view_lead > 0.0 && self.last_dt > 0.0 => (1.0 - self.view_lead / self.last_dt).clamp(0.0, 1.0),
            None => 1.0,
        }
    }

    /// How far the view is behind the latest tick, real seconds (0 on the per-frame path and on a frame that ends on a
    /// tick, plus a cine's view lead). Recorded poses (ghosts, a demo's car) are looked up this much before the race
    /// clock, so they move with the interpolated cars.
    pub fn view_lag(&self) -> f32 {
        match self.tick_s {
            Some(h) => (self.view_lead - self.acc).clamp(0.0, self.tick_real(h).max(-self.acc)),
            None => self.view_lead.min(self.last_dt),
        }
    }

    /// The pose to draw car `slot` at: between its previous and its latest tick by `alpha`, so the motion is
    /// smooth at any frame rate (one tick behind the physics). Remote cars (posed from outside every frame) and
    /// the per-frame path give the latest pose (unless a cine's view lead is set, #423).
    pub fn view_pose(&self, slot: usize) -> ViewPose {
        let r = &self.racers[slot];
        let now = ViewPose::of(&r.car);
        let alpha = self.alpha();
        match self.prev.get(slot) {
            // alpha 1: the latest tick exactly (no rounding of the lerp: 60 fps draws as the per-frame path)
            // a network car is posed by the race every tick (#7), so it is interpolated like a local one
            Some(prev) if (!r.remote || r.net.is_some()) && alpha < 1.0 => prev.lerp(&now, alpha),
            _ => now,
        }
    }

    /// The real time one fixed tick of `h` sim seconds takes now (`step_once` scales it back to `h`).
    fn tick_real(&self, h: f32) -> f32 {
        if self.started() { h / crate::cheats::time_scale(self.name_cheat) } else { h }
    }

    fn capture_prev(&mut self) {
        self.prev.clear();
        self.prev.extend(self.racers.iter().map(|r| ViewPose::of(&r.car)));
    }

    /// One step of `dt` real seconds: a rendered frame on the per-frame path, one tick on the fixed one. Every step
    /// clears the cars' per-frame contact flags for its physics; on a frame's later ticks (`first` false) the
    /// earlier ticks' flags are merged back afterwards, so the frame's readers see all of them.
    fn step_once(&mut self, dt: f32, player: Input, hand: Option<usize>, first: bool) {
        let racing = self.started();
        let net_from = self.net_clock_ms();
        if !racing {
            self.countdown -= dt;
        } else {
            self.clock_ms += dt as f64 * 1000.0;
        }
        let net_to = self.net_clock_ms();
        let now = self.clock_ms as u32;
        self.step_water();
        self.ai_water();
        // CHEAT ramlosa / h2o (0x45c2d6, #317): once the clock runs, the sim steps half the frame while the clock keeps
        // real time. `dt` stays the clock's (the countdown, the clock, the wrong-way time in `progress.update`); `sim_dt`
        // drives the world: props, physics substeps, the AI, the car's frame end and the respawn timers [I: the
        // original's timers sit in sim_step's callers; ours count how long a car is in a state of the sim].
        let sim_dt = if racing { dt * crate::cheats::time_scale(self.name_cheat) } else { dt };
        // CLASSIC 0x45ac13..0x45acdc / 0x45c238: for 7 s after GO the start spread scales the AI cars, after that (and
        // before GO, when the green-light time 0x704e30 is still 0) the rubber band does
        if racing && self.clock_ms < START_SPREAD_MS && self.start_spread {
            self.spread_start();
        } else {
            self.rubber_band();
        }
        // inputs first: the frame's base input per car. The AI cars' inputs are replaced by the
        // AI step before every physics substep below.
        let mut inputs = Vec::with_capacity(self.racers.len());
        let mut held = Vec::with_capacity(self.racers.len());
        for (slot, r) in self.racers.iter_mut().enumerate() {
            let done = r.progress.done();
            // the car the caller's input drives (a car with the AI under it too, when `hand` names it)
            let driven = match hand {
                Some(h) => h == slot,
                None => r.human && !self.autopilot,
            };
            // Before GO the car step runs in its grid-hold mode (0x47cdf4 mode 1: no tyre forces,
            // horizontal speed removed). A Knockout car that is out brakes, only while rolling forward
            // because the automatic gearbox engages reverse when the brake is held at a
            // standstill [design choice]. A manual gearbox can still be shifted in both.
            let shift = hand.map_or(r.human, |h| h == slot) && r.car.manual;
            let hold = Input {
                hold: !racing,
                brake: if racing && r.car.kmh() > 3.0 { 1.0 } else { 0.0 },
                shift_up: shift && player.shift_up,
                shift_down: shift && player.shift_down,
                ..Default::default()
            };
            // CLASSIC 0x45a6af / 0x45a72b: the original reads the throttle and steering bindings
            // before the start too, only the brake waits for the flag (0x45a699). The car step
            // runs in its grid hold (clutch in, no tyre forces), so the engine free-revs on the
            // pedal and the car stays put; the revs it built give the wheelspin launch at GO.
            let input = if racing && r.progress.finished_ms.is_some() {
                // CLASSIC 0x45a6af..: the input reader has no finished test, so a finished driver keeps the steering,
                // handbrake and gear keys; throttle and brake are the finished-car override's (`finished_input`) [O]
                if driven { Input { steer: player.steer, handbrake: player.handbrake, shift_up: hold.shift_up, shift_down: hold.shift_down, ..Default::default() } } else { Input::default() }
            } else if racing && !done && driven {
                player
            } else if !racing && driven {
                Input { throttle: player.throttle, steer: player.steer, ..hold }
            } else if r.human && !self.autopilot && hand.is_some() {
                // the human's car while another is driven by hand: coasts
                Input { hold: !racing, ..Default::default() }
            } else {
                hold
            };
            // a remote car's per-frame contacts come only from `demo::drive_remote` (the spark slots, apply
            // 0x40c5f4), which runs after the step: clearing them here would wipe them before the effects read them
            if !r.remote {
                held.push((!first).then(|| r.car.contact_flags()));
                r.car.begin_frame();
            } else {
                held.push(None);
            }
            if let Some(n) = r.net.as_mut().filter(|_| first) {
                n.set_touching(false);
                // its prop hits (#560) are this frame's only: `begin_frame` above is skipped for a remote car
                r.car.bump = None;
            }
            inputs.push(input);
        }
        // the world step 0x480fbc: car integrate, prop integrate, cars vs props, props vs track
        self.props.animate(sim_dt);
        let mut traffic: Vec<Option<Traffic>> = Vec::with_capacity(self.racers.len());
        let mut others: Vec<Traffic> = Vec::with_capacity(self.racers.len());
        let mut order: Vec<usize> = Vec::with_capacity(self.racers.len());
        let mut stepped = 0.0;
        if racing && self.ai_style == AiStyle::Rivals {
            // RIVALS (#577): how far each car has driven, for the racecraft layer to tell a lapping car (once a frame:
            // the progress moves after the step)
            for r in self.racers.iter_mut() {
                let m = r.progress.distance(&self.line).unwrap_or(0.0);
                r.ai.set_race_m(m);
            }
        }
        for h in car::substeps(sim_dt) {
            // CLASSIC 0x48172e: the AI step 0x407800 runs once per physics substep with the slice
            // length, before the cars' forces. It only runs while racing: on the grid its "stuck,
            // back up" timer would arm and the car would reverse at GO. Eliminated cars (Knockout)
            // are out of the traffic the AI looks at. 0x407800 is one loop over the cars and
            // writes each car's traffic fields (speed at the start, offset at the end of its
            // turn), so a car sees the cars before it as updated in this same step; the loop
            // walks them sorted by race progress, the largest (node, projection on the node's
            // direction) first (prepass 0x40781e..0x40788b, lap-independent) [O]
            if racing {
                traffic.clear();
                traffic.extend(self.racers.iter().map(|r| r.progress.eliminated_ms.is_none().then(|| r.ai.traffic())));
                order.clear();
                order.extend(0..self.racers.len());
                let keys: Vec<_> = self.racers.iter().map(|r| r.ai.order_key()).collect();
                order.sort_by(|&a, &b| keys[b].0.cmp(&keys[a].0).then(keys[b].1.total_cmp(&keys[a].1)));
                for &slot in &order {
                    let r = &mut self.racers[slot];
                    // a finished car stays in the AI step and the traffic: 0x407800 has no finished test [O]
                    if r.progress.eliminated_ms.is_some() {
                        continue;
                    }
                    others.clear();
                    others.extend(traffic.iter().flatten().filter(|t| t.slot != slot).copied());
                    // a network car (#7) is another player's: tracked for the traffic like a human's, never driven
                    if (r.human && !self.autopilot) || r.net.is_some() {
                        // CLASSIC 0x407ab2: a human car only gets the prepass tracking (node, speed, alignment,
                        // offset); its lane and lateral velocity stay as initialised [O, #404]
                        r.ai.track(&r.car);
                    } else {
                        let ai_input = r.ai.drive(&r.car, h, &others);
                        if hand != Some(slot) {
                            inputs[slot] = ai_input;
                        }
                    }
                    traffic[slot] = Some(r.ai.traffic());
                }
                for (slot, r) in self.racers.iter().enumerate().filter(|(_, r)| r.progress.finished_ms.is_some() && !r.remote) {
                    let driven = match hand {
                        Some(h) => h == slot,
                        None => r.human && !self.autopilot,
                    };
                    inputs[slot] = finished_input(inputs[slot], &r.car, !driven, self.goal_wheel);
                }
                // #609: a scripted stop owns the pedals of its car (the AI keeps the steering)
                for st in self.stops.iter().filter(|st| hand != Some(st.slot)) {
                    let Some(r) = self.racers.get(st.slot).filter(|r| !r.remote && r.progress.finished_ms.is_none()) else { continue };
                    let d = stop_distance(self.line.arc_smooth(r.car.model_pos(), r.progress.sample()), st.arc, self.line.length);
                    inputs[st.slot] = stop_input(inputs[st.slot], r.car.vel.z, d, st.decel);
                }
            }
            self.props.begin_substep(h, self.world.gravity);
            for (r, &input) in self.racers.iter_mut().zip(&inputs).filter(|(r, _)| !r.remote) {
                r.telemetry = r.car.substep(h, input, &self.world);
            }
            // network cars (#7) where their owners are at the substep's end, for the contacts below
            stepped += h;
            if self.net {
                let f = if sim_dt > 0.0 { f64::from((stepped / sim_dt).min(1.0)) } else { 1.0 };
                self.pose_net(net_from + (net_to - net_from) * f);
            }
            // the world step per car (0x480fbc): up to three passes of world collide and car vs
            // cars (eliminated cars are out of the traffic), then the resting pass
            self.world_step(h);
            // a network car (#7) hits the props too (#560): its owner's game knocks its own copy, ours knocks this one
            // (props are not synced). The proxy's half of the impulse is overwritten by the next `pose_net`.
            let remote_props = self.remote_props;
            for r in self.racers.iter_mut().filter(|r| r.progress.eliminated_ms.is_none() && (!r.remote || (r.net.is_some() && remote_props))) {
                self.props.contact(&mut r.car);
            }
            self.props.finish_substep(h, &self.world);
        }
        for (r, held) in self.racers.iter_mut().zip(&held) {
            if let Some(f) = held {
                r.car.merge_contact_flags(f);
            }
        }
        let eye = self.racers.iter().find(|r| r.human).map(|r| r.car.pos);
        for (slot, (r, input)) in self.racers.iter_mut().zip(&inputs).enumerate() {
            r.brake = input.brake;
            let done = r.progress.done();
            (r.airborne_s, r.flip_s) = if r.remote { (0.0, 0.0) } else { reset_timers(r.airborne_s, r.flip_s, r.car.wheel_contact, r.car.flip_contact, sim_dt) };
            if !r.human && racing && !done && hand != Some(slot) && r.net.is_none() && !self.stops.iter().any(|st| st.slot == slot) {
                r.stuck = stuck_timer(r.stuck, r.car.vel.z.abs() > 15.0, r.ai.reversing(), sim_dt);
                // CLASSIC 0x40d99b: the distance from the car's own position (`[P+0x324]` = rb+0x6c, the body matrix,
                // +0x24..0x2c) to the rendered camera (0x45b06c passes 0x704e50). APPROX [I]: the human's car stands in for
                // the camera, so a replay, a rewind or a ghost run does not depend on the view. No human (motorrace): no
                // camera, reset after 8 s.
                let dist = eye.map(|e| r.car.pos.distance(e));
                if stuck_due(r.stuck, dist) {
                    r.airborne_s = RESET_AFTER.get() + 1.0; // reuse the reset path below
                }
                // RIVALS (#593, design choice): a car that gets nowhere along the lap for `AI_LOST_AFTER` is put back as
                // well, out of sight like the stuck reset. The original's does not see a car that drives at a wall again
                // and again (it backs up for 2 s, then reaches 15 m/s and disarms).
                if self.lost_reset && self.ai_style == AiStyle::Rivals {
                    if let Some(m) = r.progress.distance(&self.line) {
                        r.lost = lost_timer(r.lost, m, sim_dt);
                    }
                    if r.lost.1 > AI_LOST_AFTER.get() && dist.is_none_or(|d| d * d > AI_RESET_HIDDEN.get().powi(2)) {
                        r.airborne_s = RESET_AFTER.get() + 1.0;
                    }
                }
            }
            if racing {
                r.progress.update(&self.line, r.car.pos, now, dt * 1000.0);
                // a network car's lap and finish are its owner's (#7)
                if let Some(s) = r.net.as_ref().and_then(|n| n.latest()) {
                    r.progress.follow_owner(s.lap, s.keys, s.finished_ms);
                }
            }
        }
        if self.rules == Rules::Elimination {
            self.eliminate();
        }
        // #637: a car whose position went NaN or infinite is a bug to report, once per car and process (the log)
        static NON_FINITE_SEEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        for (slot, r) in self.racers.iter().enumerate().filter(|(slot, r)| *slot < 64 && !r.car.pos.is_finite()) {
            if NON_FINITE_SEEN.fetch_or(1 << slot, std::sync::atomic::Ordering::Relaxed) & (1 << slot) == 0 {
                log::warn!(target: "phys", "car in slot {slot} (car {:02}) has a position that is not finite at {} ms", r.car_id, self.clock_ms as u32);
            }
        }
        for slot in 0..self.racers.len() {
            if reset_now(&self.racers[slot], racing) {
                self.respawn(slot);
            }
        }
    }

    /// Knockout rules (our design). Round k = eliminated so far + 1: once every running car but one
    /// has completed k laps, the one still on lap k is out. When a car wins (finishes the last lap)
    /// the cars still running are out too.
    fn eliminate(&mut self) {
        let now = self.clock_ms as u32;
        let done_laps = |r: &Racer| if r.progress.finished_ms.is_some() { self.laps } else { r.progress.lap - 1 };
        let running: Vec<usize> = (0..self.racers.len()).filter(|&i| !self.racers[i].progress.done()).collect();
        let out = self.racers.iter().filter(|r| r.progress.eliminated_ms.is_some()).count() as u32;
        let winner = self.racers.iter().any(|r| r.progress.finished_ms.is_some());
        let knocked: Vec<usize> = if winner {
            running
        } else if running.len() >= 2 && out + 1 < self.laps {
            let k = out + 1;
            let behind: Vec<usize> = running.iter().copied().filter(|&i| done_laps(&self.racers[i]) < k).collect();
            if behind.len() == 1 { behind } else { Vec::new() }
        } else {
            Vec::new()
        };
        for i in knocked {
            self.racers[i].progress.eliminated_ms = Some(now);
        }
    }

    /// `0x480fbc` for the cars, after their steps: each car runs up to three passes of
    /// {world collide `0x47f5e8`; car vs every other car `0x480400`} while the last pass hit
    /// something (0x481149), then the resting pass `0x47eda0` and the record copy (04 §4.9.1).
    fn world_step(&mut self, h: f32) {
        let n = self.racers.len();
        let local: Vec<usize> = (0..n).filter(|&i| !self.racers[i].remote).collect();
        let t = self.net_clock_ms();
        let mut touch_now = 0u128;
        for i in local {
            let mut again = true;
            for _ in 0..3 {
                if !again {
                    break;
                }
                again = self.racers[i].car.world_collide(&self.world, h);
                // REMASTER (#674): the fill's static solids, like the world (a race without them skips this)
                if !self.solids.is_empty() {
                    again |= self.racers[i].car.solid_collide(&self.solids, h);
                }
                for j in 0..n {
                    if j == i || (self.racers[j].remote && !self.solid_remote) || self.racers[i].progress.eliminated_ms.is_some() || self.racers[j].progress.eliminated_ms.is_some() {
                        continue;
                    }
                    // network races (#7): a car just respawned (or a player's car the caller ghosts) passes through
                    if self.net && (self.racers[i].ghosted(t) || self.racers[j].ghosted(t)) {
                        continue;
                    }
                    let (a, b) = two_mut(&mut self.racers, i, j);
                    // a network car is a proxy: the local car takes its half of the separation and its share of the
                    // impulse; the owner's game moves the other car by the other half, and the proxy is posed again
                    // from the samples at the next substep [design choice, #7]
                    let hit = body::car_pair(&mut a.car, &mut b.car);
                    if let Some(nc) = b.net.as_mut().filter(|_| hit) {
                        nc.set_touching(true);
                    }
                    again |= hit;
                    touch_now |= u128::from(hit) * pair_bit(i, j, n);
                }
            }
            self.racers[i].car.world_post(&self.world, h);
            self.racers[i].car.end_substep();
        }
        self.car_contacts += (touch_now & !self.touching).count_ones();
        self.touching = touch_now;
    }

    /// Slot indices ordered by race position: finishers by time, then by progress.
    pub fn standings(&self) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.racers.len()).collect();
        order.sort_by(|&a, &b| {
            let (pa, pb) = (&self.racers[a].progress, &self.racers[b].progress);
            match (pa.finished_ms, pb.finished_ms) {
                (Some(x), Some(y)) => x.cmp(&y),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                // Knockout: running cars by progress, then the knocked-out, the latest first
                (None, None) => match (pa.eliminated_ms, pb.eliminated_ms) {
                    (Some(x), Some(y)) => y.cmp(&x),
                    (Some(_), None) => std::cmp::Ordering::Greater,
                    (None, Some(_)) => std::cmp::Ordering::Less,
                    (None, None) => pb.score().total_cmp(&pa.score()),
                },
            }
        });
        order
    }

    /// CLASSIC 0x429290: the race times the results screen shows, one per place of `standings()` (`None` =
    /// no time: a Knockout car). Cars that have not finished get a made-up time, see `made_up_times`.
    /// The seed is APPROX [I]: the original draws from the C library's rand state, ours is the race clock
    /// so a headless shot is reproducible.
    pub fn results_times(&self) -> Vec<Option<u32>> {
        let rows: Vec<ResultRow> = self
            .standings()
            .into_iter()
            .map(|i| {
                let r = &self.racers[i];
                let p = &r.progress;
                ResultRow { finished_ms: p.finished_ms, out: p.eliminated_ms.is_some(), lap: p.lap, best_lap_ms: p.best_lap_ms, human: r.human }
            })
            .collect();
        made_up_times(&rows, self.clock_ms as u32, (self.clock_ms as u32).wrapping_mul(2_654_435_761).wrapping_add(1))
    }

    /// REMASTER live gap (#299): slot `behind`'s gap to slot `ahead` now (`race::live_gap`).
    pub fn live_gap(&self, ahead: usize, behind: usize) -> Option<crate::race::Gap> {
        crate::race::live_gap(&self.line, &self.racers[ahead].progress, &self.racers[behind].progress, self.clock_ms as u32)
    }

    /// REMASTER (#299): metres from slot `behind` to slot `ahead` along the track.
    pub fn distance_gap(&self, ahead: usize, behind: usize) -> Option<f32> {
        crate::race::distance_gap(&self.line, &self.racers[ahead].progress, &self.racers[behind].progress)
    }

    pub fn all_finished(&self) -> bool {
        self.racers.iter().all(|r| r.progress.done())
    }

    /// The driver/team name cheat of this race (`cheats::NameCheat::of`, 08 §8.14), and its effects
    /// that live in the sim: buzz aldrin / nasa halves gravity for the whole race (`0x481548`, #315),
    /// demon / grem gives every car long soft springs and a weak damper (`0x40ced0`, #313),
    /// g-ride / west a negative damper on 1.2x longer, half-as-stiff springs (`0x40ced0`, #314).
    /// Set it before the first step; a plain `None` puts everything back.
    pub fn set_name_cheat(&mut self, cheat: Option<crate::cheats::NameCheat>) {
        self.name_cheat = cheat;
        // demon / grem (#313): bouncy wheels for every car, as ratios of where they are now (they
        // compose with gulliver); the body moves to the new resting height at the old gravity
        let (len, rate, damper) = crate::cheats::suspension(cheat);
        if (len, rate) != self.susp || self.racers.iter().any(|r| !r.remote && r.car.p.damper != damper) {
            let g = self.world.gravity;
            for r in self.racers.iter_mut().filter(|r| !r.remote) {
                r.car.resuspend(len / self.susp.0, rate / self.susp.1, damper, g);
            }
            self.susp = (len, rate);
        }
        self.world.gravity = crate::cheats::gravity(cheat);
    }

    /// CHEAT greatscott (ours, 08 §8.14): every car hovers (`World::hover`: less grip on every surface, `Car::grip`;
    /// the AI plans on it), from where it is, mid-race too. A network race never does.
    pub fn set_hover(&mut self, on: bool) {
        if self.net || on == self.world.hover {
            return;
        }
        self.world.hover = on;
        self.ai_weather();
    }

    /// Whether the cars hover (`set_hover`).
    pub fn hover(&self) -> bool {
        self.world.hover
    }

    /// CHEAT gulliver (08 §8.14): every car at size `scale`, the human's turning like a car of
    /// size `feel` and the AI's with the full-size response (`GULLIVER_FEEL`; `CarParams::scaled`;
    /// (1.0, 1.0) = the original), from where it is, mid-race too. The AI's traffic rules take
    /// the new width and length. Remote racers keep their size.
    pub fn set_car_scale(&mut self, scale: f32, feel: f32) {
        if self.car_scale == (scale, feel) {
            return;
        }
        let k = scale / self.car_scale.0;
        let g = self.world.gravity;
        // remote racers are posed from full-size recordings and drawn shrunk (motorview `Session`)
        for r in self.racers.iter_mut().filter(|r| !r.remote) {
            r.car.rescale(scale, if r.human { feel } else { 1.0 }, g);
            r.ai.rescale(k);
        }
        self.car_scale = (scale, feel);
    }

    /// Dev tool (`motorhead --place`): stand a racer on the first surface below `from_y` at (`x`, `z`), facing `heading_deg`
    /// (0 = +z, clockwise seen from above: x = sin, z = cos). Returns false when there is no ground there.
    pub fn place_at(&mut self, slot: usize, x: f32, z: f32, heading_deg: f32, from_y: f32) -> bool {
        let Some(y) = self.world.ground(x, z, from_y) else { return false };
        let r = &mut self.racers[slot];
        let h = heading_deg.to_radians();
        r.car.place(Vec3::new(x, y - r.car.p.ride_height(), z), Vec3::new(h.sin(), 0.0, h.cos()));
        (r.airborne_s, r.flip_s) = (0.0, 0.0);
        r.stuck = None;
        r.lost = (f32::NAN, 0.0);
        r.ai.reset(&r.car);
        if let Some(p) = self.prev.get_mut(slot) {
            *p = ViewPose::of(&self.racers[slot].car);
        }
        true
    }

    /// Put a racer back on the track (every reset: the wheel / flip / stuck timers, a fall, the R key, a replay's
    /// respawn): on the centreline at the point nearest its model origin, looking along the line with its slope,
    /// at rest. The model origin goes on the line, which runs 1-2.5 m over the road, so the car drops onto it.
    /// The state wipe 0x40da34 is `Car::place_along` and the timers here.
    // CLASSIC 0x425910: 0x456ab0 -> 0x4567d4 projects the position on the spline [0x74b87c] from the nearest key of
    // all (0x45604c without a hint) and writes the spline point back (0x456939), 0x456af4 the tangent there (param
    // ± 0.5), 0x42c334 the look-at, rb v and ω = 0 [O]. APPROX [D]: ours takes the nearest point of the sampled
    // spline (`Centreline::nearest`), the original the key-chord projection mapped onto the spline: the point differs
    // where the line curves between keys, by well under a metre along the line.
    pub fn respawn(&mut self, slot: usize) {
        let near = self.racers[slot].car.model_pos();
        let respawns = self.racers[slot].respawns + 1;
        log::debug!(target: if self.racers[slot].human { "phys" } else { "ai" }, "slot {slot} put back on the line (reset {respawns}) at {} ms", self.clock_ms as u32);
        let p = self.put_on_line(slot, near, respawns);
        self.racers[slot].progress.teleported(&self.line, p, self.clock_ms as u32);
        // a teleport, not motion: no interpolation from where the car was
        self.sync_view_pose(slot);
    }

    /// #554 (our design): the local car of a network race whose game was restarted, back where its last sample put it
    /// (`at`, the model origin): placed as `respawn` places it, at rest, its progress rebuilt from the server's
    /// (`Progress::resume`). Its respawn counter goes past the sample's `respawns`, so the others draw a teleport, not a
    /// slide from the grid, and it passes through the others for a while like a respawned car. Call it once the race
    /// clock is the server's.
    pub fn resume_net(&mut self, slot: usize, at: Vec3, respawns: u32, resume: &crate::race::Resume) {
        let p = self.put_on_line(slot, at, respawns.wrapping_add(1));
        self.racers[slot].progress.resume(&self.line, p, self.clock_ms as u32, resume);
        self.sync_view_pose(slot);
    }

    /// `respawn`'s placement: on the centreline point nearest `near`, at rest, the reset timers cleared, the respawn
    /// counter set to `respawns`. Returns the line point (the new model origin).
    fn put_on_line(&mut self, slot: usize, near: Vec3, respawns: u32) -> Vec3 {
        let ghost_until = self.net_clock_ms() + f64::from(netcar::NET_GHOST_AFTER_RESPAWN.get()) * 1000.0;
        let net = self.net;
        let r = &mut self.racers[slot];
        r.respawns = respawns;
        // a network race (#7): the respawned car passes through the others for a while
        if net {
            r.ghost_until_ms = ghost_until;
        }
        let (p, dir) = self.line.at(self.line.nearest(near));
        r.car.place_along(p, dir);
        let up = r.car.rot.y_axis;
        r.car.pos = p - up * r.car.p.ride_height();
        (r.airborne_s, r.flip_s) = (0.0, 0.0); // 0x40da34
        r.stuck = None;
        r.lost = (f32::NAN, 0.0);
        r.ai.reset(&r.car);
        p
    }

    /// Draw car `slot` where it is now, not interpolated from its previous tick (after a teleport or a pose set
    /// from outside, e.g. motorview `--car-states`, #275).
    pub fn sync_view_pose(&mut self, slot: usize) {
        if let Some(p) = self.prev.get_mut(slot) {
            *p = ViewPose::of(&self.racers[slot].car);
        }
    }
}

/// Network races (#7, our design): one local car among network cars posed from their owners' samples.
impl Race {
    /// A race from `load_net`.
    pub fn is_net(&self) -> bool {
        self.net
    }

    /// The clock the players share: ms since GO, negative before it (the fly-by and the countdown).
    pub fn net_clock_ms(&self) -> f64 {
        if self.countdown > 0.0 {
            -f64::from(self.countdown) * 1000.0
        } else {
            self.clock_ms
        }
    }

    /// Put the race at time `ms` of the shared clock (`net_clock_ms`): before GO the countdown (at most the whole
    /// `COUNTDOWN`), after it the race clock. The game sets it from the server's start time (phase 3 of #7).
    pub fn set_net_clock(&mut self, ms: f64) {
        if ms < 0.0 {
            self.countdown = ((-ms / 1000.0) as f32).min(COUNTDOWN);
            self.clock_ms = 0.0;
        } else {
            self.countdown = 0.0;
            self.clock_ms = ms;
        }
    }

    /// Car `slot` as a sample to send, at the shared clock now.
    pub fn net_sample(&self, slot: usize) -> NetSample {
        netcar::pack(&self.racers[slot], self.net_clock_ms(), &self.world.materials)
    }

    /// A sample of network car `slot` arrived (ignored for a slot that is no network car).
    pub fn push_net_sample(&mut self, slot: usize, s: NetSample) {
        if let Some(n) = self.racers.get_mut(slot).and_then(|r| r.net.as_mut()) {
            n.push(s);
        }
    }

    /// #578: network car `slot` has a new driver (a weekly run's seat changed hands, or emptied): its samples, blend
    /// and respawn mark start again, so the new driver's first sample is not blended from the old car; the car's
    /// effects stop (a seat left empty keeps no smoke or skids going) and it is drawn where it is, not interpolated.
    pub fn reset_net(&mut self, slot: usize) {
        let Some(r) = self.racers.get_mut(slot).filter(|r| r.net.is_some()) else { return };
        if let Some(n) = r.net.as_mut() {
            n.restart();
        }
        r.ghost_until_ms = f64::NEG_INFINITY;
        let c = &mut r.car;
        (c.tyre_effect, c.world_hits) = ([None; 2], [None, None]);
        (c.sliding, c.wheelspin, c.brake_locked, c.horn) = (false, false, false, false);
        r.brake = 0.0;
        self.sync_view_pose(slot);
    }

    /// Pose every network car at shared time `t` (ms): `NetCar::pose_at`, then `demo::drive_net`.
    ///
    /// Design choice (#710): a network car is extrapolated past its newest sample, so after a jump it can be drawn
    /// below the road. It is lifted until no tyre is deeper under the road than the newest sample's were (`netcar::sunk_by`,
    /// `lift_for`), its downward speed is dropped, and the `NetCar` is told, so the next sample's correction starts from the car as drawn.
    fn pose_net(&mut self, t: f64) {
        let (world, reach, g) = (&self.world, netcar::NET_SINK_REACH.get(), self.world.gravity);
        for r in self.racers.iter_mut() {
            let Some(n) = r.net.as_mut() else { continue };
            n.gravity = g;
            let Some(mut p) = n.pose_at(t) else { continue };
            // deeper than the newest sample was (a car on the road reads a few cm under it, more on a slope)
            let base = n.newest_pose().map_or(0.0, |(pos, rot, ext)| netcar::sunk_by(&r.car.p, pos, rot, ext, world, reach));
            let up = netcar::lift_for(netcar::sunk_by(&r.car.p, p.pos, p.rot, p.state.spring, world, reach) - base);
            if up > 0.0 {
                p.pos.y += up;
                p.vel.y = p.vel.y.max(0.0);
                n.lift(up);
            }
            crate::demo::drive_net(r, &p, &world.materials);
        }
    }
}

impl Racer {
    /// Out of the race (eliminated) or, in a weekly run, an empty seat (#578): not drawn, heard or shown.
    pub fn absent(&self) -> bool {
        self.vacant || self.progress.eliminated_ms.is_some()
    }

    /// A network race (#7): whether this car passes through the others at shared time `t`.
    fn ghosted(&self, t: f64) -> bool {
        t < self.ghost_until_ms || self.net.as_ref().is_some_and(|n| n.ghosted(t))
    }
}

impl Race {
    /// Rubber band (0x40d450 normalises, 0x40d574 applies): AI forward gear tops and acc force scale by
    /// 1 + clamp(diff, −2, 2) · AI[10] · 0.01 [O]. Cars are rated by progress in ai.dat nodes
    /// ((laps counted − 1 + finished) · N + node, 1-based; a car whose lap counter has just
    /// turned but which has not reached the lap's first checkpoint and is past 70 % of the
    /// nodes is still on the old lap: minus N, 0x40d5f5..0x40d64a): the leader (race position one)
    /// gets −1 and the last car +1 (linear between); when the field is within 50 nodes the
    /// pair is ∓0.02 · spread, so a tight pack is hardly touched. `diff` is the car's rating
    /// minus the human's (0 when there is no human). The original rates from the previous
    /// frame's progress table, indexed by race position; ours uses this frame's [D].
    fn rubber_band(&mut self) {
        let k = self.ai_vector[10] * 0.01;
        if k == 0.0 {
            return;
        }
        let n = self.ai_line.nodes.len() as f32;
        let progress: Vec<f32> = self
            .racers
            .iter()
            .map(|r| {
                let laps = (r.progress.lap - 1 + u32::from(r.progress.finished_ms.is_some())) as f32;
                let p = laps * n + (r.ai.node() + 1) as f32;
                let first_cp = r.progress.splits.get(r.progress.lap as usize * 4 + 2).is_some_and(|s| s.is_some());
                if !first_cp && f64::from(laps * n) + f64::from(n) * 0.7 < f64::from(p) {
                    p - n
                } else {
                    p
                }
            })
            .collect();
        let order = self.standings();
        let (Some(&first), Some(&last)) = (order.first(), order.last()) else { return };
        let (best, worst) = (progress[first], progress[last]);
        let spread = best - worst; // may be <= 0 when the position order disagrees with progress
        // value of a progress: −1 for the leader … +1 for the last car (0 if the field is one car)
        let one_car = self.racers.len() < 2;
        let rank = |p: f32| {
            if one_car || spread <= 0.0 {
                0.0
            } else {
                let amp = spread.min(50.0) / 50.0; // 0x4cf43b / 0x4cf443
                -amp + 2.0 * amp * (best - p) / spread
            }
        };
        let reference = self.racers.iter().position(|r| r.human).map_or(0.0, |h| rank(progress[h]));
        for (r, &p) in self.racers.iter_mut().zip(&progress) {
            if r.human {
                continue;
            }
            r.scale_power(1.0 + (rank(p) - reference).clamp(-2.0, 2.0) * k);
        }
    }
}

/// #609 (design choice, cine only): a car that is braked to a halt at a point of the lap. The AI keeps steering it along its
/// line; its pedals follow the speed profile `stop_speed` to the point `arc` (a lap arc of `Race::line`).
#[derive(Debug, Clone, Copy)]
pub struct Stop {
    pub slot: usize,
    /// the lap arc of the stop point, metres
    pub arc: f32,
    /// the profile's deceleration, m/s^2 (a car that cannot slow that hard overshoots)
    pub decel: f32,
}

/// Metres still to drive from lap arc `at` to the stop point `stop` on a lap of `len`: always ahead along the lap (a point
/// 2 km ahead is 2 km ahead, not behind), negative only for the `STOP_OVERSHOOT_M` just past it.
pub fn stop_distance(at: f32, stop: f32, len: f32) -> f32 {
    (stop - at + STOP_OVERSHOOT_M).rem_euclid(len) - STOP_OVERSHOOT_M
}

/// How far past its stop point (m) a car still counts as having overshot it, rather than as a lap short of it.
const STOP_OVERSHOOT_M: f32 = 30.0;
/// The profile's deceleration fades from `decel` at `STOP_SOFT_MS` down to `STOP_LAST_DECEL` at `STOP_LAST_MS` and stays
/// there to the point: what the car can do slowly without locking or reversing (the brake force ramps in below 1 m/s,
/// `Car::engine_manual` / `engine`, and the brake is held under 0.25 below 2 m/s), so it settles instead of stopping with a jolt.
const STOP_SOFT_MS: f32 = 10.0;
const STOP_LAST_MS: f32 = 2.0;
const STOP_LAST_DECEL: f32 = 1.0;
/// Brake per m/s over the profile, and throttle per m/s under it.
const STOP_BRAKE_GAIN: f32 = 0.4;
const STOP_THROTTLE_GAIN: f32 = 0.5;
/// The pedals are the stop's once the car is less than this (m/s) under the profile, or within `STOP_FINAL_M` of the point;
/// before that the AI drives.
const STOP_TAKEOVER_MS: f32 = 2.0;
const STOP_FINAL_M: f32 = 30.0;
/// The most throttle in the final metres (a car short of the point creeps on).
const STOP_CREEP: f32 = 0.3;
/// The brake stays under the 0.9 that locks the wheels (`Car::brake_locked`: skids, smoke, the tyre squeal), and under 2 m/s
/// under the 0.25 that puts an automatic gearbox into reverse at a standstill (`Car::engine`).
const STOP_BRAKE_MAX: f32 = 0.85;
const STOP_SLOW_BRAKE_MAX: f32 = 0.24;
/// Within `STOP_HOLD_M` of the point and under `STOP_HOLD_MS` the car is held with this much brake (no handbrake: it slides).
const STOP_HOLD_BRAKE: f32 = 0.2;
const STOP_HOLD_M: f32 = 1.0;
const STOP_HOLD_MS: f32 = 0.5;

/// The distance (m) the stop profile takes from `v` m/s to a standstill: deceleration `STOP_LAST_DECEL` up to `STOP_LAST_MS`,
/// rising linearly to `decel` at `STOP_SOFT_MS`, `decel` above (d = the integral of v / a(v) dv).
pub fn stop_profile_distance(v: f32, decel: f32) -> f32 {
    let (a0, v0, v1) = (STOP_LAST_DECEL, STOP_LAST_MS, STOP_SOFT_MS);
    let a1 = decel.max(a0);
    let v = v.max(0.0);
    if v <= v0 {
        return v * v / (2.0 * a0);
    }
    let base = v0 * v0 / (2.0 * a0);
    // a(u) = c + m u on v0..v1: the integral of u / (c + m u) is u / m - c / m^2 ln(c + m u)
    let m = (a1 - a0) / (v1 - v0);
    let ramp = |u: f32| if m.abs() < 1e-6 { u * u / (2.0 * a0) } else { u / m - (a0 - m * v0) / (m * m) * (a0 + m * (u - v0)).ln() };
    let top = v.min(v1);
    let mid = ramp(top) - ramp(v0);
    if v <= v1 {
        return base + mid;
    }
    base + mid + (v * v - v1 * v1) / (2.0 * a1)
}

/// The speed (m/s) the stop profile allows `d` metres before the stop point (`stop_profile_distance` inverted).
pub fn stop_speed(d: f32, decel: f32) -> f32 {
    if d <= 0.0 {
        return 0.0;
    }
    let (mut lo, mut hi) = (0.0f32, 200.0f32);
    for _ in 0..32 {
        let mid = 0.5 * (lo + hi);
        if stop_profile_distance(mid, decel) < d {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    0.5 * (lo + hi)
}

/// The pedals of a car `d` metres before its stop point at `speed` m/s (forward): the AI's own input while the car is well
/// under the profile (`stop_speed`), else the brake over it and the throttle under it, both proportional, with the brake
/// kept off the wheel lock and the reverse gear; held with a light brake once it stands at the point. The AI's steering stays.
pub fn stop_input(base: Input, speed: f32, d: f32, decel: f32) -> Input {
    let err = speed - stop_speed(d, decel);
    if err < -STOP_TAKEOVER_MS && d > STOP_FINAL_M {
        return base;
    }
    let held = d < STOP_HOLD_M && speed.abs() < STOP_HOLD_MS;
    let cap = if speed.abs() < 2.0 { STOP_SLOW_BRAKE_MAX } else { STOP_BRAKE_MAX };
    let brake = (err * STOP_BRAKE_GAIN).clamp(if held { STOP_HOLD_BRAKE } else { 0.0 }, cap);
    let creep = if d < STOP_FINAL_M { STOP_CREEP } else { 1.0 };
    let throttle = if held || d <= 0.0 { 0.0 } else { (-err * STOP_THROTTLE_GAIN).clamp(0.0, creep) };
    Input { throttle, brake, handbrake: false, ..base }
}

/// CLASSIC 0x481744..0x4817a5 (the sim step, every substep, after the AI step): a finished car's pedals are throttle
/// 0.05 while its model origin's z (`[car+0x1a31]+0x30`, as 0x425910 reads it) is <= 0, else a 0.1 brake; an AI car
/// (`car+0x1c` == 2; ours: every car the caller does not drive) also steers `AIGoalWheel` with the handbrake and the gear
/// keys (`ctrl+4`) off. [U] why the world z: the finish lines are not at z = 0 (NeoCity -429, NolbyHills +386), so some
/// tracks' finished cars creep on and the others brake to a stop. [O, #484] traces: RuhrStadt (z < 0) 194 -> 7 km/h in
/// 5 s, then circles at 1-8 km/h; Goldbridge (z > 0) 253 -> 45 km/h in 5 s, standing by 15 s.
fn finished_input(base: Input, car: &Car, ai: bool, goal_wheel: f32) -> Input {
    let creep = car.model_pos().z <= 0.0;
    let mut i = Input { throttle: if creep { 0.05 } else { 0.0 }, brake: if creep { 0.0 } else { 0.1 }, ..base };
    if ai {
        (i.steer, i.handbrake, i.shift_up, i.shift_down) = (goal_wheel, false, false, false);
    }
    i
}

/// Whether a car is reset this frame: a car object below `FALL_RESET_Y` at once, at any time; the timers of 0x40d854
/// only while the race clock runs (0x704e30 != 0) and the car has not finished (car+0x1a99). Knockout's eliminated cars
/// (ours) stay where they are.
// CLASSIC 0x45b01e..0x45b084 / 0x45c332 (per car, every frame) [O]
fn reset_now(r: &Racer, racing: bool) -> bool {
    // a network car (#7) is reset by its owner only
    if r.net.is_some() {
        return false;
    }
    let fell = !r.remote && r.car.model_pos().y < FALL_RESET_Y;
    let timed = racing && r.progress.finished_ms.is_none() && reset_due(r.airborne_s, r.flip_s);
    (fell || timed) && r.progress.eliminated_ms.is_none()
}

/// A car whose model origin is below this is reset at once (`fcomp [0x4d4f56]` at 0x45b02f) [O].
const FALL_RESET_Y: f32 = -100.0;

/// How long after GO the start spread runs: `[0x704e30] + 7000` (`add eax,0x1b58` at 0x45ac1f) [O].
const START_SPREAD_MS: f64 = 7000.0;

impl Race {
    /// The AI start spread (#481): for the first 7 s after GO every car but the human's runs at
    /// `f = 1 + clamp((rank − 1)·2/(n − 1) − 1, ±2) · arg`, `arg = t/7000·0.25 − 0.25` (t = ms since GO): the leading
    /// AI car ×1.25 at GO, the last ×0.75, both easing to ×1 at 7 s (`scale_power`). `n` counts every car (the human too,
    /// 0x4276c4), the rank is the race position (car+0x1a7d, `standings`). It does not look at CatchUp. With one car
    /// `2/(n − 1)` is infinite and `0·inf` NaN, which the clamp's compares turn into −2 [O]. The original runs it in
    /// GameType 0, 1 and 5 (Single, League, demo); ours has AI cars in those and in Knockout (a Single race) only.
    // CLASSIC 0x45ac13..0x45acdc (gate, arg: 0x4d4f0e 1/7000, 0x4d4f16 0.25, 0x4d4f1e −0.25), 0x40d6f0 (2/(n−1),
    // 0x4cf463 −1, 0x4cf46b 2), 0x40d718 (scale: 0x4cf473 −1, clamp 0x4cf47b / 0x4cf483 ±2)
    fn spread_start(&mut self) {
        let n = self.racers.len();
        let step = 2.0 / (n as f32 - 1.0);
        let arg = self.clock_ms as f32 * (1.0 / 7000.0) * 0.25 - 0.25;
        for (place, slot) in self.standings().into_iter().enumerate() {
            let r = &mut self.racers[slot];
            if r.human {
                continue;
            }
            let x = place as f32 * step - 1.0;
            let x = if x.is_nan() { -2.0 } else { x.clamp(-2.0, 2.0) };
            r.scale_power(1.0 + x * arg);
        }
    }
}

impl Racer {
    /// The AI power scale of the rubber band (0x40d574) and the start spread (0x40d718): the forward gear tops and the
    /// acc force at `f` times their unscaled values. Reverse (`gear_top[0]`, P[1]) is never scaled: both loops write
    /// `P[k+1] = f·P[k+0x1b]` for k = 1..Gears from the copy 0x40cffd made, and `P[0xd] = f·P[0x22]` [O].
    fn scale_power(&mut self, f: f32) {
        for (i, (g, b)) in self.car.p.gear_top.iter_mut().zip(&self.base_gear_top).enumerate() {
            *g = if i == 0 { *b } else { b * f };
        }
        self.car.p.acc_force = self.base_acc * f;
    }

    /// Debug tuning (motorview F11): `car.p` was edited from `before`; take its gear tops and
    /// acc force as the new unscaled values, dividing out the AI power scale (`scale_power`) of the moment, so
    /// the next rubber-band pass keeps the edit.
    pub fn rebase(&mut self, before: &CarParams) {
        let scale = if self.base_acc != 0.0 && before.acc_force != 0.0 { before.acc_force / self.base_acc } else { 1.0 };
        self.base_acc = self.car.p.acc_force / scale;
        self.base_gear_top = self.car.p.gear_top.iter().enumerate().map(|(i, g)| if i == 0 { *g } else { g / scale }).collect();
    }

    /// Debug tuning (motorview, #434): the parameters without the AI power scale (`base_acc`, `base_gear_top`),
    /// what a tuning edit compares with the car file.
    pub fn tuned(&self) -> CarParams {
        let mut p = self.car.p.clone();
        p.acc_force = self.base_acc;
        p.gear_top.clone_from(&self.base_gear_top);
        p
    }

    /// Debug tuning: put unscaled parameters (`tuned`) in place, the current AI power scale kept on top.
    pub fn set_tuned(&mut self, p: &CarParams) {
        let scale = if self.base_acc != 0.0 { self.car.p.acc_force / self.base_acc } else { 1.0 };
        self.base_acc = p.acc_force;
        self.base_gear_top.clone_from(&p.gear_top);
        self.car.p = p.clone();
        self.car.p.acc_force = p.acc_force * scale;
        for g in self.car.p.gear_top.iter_mut().skip(1) {
            *g *= scale;
        }
    }
}

/// RIVALS (#577): a profile's aggression (0..1) under either spelling of its key: `Aggressiveness`, which the original's
/// parser looks for (0x44f314), or `Aggressivness`, which every shipped file has. `None` when the profile has neither.
pub fn aggression_either_spelling(c: &cfg::Config) -> Option<f32> {
    ["Aggressiveness", "Aggressivness"].iter().find_map(|k| c.get(k).and_then(|e| e.f32(0))).map(|v| (v * 0.01).clamp(0.0, 1.0))
}

/// Drivers from League/Profiles/*.adp, sorted by file name.
/// The profiles in League/Profiles, sorted by file name.
pub fn load_drivers(root: &Path) -> Vec<Driver> {
    let Some(dir) = fs::find_ci(root, "League/Profiles") else { return Vec::new() };
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .map(|d| d.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("adp"))).collect())
        .unwrap_or_default();
    files.sort();
    files
        .iter()
        .filter_map(|p| {
            let raw = std::fs::read(p).ok()?;
            let c = cfg::Config::parse(&motor_data::tbl::load(&raw, None).ok()?.data);
            let get = |k: &str| (c.get(k).and_then(|e| e.f32(0)).unwrap_or(50.0) * 0.01).clamp(0.0, 1.0);
            let text = |k: &str| c.get(k).map(|e| e.values.join(" ")).unwrap_or_default();
            Some(Driver {
                name: text("PlayerName"),
                nick: text("PlayerNick"),
                picture: format!("League/Profiles/Gfx/{}", text("PlayerPicture")),
                colour: {
                    let e = c.get("PlayerColour");
                    let ch = |i: usize| e.and_then(|e| e.f32(i)).unwrap_or(200.0).clamp(0.0, 255.0) as u8;
                    [ch(0), ch(1), ch(2)]
                },
                // CLASSIC: the parser (0x44f314) looks for "Aggressiveness"; the files spell it
                // "Aggressivness", so every AI keeps the default 0.5
                temper: Temper { aggression: get("Aggressiveness"), eagerness: get("Eagerness") },
                // RIVALS: the value under either spelling of the key (#577)
                aggression_raw: aggression_either_spelling(&c),
                // the parser's default is 0xffff00 (0x44e8a8)
                car_colours: Some(std::array::from_fn(|k| {
                    let e = c.get(&format!("CarColour{}", k + 1));
                    match e {
                        Some(e) => std::array::from_fn(|i| e.f32(i).unwrap_or(0.0).clamp(0.0, 255.0) as u8),
                        None => [0xff, 0xff, 0],
                    }
                })),
                ninja_marker: false,
            })
        })
        .collect()
}

/// The bit of the pair {i, j} (i != j) in `Race::touching`: the lower triangle, 120 pairs for the 16 cars of `MAX_CARS`; 0 beyond.
fn pair_bit(i: usize, j: usize, n: usize) -> u128 {
    let (lo, hi) = (i.min(j), i.max(j));
    if n > 16 || lo == hi {
        return 0;
    }
    1u128 << (hi * (hi - 1) / 2 + lo)
}

/// Two distinct elements of a slice, mutably.
fn two_mut<T>(v: &mut [T], i: usize, j: usize) -> (&mut T, &mut T) {
    if i < j {
        let (x, y) = v.split_at_mut(j);
        (&mut x[i], &mut y[0])
    } else {
        let (x, y) = v.split_at_mut(i);
        (&mut y[0], &mut x[j])
    }
}

/// One place of the finishing order, as `made_up_times` reads it.
#[derive(Debug, Clone, Copy)]
pub struct ResultRow {
    pub finished_ms: Option<u32>,
    /// knocked out (Knockout, ours): no time
    pub out: bool,
    /// `S+0`: the current lap, capped at the race's laps once the car finished
    pub lap: u32,
    pub best_lap_ms: Option<u32>,
    pub human: bool,
}

/// `Progress` starts every car's best lap at this (04 §4.6 "Init: best = 1 000 000").
const BEST_LAP_INIT: u32 = 1_000_000;

/// CLASSIC 0x429290 (04 §4.6 "Race end"): `rows` in place order, `now` = the race clock for the case that nobody
/// finished, `seed` for the generator.
/// - `last` = the finish time of the last finished place;
/// - the n-th place (1-based) without a time gets `last + 5000·n + rand % 4900 − 2450`;
/// - if the local player finished, every place then gets `+ (leader.lap − lap) · best lap`;
/// - the order is not touched.
pub fn made_up_times(rows: &[ResultRow], now: u32, seed: u32) -> Vec<Option<u32>> {
    let last = rows.iter().rev().find_map(|r| r.finished_ms).unwrap_or(now);
    let human_done = rows.iter().any(|r| r.human && r.finished_ms.is_some());
    let leader_lap = rows.first().map_or(0, |r| r.lap);
    let mut rng = seed;
    let mut n = 0i64;
    rows.iter()
        .map(|r| {
            let base = match r.finished_ms {
                Some(t) => i64::from(t),
                None if r.out => return None,
                None => {
                    n += 1;
                    i64::from(last) + 5000 * n + i64::from(crate::ai::watcom_rand(&mut rng) % 4900) - 2450
                }
            };
            let behind = if human_done { i64::from(leader_lap.saturating_sub(r.lap)) } else { 0 };
            let best = i64::from(r.best_lap_ms.unwrap_or(BEST_LAP_INIT));
            Some((base + behind * best).clamp(0, i64::from(u32::MAX)) as u32)
        })
        .collect()
}


/// Rain (#744 phase 4): where the AI reads the water at each node of `line` (`Race::ai_water`): on the node and
/// `AI_WATER_BAND` either side across the line, at the `ground` height under it; empty where the two do not match.
fn water_points(line: &aidat::RacingLine, ground: &[f32]) -> Vec<[Vec3; 3]> {
    let n = line.nodes.len();
    if ground.len() != n || n < 2 {
        return Vec::new();
    }
    let band = crate::ai::AI_WATER_BAND.get().max(0.0);
    (0..n)
        .map(|k| {
            let (a, b) = (&line.nodes[(k + n - 1) % n], &line.nodes[(k + 1) % n]);
            let along = glam::Vec2::new(b.x - a.x, b.z - a.z).normalize_or_zero();
            let q = &line.nodes[k];
            [0.0, -band, band].map(|side| Vec3::new(q.x - along.y * side, ground[k], q.z + along.x * side))
        })
        .collect()
}
#[cfg(test)]
mod rewind_tests {
    use super::*;

    /// #201 phase 4d: light and heavy rain are the same wet race; the switch between them restarts nothing and a dry race
    /// stays dry (needs the install).
    #[test]
    fn light_and_heavy_rain_share_the_wet_race() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../installed_game");
        if !root.exists() {
            return;
        }
        let mut race = Race::load(&root, 2, &[1, 2], None, Some(3)).unwrap();
        assert_eq!(race.weather(), Weather::Dry);
        race.set_weather(Weather::LightRain);
        assert_eq!((race.weather(), race.world.wet), (Weather::LightRain, true));
        race.step(0.02, Input::default());
        let clock = race.clock_ms;
        race.set_weather(Weather::Rain);
        assert_eq!(race.weather(), Weather::Rain);
        assert_eq!(race.clock_ms, clock, "light to heavy is no restart");
        race.switch_weather(Weather::LightRain);
        assert_eq!(race.weather(), Weather::LightRain);
        race.switch_weather(Weather::Dry);
        assert_eq!((race.weather(), race.world.wet), (Weather::Dry, false));
        assert_eq!(Weather::parse("light"), Some(Weather::LightRain));
        assert_eq!((Weather::parse("Heavy"), Weather::parse("wet")), (Some(Weather::Rain), Some(Weather::Rain)));
        assert_eq!((Weather::LightRain.name(), Weather::LightRain.label(), Weather::Rain.label()), ("light", "Light rain", "Heavy rain"));
    }

    /// #744: a dry race never builds the water map; a wet one starts with the warm-up's water, steps it with the race
    /// clock (the countdown included), keeps it in its snapshot, and dries it once the rain stops (needs the install).
    #[test]
    fn the_water_follows_the_race_clock() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../installed_game");
        if !root.exists() {
            return;
        }
        let dt = 1.0 / 60.0;
        let mut race = Race::load(&root, 2, &[1, 2], None, Some(3)).unwrap();
        race.set_weather(Weather::Dry);
        for _ in 0..120 {
            race.step(dt, Input::default());
        }
        assert!(race.water().is_none() && race.world.water.is_none());
        assert_eq!(race.water_depth_at(Vec3::ZERO), 0.0);

        race.set_weather(Weather::Rain);
        let (map, w) = race.water().unwrap();
        assert!(map.stats.basins > 0 && w.stored() > 0.0 && w.ticks == 0);
        let warm = w.stored();
        for _ in 0..600 {
            race.step(dt, Input::default());
        }
        assert_eq!(race.water().unwrap().1.ticks, race.water_ticks_now());
        assert!(race.water().unwrap().1.ticks >= 39);
        let snap = race.snapshot();
        let run = |race: &mut Race| {
            for _ in 0..300 {
                race.step(dt, Input::default());
            }
            race.water().unwrap().1.clone()
        };
        let first = run(&mut race);
        race.restore(&snap);
        assert_eq!(first, run(&mut race));
        assert!(first.stored() >= warm);

        race.switch_weather(Weather::Dry);
        for _ in 0..600 {
            race.step(dt, Input::default());
        }
        let w = race.water().unwrap().1;
        assert!(w.stored() < first.stored() && w.dried > 0.0 && w.rate() == 0.0);
        // a restart of the (now dry) race: an empty road
        race.restart();
        assert_eq!(race.water().unwrap().1.stored(), 0.0);
    }

    /// #736: the drivers of a wet race know the cover over their line; a dry race, a recording of before the shelter map
    /// and the running race switched dry know none. Needs the install.
    #[test]
    fn the_ai_plans_the_cover_of_a_wet_race_only() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../installed_game");
        if !root.exists() {
            return;
        }
        for style in [AiStyle::Classic, AiStyle::Rivals] {
            let mut race = Race::load_with(&root, 1, &[1, 2], None, Some(1), Difficulty::Hard).unwrap();
            let covered = |r: &Race| r.racers[1].ai.covered_nodes();
            race.set_ai_style(style);
            assert_eq!(covered(&race), 0, "dry");
            race.set_weather(Weather::Rain);
            race.set_ai_style(style);
            // RedRock's tunnels
            let n = covered(&race);
            assert!(n > 100 && n < race.ai_line.nodes.len() / 2, "{style:?}: {n}");
            race.set_shelter_grip(false);
            assert_eq!(covered(&race), 0, "off");
            race.set_shelter_grip(true);
            assert_eq!(covered(&race), n, "on again");
            race.switch_weather(Weather::Dry);
            assert_eq!(covered(&race), 0, "switched dry");
        }
    }

    /// #638: a network race takes the server's weather at its load (`set_weather`), and the running race's weather never
    /// changes under it (`switch_weather`, the `makeitrain` cheat: the other games would not follow). Needs the install.
    #[test]
    fn a_network_race_takes_its_weather_once() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../installed_game");
        if !root.exists() {
            return;
        }
        let mut race = Race::load_net(&root, 2, &[1, 2], 0, Some(3), None).unwrap();
        race.set_weather(Weather::Rain);
        assert_eq!((race.weather(), race.world.wet), (Weather::Rain, true));
        race.switch_weather(Weather::Dry);
        assert_eq!(race.weather(), Weather::Rain, "no switch in a network race");
    }

    /// #618: the League final's AI Serpent drives slower when the human's car is a Titan, and nothing else changes
    /// (needs the install).
    #[test]
    fn the_final_ai_is_paced_against_the_players_car() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../installed_game");
        if !root.exists() {
            return;
        }
        let headroom = |track: u32, row: AiRow, mine: u32| {
            let mut race = Race::load_field(&root, track, &[4, mine], Some(1), Some(2), row, None).unwrap();
            race.set_ai_style(AiStyle::Rivals);
            (race.final_handicap(4), race.final_handicap(mine))
        };
        let (serpent, titan) = headroom(5, AiRow::Division(0), 10);
        assert!(serpent > 1.0 && titan == 1.0, "{serpent} {titan}");
        // the same car as yours, another division and another row: untouched
        assert_eq!(headroom(5, AiRow::Division(0), 4), (1.0, 1.0));
        assert_eq!(headroom(5, AiRow::Division(1), 10), (1.0, 1.0));
        assert_eq!(headroom(5, AiRow::Difficulty(Difficulty::Hard), 10), (1.0, 1.0));
    }

    /// Restoring a snapshot and stepping again reproduces the original run (needs the install).
    #[test]
    fn snapshot_restore_replays_identically() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../installed_game");
        if !root.exists() {
            return;
        }
        let mut race = Race::load(&root, 1, &[1, 2, 3], None, Some(3)).unwrap();
        let dt = 1.0 / 60.0;
        for _ in 0..1320 {
            race.step(dt, Input::default());
        }
        let snap = race.snapshot();
        let run = |race: &mut Race| {
            for _ in 0..300 {
                race.step(dt, Input::default());
            }
            race.racers.iter().map(|r| (r.car.pos, r.car.vel, r.progress.lap)).collect::<Vec<_>>()
        };
        let first = run(&mut race);
        race.restore(&snap);
        assert_eq!(first, run(&mut race));
    }

    /// #577: the same under Rivals: the racecraft state is in the snapshot, so a restored race plays on identically (needs the install).
    #[test]
    fn snapshot_restore_replays_identically_with_rivals() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../installed_game");
        if !root.exists() {
            return;
        }
        let mut race = Race::load(&root, 1, &[1, 2, 3], None, Some(3)).unwrap();
        race.set_ai_style(AiStyle::Rivals);
        let dt = 1.0 / 60.0;
        for _ in 0..1320 {
            race.step(dt, Input::default());
        }
        let snap = race.snapshot();
        let run = |race: &mut Race| {
            for _ in 0..300 {
                race.step(dt, Input::default());
            }
            race.racers.iter().map(|r| (r.car.pos, r.car.vel, r.progress.lap, r.ai.racecraft().clone())).collect::<Vec<_>>()
        };
        let first = run(&mut race);
        race.restore(&snap);
        assert_eq!(first, run(&mut race));
        // the layer was live: the cars saw each other
        assert!(race.racers.iter().any(|r| r.ai.racecraft().dwell > 0.0));
    }

    /// #744 phase 4: in heavy rain the drivers plan on the water on their lines, and a rewind hands them the same water,
    /// so the race plays on identically (needs the install).
    #[test]
    fn a_wet_race_with_water_replays_identically() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../installed_game");
        if !root.exists() {
            return;
        }
        let mut race = Race::load(&root, 7, &[1, 2, 3], None, Some(3)).unwrap();
        race.set_weather(Weather::Rain);
        race.set_ai_style(AiStyle::Rivals);
        let dt = 1.0 / 60.0;
        for _ in 0..1320 {
            race.step(dt, Input::default());
        }
        assert!(race.racers.iter().all(|r| r.ai.water_nodes() > 0), "the drivers know the water");
        let snap = race.snapshot();
        let run = |race: &mut Race| {
            for _ in 0..300 {
                race.step(dt, Input::default());
            }
            race.racers.iter().map(|r| (r.car.pos, r.car.vel, r.progress.lap, r.ai.racecraft().clone())).collect::<Vec<_>>()
        };
        let first = run(&mut race);
        race.restore(&snap);
        assert_eq!(first, run(&mut race));
        // without the drag, the drivers plan on no water
        race.set_water_drag(false);
        race.step(dt, Input::default());
        assert!(race.racers.iter().all(|r| r.ai.water_nodes() == 0));
    }

    /// #577 phase 6: RuhrStadt's alternative routes load as lines of their own, the drivers take them, and a rewind with
    /// cars on a route plays on identically (needs the install).
    #[test]
    fn routes_are_driven_and_survive_a_rewind() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../installed_game");
        if !root.exists() {
            return;
        }
        let mut race = Race::load(&root, 7, &[1, 2, 3, 4], None, Some(3)).unwrap();
        // Classic knows no routes
        assert!(race.ai_routes.is_empty());
        race.set_ai_style(AiStyle::Rivals);
        // the yard, the side road, and the two in a row as one way through; each the main line but round its route
        let names: Vec<&str> = race.ai_routes.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["yard", "side-road", "yard+side-road"]);
        for r in &race.ai_routes {
            // (#584: the yard does not pay with phase 8's driver, its table says so and the drivers leave it; the side road does)
            assert!((r.gain > 0.0) == (r.name != "yard") && r.caps.is_some() && r.from > 400 && r.to > r.from && r.to < race.ai_line.nodes.len() - 100, "{}: {}..{} gain {}", r.name, r.from, r.to, r.gain);
            assert_eq!(crate::routes::differing(&race.ai_line, &r.line), Some((r.from, r.to)));
        }
        let dt = 1.0 / 60.0;
        let mut steps = 0;
        while !race.racers.iter().any(|r| r.ai.route() != 0) {
            race.step(dt, Input::default());
            steps += 1;
            assert!(steps < 60 * 120, "no car took a route in two minutes");
        }
        let snap = race.snapshot();
        let run = |race: &mut Race| {
            for _ in 0..600 {
                race.step(dt, Input::default());
            }
            race.racers.iter().map(|r| (r.car.pos, r.car.vel, r.ai.route(), r.ai.routes_taken(), r.ai.racecraft().clone())).collect::<Vec<_>>()
        };
        let first = run(&mut race);
        race.restore(&snap);
        assert_eq!(first, run(&mut race));
        // back under Classic the routes are gone with the racing line
        race.set_ai_style(AiStyle::Classic);
        assert!(race.ai_routes.is_empty() && race.racers.iter().all(|r| r.ai.route() == 0));
    }

    /// #577 phase 4: under Rivals the AI drivers show their table first names, the human its own; the nick stays in the
    /// driver record (needs the install).
    #[test]
    fn rivals_shows_the_first_names_of_the_ai_drivers_only() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../installed_game");
        if !root.exists() {
            return;
        }
        let mut race = Race::load(&root, 1, &[1, 2, 3], Some(0), Some(3)).unwrap();
        race.racers[0].driver.nick = "Zeb".into();
        let classic: Vec<String> = (0..3).map(|i| race.shown_nick(i).to_string()).collect();
        assert_eq!(classic, race.racers.iter().map(|r| r.driver.nick.clone()).collect::<Vec<_>>());
        race.set_ai_style(AiStyle::Rivals);
        assert_eq!(race.shown_nick(0), "Zeb", "the player keeps a name the table knows");
        for (i, nick) in classic.iter().enumerate().skip(1) {
            let rivals = crate::racecraft::rivals_name(nick).unwrap();
            assert_eq!((race.shown_nick(i), race.shown_name(i)), (rivals, rivals));
            assert_eq!(&race.racers[i].driver.nick, nick, "the record keeps the nick");
        }
    }

    /// #577: a Rivals race is deterministic, and a Classic race is what it was (needs the install). The style reaches
    /// every car's driver (phase 5: the human's too, which drives only under `autopilot`; a player's car just tracks the
    /// line in either style).
    #[test]
    fn rivals_is_deterministic_and_reaches_every_driver() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../installed_game");
        if !root.exists() {
            return;
        }
        let run = |style: AiStyle| {
            let mut race = Race::load(&root, 1, &[1, 2, 3], Some(0), Some(3)).unwrap();
            race.set_ai_style(style);
            assert_eq!(race.ai_style(), style);
            assert_eq!(race.racers.iter().map(|r| r.ai.style()).collect::<Vec<_>>(), [style, style, style], "slot 0 is the human");
            for _ in 0..1800 {
                race.step(1.0 / 60.0, Input { throttle: 1.0, ..Default::default() });
            }
            race.racers.iter().map(|r| (r.car.pos, r.car.vel)).collect::<Vec<_>>()
        };
        assert_eq!(run(AiStyle::Rivals), run(AiStyle::Rivals));
        assert_ne!(run(AiStyle::Rivals), run(AiStyle::Classic), "the characters change the pace");
    }

    /// #404: the human's traffic record keeps its lane as initialised while it races, the AIs' lanes move (needs the install).
    #[test]
    fn human_lane_stays_as_initialised() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../installed_game");
        if !root.exists() {
            return;
        }
        let mut race = Race::load(&root, 1, &[1, 2, 3], Some(0), Some(3)).unwrap();
        let dt = 1.0 / 60.0;
        let drive = Input { throttle: 1.0, ..Default::default() };
        let start_node = race.racers[0].ai.node();
        let mut ai_lane_moved = false;
        for _ in 0..3000 {
            race.step(dt, drive);
            ai_lane_moved |= race.racers.iter().skip(1).any(|r| r.ai.traffic().lane != 0.0);
        }
        let human = &race.racers[0];
        assert!(human.human);
        assert_eq!(human.ai.traffic().lane, 0.0);
        assert!(human.ai.node() != start_node, "the human was tracked along the line");
        assert!(ai_lane_moved, "an AI car changed lane in the same run");
    }

    /// buzz aldrin / nasa (#315): a car dropped 20 m falls about half as far in the same time
    /// with the cheat (needs the install). Free fall is `g t^2 / 2`, so the cheat's drop is half.
    #[test]
    fn moon_gravity_halves_the_fall() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../installed_game");
        if !root.exists() {
            return;
        }
        let drop = |cheat: Option<crate::cheats::NameCheat>| {
            let mut race = Race::load(&root, 1, &[1], None, Some(3)).unwrap();
            race.set_name_cheat(cheat);
            // from rest 20 m over the grid spot (the load's first frame has dropped the car already, #532)
            let (p, fwd) = race.grid_spawn(0);
            race.racers[0].car.place(p + Vec3::Y * 20.0, fwd);
            let y0 = race.racers[0].car.pos.y;
            for _ in 0..30 {
                race.step(1.0 / 60.0, Input::default());
            }
            y0 - race.racers[0].car.pos.y
        };
        let (earth, moon) = (drop(None), drop(crate::cheats::NameCheat::of("buzz aldrin", "nasa")));
        eprintln!("fall in 0.5 s: earth {earth:.2} m, moon {moon:.2} m");
        assert!(earth > 1.0 && (moon / earth - 0.5).abs() < 0.1, "{earth} {moon}");
    }

    /// ramlosa / h2o (#317): after GO the sim runs at half speed and the clock at full speed, so 4 s of
    /// clock under water bring the cars as far as 2 s without it (needs the install).
    #[test]
    fn underwater_halves_the_race_speed() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../installed_game");
        if !root.exists() {
            return;
        }
        let run = |cheat: Option<crate::cheats::NameCheat>, secs: f32| {
            let mut race = Race::load(&root, 1, &[1, 2], None, Some(3)).unwrap();
            race.set_name_cheat(cheat);
            let dt = 1.0 / 60.0;
            while !race.started() {
                race.step(dt, Input::default());
            }
            let (p0, c0) = (race.racers[0].car.pos, race.clock_ms);
            for _ in 0..(secs / dt).round() as usize {
                race.step(dt, Input::default());
            }
            ((race.racers[0].car.pos - p0).length(), race.clock_ms - c0)
        };
        let (dry, dry_ms) = run(None, 2.0);
        let (wet, wet_ms) = run(crate::cheats::NameCheat::of("ramlosa", "h2o"), 4.0);
        eprintln!("normal 2 s: {dry:.2} m ({dry_ms:.0} ms); underwater 4 s: {wet:.2} m ({wet_ms:.0} ms)");
        assert!(dry > 5.0 && (wet / dry - 1.0).abs() < 0.1, "{dry} {wet}");
        assert!((dry_ms - 2000.0).abs() < 1.0 && (wet_ms - 4000.0).abs() < 1.0);
    }

    /// demon / grem (#313): the springs are 3x longer, 0.16x as stiff, the damper 21666; the car rests
    /// higher; `None` gives the loaded values back (needs the install).
    #[test]
    fn bouncy_wheels_soften_and_restore_the_suspension() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../installed_game");
        if !root.exists() {
            return;
        }
        let mut race = Race::load(&root, 1, &[1], None, Some(3)).unwrap();
        let (len, k, y0) = (race.racers[0].car.p.spring_len, race.racers[0].car.p.spring_k, race.racers[0].car.pos.y);
        race.set_name_cheat(crate::cheats::NameCheat::of("demon", "grem"));
        let p = &race.racers[0].car.p;
        assert!((p.spring_len / len - 3.0).abs() < 1e-5 && (p.spring_k / k - 0.16).abs() < 1e-5 && p.damper == 21666.0);
        let rest = p.rest_ground(race.world.gravity);
        eprintln!("rest height: {:.3} m -> {rest:.3} m, car y {y0:.3} -> {:.3}", race.racers[0].car.p.rest_ground(race.world.gravity), race.racers[0].car.pos.y);
        // repeating the same cheat changes nothing
        race.set_name_cheat(crate::cheats::NameCheat::of("demon", "grem"));
        assert!((race.racers[0].car.p.spring_len / len - 3.0).abs() < 1e-5);
        race.set_name_cheat(None);
        let p = &race.racers[0].car.p;
        assert!((p.spring_len - len).abs() < 1e-6 && (p.spring_k - k).abs() < 1e-3 && p.damper == 65000.0);
        assert!((race.racers[0].car.pos.y - y0).abs() < 1e-4);
    }

    /// g-ride / west (#314): length 1.2x, rate 0.5x, damper -50000; the parked car pumps up and down
    /// much more than normal and stays finite; `None` restores the loaded values (needs the install).
    #[test]
    fn bouncy_cars_pump_but_stay_finite() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../installed_game");
        if !root.exists() {
            return;
        }
        let travel = |cheat: Option<crate::cheats::NameCheat>| {
            let mut race = Race::load(&root, 2, &[1], None, Some(3)).unwrap();
            race.set_name_cheat(cheat);
            let (mut lo, mut hi) = (f32::MAX, f32::MIN);
            for i in 0..600 {
                race.step(1.0 / 60.0, Input::default());
                let y = race.racers[0].car.pos.y;
                assert!(y.is_finite() && y.abs() < 1000.0, "diverged at step {i}: {y}");
                if i >= 120 {
                    lo = lo.min(y);
                    hi = hi.max(y);
                }
            }
            hi - lo
        };
        let mut race = Race::load(&root, 2, &[1], None, Some(3)).unwrap();
        let (len, k) = (race.racers[0].car.p.spring_len, race.racers[0].car.p.spring_k);
        race.set_name_cheat(crate::cheats::NameCheat::of("g-ride", "west"));
        let p = &race.racers[0].car.p;
        assert!((p.spring_len / len - 1.2).abs() < 1e-5 && (p.spring_k / k - 0.5).abs() < 1e-5 && p.damper == -50000.0);
        race.set_name_cheat(None);
        let p = &race.racers[0].car.p;
        assert!((p.spring_len - len).abs() < 1e-6 && (p.spring_k - k).abs() < 1e-3 && p.damper == 65000.0);
        let (normal, bouncy) = (travel(None), travel(crate::cheats::NameCheat::of("g-ride", "west")));
        eprintln!("vertical travel after 2 s: normal {normal:.4} m, g-ride {bouncy:.4} m");
        assert!(bouncy > normal * 2.0 && bouncy > 0.02, "{normal} {bouncy}");
    }

    /// `Car::world_vel` is the velocity the car moves by; the body-frame `vel` is not once the
    /// car has turned (#202; needs the install).
    #[test]
    fn world_velocity_moves_the_car() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../installed_game");
        if !root.exists() {
            return;
        }
        let mut race = Race::load(&root, 2, &[1, 2, 3], None, Some(3)).unwrap();
        let dt = 1.0 / 60.0;
        let mut turned = false;
        for _ in 0..1920 {
            let before: Vec<_> = race.racers.iter().map(|r| (r.car.pos, r.car.world_vel())).collect();
            race.step(dt, Input::default());
            for (i, ((p0, v0), r)) in before.into_iter().zip(&race.racers).enumerate() {
                let (moved, v) = ((r.car.pos - p0) / dt, (v0 + r.car.world_vel()) * 0.5);
                // a hull hit or a touch with another car moves the car apart from its velocity
                let alone = race.racers.iter().enumerate().all(|(j, o)| j == i || (o.car.pos - r.car.pos).length() > 6.0);
                if v.length() > 10.0 && r.car.hull_hits.is_empty() && alone {
                    assert!(moved.normalize().dot(v.normalize()) > 0.99, "moved {moved} at world velocity {v}");
                    turned |= moved.normalize().dot(r.car.vel.normalize()) < 0.5;
                }
            }
        }
        assert!(turned, "no car turned away from +z");
    }

    /// #706: a network race leaves RuhrStadt's crane load (`Je_kran5`) out; the meshes and the other objects stay, and
    /// single player keeps it (needs the install).
    #[test]
    fn net_race_leaves_out_the_crane_load() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../installed_game");
        if !root.exists() {
            return;
        }
        let names = |r: &Race| r.props.props.iter().map(|p| r.props.meshes[p.mesh].name.to_ascii_lowercase()).collect::<Vec<_>>();
        let solo = Race::load(&root, 7, &[1, 2], Some(0), Some(3)).unwrap();
        let net = Race::load_net(&root, 7, &[1, 2], 0, Some(3), None).unwrap();
        let (a, b) = (names(&solo), names(&net));
        assert!(a.iter().any(|n| n == "je_kran5"), "single player keeps the crane load");
        assert!(!b.iter().any(|n| n == "je_kran5"), "a network race leaves it out");
        let rest: Vec<_> = a.iter().filter(|n| *n != "je_kran5").cloned().collect();
        assert_eq!(rest, b, "every other object stays, in order");
        assert_eq!(solo.props.meshes.len(), net.props.meshes.len(), "mesh numbers do not move");
        // another track is untouched
        let other = Race::load_net(&root, 2, &[1, 2], 0, Some(3), None).unwrap();
        assert_eq!(names(&other).len(), names(&Race::load(&root, 2, &[1, 2], Some(0), Some(3)).unwrap()).len());
    }
}

#[cfg(test)]
mod bump_tests {
    use super::*;
    use crate::props::Kind;

    /// A car pushed into a cone of NeoCity records the hit with the cone's `ObjectColSound` id
    /// (needs the install).
    #[test]
    fn car_hits_a_cone_and_records_its_sound_id() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../installed_game");
        if !root.exists() {
            return;
        }
        let mut race = Race::load(&root, 3, &[1], None, Some(1)).unwrap();
        let mut car = race.racers.remove(0).car;
        let spots: Vec<_> = race.props.props.iter().filter(|p| matches!(p.kind, Kind::Body { .. })).map(|p| p.pose.pos).collect();
        let mut ids = std::collections::BTreeSet::new();
        for pos in spots {
            car.begin_frame();
            car.pos = pos + Vec3::new(0.5, 0.3, 0.0);
            car.vel = Vec3::new(0.0, 0.0, 20.0);
            race.props.contact(&mut car);
            if let Some(b) = car.bump {
                assert!(b.impact >= 0.0);
                ids.insert(b.id);
            }
        }
        assert!(ids.contains(&1), "no cone hit recorded, ids {ids:?}");
    }
}

#[cfg(test)]
mod solid_tests {
    use super::*;
    use crate::solids::{Solid, BUMP_ID};
    use glam::Quat;

    fn root() -> Option<std::path::PathBuf> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../installed_game");
        root.exists().then_some(root)
    }

    /// A one-car race on track 2 whose car drives itself (Classic AI: it ignores the solids), past the countdown.
    fn race(root: &Path) -> Race {
        let mut race = Race::load(root, 2, &[1], Some(0), Some(1)).unwrap();
        race.autopilot = true;
        race
    }

    /// The point of the AI line about `metres` ahead of grid slot 0 along the nodes, and the line's direction there.
    fn ahead(race: &Race, metres: f32) -> (Vec3, Vec3) {
        let (p, _) = race.grid_spawn(0);
        let nodes = &race.ai_line.nodes;
        let flat = |i: usize| Vec3::new(nodes[i].x, 0.0, nodes[i].z);
        let mut i = (0..nodes.len()).min_by(|&a, &b| (flat(a) - Vec3::new(p.x, 0.0, p.z)).length().total_cmp(&(flat(b) - Vec3::new(p.x, 0.0, p.z)).length())).unwrap();
        let mut went = 0.0;
        while went < metres {
            let j = (i + 1) % nodes.len();
            went += (flat(j) - flat(i)).length();
            i = j;
        }
        let j = (i + 1) % nodes.len();
        (Vec3::new(nodes[i].x, p.y, nodes[i].z), (flat(j) - flat(i)).normalize())
    }

    /// Where the car of a dry run (no solids) is `secs` after GO: its position and its flat heading. The sim is
    /// deterministic, so a solid planted there stands in the path of the same run.
    fn path_at(root: &Path, secs: f32) -> (Vec3, Vec3) {
        let mut race = race(root);
        race.skip_intro();
        while !race.started() {
            race.step(1.0 / 60.0, Input::default());
        }
        for _ in 0..(secs * 60.0) as usize {
            race.step(1.0 / 60.0, Input::default());
        }
        let c = &race.racers[0].car;
        let f = c.rot.z_axis;
        (c.pos, Vec3::new(f.x, 0.0, f.z).normalize())
    }

    /// How deep the column points of `solids` at the car's height lie inside its hull (0 = none inside).
    fn depth_inside(car: &Car, solids: &crate::solids::Solids) -> f32 {
        let mut pts = Vec::new();
        for i in solids.near(car.pos, car.p.radius(), 3.0) {
            solids.columns(i, car.pos.y - 3.0, car.pos.y + 3.0, &mut pts);
        }
        let to = car.rot.transpose();
        pts.iter().filter_map(|&(p, r)| {
            let q = to * (p - car.pos);
            car.p.hull.sweep_in(q, q, r, |_| true).map(|d| d.0)
        }).fold(0.0, f32::max)
    }

    /// Drive into `list` for up to `secs` after GO; returns the speed (m/s) the car had on the frame before its first
    /// solid hit, and asserts that it never sinks into a solid.
    fn drive_into(race: &mut Race, list: Vec<Solid>, secs: f32) -> Option<f32> {
        race.set_solids(list);
        assert!(!race.solids.is_empty(), "the solid was left out");
        race.skip_intro();
        let dt = 1.0 / 60.0;
        while !race.started() {
            race.step(dt, Input::default());
        }
        let mut speed = 0.0;
        let mut t = 0.0;
        while t < secs {
            race.step(dt, Input::default());
            t += dt;
            let car = &race.racers[0].car;
            let d = depth_inside(car, &race.solids);
            assert!(d < 0.2, "the car sank {d:.2} m into a solid at {t:.2} s ({:.1} m/s)", car.vel.length());
            if car.bump.is_some_and(|b| b.id == BUMP_ID) {
                return Some(speed);
            }
            speed = car.vel.length();
        }
        None
    }

    /// A lamp post on the line stops the car head-on, slow and fast, without a kick up (needs the install).
    #[test]
    fn a_pole_on_the_line_stops_the_car() {
        let Some(root) = root() else { return };
        for secs in [3.0, 6.5] {
            let (p, dir) = path_at(&root, secs);
            let mut race = race(&root);
            // 3 m ahead of where the car's middle would be: in front of its nose, on its centre line
            let pole = Solid::Pole { foot: p + dir * 3.0 - Vec3::Y * 5.0, height: 15.0, radius: 0.12 };
            let speed = drive_into(&mut race, vec![pole], secs + 2.0).unwrap_or_else(|| panic!("no hit at {secs} s"));
            assert!(speed > 10.0, "hit at {speed:.1} m/s");
            // half a second later: slowed hard, not flying
            for _ in 0..30 {
                race.step(1.0 / 60.0, Input::default());
                let d = depth_inside(&race.racers[0].car, &race.solids);
                assert!(d < 0.2, "the car sank {d:.2} m into the pole after the hit");
            }
            let car = &race.racers[0].car;
            assert!(car.vel.y < 5.0, "kicked up: {:?}", car.vel);
            assert!(car.vel.length() < 0.5 * speed, "not slowed: {:.1} m/s", car.vel.length());
            eprintln!("pole at {secs} s: hit at {speed:.1} m/s, half a second later {:.1} m/s", car.vel.length());
        }
    }

    /// A box 6 cm wide standing along the line, its end facing the car: it fits between the hull's corner points, so
    /// only its edge columns can stop the car (needs the install).
    #[test]
    fn a_thin_box_between_the_hull_corners_stops_the_car() {
        let Some(root) = root() else { return };
        let (p, dir) = path_at(&root, 4.0);
        let mut race = race(&root);
        let rot = Quat::from_rotation_arc(Vec3::Z, dir);
        let b = Solid::Box { base: p - Vec3::Y * 5.0 + dir * 4.5, half: Vec3::new(0.03, 8.0, 1.5), rot };
        let speed = drive_into(&mut race, vec![b], 6.0).expect("no hit");
        assert!(speed > 10.0, "hit at {speed:.1} m/s");
    }

    fn bits(race: &Race) -> Vec<u32> {
        race.racers.iter().flat_map(|r| {
            let c = &r.car;
            [c.pos.to_array(), c.vel.to_array(), c.ang.to_array()].into_iter().flatten().chain(c.rot.to_cols_array()).map(f32::to_bits).collect::<Vec<_>>()
        }).collect()
    }

    /// No solids, an empty list or one far away: the race is bit for bit the race without them (needs the install).
    #[test]
    fn no_solids_is_bit_identical() {
        let Some(root) = root() else { return };
        let run = |list: Option<Vec<Solid>>| {
            let mut race = Race::load(&root, 2, &[1, 2, 3], Some(0), Some(1)).unwrap();
            race.autopilot = true;
            if let Some(l) = list {
                race.set_solids(l);
            }
            race.skip_intro();
            for _ in 0..(60 * 20) {
                race.step(1.0 / 60.0, Input::default());
            }
            bits(&race)
        };
        let plain = run(None);
        assert_eq!(plain, run(Some(Vec::new())));
        assert_eq!(plain, run(Some(vec![Solid::Pole { foot: Vec3::new(5000.0, 0.0, 5000.0), height: 8.0, radius: 0.12 }])));
        // #687 phase 3: a cut far away, and a cut over the road the cars drive through (floors are never cut)
        let far = Solid::Cut { base: Vec3::new(5000.0, 0.0, 5000.0), half: Vec3::ONE, rot: Quat::IDENTITY };
        assert_eq!(plain, run(Some(vec![far])));
        let road = {
            let r = Race::load(&root, 2, &[1, 2, 3], Some(0), Some(1)).unwrap();
            let (p, dir) = ahead(&r, 60.0);
            Solid::Cut { base: p - Vec3::Y * 2.0, half: Vec3::new(3.0, 3.0, 6.0), rot: Quat::from_rotation_y(dir.x.atan2(dir.z)) }
        };
        assert_eq!(plain, run(Some(vec![road])));
    }

    /// REMASTER: a car stands on a surface of the fill where the track has nothing, and falls without it; the surface's name
    /// is its material; a race with an empty mesh or one far away is bit for bit the race as loaded; a network race takes
    /// none (needs the install).
    #[test]
    fn a_car_stands_on_the_fills_ground() {
        let Some(root) = root() else { return };
        // 60 m over the grid: nothing of the track is near
        let at = race(&root).grid_spawn(0).0 + Vec3::Y * 60.0;
        let slab = |at: Vec3, name: &str| {
            let p = |x: f32, z: f32| at + Vec3::new(x, 0.0, z);
            crate::ground::Mesh { surfaces: vec![name.into()], points: vec![p(-30.0, -30.0), p(-30.0, 30.0), p(30.0, 30.0), p(30.0, -30.0)], faces: vec![([0, 1, 2], 0), ([0, 2, 3], 0)] }
        };
        let mut r = race(&root);
        r.autopilot = false;
        r.set_ground(slab(at, "Gravel"));
        assert!(r.place_at(0, at.x, at.z, 0.0, at.y + 5.0), "no ground to place the car on");
        r.skip_intro();
        for _ in 0..180 {
            r.step(1.0 / 60.0, Input::default());
        }
        let car = &r.racers[0].car;
        assert!((car.pos - at).length() < 3.0 && car.vel.length() < 0.5, "the car did not stay: {} from {at}, {}", car.pos, car.vel);
        let hit = r.world.raycast(car.pos + Vec3::Y * 3.0, car.pos - Vec3::Y * 3.0).expect("the slab under it");
        assert!(r.world.materials[hit.material].name.eq_ignore_ascii_case("gravel"));
        // taken away, the car drops
        r.set_ground(Default::default());
        for _ in 0..60 {
            r.step(1.0 / 60.0, Input::default());
        }
        assert!(r.racers[0].car.pos.y < at.y - 3.0, "it hangs in the air");

        let run = |mesh: Option<crate::ground::Mesh>| {
            let mut r = race(&root);
            if let Some(m) = mesh {
                r.set_ground(m);
            }
            r.skip_intro();
            for _ in 0..(60 * 15) {
                r.step(1.0 / 60.0, Input::default());
            }
            bits(&r)
        };
        let plain = run(None);
        assert_eq!(plain, run(Some(Default::default())));
        assert_eq!(plain, run(Some(slab(at, "asphalt"))));
        let mut net = Race::load_net(&root, 2, &[1, 2], 0, Some(1), None).unwrap();
        net.set_ground(slab(at, "asphalt"));
        assert!(net.ground().is_empty());
    }

    /// #687 phase 3: a cut takes a wall of the track in its box, never the ground under it, goes to `World::cuts` (not
    /// the solids the cars meet, no grid test) and comes back from `solids()` after them; a network race takes none
    /// (needs the install).
    #[test]
    fn a_cut_takes_a_wall_not_the_ground() {
        let Some(root) = root() else { return };
        let mut race = race(&root);
        let (p, _) = ahead(&race, 100.0);
        let from = p + Vec3::Y * 0.8;
        let (to, wall) = (0..32)
            .map(|k| {
                let a = k as f32 * std::f32::consts::TAU / 32.0;
                from + Vec3::new(a.cos(), 0.0, a.sin()) * 40.0
            })
            .find_map(|to| race.world.raycast(from, to).filter(|h| h.normal.y.abs() < 0.5).map(|h| (to, h)))
            .expect("a wall within 40 m");
        let down = |w: &crate::world::World| w.raycast(wall.point - (to - from).normalize() * 0.3 + Vec3::Y * 3.0, wall.point + Vec3::Y * -6.0);
        let ground = down(&race.world).expect("ground under the wall's foot");
        let cut = Solid::Cut { base: wall.point - Vec3::Y * 2.0, half: Vec3::new(0.4, 3.0, 0.4), rot: Quat::IDENTITY };
        let pole = Solid::Pole { foot: race.grid_spawn(0).0, height: 8.0, radius: 0.12 };
        race.set_solids(vec![cut, pole]);
        assert_eq!(race.world.cuts.list(), &[cut]);
        assert_eq!(race.solids(), vec![cut], "the pole over the grid is left out, the cut is not");
        // through the wall: nothing there any more (a farther face may answer)
        assert!(race.world.raycast(from, to).is_none_or(|h| h.t > wall.t + 0.01), "the wall is still there");
        let under = down(&race.world).expect("the ground stays");
        assert_eq!((under.t.to_bits(), under.point), (ground.t.to_bits(), ground.point));
        // the cut went in through the recorders' list as well
        let mut again = self::race(&root);
        again.set_solids(race.solids());
        assert_eq!(again.world.cuts.list(), &[cut]);
        let mut net = Race::load_net(&root, 2, &[1, 2], 0, Some(1), None).unwrap();
        net.set_solids(vec![cut]);
        assert!(net.solids().is_empty() && net.world.cuts.is_empty());
    }

    /// A solid over a grid slot is left out; a network race takes none (needs the install).
    #[test]
    fn grid_solids_and_network_races_take_none() {
        let Some(root) = root() else { return };
        let mut race = race(&root);
        let (p, _) = race.grid_spawn(0);
        race.set_solids(vec![Solid::Pole { foot: p, height: 8.0, radius: 0.12 }]);
        assert!(race.solids().is_empty());
        let mut net = Race::load_net(&root, 2, &[1, 2], 0, Some(1), None).unwrap();
        let (p, _) = ahead(&net, 100.0);
        net.set_solids(vec![Solid::Pole { foot: p, height: 8.0, radius: 0.12 }]);
        assert!(net.solids().is_empty());
    }

    /// The Rivals line keeps clear of the solids: they join its obstacles, set before or after the style (needs the install).
    #[test]
    fn rivals_obstacles_include_the_solids() {
        let Some(root) = root() else { return };
        let mut race = race(&root);
        let (p, _) = ahead(&race, 100.0);
        let pole = Solid::Pole { foot: p, height: 8.0, radius: 0.12 };
        let has = |race: &Race| race.ai_obstacles.iter().any(|o| (o.x - p.x).abs() < 1e-3 && (o.z - p.z).abs() < 1e-3);
        race.set_ai_style(AiStyle::Rivals);
        if !race.ai_line_racing {
            return; // LINE_BLEND tuned off: no racing line
        }
        assert!(!has(&race));
        race.set_solids(vec![pole]);
        assert!(has(&race), "set after the style");
        let mut race2 = self::race(&root);
        race2.set_solids(vec![pole]);
        race2.set_ai_style(AiStyle::Rivals);
        assert!(has(&race2), "set before the style");
    }
}

#[cfg(test)]
mod countdown_tests {
    use super::*;

    /// 6 s of fly-by, then "3", "2", "1" for 2 s each, GO at 12 s (0x45e3c7..0x45e64f); the intro
    /// skip lands on the "3"; the start camera follows the track's splines (needs the install).
    #[test]
    fn twelve_second_pre_race_with_fly_by() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../installed_game");
        if !root.exists() {
            return;
        }
        let mut race = Race::load(&root, 3, &[1, 2, 3], Some(0), Some(3)).unwrap();
        let dt = 1.0 / 60.0;
        // the .MDE clock: 0 at the "3", 6000 at GO (demo::GO_MS)
        assert_eq!(crate::demo::race_ms(&race), -6000.0);
        let mut seen = Vec::new();
        let mut eyes = Vec::new();
        let mut t = 0.0;
        while !race.started() {
            race.step(dt, Input::default());
            t += dt;
            let d = race.count_digit().map(|d| d.0);
            if seen.last().copied() != Some(d) {
                seen.push(d);
                eyes.push((t, race.start_eye()));
            }
        }
        assert_eq!(seen, [None, Some(3), Some(2), Some(1), None]);
        assert!((t - 12.0).abs() < 0.05, "GO at {t}");
        // the digits start at 6, 8 and 10 s
        for (got, want) in eyes.iter().skip(1).map(|e| e.0).zip([6.0, 8.0, 10.0]) {
            assert!((got - want).abs() < 0.05, "digit at {got}, want {want}");
        }
        assert!(eyes[0].1.is_some(), "no start camera at the race start");
        assert!(eyes[3].1.is_none(), "the fly-by is over at the \"1\"");
        assert!((crate::demo::race_ms(&race) - crate::demo::GO_MS).abs() < 20.0);
        let mut skipped = Race::load(&root, 3, &[1, 2, 3], Some(0), Some(3)).unwrap();
        skipped.step(dt, Input::default());
        skipped.skip_intro();
        assert_eq!(skipped.count_digit().map(|d| d.0), Some(3));
        skipped.skip_intro();
        assert!((skipped.countdown - COUNT_DIGITS_S).abs() < 1e-6);
    }

    /// The original reads throttle and steering before the start (0x45a6af): the engine free-revs
    /// in the grid hold, the car stays on its slot, and the revs give a wheelspin launch at GO
    /// (needs the install). Without throttle the engine idles.
    #[test]
    fn throttle_revs_the_engine_on_the_grid() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../installed_game");
        if !root.exists() {
            return;
        }
        let dt = 1.0 / 60.0;
        let human = |race: &Race| race.racers.iter().position(|r| r.human).unwrap();
        let mut revved = Race::load(&root, 2, &[1, 2, 3], Some(0), Some(3)).unwrap();
        let mut idle = Race::load(&root, 2, &[1, 2, 3], Some(0), Some(3)).unwrap();
        let (i, j) = (human(&revved), human(&idle));
        let start = revved.racers[i].car.pos;
        let full = Input { throttle: 1.0, ..Default::default() };
        let mut spun = false;
        while !revved.started() {
            revved.step(dt, full);
            idle.step(dt, Input::default());
        }
        // along the ground: the car drops onto its springs from the grid's line height first (#531)
        let flat = |d: Vec3| Vec3::new(d.x, 0.0, d.z).length();
        let (min, moved) = (revved.racers[i].car.p.min_rpm, flat(revved.racers[i].car.pos - start));
        assert!(revved.racers[i].car.rpm > min + 3000.0, "rpm {}", revved.racers[i].car.rpm);
        assert!(moved < 0.2, "the car rolled {moved} m on the grid");
        assert!(idle.racers[j].car.rpm <= min + 1.0, "idle rpm {}", idle.racers[j].car.rpm);
        for _ in 0..90 {
            revved.step(dt, full);
            spun |= revved.racers[i].car.wheelspin;
        }
        assert!(spun, "no wheelspin launch");
        assert!(flat(revved.racers[i].car.pos - start) > 1.0, "the car did not launch");
    }
}

#[cfg(test)]
mod beginner_tests {
    use super::*;

    /// Beginner is the track's Easy row slowed down; the other levels read their own rows.
    #[test]
    fn beginner_row_is_easy_slowed() {
        let trk = cfg::Config::parse(b"AI1 7 0 10 0.1 10 0.1 0.2 0.1 2.3 14 15\nAI2 7 0 10 0.3 10 0.2 0.5 0.2 2.7 16 10\n");
        let easy = ai_vector(&trk, AiRow::Difficulty(Difficulty::Easy));
        let medium = ai_vector(&trk, AiRow::Difficulty(Difficulty::Medium));
        let b = ai_vector(&trk, AiRow::Difficulty(Difficulty::Beginner));
        assert_eq!(easy[8], 2.3);
        assert_eq!(medium[8], 2.7);
        assert!(b[8] < easy[8] && b[9] < easy[9]);
        assert_eq!((b[8], b[9]), (2.3 * BEGINNER_CORNER_GRIP.get(), 14.0 * BEGINNER_CORNER_BASE.get()));
        // grip, brake and the rubber band stay as on Easy
        assert_eq!((b[4], b[5], b[6], b[7], b[10]), (easy[4], easy[5], easy[6], easy[7], easy[10]));
        assert_eq!((b[0], b[1], b[2], b[3]), (3.0, 0.7, 3.0, 0.7));
    }
}

#[cfg(test)]
mod made_up_time_tests {
    use super::*;

    fn row(finished: Option<u32>, lap: u32, best: u32, human: bool) -> ResultRow {
        ResultRow { finished_ms: finished, out: false, lap, best_lap_ms: Some(best), human }
    }

    /// The n-th unfinished place lands in last + 5000·n ± 2450, whatever the seed.
    #[test]
    fn made_up_times_stay_in_range() {
        let mut rows = vec![row(Some(200_000), 3, 60_000, true), row(Some(205_000), 3, 61_000, false)];
        rows.extend((0..6).map(|_| row(None, 3, 62_000, false)));
        for seed in 0..500u32 {
            let t = made_up_times(&rows, 0, seed.wrapping_mul(7919));
            assert_eq!(&t[..2], &[Some(200_000), Some(205_000)], "finished cars keep their time");
            for n in 1..=6u32 {
                let v = t[1 + n as usize].unwrap();
                let centre = 205_000 + 5000 * n;
                assert!((centre - 2450..=centre + 2449).contains(&v), "n {n} seed {seed}: {v}");
            }
        }
    }

    /// A lap-down car pays its best lap per lap, but only if the local player finished.
    #[test]
    fn lap_down_penalty_needs_a_finished_human() {
        let rows = |human_done: bool| {
            vec![row(Some(200_000), 3, 60_000, false), row(Some(210_000), 3, 61_000, human_done), row(None, 2, 70_000, false)]
        };
        let with = made_up_times(&rows(true), 0, 5)[2].unwrap();
        let without = made_up_times(&rows(false), 0, 5)[2].unwrap();
        // same seed, so the same noise; the human (place 2) finished in the first case only
        assert_eq!(with, without + 70_000);
        assert!((210_000 + 5000 - 2450 + 70_000..=210_000 + 5000 + 2449 + 70_000).contains(&with));
    }

    /// Nobody finished: the base is the clock; Knockout cars get no time; the length stays.
    #[test]
    fn no_finisher_and_knocked_out() {
        let mut rows = vec![row(None, 1, 0, false), row(None, 1, 0, false)];
        rows[1].out = true;
        let t = made_up_times(&rows, 100_000, 1);
        assert_eq!(t.len(), 2);
        assert!((102_550..=107_449).contains(&t[0].unwrap()));
        assert_eq!(t[1], None);
    }
}

#[cfg(test)]
mod tick_tests {
    use super::*;

    fn race(player: Option<usize>) -> Option<Race> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../installed_game");
        root.exists().then(|| Race::load(&root, 1, &[1, 4, 7], player, Some(3)).unwrap())
    }

    type CarState = (Vec3, Vec3, glam::Mat3, [f32; 4], u32, Option<usize>);

    fn state(race: &Race) -> Vec<CarState> {
        race.racers.iter().map(|r| (r.car.pos, r.car.vel, r.car.rot, r.car.wheel_ext, r.progress.lap, r.car.chassis_mat)).collect()
    }

    /// #374: the 60 Hz tick stepped by 1/60 s frames is the per-frame path at 60 fps, bit for bit (needs the install).
    #[test]
    fn tick_60_at_60_fps_is_the_per_frame_path() {
        let (Some(mut frame), Some(mut tick)) = (race(Some(0)), race(Some(0))) else { return };
        tick.set_fixed_tick(Some(60.0));
        let drive = Input { throttle: 1.0, steer: 0.1, ..Default::default() };
        for _ in 0..1500 {
            frame.step(1.0 / 60.0, drive);
            tick.step(1.0 / 60.0, drive);
            assert_eq!(tick.ticks_last_frame(), 1);
            assert_eq!(state(&frame), state(&tick));
            let flags = |r: &Race| r.racers.iter().map(|r| r.car.contact_flags()).collect::<Vec<_>>();
            assert_eq!(flags(&frame), flags(&tick));
        }
        assert_eq!(frame.clock_ms, tick.clock_ms);
    }

    /// #374: on the fixed tick the race is the same after the same number of ticks at any frame rate (needs the install).
    #[test]
    fn tick_is_independent_of_the_frame_rate() {
        let drive = Input { throttle: 1.0, steer: -0.05, ..Default::default() };
        let run = |dt: f32| {
            let mut race = race(Some(0))?;
            race.set_fixed_tick(Some(60.0));
            let mut ticks = 0;
            while ticks < 1500 {
                race.step(dt, drive);
                ticks += race.ticks_last_frame();
            }
            assert_eq!(ticks, 1500, "frames of {dt} s overshot");
            Some((state(&race), race.clock_ms))
        };
        let Some(at60) = run(1.0 / 60.0) else { return };
        for dt in [1.0 / 30.0, 1.0 / 120.0, 1.0 / 144.0] {
            assert_eq!(run(dt).unwrap(), at60, "frames of {dt} s");
        }
    }

    /// #374: between two ticks the view pose is between the cars' tick poses; a snapshot taken between ticks
    /// replays identically (needs the install).
    #[test]
    fn view_pose_interpolates_and_snapshots_keep_the_phase() {
        let Some(mut race) = race(None) else { return };
        race.set_fixed_tick(Some(60.0));
        for _ in 0..800 {
            race.step(1.0 / 60.0, Input::default());
        }
        // half a tick: the tick runs to cover it, the view is drawn halfway from the previous one
        race.step(0.5 / 60.0, Input::default());
        assert_eq!(race.ticks_last_frame(), 1);
        assert!((race.view_lag() - 0.5 / 60.0).abs() < 1e-5);
        assert!((race.alpha() - 0.5).abs() < 1e-3);
        let (prev, now) = (race.prev[1], ViewPose::of(&race.racers[1].car));
        assert!(prev.pos.distance(now.pos) > 0.1, "the car moves");
        let mid = race.view_pose(1);
        assert!((mid.pos - (prev.pos + now.pos) * 0.5).length() < 1e-3);
        let snap = race.snapshot();
        let run = |race: &mut Race| {
            for _ in 0..300 {
                race.step(1.0 / 144.0, Input::default());
            }
            (state(race), race.view_pose(2))
        };
        let first = run(&mut race);
        race.restore(&snap);
        assert_eq!(first, run(&mut race));
    }

    /// #423: without a view lead the drawn pose is the latest on the per-frame path and between ticks on the fixed
    /// tick, as before; a lead of half the step draws halfway back on both, and the next step clears it (needs the install).
    #[test]
    fn view_lead_draws_before_the_frame_end() {
        for hz in [None, Some(60.0)] {
            let Some(mut race) = race(None) else { return };
            race.set_fixed_tick(hz);
            for _ in 0..800 {
                race.step(1.0 / 60.0, Input::default());
            }
            let latest = ViewPose::of(&race.racers[1].car);
            let start = race.prev[1];
            assert!(start.pos.distance(latest.pos) > 0.1, "the car moves");
            assert_eq!(race.alpha(), 1.0);
            assert_eq!(race.view_lag(), 0.0);
            assert_eq!(race.view_pose(1).pos, latest.pos);
            race.set_view_lead(0.5 / 60.0);
            assert!((race.alpha() - 0.5).abs() < 1e-3, "{hz:?}: alpha {}", race.alpha());
            assert!((race.view_lag() - 0.5 / 60.0).abs() < 1e-5);
            assert!((race.view_pose(1).pos - (start.pos + latest.pos) * 0.5).length() < 1e-3);
            race.set_view_lead(1.0);
            assert_eq!(race.view_pose(1).pos, start.pos, "{hz:?}: clamped to the step's start");
            race.step(1.0 / 60.0, Input::default());
            assert_eq!(race.alpha(), 1.0);
        }
    }
}

#[cfg(test)]
mod reset_tests {
    use super::{reset_due, reset_timers};

    const ALL: [bool; 4] = [true; 4];
    const NONE: [bool; 4] = [false; 4];

    /// 0x40d854: upside down against the world, reset after 2 s; the wheel timer runs alongside.
    #[test]
    fn flip_timer_resets_after_two_seconds() {
        let (mut w, mut f) = (0.0, 0.0);
        for _ in 0..8 {
            (w, f) = reset_timers(w, f, NONE, true, 0.25);
        }
        assert!(!reset_due(w, f), "2.0 s is not yet above the limit: {f}");
        (w, f) = reset_timers(w, f, NONE, true, 0.25);
        assert!(reset_due(w, f));
        // the flip timer holds when the flag drops; only 3 wheels down clear it
        let (w2, f2) = reset_timers(0.0, 1.5, NONE, false, 0.1);
        assert_eq!((w2, f2), (0.1, 1.5));
        assert_eq!(reset_timers(5.0, 1.5, [true, true, true, false], false, 0.1), (0.0, 0.0));
    }

    /// Two wheels: a side pair (FL+BL, FR+BR) holds the wheel timer, every other pair counts.
    #[test]
    fn wheel_pairs() {
        let pair = |a: usize, b: usize| {
            let mut w = NONE;
            (w[a], w[b]) = (true, true);
            reset_timers(1.0, 0.0, w, false, 0.25).0
        };
        assert_eq!(pair(0, 3), 1.0); // FL + BL
        assert_eq!(pair(1, 2), 1.0); // FR + BR
        assert_eq!(pair(0, 1), 1.25); // front
        assert_eq!(pair(2, 3), 1.25); // rear
        assert_eq!(pair(0, 2), 1.25); // diagonal
        assert_eq!(pair(1, 3), 1.25);
        assert_eq!(reset_timers(1.0, 0.0, [true, false, false, false], false, 0.25).0, 1.25);
        assert_eq!(reset_timers(1.0, 0.0, ALL, false, 0.25).0, 0.0);
        assert!(reset_due(8.01, 0.0) && !reset_due(8.0, 0.0));
    }

    /// The frame time counts at most 0.5 s.
    #[test]
    fn frame_time_capped() {
        assert_eq!(reset_timers(0.0, 0.0, NONE, true, 2.0), (0.5, 0.5));
    }
}

#[cfg(test)]
mod stuck_reset_tests {
    use super::*;

    /// #609: the scripted stop's pedals: the AI's well under the profile, the brake over it (never the 0.9 that locks the
    /// wheels, under 2 m/s never the 0.25 that reverses), a light brake to hold at the point, no handbrake (it slides).
    #[test]
    fn a_scripted_stop_follows_its_profile_without_locking_or_reversing() {
        // the profile: STOP_LAST_DECEL slowly, `decel` fast, continuous, and `stop_speed` inverts it
        assert!((stop_profile_distance(STOP_LAST_MS, 7.0) - STOP_LAST_MS * STOP_LAST_MS / 2.0 / STOP_LAST_DECEL).abs() < 1e-4);
        let top = stop_profile_distance(STOP_SOFT_MS, 7.0);
        assert!((stop_profile_distance(30.0, 7.0) - top - (900.0 - STOP_SOFT_MS * STOP_SOFT_MS) / 14.0).abs() < 1e-3);
        let mid = stop_profile_distance(6.0, 7.0);
        assert!(mid > stop_profile_distance(STOP_LAST_MS, 7.0) && mid < top);
        for v in [0.5f32, 1.9, 2.1, 6.0, 9.9, 10.1, 40.0] {
            assert!((stop_speed(stop_profile_distance(v, 7.0), 7.0) - v).abs() < 1e-3, "{v}");
        }
        assert_eq!(stop_speed(0.0, 7.0), 0.0);
        let ai = Input { throttle: 1.0, steer: 0.3, ..Default::default() };
        assert_eq!(stop_input(ai, 30.0, 500.0, 7.0).throttle, 1.0, "well under the profile the AI drives");
        let b = stop_input(ai, 60.0, 100.0, 7.0);
        assert!(b.throttle == 0.0 && b.brake == STOP_BRAKE_MAX && b.steer == 0.3 && !b.handbrake, "far over: hard, unlocked");
        let slow = stop_input(ai, 1.5, 0.05, 7.0);
        assert!(slow.brake <= STOP_SLOW_BRAKE_MAX && slow.throttle == 0.0, "slow: no reverse");
        let short = stop_input(ai, 0.0, 5.0, 7.0);
        assert!(short.throttle > 0.0 && short.throttle <= STOP_CREEP && short.brake == 0.0, "short of the point: creeps on");
        let held = stop_input(ai, 0.1, 0.5, 7.0);
        assert!(held.brake >= STOP_HOLD_BRAKE && held.brake <= STOP_SLOW_BRAKE_MAX && held.throttle == 0.0 && !held.handbrake);
        assert!(stop_input(ai, 3.0, -1.0, 7.0).throttle == 0.0, "past the point: no throttle");
        // distance round the lap's seam
        assert_eq!(stop_distance(4400.0, 20.0, 4415.0), 35.0);
        assert_eq!(stop_distance(20.0, 4400.0, 4415.0), 4380.0, "a lap short, not 35 m past");
        assert_eq!(stop_distance(4400.0, 4390.0, 4415.0), -10.0, "10 m past it");
    }

    /// #609: Titan alone on Olympos is brought to a smooth halt where its line crosses the sample's camera axis (-553.4,
    /// -1106.2) and stays there: no locked wheels and no slide on the way (the tyre squeal, smoke and skid marks), no jolt at
    /// the end, no reverse, no stuck reset (needs the install).
    #[test]
    fn a_scripted_stop_halts_a_car_smoothly_at_the_point_and_keeps_it_there() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../installed_game");
        if !root.exists() {
            return;
        }
        let mut race = Race::load(&root, 6, &[10], None, Some(3)).unwrap();
        let at = Vec3::new(-553.36, -30.6, -1106.18);
        race.set_stop(0, at, 5.5);
        let dt = 1.0 / 60.0;
        let mut t_stop = None;
        let (mut min_vz, mut last_v, mut slid, mut jolt) = (0.0f32, 0.0f32, 0, 0.0f32);
        for i in 0..60 * 150 {
            race.step(dt, Input::default());
            let car = &race.racers[0].car;
            let v = car.vel.z;
            min_vz = min_vz.min(v);
            let near = car.pos.distance(at) < 400.0;
            if near && t_stop.is_none() && (car.sliding || car.brake_locked) {
                slid += 1;
            }
            // the deceleration over the last metre per second of speed
            if near && v < 1.0 && t_stop.is_none() {
                jolt = jolt.max((last_v - v) / dt);
            }
            last_v = v;
            if t_stop.is_none() && race.started() && v.abs() < 0.05 && car.pos.distance(at) < 15.0 {
                t_stop = Some((i, car.pos));
            }
            if let Some((i0, p0)) = t_stop {
                if i > i0 + 60 * 15 {
                    assert!(car.pos.distance(p0) < 0.3, "still: moved {} m", car.pos.distance(p0));
                    break;
                }
            }
        }
        let (_, p0) = t_stop.expect("the car came to a stop");
        assert!(p0.with_y(0.0).distance(at.with_y(0.0)) < 1.0, "stopped at {p0}, {} m from the point", p0.with_y(0.0).distance(at.with_y(0.0)));
        assert!(min_vz > -0.2, "never reversed ({min_vz} m/s)");
        assert_eq!(slid, 0, "frames sliding or locked on the way in");
        assert!(jolt < 3.0, "the last metre per second slows at {jolt} m/s^2");
    }

    /// 0x40d937..0x40d982: disarm above 15 m/s, arm on reverse (both ifs), count the capped frame time.
    #[test]
    fn stuck_timer_arms_counts_and_disarms() {
        assert_eq!(stuck_timer(None, false, false, 0.1), None);
        assert_eq!(stuck_timer(None, false, true, 0.1), Some(0.1));
        // stays armed after the reverse ends, until the car is fast
        assert_eq!(stuck_timer(Some(1.0), false, false, 0.25), Some(1.25));
        assert_eq!(stuck_timer(Some(1.0), true, false, 0.25), None);
        // fast and reversing: the disarm and the arm are separate ifs
        assert_eq!(stuck_timer(Some(5.0), true, true, 0.25), Some(0.25));
        // the frame time is capped at 0.5 s
        assert_eq!(stuck_timer(Some(1.0), false, false, 3.0), Some(1.5));
    }

    /// 0x40d98c..0x40d9de: past 8 s the reset waits for the car to be more than 150 m from the camera.
    #[test]
    fn lost_timer_counts_until_the_car_gets_somewhere() {
        let t = lost_timer((f32::NAN, 0.0), 100.0, 0.1);
        assert_eq!(t, (100.0, 0.0), "the first frame sets the place");
        let t = lost_timer(t, 95.0, 0.5);
        assert_eq!(t, (100.0, 0.5), "backing up is no progress");
        let t = lost_timer(t, 105.0, 0.5);
        assert_eq!(t, (100.0, 1.0), "within the margin");
        assert_eq!(lost_timer(t, 111.0, 0.1), (111.0, 0.0), "past it: progress");
        assert_eq!(lost_timer((5000.0, 9.0), 50.0, 0.1), (50.0, 0.0), "a jump far back restarts");
    }

    #[test]
    fn stuck_reset_waits_while_near_the_camera() {
        assert!(!stuck_due(None, Some(500.0)));
        assert!(!stuck_due(Some(7.9), Some(500.0)));
        assert!(!stuck_due(Some(9.0), Some(100.0)));
        assert!(!stuck_due(Some(9.0), Some(150.0)));
        assert!(stuck_due(Some(9.0), Some(150.5)));
        assert!(stuck_due(Some(8.1), None));
    }
}

/// The #480 Phase 3 ports: start spread (#481), reset placement and rules (#482), radius and reverse (#483), finished
/// cars (#484).
#[cfg(test)]
mod coverage_gap_tests {
    use super::*;

    fn race(player: Option<usize>) -> Option<Race> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../installed_game");
        root.exists().then(|| Race::load(&root, 1, &[1, 4, 7], player, Some(3)).unwrap())
    }

    fn at_go(player: Option<usize>) -> Option<Race> {
        let mut race = race(player)?;
        while !race.started() {
            race.step(1.0 / 60.0, Input::default());
        }
        Some(race)
    }

    /// #483: the contact radius is the larger flat distance of hull corners FL and BR (0x47cce8).
    #[test]
    fn contact_radius_from_the_hull_corners() {
        let Some(race) = race(None) else { return };
        // car01: FL (-0.974, 2.027), BR (0.974, -2.057)
        let r = race.racers[0].car.p.radius();
        assert!((r - 2.2761).abs() < 1e-3, "{r}");
    }

    /// #481 / #483: right after GO the leading AI car runs at x1.25 and the last at x0.75 (forward gears and acc force,
    /// never reverse), easing to x1 at 7 s. Without catch-up nothing rescales after that, so the last factor stays.
    #[test]
    fn start_spread_by_race_position() {
        let Some(mut race) = at_go(None) else { return };
        race.ai_vector[10] = 0.0;
        race.step(1.0 / 60.0, Input::default());
        let order = race.standings();
        let ratio = |r: &Racer| r.car.p.acc_force / r.base_acc;
        let arg = 0.25 - race.clock_ms as f32 / 7000.0 * 0.25;
        let want = [1.0 + arg, 1.0, 1.0 - arg];
        for (place, &slot) in order.iter().enumerate() {
            let r = &race.racers[slot];
            assert!((ratio(r) - want[place]).abs() < 1e-4, "place {place}: {} want {}", ratio(r), want[place]);
            assert_eq!(r.car.p.gear_top[0], r.base_gear_top[0], "reverse is never scaled");
            assert!((r.car.p.gear_top[1] / r.base_gear_top[1] - ratio(r)).abs() < 1e-4);
        }
        while race.clock_ms < 7100.0 {
            race.step(1.0 / 60.0, Input::default());
        }
        for r in &race.racers {
            assert!((ratio(r) - 1.0).abs() < 1e-3, "{}", ratio(r));
        }
        // the dev hook leaves the cars alone
        let mut off = self::race(None).unwrap();
        off.ai_vector[10] = 0.0;
        off.start_spread = false;
        while !off.started() {
            off.step(1.0 / 60.0, Input::default());
        }
        off.step(1.0 / 60.0, Input::default());
        assert!(off.racers.iter().all(|r| r.car.p.acc_force == r.base_acc));
    }

    /// #483: the AI power scale (rubber band and start spread) leaves reverse alone; the tuning paths keep it unscaled.
    #[test]
    fn power_scale_keeps_reverse() {
        let Some(mut race) = race(None) else { return };
        let r = &mut race.racers[1];
        r.scale_power(1.2);
        assert_eq!(r.car.p.gear_top[0], r.base_gear_top[0]);
        assert!((r.car.p.gear_top[1] - r.base_gear_top[1] * 1.2).abs() < 1e-3);
        let before = r.car.p.clone();
        r.car.p.gear_top[0] += 1.0;
        r.rebase(&before);
        assert_eq!(r.base_gear_top[0], before.gear_top[0] + 1.0, "an edited reverse is taken as is");
        let tuned = r.tuned();
        r.set_tuned(&tuned);
        assert_eq!(r.car.p.gear_top[0], tuned.gear_top[0]);
    }

    /// #482: a reset puts the model origin on the nearest centreline point, looking along the line with its slope,
    /// at rest, the bump phase at 0.
    #[test]
    fn respawn_on_the_nearest_centreline_point() {
        let Some(mut race) = at_go(Some(0)) else { return };
        let (p, dir) = race.line.at(900.0);
        let side = Vec3::new(dir.z, 0.0, -dir.x).normalize() * 6.0;
        let r = &mut race.racers[0];
        r.car.place(p + side, -dir);
        r.car.set_bump_phase(3.0);
        r.car.vel = Vec3::new(1.0, 2.0, 30.0);
        race.respawn(0);
        let car = &race.racers[0].car;
        assert!(car.model_pos().distance(p) < 0.1, "{} from {p}", car.model_pos());
        assert!(car.rot.z_axis.dot(dir) > 0.999, "along the line, pitched with it: {} vs {dir}", car.rot.z_axis);
        assert!(car.rot.x_axis.y.abs() < 1e-6, "not rolled");
        assert_eq!((car.vel, car.ang, car.bump_phase()), (Vec3::ZERO, Vec3::ZERO, 0.0));
    }

    /// #554: a resumed car stands on the line nearest its last sample, at rest, on the server's lap, with a respawn
    /// counter past the sample's.
    #[test]
    fn a_resumed_car_stands_where_it_was_last_seen() {
        let Some(mut race) = at_go(Some(0)) else { return };
        race.set_net_clock(95_000.0);
        let (p, dir) = race.line.at(1500.0);
        let side = Vec3::new(dir.z, 0.0, -dir.x).normalize() * 4.0;
        let r = crate::race::Resume { lap: 2, keys: 3, lap_start_ms: 70_000, last_lap_ms: None, best_lap_ms: Some(70_000) };
        race.resume_net(0, p + side, 7, &r);
        let me = &race.racers[0];
        assert!(me.car.model_pos().distance(p) < 1.0, "{} from {p}", me.car.model_pos());
        assert_eq!((me.car.vel, me.respawns), (Vec3::ZERO, 8));
        assert_eq!((me.progress.lap, me.progress.lap_start_ms, me.progress.best_lap_ms), (2, 70_000, Some(70_000)));
        assert!(me.progress.keys() >= 3, "{}", me.progress.debug());
        // it races on from there
        race.step(1.0 / 60.0, Input { throttle: 1.0, ..Input::default() });
        assert_eq!(race.racers[0].progress.lap, 2);
    }

    /// #482: a fall below -100 resets at once, even before GO.
    #[test]
    fn a_fall_resets_at_once() {
        let Some(mut race) = race(Some(0)) else { return };
        let p = race.racers[1].car.pos;
        race.racers[1].car.place(Vec3::new(p.x, -150.0, p.z), Vec3::Z);
        race.step(1.0 / 60.0, Input::default());
        let m = race.racers[1].car.model_pos();
        assert!(m.y > -100.0 && race.line.at(race.line.nearest(m)).0.distance(m) < 0.01, "{m}");
    }

    /// #482: the timers reset a car only while racing and not after it finished; a fall always does.
    #[test]
    fn reset_rules() {
        let Some(mut race) = at_go(Some(0)) else { return };
        let r = &mut race.racers[1];
        r.airborne_s = RESET_AFTER.get() + 1.0;
        assert!(reset_now(r, true));
        assert!(!reset_now(r, false), "not before GO");
        r.progress.finished_ms = Some(1000);
        assert!(!reset_now(r, true), "not a finished car");
        r.car.pos.y = -120.0;
        assert!(reset_now(r, true), "a fall always");
        r.progress.eliminated_ms = Some(1000);
        assert!(!reset_now(r, true), "not a knocked-out car");
    }

    /// #484: a finished car's pedals by the sign of its z; an AI car steers the track's AIGoalWheel.
    #[test]
    fn finished_car_override() {
        let Some(mut race) = race(Some(0)) else { return };
        assert_eq!(race.goal_wheel, 0.05, "RedRock");
        let base = Input { throttle: 1.0, brake: 0.0, steer: -0.7, handbrake: true, shift_up: true, ..Input::default() };
        let car = &mut race.racers[1].car;
        car.place(Vec3::new(0.0, 10.0, -5.0), Vec3::Z);
        let i = finished_input(base, car, true, 0.4);
        assert_eq!((i.throttle, i.brake, i.steer, i.handbrake, i.shift_up), (0.05, 0.0, 0.4, false, false));
        car.place(Vec3::new(0.0, 10.0, 5.0), Vec3::Z);
        let i = finished_input(base, car, false, 0.4);
        assert_eq!((i.throttle, i.brake, i.steer, i.handbrake, i.shift_up), (0.0, 0.1, -0.7, true, true), "the driver keeps steering");
    }
}

#[cfg(test)]
mod net_tests {
    use super::*;

    /// NolbyHills, the local car in slot 0, a network car in slot 1.
    fn net_race() -> Option<Race> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../installed_game");
        root.exists().then(|| Race::load_net(&root, 2, &[1, 4], 0, Some(3), None).unwrap())
    }

    #[test]
    fn load_net_makes_network_slots() {
        let Some(race) = net_race() else { return };
        assert!(race.is_net() && race.solid_remote);
        let (me, other) = (&race.racers[0], &race.racers[1]);
        assert!(me.human && !me.remote && me.net.is_none() && !me.car.ai_driver);
        assert!(!other.human && other.remote && other.net.is_some(), "slot 1 is a network car");
        assert!(!other.car.ai_driver, "a player's car: the human hull with the roof points");
    }

    #[test]
    fn net_clock_round_trips() {
        let Some(mut race) = net_race() else { return };
        assert_eq!(race.net_clock_ms(), -f64::from(COUNTDOWN) * 1000.0);
        race.set_net_clock(-5000.0);
        assert!(!race.started() && (race.net_clock_ms() + 5000.0).abs() < 1e-3);
        race.set_net_clock(-60_000.0);
        assert_eq!(race.countdown, COUNTDOWN, "at most the whole pre-race");
        race.set_net_clock(1234.5);
        assert!(race.started() && race.net_clock_ms() == 1234.5);
    }

    /// How far the local car moves along its x axis in 5 ticks after GO with the network car overlapping it 1.2 m to
    /// its right, the proxy ghosted or not, in a weekly run (#578: `solid_remote` off) or not.
    fn pushed(ghost: bool, run: bool) -> Option<f32> {
        let mut race = net_race()?;
        race.solid_remote = !run;
        race.set_fixed_tick(Some(60.0));
        while !race.started() {
            race.step(1.0 / 60.0, Input::default());
        }
        let (start, rot) = (race.racers[0].car.pos, race.racers[0].car.rot);
        race.racers[1].car = race.racers[0].car.clone();
        race.racers[1].car.pos += rot.x_axis * 1.2;
        race.racers[1].net.as_mut().unwrap().ghost = ghost;
        for _ in 0..5 {
            // the owner holds its car there
            let mut s = race.net_sample(1);
            s.state.pos = (start + rot.x_axis * 1.2 + rot.y_axis * race.racers[1].car.p.ride_height()).to_array();
            (s.vel, s.ang) = (Vec3::ZERO, Vec3::ZERO);
            race.push_net_sample(1, s);
            race.step(1.0 / 60.0, Input::default());
        }
        Some((race.racers[0].car.pos - start).dot(rot.x_axis))
    }

    #[test]
    fn a_network_car_pushes_the_local_car_unless_ghosted() {
        let (Some(solid), Some(ghost), Some(run)) = (pushed(false, false), pushed(true, false), pushed(false, true)) else { return };
        assert!(solid < -0.05, "pushed away from the proxy: {solid}");
        assert!(ghost.abs() < 0.01, "a ghost passes through: {ghost}");
        assert!(run.abs() < 0.01, "in a weekly run every network car passes through: {run}");
        let Some(mut race) = net_race() else { return };
        race.solid_remote = false;
        for _ in 0..30 {
            race.step(1.0 / 60.0, Input::default());
        }
        assert_eq!(race.car_contacts, 0);
    }

    /// #578: a network car's new driver (a weekly run's seat changed hands) is shown at its first sample, not blended
    /// from where the old driver's car was; the horn count carries on and the old car's effects stop.
    #[test]
    fn reset_net_shows_the_new_driver_as_is() {
        let Some(mut race) = net_race() else { return };
        race.set_fixed_tick(Some(60.0));
        while !race.started() {
            race.step(1.0 / 60.0, Input::default());
        }
        let (start, rot, ride) = (race.racers[1].car.pos, race.racers[1].car.rot, race.racers[1].car.p.ride_height());
        let sample = |race: &Race, at: Vec3, horn: bool| {
            let mut s = race.net_sample(1);
            s.state.pos = (at + rot.y_axis * ride).to_array();
            (s.vel, s.ang) = (Vec3::ZERO, Vec3::ZERO);
            s.state.flags = if horn { 2 } else { 0 };
            s
        };
        for horn in [false, true] {
            let s = sample(&race, start, horn);
            race.push_net_sample(1, s);
            race.step(1.0 / 60.0, Input::default());
        }
        assert_eq!(race.racers[1].net.as_ref().unwrap().honks, 1);
        race.racers[1].car.tyre_effect = [Some((1, 1.0)), None];
        // the new driver is 3 m to the side: within `SNAP_M`, so without the reset it would be blended in
        let to = start + rot.x_axis * 3.0;
        race.reset_net(1);
        assert_eq!(race.racers[1].car.tyre_effect, [None; 2]);
        let s = sample(&race, to, false);
        race.push_net_sample(1, s);
        race.step(1.0 / 60.0, Input::default());
        let at = race.racers[1].car.pos;
        assert!(at.distance(to) < 0.05, "at the new driver's sample: {at} vs {to}");
        assert_eq!(race.racers[1].net.as_ref().unwrap().honks, 1, "the horn count carries on");
    }

    /// `Car::ground_mats` finds what the car step found under the wheels (#560, the grass trail of a network car).
    #[test]
    fn ground_mats_match_the_car_step() {
        let Some(mut race) = net_race() else { return };
        for _ in 0..30 {
            race.step(1.0 / 60.0, Input::default());
        }
        let car = &race.racers[0].car;
        assert!(car.wheel_mat.iter().all(Option::is_some), "on the grid, all four wheels down");
        assert_eq!(car.ground_mats(&race.world), car.wheel_mat);
    }

    /// How far a NeoCity cone moves when a network car is driven through it by its owner, with `remote_props` on or off.
    fn cone_moved(remote_props: bool) -> Option<f32> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../installed_game");
        if !root.exists() {
            return None;
        }
        let mut race = Race::load_net(&root, 3, &[1, 4], 0, Some(3), None).unwrap();
        race.remote_props = remote_props;
        race.set_fixed_tick(Some(60.0));
        while !race.started() {
            race.step(1.0 / 60.0, Input::default());
        }
        let k = race.props.props.iter().position(|p| matches!(p.kind, crate::props::Kind::Body { .. })).expect("a cone");
        let at = race.props.props[k].pose.pos;
        let rot = race.racers[1].car.rot;
        let ride = race.racers[1].car.p.ride_height();
        for n in 0..20 {
            // the owner drives through the cone at 20 m/s along its car's forward axis
            let mut s = race.net_sample(1);
            s.state.pos = (at + rot.z_axis * (n as f32 * 20.0 / 60.0 - 2.0) + rot.y_axis * ride).to_array();
            (s.vel, s.ang) = (rot.z_axis * 20.0, Vec3::ZERO);
            race.push_net_sample(1, s);
            race.step(1.0 / 60.0, Input::default());
        }
        Some(race.props.props[k].pose.pos.distance(at))
    }

    /// A network car driven by its owner through a NeoCity cone knocks it over here too (#560); not in a weekly run,
    /// whose other cars are ghosts (#578).
    #[test]
    fn a_network_car_knocks_a_prop() {
        let (Some(knocked), Some(ghost)) = (cone_moved(true), cone_moved(false)) else { return };
        assert!(knocked > 0.1, "the cone did not move: {knocked}");
        assert!(ghost < 1e-4, "a weekly run's ghost moved the cone: {ghost}");
    }

    #[test]
    fn owner_progress_wins() {
        let Some(mut race) = net_race() else { return };
        let p = &mut race.racers[1].progress;
        p.follow_owner(2, 3, None);
        assert_eq!((p.lap, p.keys()), (2, 3), "the owner ahead: taken");
        p.follow_owner(2, 2, None);
        assert_eq!((p.lap, p.keys()), (2, 3), "ours one key ahead: kept");
        p.follow_owner(1, 3, None);
        assert_eq!((p.lap, p.keys()), (1, 3), "ours far ahead: set back");
        p.follow_owner(3, 1, Some(90_000));
        assert_eq!(p.finished_ms, Some(90_000), "the finish is the owner's");
    }
}
