//! motorview — viewer and driving test for Motorhead tracks and cars (user-supplied install).
//!
//!   motorview <installed_game> [--track N (default 2)] [--car NN] [--free]
//!   motorview <installed_game> --shot out.png [--view chase|side|near|hood|quarter|top] [--sim-seconds S] [--size WxH]
//!   motorview <installed_game> --cine FILE.cine --render out.mp4 [--from S --to S] [--fps N] [--size WxH] [--codec h264|hevc|nvenc|png|edit] [--no-audio]
//!   motorview <installed_game> --cine FILE.cine --shot out.png --at-time S   (cine.rs: planned camera sequences, re-notes/20-cine.md)
//!   motorview <installed_game> ... --view-distance PERCENT   (30..400: the game's view-distance option for --shot, --cine and the window; the track's far plane, not unlimited)
//!   motorview <installed_game> --export-body N out.obj [--cars-dir DIR]   (car N's generated Remaster body for Blender, procgen/bodyobj.rs)
//!   motorview <installed_game> --cine FILE.cine --export-tv   (write the sequence's static cameras as TV camera stations, remaster/tv/trackNN.mot, #424)
//!   motorview <installed_game> --cine FILE.cine --cine-edit [--shot out.png [--at-time S] [--cine-preview air|selected] [--cine-sel N] [--cine-gizmo move|rotate] --menu cine --tune cine]   (the Cine editor, cine_edit.rs)
//!
//! Race (default): you start at the back of an 8-car grid against bots.
//! Up/W throttle, Down/S brake/reverse, Left/A Right/D steer, R respawn, Backspace restart race.
//! Free camera (Tab toggles): WASD move, Q/E down/up, Shift fast, Shift+wheel speed, arrows or right-drag look.
//! Free camera grabs the mouse (mouse look); Esc releases it, left click grabs it again.
//! The race is paused in free camera; Space runs it.
//! Both: 1-8 track, C next car, L racing line, V camera, B look back, F fog, H shadows, M car shading, G halos, [ ] brightness,
//! F9 Classic/Remaster graphics, K Enhanced car paint, J dynamic lights, Ctrl+F flashlight (a torch cone at the camera, Classic and Remaster),
//! U MSAA and O colour grade (Remaster),
//! F3 debug overlay (FPS, camera, crosshair target), F4 wire style (lines, solid, check; Shift+F4 back), Esc exit (asks first).
//! Menu bar along the top (\ hides it): every option by topic, with its key. F1: command search (#436, `command.rs`).
//! The F3 card has a copy button: its values as Markdown to the clipboard.
//! Debug (see `BINDS`): Space pause, . single step, - / = time scale, N focus car, I inspect target,
//! F6 sim panel, F7 car gizmos, F8 track gizmos, F2 collision faces, F12 screenshot
//! (`screenshots/motorview-NNNN.png` under the working directory).
//! Render debug: F10 shading view (normals, UV checker, texture, lighting, depth), Shift+F1 pass
//! panel (then 1-9 hide passes, 0 unlimited view distance; off when the game's settings.cfg is read, see below), Z bounding
//! volumes, X light ranges. Data: T browser (textures, scene objects, cars; PgUp/PgDn,
//! Home/End, Enter jumps to the next object), I pins the target's full data (texture preview).
//! ` (or F11) tuning window (egui): car parameters, camera offsets, render options, debug layers.
//! Ctrl+E world-fill editor (re-notes/12-world-fill.md 12.5): Ctrl / Ctrl+Shift keys, F1 (or Help > Shortcuts) finds them.

use glam::Vec3;
use motor_sim::replay::{Header, Recording};
use motor_sim::{AiRow, AiStyle, Difficulty, Input, Pedals, Rules, SteerKeys};
use crate::debug::{self, ColCache, Gizmos, Layers, TrackCache};
use crate::drive::{self, CamMode, FrameParts, PoseCam, Session};
use crate::ghost::{self, Follow, Sync as GhostSync, ViewerGhost};
use crate::inspect::{self, Browser, Catalog, Passes, Tab};
use crate::pick::{Hit, Picker, Target};
use crate::wire::WireStyle;
use crate::render::{CarDetail, CarShading, Camera, DebugShade, DebugView, Frame, Gpu, GrassLevel, RemasterView, RenderAa, RenderMode, SceneFrost, View, far_distance};
use crate::scene::TEX;
use crate::timeline::Timeline;
use crate::tune::TIME_SCALES;
use crate::ui::{Assets, Rect};
use overlay::{Ask, AskKind, Line, OverlayText, Row, Telem, Val};
use crate::palette;
use crate::cine_edit::{self, CineEdit, Preview, Req};
use crate::world_edit::{self, Cmd, GroundMode, Kind, MeshCmd, MeshMode, WorldEdit};
use crate::fill_gizmo;
use crate::glass_ui;
use crate::gui::Gui;
use crate::tune::{self, Page, Targets, Tune};
use crate::tune_changes::{self, Change, Snap};
use ribbon::{Pick, RTab, Ribbon, RibbonState};
use crate::{device, instance, png, scene};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::event::{DeviceEvent, DeviceId, ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{CursorGrabMode, Window, WindowId};

mod command;
mod overlay;
mod ribbon;
mod status;
mod transport;
mod workspace;

const USAGE: &str = "usage: motorview [installed_game] [--track N] [--car NN] [--free [--drive-free]] [--difficulty easy|medium|hard|beginner] [--ai-style classic|rivals] [--weather dry|light|rain [--lightning T[,cloud]]] [--hover] \
                     [--shot out.png [--view chase|side|near|hood|quarter|top] [--cam chase|far|incar|bumper] [--sim-seconds S [--seek S]] [--emblem P[@S]] [--car-grime WET,DIRT] [--car-air KMH] [--car-accel X,Z] [--cam-wet P] [--sim-toast running|paused] [--replay FILE.mhr] [--size WxH] [--eye X,Y,Z --at X,Y,Z] [--cam-pose X,Y,Z,M0..M8[,ZOOM]] [--lineup N,N,..] [--car-states FILE] [--world-colours FILE.wcol] [--overlay] [--wireframe [lines|solid|check]] [--backdrop R,G,B] [--sky-lines N] [--sky-stretch] [--sky classic|hdri|dynamic] [--sky-time S] [--sun AZ,EL] [--night DEG] [--time H[:MM]|own|dawn|noon|dusk|night [--day-minutes M]] [--cloud-quality low|medium|high] [--confirm-exit [unsaved|changes|both]] [--confirm-switch track|car] [--confirm-cine close|new|open|exit] [--confirm-world] [--solid-ui] [--debug car,all,track,col,bounds,lights,probes,ai,carwater,roadwater,emitters] [--ai-debug] [--debug-view normals|uv|texture|lighting|depth|lampshadow|shares|sunshare|lampshare|smooth|tint|pools|night|cascades|gate|lift|unshaded|rt-match|rt-dist|rt-inst|sun-mask|sun-vis|sun-vis-raw|sun-blur|rain-veil|rain-open|rt-glare|rt-emissive] [--no-rt] [--hide world,sky,props,bodies,wheels,sprites,skids,shadows,blades,shafts,sunbeams,halos,wet,rain,spray] [--net-scene] [--racing-line] [--limited-distance|--unlimited-distance|--view-distance PERCENT] [--flashlight] [--car-sheet sheet.png] [--ortho-views DIR [--ortho-scale PX_PER_M] [--ortho-frame M] [--ortho-sides front,rear,..]] [--env-cube cube.png] [--paint R,G,B/R,G,B/R,G,B [--car-finish gloss|metallic|pearl[,F,F]]] [--swap-mesh] [--no-settings] [--cars-dir DIR] [--classic] [--inspect] [--ghost FILE.ghl|.mhr [--ghost-sync lap|loop] [--ghost-window] [--ghost-follow ghost|SLOT] [--ghost-shot out.png [--ghost-cam chase|far|incar|bumper|tv]]] [--tune [car|camera|fog|sky|lamps|carlights|world|ghost|cine|sim]] [--menu [view|sim|render|remaster|debug|world|ghost|cine|help] [--ribbon-flyout GROUP] [--ribbon-pick car|track|NAME]] [--tune-search TEXT] [--command [TEXT]] [--tune-set KEY=VALUE,... (mass, acc-force, gear-2-top, centre-of-mass-y, chase-eye-y, max-lag, gravity)] [--changes] [--wgsl NAME=VALUE] [--const NAME=VALUE]... [--browse textures|props|cars[:N]] [--panel] [--focus N] [--dump] [--car-shading flat|gouraud|reflection|glenz] [--car-detail low|medium|high] [--remaster [--no-enhanced-paint] [--no-dynamic-lights] [--no-msaa] [--no-hdr] [--grass off|short|full|ultra] [--grass-range P] [--car-lod-distance P] [--fog-strength P] [--god-rays P] [--sun-beams P] [--fog-tune key=value,...] [--shadows classic|real] [--skids off|on|detailed] [--water on|off] [--car-water simple|full] [--rain-detail simple|full] [--trees on|off] [--water-reflect sky|scene] [--glass off|reflective|ssr] [--rt-reflections on|off] [--rt-shadows on|off] [--rt-sun-shadows on|off] [--rt-lamp-shadows on|off] [--rt-fog-beams on|off] [--rt-ao on|off] [--rt-glare on|off] [--rt-car-glare on|off] [--rt-emissive on|off] [--rt-softness PCT] [--rt-refl-distance M] [--rt-ao-reach M] [--local-light on|off [--local-tune OCCLUSION,BOUNCE]] [--texture-pack on|off] [--colour-grade] [--brake-preview 0..1]]] \
                     [--cine FILE.cine [--export-tv | --render out.mp4 [--from S] [--to S] [--fps N] [--codec h264|hevc|nvenc|png|edit] [--no-audio] | --shot out.png --at-time S | --cine-edit [--shot out.png [--at-time S] [--cine-preview air|selected] [--cine-sel N] [--cine-gizmo move|rotate]]] [--size WxH] [--classic|--remaster ...]] \
                     [--fill-auto [--seed S] [--force]] [--probes-stats [--track N|all]] [--bake-shelter [--track N|all]] [--export-body N OUT.obj [--cars-dir DIR]] [--export-blueprint N OUT.glb [--cars-dir DIR]] [--check-model N [--cars-dir DIR]] [--car-source imported|generated|original] [--world-edit [--world-gizmo move|rotate[:N]] [--world-holes off|on] [--world-select N|none [--world-mesh vertex|edge|face] [--world-knife LIST]] [--world-strip \"X0 Z0 X1 Z1 W\"] [--paused] [--world-tool KIND|ground-edge] [--world-stamp N] [--world-water N] [--world-grass N] [--world-glass N] [--world-capture X Z] [--world-hide X Z] [--world-cover X Z auto|covered|open auto|on|off]]";

struct Args {
    root: PathBuf,
    /// `--fog-tune key=value,...` over the track's own fog (applied once the track is known)
    fog_tune: Option<String>,
    /// REMASTER `--sun AZ,EL` (#635): the Dynamic sky's sun placed by hand, over the track's recipe
    sun: Option<[f32; 2]>,
    /// REMASTER `--night DEG` (#444 phase 5): the Dynamic sky's sun placed DEG degrees under the horizon (the track's night)
    night: Option<f32>,
    /// REMASTER `--time H[:MM]|own|dawn|noon|dusk|night` (#444 phases 7, 8): the Dynamic sky's time of day (the sun on the track's day arc)
    time: Option<crate::render::TimeOfDay>,
    /// --day-minutes M (#444 phase 7 stage B): a whole day takes M real minutes of the race's clock (with --time, else from
    /// the track's own hour)
    day_minutes: Option<f32>,
    track: u32,
    car: u32,
    free: bool,
    /// start with hand driving on in the free camera (`Act::DriveFree`)
    drive_free: bool,
    shot: Option<PathBuf>,
    /// the focus car from four sides in one image (2 x 2 tiles of `size`), for a body recipe check
    car_sheet: Option<PathBuf>,
    /// #513 `--ortho-views DIR`: the focus car alone, orthographic from six sides, into DIR (`ortho_views`)
    ortho_views: Option<PathBuf>,
    /// `--ortho-scale`: pixels per metre of the ortho views
    ortho_scale: f32,
    /// `--ortho-frame`: the side of the ortho views' square frame, metres
    ortho_frame: f32,
    /// `--ortho-sides`: the ortho views to render (empty = all six); one process per few views keeps 8K frames inside the video memory
    ortho_sides: Vec<String>,
    /// `--sim-seconds` was given (the ortho views settle the car `ORTHO_SETTLE` seconds otherwise)
    sim_set: bool,
    /// DEBUG the Enhanced paint's env cube after the shot, six faces as a vertical strip (#196)
    env_cube: Option<PathBuf>,
    /// CustomCarColours CarColour1..3 for the followed car (shots); Swap mesh on from the start
    paint: Option<[[u8; 3]; 3]>,
    /// REMASTER --car-finish (#136, #351): the finish of each zone of every repainted car (--paint, Properties > Car > Paint)
    car_finish: [scene::Finish; 3],
    swap_mesh: bool,
    view: String,
    /// REMASTER body recipes read from here instead of the install's `remaster/cars` (#183)
    cars_dir: Option<PathBuf>,
    cam: CamMode,
    sim_seconds: f32,
    /// DEBUG (#719): `--emblem P[@S]`, the podium emblem of place P (1..3) shown S seconds after a pretend finish
    emblem: Option<(usize, f32)>,
    /// REMASTER rain (#201 phase 5): `--car-grime WET,DIRT`, every car's wet paint and mud forced
    car_grime: Option<[f32; 2]>,
    /// REMASTER rain (#770): `--car-air KMH`, every car meets the rain as if it drove this fast (the beads' turnover)
    car_air: Option<f32>,
    /// REMASTER rain (#770 phase 3): `--car-accel X,Z`, every car's acceleration as this for the running drops (m/s^2, game axes)
    car_accel: Option<glam::Vec3>,
    /// REMASTER rain (#201 phase 6): `--cam-wet P`, the camera lens's wetness forced (0..1)
    cam_wet: Option<f32>,
    /// #201 phase 7 `--lightning T[,cloud]`: one extra lightning strike at race time T, straight ahead (a wet race; #810:
    /// `cloud` = sheet lightning)
    lightning: Option<crate::lightning::Force>,
    /// shot: draw the sim-state toast at age 0 (`--sim-toast running|paused`)
    sim_toast: Option<bool>,
    /// `--seek S`: after `--sim-seconds`, jump back to timeline second S (#60)
    seek: Option<f32>,
    /// `--replay FILE`: a recorded run (`.mhr`) opened instead of a fresh race (#60 phase 2)
    replay: Option<PathBuf>,
    size: (u32, u32),
    difficulty: Difficulty,
    /// #577: how the AI cars drive (`--ai-style`)
    ai_style: AiStyle,
    /// #201: the race's weather (`--weather`): wet grip and the Remaster rain look
    weather: motor_sim::Weather,
    /// #712: the game's greatscott cheat (`--hover`): every car hovers, wheels folded
    hover: bool,
    /// shot camera eye and target, game coordinates
    eye: Option<Vec3>,
    at: Option<Vec3>,
    /// `--cam-pose X,Y,Z,M0..M8[,ZOOM]`: shot camera from the original's camera block (#275): eye, the 3x3 rows
    /// (right, up, forward) and the zoom, game coordinates; wins over `--eye/--at`
    cam_pose: Option<(Vec3, glam::Mat3, f32)>,
    /// `--lineup N,N,..`: the car of each grid slot of a shot's race (#275), else `drive::lineup(car)`
    lineup: Option<Vec<u32>>,
    /// `--car-states FILE`: per slot the original's pose, set after the shot's sim seconds (#275)
    car_states: Option<PathBuf>,
    /// DEBUG `--world-colours FILE`: the world drawn with the corner colours of a set from
    /// `examples/lightsplit.rs` (#444 phase 1; `lightsplit::apply`)
    world_colours: Option<PathBuf>,
    /// shot: debug overlay and crosshair, wireframe, exit requester
    overlay: bool,
    wireframe: WireStyle,
    /// DEBUG: a solid colour in place of the sky (`--backdrop R,G,B`)
    backdrop: Option<[u8; 3]>,
    /// DEBUG, Classic (#448 previews): `--sky-lines N`, `--sky-stretch`
    sky_lines: f32,
    sky_stretch: bool,
    confirm_exit: bool,
    /// shot: the exit requester as with unsaved World Editor edits
    confirm_unsaved: bool,
    /// shot: the requester lists the tuning changes (`--confirm-exit changes`, #434)
    confirm_changes: bool,
    /// shot: the requester of a track / car switch (`--confirm-switch track|car`)
    confirm_switch: Option<bool>,
    /// shot: the requester of a Cine sequence with unsaved edits (`--confirm-cine close|new|open|exit`, #438)
    confirm_cine: Option<String>,
    /// shot: the requester of closing the World Editor with unsaved edits (`--confirm-world`, #473)
    confirm_world: bool,
    /// shot: tuning edits of the followed car / the camera (`--tune-set KEY=VALUE,...`, `Snap::set_slug`, #434)
    tune_set: Vec<(String, f32)>,
    /// shot: the status bar's Changes card open (`--changes`)
    changes: bool,
    /// Solid panels: opaque glass, no scene frost (`--solid-ui`, #395)
    solid_ui: bool,
    /// shot: debug gizmo layers, sim panel, followed car, print the sim panels
    layers: Layers,
    panel: bool,
    focus: Option<usize>,
    dump: bool,
    /// REMASTER ray tracing (#625): may the device be asked for it (settings.cfg `RayTracing`; `--no-rt` clears it)
    rt: bool,
    car_shading: CarShading,
    car_detail: CarDetail,
    mode: RenderMode,
    remaster: RemasterView,
    /// the graphics options the rest of `view()` comes from: the game's settings.cfg, else the defaults below
    base: View,
    /// shot: render debug view, hidden passes, the track's own far plane, pinned target, browser
    shade: DebugShade,
    hide: Passes,
    /// `--net-scene` (#706): the scene objects a network race leaves out are dropped too (`Props::drop_for_net`)
    net_scene: bool,
    /// `--racing-line`: the red AI racing line on the road in a shot (off like the window's L key; #194)
    racing_line: bool,
    limited: bool,
    /// `--flashlight`: the torch cone at the camera is on
    flashlight: bool,
    inspect: bool,
    browse: Option<(Tab, usize)>,
    /// shot: the Properties pane open on this page (`--tune [PAGE]`)
    tune: Option<Page>,
    /// shot: the ribbon on this tab (`--menu [TAB]`)
    menu: Option<RTab>,
    /// shot: the Properties dock's search text (`--tune-search mass`)
    tune_search: Option<String>,
    /// shot: the command search open on this text (`--command fog`, #436; the toolbar too)
    command: Option<String>,
    /// shot: `--wgsl NAME=VALUE` shader values set after a first frame, then the shaders rebuilt (#398)
    wgsl: Vec<(String, String)>,
    /// shot: the flyout of this shelf group open (`--ribbon-flyout HDR`, with `--menu TAB`)
    ribbon_flyout: Option<String>,
    /// shot: a dropdown held open (`--ribbon-pick car|track`, or a toolbar choice of 5 or more options by name, with `--menu`)
    ribbon_pick: Option<Pick>,
    /// `--world-edit` (`--fill-edit`): the World Editor open in the shot (forces Remaster, 400 % distance)
    world_edit: bool,
    /// `--fill-gizmo move|rotate[:N]`: the transform gizmo on piece N (default 0) in the shot
    fill_gizmo: Option<(fill_gizmo::Mode, usize)>,
    /// `--world-tool KIND`: a place tool armed in the shot (`ground`, `block`, `plant` ...)
    world_tool: Option<Kind>,
    /// `--world-tool lamp-row`: the lamp tool armed in Row mode (#673 phase 2)
    world_lamp_row: bool,
    /// `--world-tool lamp-light` (#687): the lamp tool with its LIGHT popup held open
    world_lamp_light: bool,
    /// `--world-capture X Z`: "New stamp" clicked on the topmost world triangle over game point (X, Z), fitted round its
    /// building (#475)
    world_capture: Option<(f32, f32)>,
    /// `--world-hide X Z` (#687 phase 2): the Hide tool clicked on the topmost world triangle over game point (X, Z)
    world_hide: Option<(f32, f32)>,
    /// `--world-cover X Z RAIN SHADE` (#649): a cover box on the topmost world triangle over game point (X, Z)
    world_cover: Option<(f32, f32, crate::procgen::fill::CoverRain, crate::procgen::fill::CoverShade)>,
    /// `--world-stamp N`: stamp N of the fill selected in the shot (its box, gizmo and cut triangles, #466)
    world_stamp: Option<usize>,
    /// `--world-water N` / `--world-grass N` (#476): water body N / grass body N of the fill selected in the shot (their rows)
    world_water: Option<usize>,
    world_grass: Option<usize>,
    /// `--world-tab NAME` (#793): motorworld's Properties shows this fill tab (default: the selection's)
    world_tab: Option<crate::world_edit::WorldTab>,
    /// `--world-glass N` (#626 phase 2): glass style N of the fill selected in the shot (the Glass card, its outline)
    world_glass: Option<usize>,
    /// `--world-holes off|on` (#474): the hole finder in the shot (default on; the interactive editor opens with it off)
    world_holes: bool,
    /// `--world-select N|none` (#474): the selected piece in the shot (absent: piece 0, or the `--world-gizmo` piece)
    world_select: Option<Option<usize>>,
    /// `--world-mesh vertex|edge|face` (#791): the selected ground in Edit Mesh in that mode, its first element selected
    world_mesh: Option<MeshMode>,
    /// `--world-knife LIST` (#791 phase 3): knife clicks on the ground in Edit Mesh (`WorldEdit::mesh_knife_text`), a last
    /// `cut` makes the cut
    world_knife: Option<String>,
    /// `--world-strip "X0 Z0 X1 Z1 W"` (#791 phase 4): a From-edge strip between the world-edge points nearest (X0, Z0)
    /// and (X1, Z1), game space, W metres wide, made and opened in Edit Mesh
    world_strip: Option<(Vec3, Vec3, f32)>,
    /// `--world-tool ground-edge`: the Ground tool armed in From edge mode
    world_ground_edge: bool,
    /// `--paused` (#474): the sim paused in the shot (status bar PAUSED, as the editor opens)
    paused: bool,
    /// `--track all` (every track: `--fill-auto`, `--probes-stats`, `--bake-shelter`)
    all_tracks: bool,
    /// REMASTER: generate `remaster/fill/trackNN.fill` (12-world-fill 12.4) and exit
    fill_auto: bool,
    fill_seed: u32,
    /// `--force`: overwrite an existing .fill
    force: bool,
    /// REMASTER: bake the irradiance probes (probes.rs), print counts and times, exit
    probes_stats: bool,
    /// Rain (#736): bake the sim's shelter map (shelter_bake.rs) into assets/weather/shelter/ (run from the repo), exit
    bake_shelter: bool,
    /// REMASTER (#292): `--export-body N OUT`: car N's generated body as OBJ (procgen/bodyobj.rs), exit
    export_body: Option<(u32, PathBuf)>,
    /// REMASTER (#478): `--export-blueprint N OUT.glb`: car N as a model-file blueprint (procgen/blueprint.rs), exit
    export_blueprint: Option<(u32, PathBuf)>,
    /// REMASTER (#478): `--check-model N`: print what loading car N's model file found, exit (1: no file or it failed)
    check_model: Option<u32>,
    /// `--ghost FILE`: a .ghl or .mhr loaded at start (in the shot: drawn in the main view)
    ghost: Option<PathBuf>,
    ghost_sync: GhostSync,
    /// `--ghost-shot out.png`: a second shot from the ghost car's camera (`--ghost-cam`)
    ghost_shot: Option<PathBuf>,
    ghost_cam: CamMode,
    /// `--ghost-window`: open the ghost view window at start
    ghost_window: bool,
    /// `--ghost-follow ghost|N`: what the ghost view follows (a grid slot N)
    ghost_follow: Follow,
    /// `--cine FILE`: a camera sequence (cine.rs); with `--render OUT` it is rendered to a video, with `--shot` + `--at-time` one frame
    cine: Option<PathBuf>,
    render: Option<PathBuf>,
    /// `--from S` / `--to S` / `--fps N` / `--codec C` / `--at-time S` of the cine render
    from: Option<f32>,
    to: Option<f32>,
    fps: Option<u32>,
    codec: crate::cine_render::Codec,
    /// `--no-audio`: the cine render stays silent (#153)
    no_audio: bool,
    /// the game's saved sound output (settings.cfg `SoundDevice`), for the Cine editor's live sound (#349)
    sound_device: Option<String>,
    /// the game's volumes, engine sound and song table, for the speaker button's Sound / Music (#495)
    sound_prefs: crate::view_settings::SoundPrefs,
    at_time: Option<f32>,
    /// `--size` was given (else the cine file's `Output Size` applies)
    size_set: bool,
    /// `--cine-edit`: open the `--cine` file in the Cine editor (#152) instead of rendering it; `--cine-preview`: the
    /// shot looks through a camera of it
    cine_edit: bool,
    /// `--export-tv` (with `--cine`): write the sequence's static cameras as TV camera stations (#424) instead of rendering
    export_tv: bool,
    cine_preview: Preview,
    /// `--cine-sel N`: the camera selected in the editor's shot (its gizmo)
    cine_sel: usize,
    /// `--cine-gizmo move|rotate`: the editor's gizmo mode in the shot
    cine_gizmo: fill_gizmo::Mode,
}

impl Args {
    fn view(&self) -> View {
        View { car_shading: self.car_shading, car_detail: self.car_detail, mode: self.mode, remaster: self.remaster, debug: DebugView { shade: self.shade, unlimited: !self.limited, flashlight: self.flashlight, backdrop: self.backdrop, sky_lines: self.sky_lines, sky_stretch: self.sky_stretch, ..DebugView::default() }, ..self.base }
    }
}

/// #760: `--rt-* on` names an effect: the master turns on, and with it off in the settings the other effects go off, so
/// exactly the named ones trace.
fn rt_named(r: &mut RemasterView) {
    if !r.rt {
        (r.rt_reflections, r.rt_sun_shadows, r.rt_lamp_shadows, r.rt_fog_beams, r.rt_ao, r.rt_glare, r.rt_car_glare, r.rt_emissive) = (false, false, false, false, false, false, false, false);
    }
    r.rt = true;
}

/// #760: the `on|off` value of a `--rt-*` switch (`on` names the effect, `rt_named`)
fn rt_switch(r: &mut RemasterView, flag: &str, v: &str) -> Result<bool, String> {
    match v.to_ascii_lowercase().as_str() {
        "on" => {
            rt_named(r);
            Ok(true)
        }
        "off" => Ok(false),
        _ => Err(format!("bad {flag} (on|off)")),
    }
}

fn parse_args(argv: &[String]) -> Result<Args, String> {
    let mut it = argv.iter().skip(1).cloned().peekable();
    // the game's graphics options (settings.cfg, everything but the window) are the baseline, so what is
    // tuned here looks the same in the game; the flags below override them, `--no-settings` skips the file
    let mut base = View { brightness: 1.0, fog: true, show_line: false, shadows: true, halos: true, car_shading: CarShading::Reflection, car_detail: CarDetail::High, distance: 1.0, fov_x: crate::render::FOV_X.get(), sky_image: true, motion_blur: false, lens_flares: true, smoke: true, sparks: true, mode: RenderMode::Classic, remaster: RemasterView::default(), debug: DebugView::default() };
    let loaded = if argv.iter().any(|x| x == "--no-settings") { None } else { crate::view_settings::load(&mut base) };
    if let Some(l) = &loaded {
        println!("settings: {}", l.path.display());
    }
    // #398: the Constants page's live values; headless shots keep the source's values (golden, byte identity), and so
    // does the shipped shelter map (#736)
    if !argv.iter().any(|x| x == "--no-settings" || x == "--shot" || x == "--bake-shelter") {
        crate::consts::load_overrides();
    }
    let mut a = Args {
        root: PathBuf::new(),
        fog_tune: None,
        sun: None,
        night: None,
        time: None,
        day_minutes: None,
        track: 2,
        car: 1,
        free: false,
        drive_free: false,
        shot: None,
        car_sheet: None,
        ortho_views: None,
        ortho_scale: 256.0,
        ortho_frame: 6.0,
        ortho_sides: Vec::new(),
        sim_set: false,
        env_cube: None,
        paint: None,
        car_finish: [scene::Finish::Gloss; 3],
        swap_mesh: false,
        view: "chase".into(),
        cars_dir: None,
        cam: CamMode::Chase,
        sim_seconds: 0.0,
        emblem: None,
        car_grime: None,
        car_air: None,
        car_accel: None,
        cam_wet: None,
        lightning: None,
        sim_toast: None,
        seek: None,
        replay: None,
        size: (1280, 720),
        difficulty: Difficulty::Medium,
        ai_style: AiStyle::Classic,
        weather: motor_sim::Weather::Dry,
        hover: false,
        eye: None,
        at: None,
        cam_pose: None,
        lineup: None,
        car_states: None,
        world_colours: None,
        overlay: false,
        wireframe: WireStyle::Off,
        backdrop: None,
        sky_lines: 0.0,
        sky_stretch: false,
        car_shading: base.car_shading,
        car_detail: base.car_detail,
        mode: base.mode,
        remaster: base.remaster,
        base,
        confirm_exit: false,
        confirm_unsaved: false,
        confirm_changes: false,
        confirm_switch: None,
        confirm_cine: None,
        confirm_world: false,
        tune_set: Vec::new(),
        changes: false,
        solid_ui: false,
        layers: Layers::default(),
        panel: false,
        focus: None,
        dump: false,
        rt: loaded.as_ref().is_none_or(|l| l.ray_tracing),
        all_tracks: false,
        fill_auto: false,
        fill_seed: 1,
        force: false,
        probes_stats: false,
        bake_shelter: false,
        export_body: None,
        export_blueprint: None,
        check_model: None,
        shade: DebugShade::Off,
        net_scene: false,
        hide: Passes { skids: loaded.as_ref().is_none_or(|l| l.skid_marks), ..Passes::default() },
        racing_line: false,
        // the game clips at its view distance (the fog's clip guard sits there); without settings the viewer is unlimited
        limited: loaded.is_some(),
        flashlight: false,
        inspect: false,
        browse: None,
        tune: None,
        tune_search: None,
        command: None,
        wgsl: Vec::new(),
        menu: None,
        ribbon_flyout: None,
        ribbon_pick: None,
        ghost: None,
        ghost_sync: GhostSync::Lap,
        ghost_shot: None,
        ghost_cam: CamMode::Chase,
        ghost_window: false,
        ghost_follow: Follow::Ghost,
        cine: None,
        render: None,
        from: None,
        to: None,
        fps: None,
        codec: crate::cine_render::Codec::H264,
        no_audio: false,
        sound_device: loaded.as_ref().and_then(|l| l.sound_device.clone()),
        sound_prefs: loaded.as_ref().map(|l| l.sound.clone()).unwrap_or_default(),
        at_time: None,
        cine_edit: false,
        export_tv: false,
        cine_preview: Preview::Off,
        cine_sel: 0,
        cine_gizmo: fill_gizmo::Mode::Move,
        size_set: false,
        world_edit: false,
        fill_gizmo: None,
        world_stamp: None,
        world_water: None,
        world_glass: None,
        world_grass: None,
        world_tab: None,
        world_holes: true,
        world_select: None,
        world_mesh: None,
        world_knife: None,
        world_strip: None,
        world_ground_edge: false,
        paused: false,
        world_capture: None,
        world_hide: None,
        world_cover: None,
        world_tool: None,
        world_lamp_row: false,
        world_lamp_light: false,
    };
    let mut root = None;
    while let Some(x) = it.next() {
        let mut val = |n: &str| it.next().ok_or(format!("{n} needs a value"));
        match x.as_str() {
            "--track" => match val("--track")?.as_str() {
                "all" => a.all_tracks = true,
                v => a.track = v.parse().map_err(|_| "bad --track")?,
            },
            "--fill-auto" => a.fill_auto = true,
            "--probes-stats" => a.probes_stats = true,
            "--bake-shelter" => a.bake_shelter = true,
            "--export-body" => {
                let car = val("--export-body")?.parse().map_err(|_| "--export-body N OUT.obj: bad car number")?;
                a.export_body = Some((car, val("--export-body")?.into()));
            }
            "--export-blueprint" => {
                let car = val("--export-blueprint")?.parse().map_err(|_| "--export-blueprint N OUT.glb: bad car number")?;
                a.export_blueprint = Some((car, val("--export-blueprint")?.into()));
            }
            "--check-model" => a.check_model = Some(val("--check-model")?.parse().map_err(|_| "--check-model N: bad car number")?),
            // REMASTER (#478): which body the cars show (procgen/carmodel.rs `CarSource`)
            "--car-source" => {
                let v = val("--car-source")?;
                crate::procgen::carmodel::set_source(crate::procgen::carmodel::CarSource::parse(&v).ok_or("--car-source imported|generated|original")?);
            }
            "--cars-dir" => a.cars_dir = Some(val("--cars-dir")?.into()),
            "--seed" => a.fill_seed = val("--seed")?.parse().map_err(|_| "bad --seed")?,
            "--force" => a.force = true,
            "--car" => a.car = val("--car")?.parse().map_err(|_| "bad --car")?,
            "--free" => a.free = true,
            "--drive-free" => a.drive_free = true,
            "--overlay" => a.overlay = true,
            "--wireframe" => {
                let style = it.next_if(|v| !v.starts_with("--")).map(|v| WireStyle::parse(&v).filter(|w| w.on()).ok_or(format!("unknown wire style {v}"))).transpose()?;
                a.wireframe = style.unwrap_or(WireStyle::Lines);
            }
            "--sky-lines" => {
                let v = val("--sky-lines")?;
                a.sky_lines = v.parse().ok().filter(|n: &f32| *n > 0.0).ok_or(format!("bad --sky-lines {v} (a line count above 0)"))?;
            }
            "--sky-stretch" => a.sky_stretch = true,
            // REMASTER sky source (09-remaster 9.32, #439) and the Dynamic sky's cloud clock held at S seconds (DEBUG)
            "--sky" => a.remaster.sky = crate::render::SkySource::parse(&val("--sky")?).ok_or("bad --sky (classic|hdri|dynamic)")?,
            "--sky-time" => a.remaster.sky_time = Some(val("--sky-time")?.parse().map_err(|_| "bad --sky-time")?),
            "--sun" => {
                let v = val("--sun")?;
                let p: Vec<f32> = v.split(',').map(|x| x.trim().parse()).collect::<Result<_, _>>().map_err(|_| format!("bad --sun {v} (AZIMUTH,ELEVATION in degrees)"))?;
                a.sun = Some(<[f32; 2]>::try_from(p).map_err(|_| format!("bad --sun {v} (AZIMUTH,ELEVATION in degrees)"))?);
            }
            "--time" => {
                let v = val("--time")?;
                a.time = Some(crate::render::TimeOfDay::parse(&v).ok_or(format!("bad --time {v} (H, H:MM in 0..24, own, dawn, noon, dusk or night)"))?);
            }
            "--day-minutes" => {
                let v = val("--day-minutes")?;
                a.day_minutes = Some(v.parse().ok().filter(|m: &f32| *m >= 0.0 && m.is_finite()).ok_or(format!("bad --day-minutes {v} (real minutes a whole day takes, 0 = still)"))?);
            }
            "--night" => {
                let v = val("--night")?;
                a.night = Some(v.parse().ok().filter(|d: &f32| (0.0..=90.0).contains(d)).ok_or(format!("bad --night {v} (degrees under the horizon, 0..90)"))?);
            }
            "--cloud-quality" => a.remaster.cloud_quality = crate::render::CloudQuality::parse(&val("--cloud-quality")?).ok_or("bad --cloud-quality (low|medium|high)")?,
            "--backdrop" => {
                let v = val("--backdrop")?;
                let c: Vec<u8> = v.split(',').map(|x| x.trim().parse()).collect::<Result<_, _>>().map_err(|_| format!("bad --backdrop {v} (R,G,B 0..255)"))?;
                a.backdrop = Some(<[u8; 3]>::try_from(c).map_err(|_| format!("bad --backdrop {v} (R,G,B 0..255)"))?);
            }
            "--car-shading" => {
                let v = val("--car-shading")?;
                a.car_shading = CarShading::parse(&v).ok_or(format!("unknown car shading {v}"))?;
            }
            "--car-detail" => {
                let v = val("--car-detail")?;
                a.car_detail = CarDetail::parse(&v).ok_or(format!("unknown car detail {v}"))?;
            }
            "--confirm-exit" => {
                a.confirm_exit = true;
                // `--confirm-exit unsaved`: the three-way requester of a World Editor with unsaved edits
                // `changes`: the tuning changes of `--tune-set` and the rest are listed; `both`: with the fill
                let what = it.next_if(|v| matches!(v.as_str(), "unsaved" | "changes" | "both"));
                a.confirm_unsaved = matches!(what.as_deref(), Some("unsaved" | "both"));
                a.confirm_changes = matches!(what.as_deref(), Some("changes" | "both"));
            }
            "--confirm-switch" => {
                // the car or track after the loaded one, with the tuning changes of `--tune-set`
                a.confirm_switch = Some(match val("--confirm-switch")?.as_str() {
                    "track" => true,
                    "car" => false,
                    v => return Err(format!("bad --confirm-switch {v} (track|car)")),
                });
            }
            "--confirm-cine" => {
                let v = val("--confirm-cine")?;
                if !matches!(v.as_str(), "close" | "new" | "open" | "exit") {
                    return Err(format!("bad --confirm-cine {v} (close|new|open|exit)"));
                }
                a.confirm_cine = Some(v);
            }
            "--confirm-world" => a.confirm_world = true,
            "--solid-ui" => a.solid_ui = true,
            "--debug" => {
                let ai = a.layers.ai;
                a.layers = Layers::parse(&val("--debug")?)?;
                a.layers.ai |= ai;
            }
            // #577: each AI car's mode and the lane it steers to (the layer `ai` of --debug)
            "--ai-debug" => a.layers.ai = true,
            "--panel" => a.panel = true,
            "--debug-view" => {
                let v = val("--debug-view")?;
                a.shade = DebugShade::parse(&v).ok_or(format!("unknown debug view {v}"))?;
            }
            "--net-scene" => a.net_scene = true,
            "--hide" => a.hide = Passes::hide(&val("--hide")?)?,
            "--racing-line" => a.racing_line = true,
            "--flashlight" => a.flashlight = true,
            // the game's view-distance option in percent (30..400; Classic caps it at 150), the track's own clip: `--shot`, `--cine`, the window
            "--view-distance" => {
                let p = val("--view-distance")?.parse::<u32>().map_err(|e| format!("--view-distance PERCENT: {e}"))?;
                a.base.distance = p.clamp(30, (View::MAX_DISTANCE * 100.0) as u32) as f32 / 100.0;
                a.limited = true;
            }
            "--limited-distance" => a.limited = true,
            "--unlimited-distance" => a.limited = false,
            "--no-settings" => {}
            "--inspect" => a.inspect = true,
            "--tune" => {
                let page = it.next_if(|v| !v.starts_with("--")).map(|v| Page::parse(&v).ok_or(format!("unknown pane page {v}"))).transpose()?;
                a.tune = Some(page.unwrap_or(Page::Car));
            }
            "--menu" => {
                let tab = it.next_if(|v| !v.starts_with("--")).map(|v| RTab::parse(&v).ok_or(format!("unknown ribbon tab {v}"))).transpose()?;
                a.menu = Some(tab.unwrap_or(RTab::View));
            }
            "--ribbon-flyout" => a.ribbon_flyout = Some(val("--ribbon-flyout")?),
            "--ribbon-pick" => a.ribbon_pick = Some(Pick::parse(&val("--ribbon-pick")?)),
            "--tune-search" => a.tune_search = Some(val("--tune-search")?),
            "--command" => a.command = Some(it.next_if(|v| !v.starts_with("--")).unwrap_or_default()),
            "--tune-set" => {
                for kv in val("--tune-set")?.split(',') {
                    let (k, v) = kv.split_once('=').ok_or(format!("bad --tune-set {kv} (KEY=VALUE)"))?;
                    a.tune_set.push((k.trim().to_string(), v.trim().parse().map_err(|_| format!("bad --tune-set value {v}"))?));
                }
            }
            "--changes" => a.changes = true,
            // a `tunable!` set for this run (its name, or its full key where two share one): the Rust side's `--wgsl`
            "--const" => {
                let v = val("--const")?;
                let (n, x) = v.split_once('=').map(|(n, x)| (n.trim(), x.trim())).ok_or("bad --const (NAME=VALUE)")?;
                let x: f64 = x.parse().map_err(|_| format!("bad --const value {x}"))?;
                let hits: Vec<_> = motor_tune::TUNABLES.iter().filter(|t| t.meta().key() == n || t.meta().name == n).collect();
                match hits.as_slice() {
                    [t] => t.set_value(x),
                    [] => return Err(format!("--const: no tunable {n}")),
                    _ => return Err(format!("--const: {n} names {} tunables, give the full key", hits.len())),
                }
            }
            "--wgsl" => {
                let v = val("--wgsl")?;
                let (n, x) = v.split_once('=').ok_or("bad --wgsl (NAME=VALUE)")?;
                a.wgsl.push((n.trim().to_string(), x.trim().to_string()));
            }
            "--world-edit" | "--fill-edit" => a.world_edit = true,
            "--ghost" => a.ghost = Some(val("--ghost")?.into()),
            "--ghost-window" => a.ghost_window = true,
            "--ghost-follow" => {
                a.ghost_follow = match val("--ghost-follow")?.as_str() {
                    "ghost" => Follow::Ghost,
                    v => Follow::Car(v.parse().map_err(|_| "--ghost-follow ghost|SLOT")?),
                }
            }
            "--ghost-shot" => a.ghost_shot = Some(val("--ghost-shot")?.into()),
            "--ghost-cam" => {
                let v = val("--ghost-cam")?;
                a.ghost_cam = CamMode::parse(&v).filter(|m| PoseCam::MODES.contains(m)).ok_or(format!("unknown ghost camera {v}"))?;
            }
            "--ghost-sync" => {
                a.ghost_sync = match val("--ghost-sync")?.as_str() {
                    "lap" => GhostSync::Lap,
                    "loop" => GhostSync::Loop,
                    v => return Err(format!("unknown ghost sync {v}")),
                }
            }
            "--world-tool" => {
                let v = val("--world-tool")?;
                a.world_lamp_row = v == "lamp-row";
                a.world_lamp_light = v == "lamp-light";
                a.world_ground_edge = v == "ground-edge";
                let v = if a.world_lamp_row || a.world_lamp_light { "lamp" } else if a.world_ground_edge { "ground" } else { v.as_str() };
                a.world_tool = Some(Kind::ALL.into_iter().find(|k| k.name() == v).ok_or("--world-tool ground|block|wall|hill|patch|cliff|water|plant|cloud|object|lamp|glass|hide|cover|lamp-row|lamp-light|ground-edge")?);
                a.world_edit = true;
            }
            "--world-stamp" => {
                a.world_stamp = Some(val("--world-stamp")?.parse().map_err(|_| "--world-stamp N")?);
                a.world_edit = true;
            }
            "--world-water" => {
                a.world_water = Some(val("--world-water")?.parse().map_err(|_| "--world-water N")?);
                a.world_edit = true;
            }
            "--world-glass" => {
                a.world_glass = Some(val("--world-glass")?.parse().map_err(|_| "--world-glass N")?);
                a.world_edit = true;
            }
            "--world-grass" => {
                a.world_grass = Some(val("--world-grass")?.parse().map_err(|_| "--world-grass N")?);
                a.world_edit = true;
            }
            "--world-tab" => {
                let v = val("--world-tab")?;
                a.world_tab = Some(crate::world_edit::WorldTab::parse(&v).ok_or(format!("unknown fill tab {v}"))?);
                a.tune = Some(Page::World);
                a.world_edit = true;
            }
            "--world-holes" => {
                a.world_holes = match val("--world-holes")?.as_str() {
                    "on" => true,
                    "off" => false,
                    _ => return Err("--world-holes off|on".into()),
                };
                a.world_edit = true;
            }
            "--world-select" => {
                let v = val("--world-select")?;
                a.world_select = Some(if v == "none" { None } else { Some(v.parse().map_err(|_| "--world-select N|none")?) });
                a.world_edit = true;
            }
            "--world-mesh" => {
                let v = val("--world-mesh")?;
                a.world_mesh = Some(MeshMode::ALL.into_iter().find(|m| m.name() == v).ok_or("--world-mesh vertex|edge|face")?);
                a.world_edit = true;
            }
            "--world-strip" => {
                let v = val("--world-strip")?;
                let n: Vec<f32> = v.split([' ', ',']).filter(|w| !w.is_empty()).map(str::parse).collect::<Result<_, _>>().map_err(|_| "--world-strip \"X0 Z0 X1 Z1 W\"")?;
                let [x0, z0, x1, z1, w] = n[..] else { return Err("--world-strip \"X0 Z0 X1 Z1 W\"".into()) };
                a.world_strip = Some((Vec3::new(x0, 0.0, z0), Vec3::new(x1, 0.0, z1), w));
                a.world_edit = true;
            }
            "--world-knife" => {
                a.world_knife = Some(val("--world-knife")?);
                a.world_edit = true;
            }
            "--paused" => a.paused = true,
            "--world-capture" => {
                let n = |v: String| v.parse::<f32>().map_err(|_| "--world-capture X Z");
                a.world_capture = Some((n(val("--world-capture")?)?, n(val("--world-capture")?)?));
                a.world_edit = true;
            }
            "--world-hide" => {
                let n = |v: String| v.parse::<f32>().map_err(|_| "--world-hide X Z");
                a.world_hide = Some((n(val("--world-hide")?)?, n(val("--world-hide")?)?));
                a.world_edit = true;
            }
            "--world-cover" => {
                let n = |v: String| v.parse::<f32>().map_err(|_| "--world-cover X Z RAIN SHADE");
                let (x, z) = (n(val("--world-cover")?)?, n(val("--world-cover")?)?);
                let (rw, sw) = (val("--world-cover")?, val("--world-cover")?);
                let rain = crate::procgen::fill::CoverRain::ALL.into_iter().find(|r| r.word() == rw).ok_or("--world-cover RAIN: auto, covered or open")?;
                let shade = crate::procgen::fill::CoverShade::ALL.into_iter().find(|r| r.word() == sw).ok_or("--world-cover SHADE: auto, on or off")?;
                a.world_cover = Some((x, z, rain, shade));
                a.world_edit = true;
            }
            "--world-gizmo" | "--fill-gizmo" => {
                let v = val("--world-gizmo")?;
                let (k, n) = v.split_once(':').unwrap_or((&v, "0"));
                let mode = match k {
                    "move" => fill_gizmo::Mode::Move,
                    "rotate" => fill_gizmo::Mode::Rotate,
                    "scale" => fill_gizmo::Mode::Scale,
                    _ => return Err("--world-gizmo move|rotate|scale[:N]".into()),
                };
                a.fill_gizmo = Some((mode, n.parse().map_err(|_| "bad --world-gizmo piece")?));
                a.world_edit = true;
            }
            "--browse" => {
                let v = val("--browse")?;
                let (t, n) = v.split_once(':').unwrap_or((&v, "0"));
                a.browse = Some((Tab::parse(t).ok_or("--browse textures|props|cars[:N]")?, n.parse().map_err(|_| "bad --browse index")?));
            }
            "--dump" => a.dump = true,
            "--no-rt" => a.rt = false,
            "--focus" => a.focus = Some(val("--focus")?.parse().map_err(|_| "bad --focus")?),
            "--remaster" => a.mode = RenderMode::Remaster,
            "--classic" => a.mode = RenderMode::Classic,
            "--no-enhanced-paint" => a.remaster.enhanced_paint = false,
            "--no-dynamic-lights" => a.remaster.dynamic_lights = false,
            "--shadows" => {
                a.remaster.car_shadows = match val("--shadows")?.to_ascii_lowercase().as_str() {
                    "classic" => false,
                    "real" => true,
                    _ => return Err("bad --shadows (classic|real)".into()),
                }
            }
            "--skids" => match val("--skids")?.to_ascii_lowercase().as_str() {
                "off" => a.hide.skids = false,
                "on" | "classic" => (a.hide.skids, a.remaster.skids_detailed) = (true, false),
                "detailed" => (a.hide.skids, a.remaster.skids_detailed) = (true, true),
                _ => return Err("bad --skids (off|on|detailed)".into()),
            },
            "--no-msaa" => a.remaster.render_aa = RenderAa::msaa(1),
            "--no-hdr" => a.remaster.hdr = false,
            "--grass" => a.remaster.grass = GrassLevel::parse(&val("--grass")?).ok_or("bad --grass (off|short|full|ultra)")?,
            "--grass-range" => {
                let (lo, hi) = RemasterView::GRASS_RANGE;
                a.remaster.grass_range = val("--grass-range")?.parse::<u32>().map_err(|e| e.to_string())?.clamp(lo, hi);
            }
            "--car-lod-distance" => {
                let (lo, hi) = RemasterView::CAR_LOD_DISTANCE;
                a.remaster.car_lod_distance = val("--car-lod-distance")?.parse::<u32>().map_err(|e| e.to_string())?.clamp(lo, hi);
            }
            "--fog-tune" => a.fog_tune = Some(val("--fog-tune")?),
            "--fog-strength" => {
                let (lo, hi) = RemasterView::FOG_STRENGTH;
                a.remaster.fog_strength = val("--fog-strength")?.parse::<u32>().map_err(|e| e.to_string())?.clamp(lo, hi);
            }
            "--god-rays" => {
                let (lo, hi) = RemasterView::GOD_RAYS;
                a.remaster.god_rays = val("--god-rays")?.parse::<u32>().map_err(|e| e.to_string())?.clamp(lo, hi);
            }
            "--sun-beams" => {
                let (lo, hi) = RemasterView::SUN_BEAMS;
                a.remaster.sun_beams = val("--sun-beams")?.parse::<u32>().map_err(|e| e.to_string())?.clamp(lo, hi);
            }
            "--trees" => a.remaster.tree_models = match val("--trees")?.to_ascii_lowercase().as_str() {
                "on" => true,
                "off" => false,
                _ => return Err("bad --trees (on|off)".into()),
            },
            "--car-water" => a.remaster.car_water = match val("--car-water")?.to_ascii_lowercase().as_str() {
                "full" => true,
                "simple" => false,
                _ => return Err("bad --car-water (simple|full)".into()),
            },
            "--rain-detail" => a.remaster.rain_full = match val("--rain-detail")?.to_ascii_lowercase().as_str() {
                "full" => true,
                "simple" => false,
                _ => return Err("bad --rain-detail (simple|full)".into()),
            },
            "--water" => a.remaster.water = match val("--water")?.to_ascii_lowercase().as_str() {
                "on" => true,
                "off" => false,
                _ => return Err("bad --water (on|off)".into()),
            },
            "--texture-pack" => a.remaster.texture_pack = match val("--texture-pack")?.to_ascii_lowercase().as_str() {
                "on" => true,
                "off" => false,
                _ => return Err("bad --texture-pack (on|off)".into()),
            },
            "--local-light" => a.remaster.local_light = match val("--local-light")?.to_ascii_lowercase().as_str() {
                "on" => true,
                "off" => false,
                _ => return Err("bad --local-light (on|off)".into()),
            },
            "--local-tune" => {
                let v: Vec<f32> = val("--local-tune")?.split(',').map(|x| x.trim().parse()).collect::<Result<_, _>>().map_err(|_| "bad --local-tune (occlusion,bounce)")?;
                let [occlusion, bounce] = v[..] else { return Err("bad --local-tune (occlusion,bounce)".into()) };
                a.remaster.local_tune = crate::render::LocalLightTune { occlusion, bounce };
            }
            "--water-reflect" => a.remaster.water_ssr = match val("--water-reflect")?.to_ascii_lowercase().as_str() {
                "sky" => false,
                "scene" => true,
                _ => return Err("bad --water-reflect (sky|scene)".into()),
            },
            "--glass" => a.remaster.glass = crate::render::GlassLevel::parse(&val("--glass")?).ok_or("bad --glass (off|reflective|ssr)")?,
            // REMASTER ray tracing (#625 phase 2): the paint mirrors the traced scene (no effect without RT)
            "--rt-reflections" => a.remaster.rt_reflections = rt_switch(&mut a.remaster, "--rt-reflections", &val("--rt-reflections")?)?,
            // REMASTER ray tracing (#625 phases 4-5, #743): the sun's, lamps' and fog beams' shadows traced (with Shadows Real /
            // Light shadows / volumetric fog; no effect without RT); #760 phase 2: one switch each, this flag sets all three
            "--rt-shadows" => {
                let on = rt_switch(&mut a.remaster, "--rt-shadows", &val("--rt-shadows")?)?;
                (a.remaster.rt_sun_shadows, a.remaster.rt_lamp_shadows, a.remaster.rt_fog_beams) = (on, on, on);
            }
            "--rt-sun-shadows" => a.remaster.rt_sun_shadows = rt_switch(&mut a.remaster, "--rt-sun-shadows", &val("--rt-sun-shadows")?)?,
            "--rt-lamp-shadows" => a.remaster.rt_lamp_shadows = rt_switch(&mut a.remaster, "--rt-lamp-shadows", &val("--rt-lamp-shadows")?)?,
            "--rt-fog-beams" => a.remaster.rt_fog_beams = rt_switch(&mut a.remaster, "--rt-fog-beams", &val("--rt-fog-beams")?)?,
            // REMASTER ray tracing (#742): the ambient occlusion traced (with --ssao above 0; no effect without RT)
            "--rt-ao" => a.remaster.rt_ao = rt_switch(&mut a.remaster, "--rt-ao", &val("--rt-ao")?)?,
            "--rt-glare" => a.remaster.rt_glare = rt_switch(&mut a.remaster, "--rt-glare", &val("--rt-glare")?)?,
            "--rt-car-glare" => a.remaster.rt_car_glare = rt_switch(&mut a.remaster, "--rt-car-glare", &val("--rt-car-glare")?)?,
            // REMASTER RT emissive lights (#842 phase 2): the signs and lit windows light their surroundings
            "--rt-emissive" => a.remaster.rt_emissive = rt_switch(&mut a.remaster, "--rt-emissive", &val("--rt-emissive")?)?,
            // REMASTER ray tracing (#760 phase 2): the traced shadows' softness (%), the reflection distance (m), the traced
            // occlusion's reach (m)
            "--rt-softness" => {
                let (lo, hi) = RemasterView::RT_SOFTNESS;
                a.remaster.rt_softness = val("--rt-softness")?.parse::<u32>().map_err(|_| "bad --rt-softness")?.clamp(lo, hi);
            }
            "--rt-refl-distance" => {
                let (lo, hi) = RemasterView::RT_REFL_DISTANCE;
                a.remaster.rt_refl_distance = val("--rt-refl-distance")?.parse::<u32>().map_err(|_| "bad --rt-refl-distance")?.clamp(lo, hi);
            }
            "--rt-ao-reach" => {
                let (lo, hi) = RemasterView::RT_AO_REACH;
                let m = val("--rt-ao-reach")?.parse::<f32>().map_err(|_| "bad --rt-ao-reach")?;
                a.remaster.rt_ao_reach = ((m * 100.0).round().max(0.0) as u32).clamp(lo, hi);
            }
            "--ssao" => a.remaster.ssao = val("--ssao")?.parse().map_err(|_| "bad --ssao")?,
            "--brake-preview" => a.remaster.car_lights.brake_preview = val("--brake-preview")?.parse().map_err(|_| "bad --brake-preview")?,
            "--lamp-gain" => a.remaster.lamp_lights.gain = val("--lamp-gain")?.parse().map_err(|_| "bad --lamp-gain")?,
            "--colour-grade" => (a.remaster.grade, a.remaster.vignette, a.remaster.grain) = (50, 50, 50),
            "--difficulty" => {
                a.difficulty = match val("--difficulty")?.as_str() {
                    "easy" => Difficulty::Easy,
                    "beginner" => Difficulty::Beginner,
                    "hard" => Difficulty::Hard,
                    _ => Difficulty::Medium,
                }
            }
            "--ai-style" => a.ai_style = AiStyle::parse(&val("--ai-style")?).ok_or("--ai-style classic|rivals")?,
            "--weather" => a.weather = motor_sim::Weather::parse(&val("--weather")?).ok_or("--weather dry|light|rain")?,
            "--hover" => a.hover = true,
            "--shot" => a.shot = Some(val("--shot")?.into()),
            "--car-sheet" => a.car_sheet = Some(val("--car-sheet")?.into()),
            "--ortho-views" => a.ortho_views = Some(val("--ortho-views")?.into()),
            "--ortho-scale" => a.ortho_scale = val("--ortho-scale")?.parse().ok().filter(|&k: &f32| k >= 1.0).ok_or("bad --ortho-scale (pixels per metre, 1 or more)")?,
            "--ortho-sides" => {
                a.ortho_sides = val("--ortho-sides")?.split(',').map(str::to_string).collect();
                if let Some(bad) = a.ortho_sides.iter().find(|s| !ORTHO_SIDES.iter().any(|o| o.0 == s.as_str())) {
                    return Err(format!("bad --ortho-sides {bad:?} (front, rear, left, right, top, bottom)"));
                }
            }
            "--ortho-frame" => a.ortho_frame = val("--ortho-frame")?.parse().ok().filter(|&m: &f32| m > 0.1).ok_or("bad --ortho-frame (metres)")?,
            "--env-cube" => a.env_cube = Some(val("--env-cube")?.into()),
            "--paint" => {
                let v = val("--paint")?;
                let c: Vec<[u8; 3]> = v
                    .split('/')
                    .map(|c| {
                        let n: Vec<u8> = c.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                        n.try_into().map_err(|_| "--paint R,G,B/R,G,B/R,G,B")
                    })
                    .collect::<Result<_, _>>()?;
                a.paint = Some(c.try_into().map_err(|_| "--paint needs 3 colours")?);
            }
            "--car-finish" => {
                let v = val("--car-finish")?;
                let f: Vec<scene::Finish> = v
                    .split(',')
                    .map(|x| match x.trim() {
                        "gloss" => Ok(scene::Finish::Gloss),
                        "metallic" => Ok(scene::Finish::Metallic),
                        "pearl" => Ok(scene::Finish::Pearl),
                        _ => Err("--car-finish gloss|metallic|pearl[,F,F]"),
                    })
                    .collect::<Result<_, _>>()?;
                a.car_finish = match f[..] {
                    [x] => [x; 3],
                    [x, y, z] => [x, y, z],
                    _ => return Err("--car-finish needs 1 or 3 finishes".into()),
                };
            }
            "--swap-mesh" => a.swap_mesh = true,
            "--view" => a.view = val("--view")?,
            "--cam" => a.cam = CamMode::parse(&val("--cam")?).ok_or("--cam: chase|far|incar|bumper|goal|tv")?,
            "--eye" | "--at" => {
                let v: Vec<f32> = val(&x)?.split(',').filter_map(|c| c.trim().parse().ok()).collect();
                let p = (v.len() == 3).then(|| Vec3::new(v[0], v[1], v[2])).ok_or(format!("{x} X,Y,Z"))?;
                if x == "--eye" { a.eye = Some(p) } else { a.at = Some(p) }
            }
            "--cam-pose" => {
                let v: Vec<f32> = val(&x)?.split(',').map(|c| c.trim().parse()).collect::<Result<_, _>>().map_err(|_| "bad --cam-pose")?;
                if !(12..=13).contains(&v.len()) {
                    return Err("--cam-pose X,Y,Z,M0..M8[,ZOOM]".into());
                }
                let row = |i: usize| Vec3::new(v[i], v[i + 1], v[i + 2]);
                a.cam_pose = Some((row(0), glam::Mat3::from_cols(row(3), row(6), row(9)), v.get(12).copied().unwrap_or(1.0)));
            }
            "--lineup" => {
                let v: Vec<u32> = val(&x)?.split(',').map(|c| c.trim().parse()).collect::<Result<_, _>>().map_err(|_| "bad --lineup N,N,..")?;
                if v.is_empty() || v.iter().any(|&c| !(1..=99).contains(&c)) {
                    return Err("--lineup: car numbers 1..99".into());
                }
                a.lineup = Some(v);
            }
            "--car-states" => a.car_states = Some(val(&x)?.into()),
            "--world-colours" => a.world_colours = Some(val(&x)?.into()),
            "--sim-toast" => a.sim_toast = Some(match val("--sim-toast")?.as_str() { "paused" => true, "running" => false, _ => return Err("--sim-toast: paused or running".into()) }),
            "--emblem" => {
                let v = val("--emblem")?;
                let (p, t) = v.split_once('@').unwrap_or((&v, "4"));
                let p: usize = p.parse().ok().filter(|p| (1..=3).contains(p)).ok_or("--emblem: place 1, 2 or 3 [@seconds]")?;
                a.emblem = Some((p - 1, t.parse().map_err(|_| "--emblem: bad seconds")?));
            }
            "--sim-seconds" => {
                a.sim_seconds = val("--sim-seconds")?.parse().map_err(|_| "bad --sim-seconds")?;
                a.sim_set = true;
            }
            "--car-grime" => {
                let v = val("--car-grime")?;
                let (w, d) = v.split_once(',').ok_or("--car-grime WET,DIRT")?;
                let num = |x: &str| x.trim().parse::<f32>().map(|x| x.clamp(0.0, 1.0)).map_err(|_| "bad --car-grime");
                a.car_grime = Some([num(w)?, num(d)?]);
            }
            "--car-accel" => {
                let v: Vec<f32> = val("--car-accel")?.split(',').map(|x| x.trim().parse::<f32>().map_err(|_| "bad --car-accel")).collect::<Result<_, _>>()?;
                let [x, z] = v[..] else { return Err("--car-accel takes X,Z (m/s^2: x right, z forward)".into()) };
                a.car_accel = Some(glam::Vec3::new(x, 0.0, z));
            }
            "--car-air" => a.car_air = Some(val("--car-air")?.parse::<f32>().map_err(|_| "bad --car-air")? / 3.6),
            "--lightning" => a.lightning = Some(crate::lightning::Force::parse(&val("--lightning")?).ok_or("bad --lightning (T or T,cloud)")?),
            "--cam-wet" => a.cam_wet = Some(val("--cam-wet")?.parse::<f32>().map_err(|_| "bad --cam-wet")?.clamp(0.0, 1.0)),
            "--replay" => a.replay = Some(val("--replay")?.into()),
            "--seek" => a.seek = Some(val("--seek")?.parse().map_err(|_| "bad --seek")?),
            "--size" => {
                let v = val("--size")?;
                let (w, h) = v.split_once('x').ok_or("--size WxH")?;
                a.size = (w.parse().map_err(|_| "bad width")?, h.parse().map_err(|_| "bad height")?);
                a.size_set = true;
            }
            "--cine" => a.cine = Some(val("--cine")?.into()),
            "--render" => a.render = Some(val("--render")?.into()),
            "--from" => a.from = Some(val("--from")?.parse().map_err(|_| "bad --from")?),
            "--to" => a.to = Some(val("--to")?.parse().map_err(|_| "bad --to")?),
            "--fps" => a.fps = Some(val("--fps")?.parse().map_err(|_| "bad --fps")?),
            "--at-time" => a.at_time = Some(val("--at-time")?.parse().map_err(|_| "bad --at-time")?),
            "--cine-edit" => a.cine_edit = true,
            "--export-tv" => a.export_tv = true,
            "--cine-preview" => a.cine_preview = Preview::parse(&val("--cine-preview")?).ok_or("--cine-preview air|selected|off")?,
            "--cine-sel" => a.cine_sel = val("--cine-sel")?.parse().map_err(|_| "--cine-sel N")?,
            "--cine-gizmo" => {
                a.cine_gizmo = match val("--cine-gizmo")?.as_str() {
                    "move" => fill_gizmo::Mode::Move,
                    "rotate" => fill_gizmo::Mode::Rotate,
                    _ => return Err("--cine-gizmo move|rotate".into()),
                }
            }
            "--no-audio" => a.no_audio = true,
            "--codec" => a.codec = crate::cine_render::Codec::parse(&val("--codec")?).ok_or("--codec h264|hevc|nvenc|png|edit")?,
            "-h" | "--help" => return Err(USAGE.into()),
            _ if root.is_none() => root = Some(PathBuf::from(x)),
            _ => return Err(format!("unexpected argument {x}\n{USAGE}")),
        }
    }
    a.root = root.or_else(motor_data::fs::default_install_root).ok_or_else(|| format!("{}\n{USAGE}", motor_data::fs::NOT_FOUND))?;
    // the view's own copy of the field is read only now, after `tune.cfg` and `--const` (#826)
    a.base.fov_x = crate::render::FOV_X.get();
    if let Some(t) = &a.fog_tune {
        let (f, warnings) = crate::fog::from_text(&t.replace(',', "\n").replace('=', " "), crate::fog::load(&a.root, a.track));
        warnings.iter().for_each(|w| eprintln!("--fog-tune: {w}"));
        a.remaster.fog_tune = Some(f);
    }
    if let Some(p) = a.sun {
        a.remaster.sky_recipe = Some(crate::sky_dyn::Recipe { sun_place: Some(p), ..crate::sky_dyn::load(&a.root, a.track) });
    }
    // #444 phase 5: the night is the Dynamic sky's (`--sun` wins)
    if let (Some(d), None, None, None) = (a.night, a.sun, a.time, a.day_minutes) {
        a.remaster.sky = crate::render::SkySource::Dynamic;
        a.remaster.sky_recipe = Some(crate::sky_dyn::night_recipe(crate::sky_dyn::load(&a.root, a.track), d));
    }
    // #444 phase 7: a time of day puts the sun on the track's day arc, through `--sun`'s place if given (`--night` is ignored)
    if let Some(h) = a.time.or(a.day_minutes.map(|_| crate::render::TimeOfDay::at(f32::NAN))) {
        a.remaster.sky = crate::render::SkySource::Dynamic;
        a.remaster.time_of_day = Some(crate::render::TimeOfDay { day_minutes: a.day_minutes.unwrap_or(0.0), ..h });
    }
    // the ortho views show the car settled on its wheels (frame 0 has them hanging)
    if a.ortho_views.is_some() && !a.sim_set {
        a.sim_seconds = ORTHO_SETTLE;
    }
    // the command search is drawn over the toolbar
    if a.command.is_some() && a.menu.is_none() {
        a.menu = Some(RTab::View);
    }
    Ok(a)
}

/// Load the render scene and the race session; `player` = drive the last slot yourself, `paint`
/// = CustomCarColours per car slot; `solids` = the fill's lamp posts are solid (#674: the view draws the World fill, as
/// the game decides at a race start; the file as saved, so the World Editor's new posts count from the next load).
#[allow(clippy::too_many_arguments)]
fn load(root: &Path, track: u32, cars: &[u32], player: bool, difficulty: Difficulty, ai_style: AiStyle, weather: motor_sim::Weather, solids: bool, paint: &[(usize, scene::CarPaint)], world_colours: Option<&Path>) -> Option<(scene::Scene, Option<Session>)> {
    let mut s = match scene::load(root, track, cars, paint) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("track {track}: {e}");
            return None;
        }
    };
    // DEBUG (#444 phase 1): before the wet road and the upload copy the world's colours
    if let Some(Err(e)) = world_colours.map(|p| crate::lightsplit::apply(&mut s, p)) {
        eprintln!("--world-colours {e}");
    }
    println!("{}", s.stats);
    let sess = match Session::new(root, track, cars, player.then_some(cars.len() - 1), difficulty) {
        Ok(mut x) => {
            x.set_wheels(&s);
            // first, as the game and a replay do (`Race::set_weather`)
            x.race.set_weather(weather);
            // REMASTER (#674): before the AI style plans round them
            if solids {
                let list = crate::procgen::fill::race_solids(root, track, &x.race.props.meshes);
                x.race.set_solids(list);
                x.race.set_ground(crate::procgen::fill::race_ground(root, track));
            }
            x.race.set_ai_style(ai_style);
            // the viewer keeps its own cameras: no start fly-by
            x.fly_by = false;
            // design choice (#374): the game's fixed physics tick (a paused single step, `STEP_DT`, is one tick at 60 Hz)
            x.race.set_fixed_tick(Some(motor_sim::session::PHYSICS_HZ.get()));
            x.setup = Some(run_setup(root, track, cars, &x, difficulty));
            Some(x)
        }
        Err(e) => {
            eprintln!("physics unavailable: {e}");
            None
        }
    };
    // #201: the race's weather (the scene's look and wet road, the sim's grip above)
    s.set_weather(root, track, weather, sess.as_ref().map(|x| &x.race.world));
    Some((s, sess))
}

/// The repro header of a fresh viewer race (#60 phase 2): the setup `Session::new` builds, the fixed
/// line-up of drivers (MHR1 style: no driver list).
fn run_setup(root: &Path, track: u32, cars: &[u32], sess: &Session, difficulty: Difficulty) -> Header {
    let player = sess.race.racers.iter().position(|r| r.human);
    let me = player.map(|p| &sess.race.racers[p]);
    Header {
        track,
        laps: sess.race.laps,
        catchup: sess.race.ai_vector[10] != 0.0,
        rules: Rules::Normal,
        manual: me.is_some_and(|r| r.car.manual),
        row: AiRow::Difficulty(difficulty),
        ai_style: sess.race.ai_style(),
        weather: sess.race.weather(),
        shelter: sess.race.world.shelter_grip,
        water: sess.race.world.water_drag,
        player,
        cars: cars.to_vec(),
        track_name: crate::ghost::track_name(root, track).unwrap_or_default(),
        nick: me.map_or_else(String::new, |r| r.driver.nick.clone()),
        car_name: me.map_or_else(String::new, |r| r.car.p.name.clone()),
        drivers: Vec::new(),
        tick_hz: sess.race.fixed_hz(),
        race_ms: None,
        best_lap_ms: None,
    }
}

/// A recorded run (#60 phase 2): its scene and a session in the recorded setup with the timeline of
/// all its frames, at 0:00; `paint` = the drivers' own car colours per slot.
#[allow(clippy::type_complexity)]
fn load_run(root: &Path, rec: &Recording) -> Result<(scene::Scene, Session, Vec<(usize, [[u8; 3]; 3])>), String> {
    let h = &rec.header;
    let mut sess = Session::for_recording(root, rec)?;
    let paint = sess.driver_paints();
    let gloss: Vec<_> = paint.iter().map(|&(i, c)| (i, scene::CarPaint::gloss(c))).collect();
    let mut s = scene::load(root, h.track, &h.cars, &gloss).map_err(|e| format!("track {}: {e}", h.track))?;
    println!("{}", s.stats);
    // #201: the recording's weather (`for_recording` wet the race)
    s.set_weather(root, h.track, h.weather, Some(&sess.race.world));
    sess.set_wheels(&s);
    sess.fly_by = false;
    sess.setup = Some(h.clone());
    sess.timeline = Some(Timeline::from_frames(&mut sess.race, &rec.frames));
    Ok((s, sess, paint))
}

/// The car of the recording's player (the last of the line-up without one).
fn run_car(rec: &Recording) -> u32 {
    let h = &rec.header;
    h.player.and_then(|p| h.cars.get(p)).or(h.cars.last()).copied().unwrap_or(1)
}

/// Chase camera behind the car (view space).
fn chase(sess: &Session) -> Camera {
    sess.camera()
}

/// Game coordinates (left-handed, z forward) of a view-space point or direction.
fn game(v: Vec3) -> Vec3 {
    v * Vec3::new(1.0, 1.0, -1.0)
}

/// Frame limit (the viewer presents without vsync).
const FPS_LIMIT: f64 = 90.0;
/// Free-camera speed multiplier range (Shift + mouse wheel, x1.25 per notch).
const SPEED_RANGE: (f32, f32) = (0.05, 20.0);

/// Picking range of the crosshair (m).
const PICK_RANGE: f32 = 2000.0;
/// The single-step length (.); the time multipliers (- / =) are `tune::TIME_SCALES`.
const STEP_DT: f32 = 1.0 / 60.0;
/// Forward runs this many sim steps per frame while held.
const FORWARD_STEPS: usize = 4;
/// Collision faces are drawn within this distance of the camera (m).
const COL_RANGE: f32 = 40.0;
/// Light gizmos (X) within this distance of the camera (m).
const LIGHT_RANGE: f32 = 250.0;
/// Probe gizmos: radius round the camera, metres.
const PROBE_RANGE: f32 = 40.0;
/// the probe debug layer rebakes when the view's sun turns more than this (cosine of 0.5°, as the GPU volume, #198)
const PROBE_SUN_TURN: f32 = 0.999_962;

/// #744: the water map of a race that has none (a dry race) for `--dump` and the `roadwater` layer, with heavy rain's
/// warm-up on it; the build time goes to stdout.
fn dump_water_map(world: &motor_sim::World) -> (motor_sim::water::WaterMap, motor_sim::water::WaterState) {
    let t0 = std::time::Instant::now();
    let m = motor_sim::water::WaterMap::build(world);
    println!("road water map built in {:.0} ms", t0.elapsed().as_secs_f64() * 1000.0);
    let w = m.warm_state(motor_sim::water::rain_rate(true, false));
    (m, w)
}

/// Debug state: gizmo layers, sim panel, time control, lazily built gizmo caches.
struct DebugState {
    layers: Layers,
    /// F6 sim panel: 0 off, 1 followed car, 2 followed car + every racer
    panel: u8,
    paused: bool,
    /// index into `TIME_SCALES`
    scale: usize,
    /// sim steps (`STEP_DT`) still to run while paused
    steps: u32,
    track: Option<TrackCache>,
    col: Option<ColCache>,
    /// #744: the water map drawn by the `roadwater` layer while the race has none (a dry race): heavy rain's warm-up
    water: Option<(motor_sim::water::WaterMap, motor_sim::water::WaterState)>,
    /// REMASTER irradiance probes, baked the first time their gizmos are on
    probes: Option<([f32; 3], crate::probes::ProbeVolume)>,
    /// I: inspected target, frozen (overlay lines), and its texture layer
    pinned: Option<Vec<String>>,
    pinned_layer: Option<usize>,
    /// Shift+F1 render panel open (digits toggle passes)
    render_panel: bool,
    passes: Passes,
    /// T data browser and its per-track lists
    browser: Browser,
    catalog: Option<Catalog>,
}

impl DebugState {
    fn new(layers: Layers, panel: bool) -> DebugState {
        DebugState {
            layers,
            panel: panel as u8,
            paused: false,
            scale: 4,
            steps: 0,
            track: None,
            col: None,
            water: None,
            probes: None,
            pinned: None,
            pinned_layer: None,
            render_panel: false,
            passes: Passes::default(),
            browser: Browser::default(),
            catalog: None,
        }
    }

    /// What the F11 tuning window edits besides the session.
    /// Drop the per-track caches (track switch).
    fn reset(&mut self) {
        (self.track, self.col, self.pinned, self.pinned_layer, self.catalog, self.probes) = (None, None, None, None, None, None);
        (self.browser.sel, self.browser.jumps) = (0, 0);
    }

    fn time_scale(&self) -> f32 {
        TIME_SCALES[self.scale]
    }

    /// This frame's sim step for a wall-clock `dt`, or None when paused.
    fn sim_dt(&mut self, dt: f32) -> Option<f32> {
        if self.steps > 0 {
            self.steps -= 1;
            return Some(STEP_DT);
        }
        (!self.paused).then(|| dt * self.time_scale())
    }

    /// Shift+F1 render panel lines.
    fn render_lines(&self, view: &View) -> Vec<String> {
        if !self.render_panel {
            return Vec::new();
        }
        let on = |b: bool| if b { "[x]" } else { "[ ]" };
        let mut p = self.passes;
        let mut out = vec!["render (Shift+F1 close)".to_string(), format!("F10 shading: {}", view.debug.shade.name())];
        for (i, help) in Passes::HELP.iter().enumerate() {
            out.push(format!("{}  {} {help}", i + 1, on(*p.get(i).unwrap())));
        }
        out.push(format!("0  {} unlimited view distance", on(view.debug.unlimited)));
        out
    }

    /// The gizmos for the current layers.
    #[allow(clippy::too_many_arguments)]
    fn gizmos(&mut self, sess: &Session, view: &View, cam: &Camera, face: Option<usize>, scene: Option<(&scene::Scene, &Picker)>, parts: &FrameParts, hit: Option<Hit>) -> Gizmos {
        let mut g = Gizmos::default();
        let l = self.layers;
        if let (true, Some((_, p))) = (l.bounds, scene) {
            let object = match hit.map(|h| h.target) {
                Some(Target::World { object, .. }) => Some(object),
                _ => None,
            };
            debug::bounds(&mut g, p, game(cam.pos), &parts.cars, &parts.props, object);
        }
        if let (true, Some((s, _))) = (l.lights, scene) {
            debug::lights(&mut g, s, game(cam.pos), &parts.cars, &parts.props, LIGHT_RANGE);
        }
        if let (true, Some((s, _))) = (l.emitters, scene) {
            debug::emitters(&mut g, s, game(cam.pos), LIGHT_RANGE);
        }
        if let (true, Some((s, _))) = (l.probes, scene) {
            // the sun the GPU volume is baked for (#198); rebaked when it turns (F11 sky turn, HDRI option)
            let sun = crate::render::view_look(view, s).sun_dir;
            if self.probes.as_ref().is_none_or(|(b, _)| glam::Vec3::from(*b).dot(glam::Vec3::from(sun)) < PROBE_SUN_TURN) {
                let v = crate::probes::ProbeVolume::bake_scene(s, &sess.race.world, glam::Vec3::from(sun));
                println!("probes: {} bricks, sun {:.2},{:.2},{:.2}, {}", v.bricks.len(), sun[0], sun[1], sun[2], v.stats);
                self.probes = Some((sun, v));
            }
            if let Some((_, vol)) = &self.probes {
                debug::probes(&mut g, vol, s.look.object_ambient, sun, game(cam.pos), PROBE_RANGE);
            }
        }
        if l.all_cars {
            for i in 0..sess.race.racers.len() {
                debug::car(&mut g, sess, i, true);
            }
        } else if l.car {
            debug::car(&mut g, sess, sess.focus, false);
        }
        if l.carwater {
            debug::carwater(&mut g, sess);
        }
        if l.roadwater {
            if let Some((m, w)) = sess.race.water() {
                debug::roadwater(&mut g, m, w, game(cam.pos));
            } else {
                let (m, w) = self.water.get_or_insert_with(|| dump_water_map(&sess.race.world));
                debug::roadwater(&mut g, m, w, game(cam.pos));
            }
        }
        if l.ai {
            let cache = self.track.get_or_insert_with(|| TrackCache::new(&sess.race));
            debug::ai(&mut g, sess, cache);
        }
        if l.track {
            let cache = self.track.get_or_insert_with(|| TrackCache::new(&sess.race));
            debug::track(&mut g, &sess.race, cache, game(cam.pos));
        }
        if l.collision {
            let cache = self.col.get_or_insert_with(|| ColCache::new(&sess.race.world));
            debug::collision(&mut g, &sess.race.world, cache, game(cam.pos), COL_RANGE, face);
        }
        g
    }

    /// Sim panel lines (bottom left).
    fn panel(&self, sess: Option<&Session>) -> Vec<String> {
        let Some(s) = sess.filter(|_| self.panel > 0) else { return Vec::new() };
        let mut out = debug::car_panel(s, s.focus);
        if self.panel > 1 {
            out.push(String::new());
            out.extend(debug::racers_panel(s));
        }
        out
    }
}

/// The COL face behind a crosshair hit on the visual world mesh (the collision mesh is
/// separate from the visual one: its surface around the hit).
fn col_hit(sess: &Session, cam: &Camera, hit: Option<Hit>) -> Option<motor_data::col::Hit> {
    let h = hit.filter(|h| matches!(h.target, Target::World { .. }))?;
    let (p, d) = (game(h.point), game(h.point - cam.pos).normalize_or_zero());
    sess.race.world.col.raycast((p - d * 0.5).to_array(), (p + d * 0.5).to_array())
}

/// The overlay lines of the wire style: its name and, in Check, the followed car's mesh counts
/// (each class in its mesh colour).
fn wire_lines(style: WireStyle, gpu: &Gpu, focus: Option<usize>, generated: bool) -> Vec<Line> {
    let mut out = vec![format!("wire style: {} (F4)", style.name()).into()];
    if let (WireStyle::Check, Some(slot)) = (style, focus) {
        if let Some(st) = gpu.wire_stats(slot * scene::CAR_MESHES, generated) {
            out.push(st.spans().into());
        }
    }
    out
}

/// The debug overlay's lines: frame rate, camera, and what the crosshair points at
/// (positions in game coordinates, as `--eye`/`--at` take them).
/// The F3 telemetry card's data (its rows are the old overlay's lines, `Telem::lines`).
/// The render mode's name for the status bar.
fn mode_name(m: RenderMode) -> &'static str {
    match m {
        RenderMode::Classic => "Classic",
        RenderMode::Remaster => "Remaster",
    }
}

/// The F5 rear mirror's rectangle in the window (x, y, w, h pixels): a strip at the top middle under the toolbar.
fn mirror_rect(size: (u32, u32), bar_h: f32) -> [f32; 4] {
    let (w, h) = (size.0 as f32 * 0.25, size.1 as f32 * 0.08);
    [(size.0 as f32 - w) * 0.5, 8.0 + bar_h, w, h]
}

/// Gizmo labels hide beyond the main view's far distance, as the scene does (None with the debug unlimited distance).
fn label_far(view_distance: f32, view: &View, cam: &Camera) -> Option<f32> {
    (!view.debug.unlimited).then(|| far_distance(view_distance, view, cam))
}

fn telemetry(fps: Option<f32>, track: u32, cam: &Camera, picker: &Picker, hit: Option<Hit>, sess: Option<&Session>) -> Telem {
    let xyz = |v: Vec3| {
        let g = game(v);
        format!("{:.2}, {:.2}, {:.2}", g.x, g.y, g.z)
    };
    let arr = |v: Vec3| {
        let g = game(v);
        [g.x, g.y, g.z]
    };
    let mut t = Telem { fps, track, rows: vec![Row { cap: "camera", val: Val::Xyz(arr(cam.pos), None), line: format!("camera: {}", xyz(cam.pos)) }] };
    // the scene objects' clock: `--sim-seconds` takes the seconds to shoot the same moment
    if let Some(s) = sess {
        let (clock, frame) = s.race.props.clock();
        t.rows.push(Row { cap: "time", val: Val::Time(clock as f64, frame), line: format!("time: {clock:.3} s  prop frame {frame:.1}") });
    }
    let Some(h) = hit else {
        t.rows.push(Row { cap: "target", val: Val::Text("-".into()), line: "target: -".into() });
        return t;
    };
    t.rows.push(Row { cap: "target", val: Val::Xyz(arr(h.point), Some(format!("{:.1} m", h.t))), line: format!("target: {}  ({:.1} m)", xyz(h.point), h.t) });
    t.rows.push(Row { cap: "object", val: Val::Xyz(arr(h.origin), None), line: format!("object: {}", xyz(h.origin)) });
    let mut label = picker.label(h.target);
    if let (Target::Car { slot, .. }, Some(s)) = (h.target, sess) {
        if let Some(r) = s.race.racers.get(slot) {
            label += &format!(", driver {}", r.driver.name);
        }
    }
    t.rows.push(Row { cap: "label", val: Val::Text(label.clone()), line: format!("label: {label}") });
    if let Some((c, s)) = sess.and_then(|s| col_hit(s, cam, hit).map(|c| (c, s))) {
        let w = &s.race.world;
        let surface = w.materials.get(w.material_of(c.material)).map_or("?", |m| m.name.as_str());
        t.rows.push(Row { cap: "surface", val: Val::Text(surface.to_string()), line: format!("surface: {surface}") });
        t.rows.push(Row { cap: "face", val: Val::Text(format!("{} · normal {:.2}, {:.2}, {:.2}", c.face, c.normal[0], c.normal[1], c.normal[2])), line: format!("col face {} normal {:.2}, {:.2}, {:.2}", c.face, c.normal[0], c.normal[1], c.normal[2]) });
    }
    t
}

fn info_lines(fps: Option<f32>, track: u32, cam: &Camera, picker: &Picker, hit: Option<Hit>, sess: Option<&Session>) -> Vec<String> {
    telemetry(fps, track, cam, picker, hit, sess).lines()
}

/// Where a key binding applies.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Ctx {
    Any,
    /// race camera (driving)
    Race,
    /// free camera
    Free,
    /// world editor open (checked before the others)
    World,
    /// #791 Edit Mesh of a ground piece (checked before `World`)
    Mesh,
}

#[derive(Clone, Copy, PartialEq)]
enum Act {
    Escape,
    FreeCam,
    Overlay,
    Wireframe,
    WireframeBack,
    Mirror,
    Pause,
    Step,
    Slower,
    Faster,
    Focus,
    Inspect,
    Panel,
    CarGizmos,
    TrackGizmos,
    ColGizmos,
    BoundGizmos,
    LightGizmos,
    ProbeGizmos,
    Shade,
    RenderPanel,
    Browse,
    BrowseUp,
    BrowseDown,
    BrowseFirst,
    BrowseLast,
    Jump,
    Screenshot,
    Cross,
    Tune,
    RacingLine,
    Fog,
    Shadows,
    CarShading,
    Halos,
    Camera,
    Mode,
    Paint,
    Lights,
    Flashlight,
    Msaa,
    Grade,
    Respawn,
    /// free camera: the arrow keys drive the followed car (#60)
    DriveFree,
    ResetCamera,
    Restart,
    Darker,
    Brighter,
    NextCar,
    /// track = position of the key in `keys` + 1
    Track,
    /// car = index + 1 (menu only)
    Car,
    MenuBar,
    Transport,
    /// the top bar's speaker button: the viewer's race sound / the track's music on or off (#495)
    Sound,
    Music,
    /// the speaker button's engine sound: Classic <-> Enhanced
    Engine,
    /// View > Show > Solid: opaque panels, no scene frost (#395)
    SolidUi,
    /// ghost view window open / closed, next camera, camera `PoseCam::MODES[i]`, clear the ghost
    GhostWindow,
    GhostCam,
    GhostCamSet,
    /// what the ghost view follows: 0 the ghost, n the car in grid slot n - 1
    GhostFollow,
    GhostClear,
    /// the recorded run saved as a repro file / the `.mhr` of `Replays` number i opened (#60)
    SaveRun,
    OpenRun,
    /// world editor on / off
    WorldToggle,
    /// world editor command
    World(Cmd),
    /// start a new fill piece: `Kind::ALL[i]`
    WorldNew,
    /// REMASTER the cars rebuilt from their body recipes (#183)
    ReloadCars,
    /// REMASTER (#292): the followed car's generated body to `Exports/carNN.obj`
    ExportBody,
    /// REMASTER (#540): the followed car as a model-file blueprint to `Exports/carNN.glb`
    ExportBlueprint,
    /// the followed car drawn with the other model, original <-> generated
    SwapMesh,
    /// Cine editor (#152): a static camera / a path key at the free camera, the preview's next mode, a shot of the
    /// selected camera at the clock
    CineAddCam,
    CineGizmo(fill_gizmo::Mode),
    CineAddKey,
    CinePreview,
    CineSave,
    CineCut,
    CineUndo,
    CineRedo,
    /// Ctrl+Z / Ctrl+Y: the dock's edits, or the Cine sequence's (`App::act`)
    Undo,
    Redo,
    /// F1: the command search (#436, `command.rs`)
    Command,
}

/// One key binding: the dispatch and the menu bar's shortcut texts both come from `BINDS`.
struct Bind {
    keys: &'static [KeyCode],
    name: &'static str,
    ctx: Ctx,
    act: Act,
    /// modifiers that must be held (`CTRL`, `SHIFT`, or neither)
    mods: u8,
}

impl Bind {
    /// What the key does, for the Help menu's full list.
    fn label(&self) -> &'static str {
        match self.act {
            Act::Escape => "release mouse / exit",
            Act::FreeCam => "free camera",
            Act::Overlay => "telemetry",
            Act::Cross => "target cross",
            Act::Wireframe => "wire style",
            Act::WireframeBack => "wire style back",
            Act::Mirror => "rear mirror",
            Act::Pause => "pause",
            Act::Step => "single step",
            Act::Slower => "slower",
            Act::Faster => "faster",
            Act::Focus => "follow next car",
            Act::Inspect => "inspect / pin target",
            Act::Panel => "sim panel",
            Act::CarGizmos => "car gizmos",
            Act::TrackGizmos => "track gizmos",
            Act::ColGizmos => "collision faces",
            Act::BoundGizmos => "bounding volumes",
            Act::LightGizmos => "light ranges",
            Act::ProbeGizmos => "irradiance probes",
            Act::Shade => "shading view",
            Act::RenderPanel => "render panel",
            Act::Browse => "data browser",
            Act::BrowseUp => "browser previous",
            Act::BrowseDown => "browser next",
            Act::BrowseFirst => "browser first",
            Act::BrowseLast => "browser last",
            Act::Jump => "jump to object",
            Act::Screenshot => "screenshot",
            Act::Tune => "properties pane",
            Act::RacingLine => "racing line",
            Act::Fog => "fog",
            Act::Shadows => "shadows",
            Act::CarShading => "car shading",
            Act::Halos => "halos",
            Act::Camera => "race camera",
            Act::Mode => "Classic / Remaster",
            Act::Paint => "Enhanced paint",
            Act::Lights => "dynamic lights",
            Act::Flashlight => "flashlight",
            Act::Msaa => "MSAA",
            Act::Grade => "colour grade",
            Act::Respawn => "respawn",
            Act::DriveFree => "drive the followed car (arrows)",
            Act::ResetCamera => "reset free camera",
            Act::Restart => "restart race",
            Act::Darker => "darker",
            Act::Brighter => "brighter",
            Act::NextCar => "next car",
            Act::Track => "track",
            Act::Car => "car",
            Act::MenuBar => "toolbar",
            Act::Transport => "transport bar",
            Act::Sound => "race sound",
            Act::Music => "track music",
            Act::Engine => "engine sound",
            Act::SolidUi => "solid panels",
            Act::GhostWindow => "ghost view window",
            Act::GhostCam => "ghost view: next camera",
            Act::GhostCamSet => "ghost view: camera",
            Act::GhostFollow => "ghost view: follow",
            Act::GhostClear => "clear ghost",
            Act::CineAddCam => "cine: camera here",
            Act::CineGizmo(fill_gizmo::Mode::Rotate) => "cine: rotate gizmo (the camera's own axes)",
            Act::CineGizmo(_) => "cine: move gizmo",
            Act::CineAddKey => "cine: path key here",
            Act::CinePreview => "cine: preview off / on air / selected",
            Act::CineSave => "cine: save the sequence",
            Act::CineCut => "cine: cut to the selected camera",
            Act::CineUndo => "cine: undo",
            Act::CineRedo => "cine: redo",
            Act::Undo => "undo (the dock's edits, or the Cine sequence)",
            Act::Redo => "redo",
            Act::Command => "command search",
            Act::SaveRun => "save run",
            Act::OpenRun => "open run",
            Act::WorldToggle => "world editor",
            Act::ReloadCars => "reload car recipes",
            Act::ExportBody => "export car body (.obj)",
            Act::ExportBlueprint => "export car blueprint (.glb)",
            Act::SwapMesh => "swap mesh (original / generated)",
            Act::WorldNew => "new world piece",
            Act::World(c) => match c {
                Cmd::Save => "world: save",
                Cmd::Reload => "world: reload",
                Cmd::Undo => "world: undo",
                Cmd::Redo => "world: redo",
                Cmd::Delete => "world: delete piece",
                Cmd::Duplicate => "world: duplicate piece",
                Cmd::Generate => "world: generate",
                Cmd::Holes => "world: hole finder",
                Cmd::Step(d) if d < 0 => "world: previous piece",
                Cmd::Step(_) => "world: next piece",
                Cmd::Start(_) => "world: new piece",
                Cmd::Finish => "world: finish piece",
                Cmd::Back => "world: remove last point",
                Cmd::Gizmo(fill_gizmo::Mode::Handles) => "world: handles only",
                Cmd::Gizmo(fill_gizmo::Mode::Move) => "world: move gizmo",
                Cmd::Gizmo(fill_gizmo::Mode::Rotate) => "world: rotate gizmo",
                Cmd::Gizmo(fill_gizmo::Mode::Scale) => "world: scale gizmo",
                Cmd::Level => "world: level selected piece",
                Cmd::MatchTint(_) => "world: match cliff tint to a track texture",
                Cmd::Mesh(m) => match m {
                    MeshCmd::Toggle => "edit mesh: leave",
                    MeshCmd::Mode(MeshMode::Vertex) => "edit mesh: vertex select",
                    MeshCmd::Mode(MeshMode::Edge) => "edit mesh: edge select",
                    MeshCmd::Mode(MeshMode::Face) => "edit mesh: face select",
                    MeshCmd::All => "edit mesh: select all",
                    MeshCmd::None => "edit mesh: select none",
                    MeshCmd::Grab => "edit mesh: grab",
                    MeshCmd::Height => "edit mesh: grab the height",
                    MeshCmd::Confirm => "edit mesh: keep the grab",
                    MeshCmd::Delete => "edit mesh: delete the selection",
                    MeshCmd::Dissolve => "edit mesh: dissolve vertices",
                    MeshCmd::Knife => "edit mesh: knife",
                    MeshCmd::Connect => "edit mesh: connect two vertices",
                    MeshCmd::Subdivide => "edit mesh: subdivide edges",
                    MeshCmd::Magnet => "edit mesh: world-edge magnet on / off",
                },
            },
        }
    }
}

/// Modifier bits of a binding. Alt is bound only in Edit Mesh (Alt+A, as Blender; #791); elsewhere a key with Alt held
/// runs as without it (Alt+F4, AltGr layouts).
const CTRL: u8 = 1;
const SHIFT: u8 = 2;
const ALT: u8 = 4;

const fn bind(keys: &'static [KeyCode], name: &'static str, ctx: Ctx, act: Act) -> Bind {
    Bind { keys, name, ctx, act, mods: 0 }
}

/// A binding that needs `mods` held; `name` includes them ("Ctrl+Z").
const fn bind_mod(mods: u8, keys: &'static [KeyCode], name: &'static str, ctx: Ctx, act: Act) -> Bind {
    Bind { keys, name, ctx, act, mods }
}

/// The binding for `code` with `mods` held in `ctx`, the Edit Mesh table first (`mesh`), then the world editor's
/// (`fill`). Exact modifiers win; then the key without Alt; Shift alone also runs a plain key (Shift is the free camera's
/// "fast", so it must not block other keys).
fn find_bind(code: KeyCode, mods: u8, ctx: Ctx, fill: bool, mesh: bool) -> Option<&'static Bind> {
    let of = |c: Ctx, m: u8| BINDS.iter().find(|b| b.mods == m && b.ctx == c && b.keys.contains(&code));
    let exact = |m: u8| {
        mesh.then(|| of(Ctx::Mesh, m)).flatten().or_else(|| fill.then(|| of(Ctx::World, m)).flatten()).or_else(|| of(ctx, m)).or_else(|| of(Ctx::Any, m))
    };
    let m = mods & !ALT;
    exact(mods).or_else(|| (mods & ALT != 0).then(|| exact(m)).flatten()).or_else(|| if m == SHIFT { exact(0) } else { None })
}

use KeyCode as K;
const BINDS: &[Bind] = &[
    bind(&[K::KeyR], "R", Ctx::Race, Act::Respawn),
    bind(&[K::Backspace], "Backspace", Ctx::Race, Act::Restart),
    bind(&[K::KeyV], "V", Ctx::Race, Act::Camera),
    bind(&[K::KeyR], "R", Ctx::Free, Act::ResetCamera),
    bind(&[K::KeyB], "B", Ctx::Free, Act::DriveFree),
    bind(&[K::Tab], "Tab", Ctx::Any, Act::FreeCam),
    bind(&[K::Space], "Space", Ctx::Any, Act::Pause),
    bind(&[K::Period], ".", Ctx::Any, Act::Step),
    bind(&[K::Minus], "-", Ctx::Any, Act::Slower),
    bind(&[K::Equal], "=", Ctx::Any, Act::Faster),
    bind(&[K::KeyN], "N", Ctx::Any, Act::Focus),
    bind(&[K::KeyI], "I", Ctx::Any, Act::Inspect),
    bind(&[K::F6], "F6", Ctx::Any, Act::Panel),
    bind(&[K::F7], "F7", Ctx::Any, Act::CarGizmos),
    bind(&[K::F8], "F8", Ctx::Any, Act::TrackGizmos),
    bind(&[K::F2], "F2", Ctx::Any, Act::ColGizmos),
    bind(&[K::KeyZ], "Z", Ctx::Any, Act::BoundGizmos),
    bind(&[K::KeyX], "X", Ctx::Any, Act::LightGizmos),
    bind(&[K::F10], "F10", Ctx::Any, Act::Shade),
    bind_mod(SHIFT, &[K::F1], "Shift+F1", Ctx::Any, Act::RenderPanel),
    bind(&[K::KeyT], "T", Ctx::Any, Act::Browse),
    bind(&[K::PageUp], "PgUp", Ctx::Any, Act::BrowseUp),
    bind(&[K::PageDown], "PgDn", Ctx::Any, Act::BrowseDown),
    bind(&[K::Home], "Home", Ctx::Any, Act::BrowseFirst),
    bind(&[K::End], "End", Ctx::Any, Act::BrowseLast),
    bind(&[K::Enter, K::NumpadEnter], "Enter", Ctx::Any, Act::Jump),
    bind(&[K::F12], "F12", Ctx::Any, Act::Screenshot),
    bind(&[K::Backquote, K::F11], "` / F11", Ctx::Any, Act::Tune),
    bind(&[K::Digit1, K::Digit2, K::Digit3, K::Digit4, K::Digit5, K::Digit6, K::Digit7, K::Digit8], "1-8", Ctx::Any, Act::Track),
    bind(&[K::KeyC], "C", Ctx::Any, Act::NextCar),
    bind(&[K::KeyL], "L", Ctx::Any, Act::RacingLine),
    bind(&[K::KeyF], "F", Ctx::Any, Act::Fog),
    bind(&[K::KeyH], "H", Ctx::Any, Act::Shadows),
    bind(&[K::KeyM], "M", Ctx::Any, Act::CarShading),
    bind(&[K::KeyG], "G", Ctx::Any, Act::Halos),
    bind(&[K::F9], "F9", Ctx::Any, Act::Mode),
    bind(&[K::KeyK], "K", Ctx::Any, Act::Paint),
    bind(&[K::KeyJ], "J", Ctx::Any, Act::Lights),
    bind_mod(CTRL, &[K::KeyF], "Ctrl+F", Ctx::Any, Act::Flashlight),
    bind(&[K::KeyU], "U", Ctx::Any, Act::Msaa),
    bind(&[K::KeyO], "O", Ctx::Any, Act::Grade),
    bind(&[K::BracketLeft], "[", Ctx::Any, Act::Darker),
    bind(&[K::BracketRight], "]", Ctx::Any, Act::Brighter),
    bind(&[K::F3], "F3", Ctx::Any, Act::Overlay),
    bind(&[K::F4], "F4", Ctx::Any, Act::Wireframe),
    bind_mod(SHIFT, &[K::F4], "Shift+F4", Ctx::Any, Act::WireframeBack),
    bind(&[K::F5], "F5", Ctx::Any, Act::Mirror),
    bind(&[K::Backslash], "\\", Ctx::Any, Act::MenuBar),
    bind_mod(SHIFT, &[K::Backslash], "Shift+\\", Ctx::Any, Act::Transport),
    bind(&[K::KeyY], "Y", Ctx::Any, Act::GhostWindow),
    bind_mod(SHIFT, &[K::KeyY], "Shift+Y", Ctx::Any, Act::GhostCam),
    bind(&[K::Escape], "Esc", Ctx::Any, Act::Escape),
    bind(&[K::F1], "F1", Ctx::Any, Act::Command),
    // fill editor (12-world-fill 12.5): Ctrl / Ctrl+Shift keep the single keys free
    bind_mod(CTRL, &[K::KeyE], "Ctrl+E", Ctx::Any, Act::WorldToggle),
    bind_mod(CTRL | SHIFT, &[K::KeyR], "Ctrl+Shift+R", Ctx::Any, Act::ReloadCars),
    bind_mod(CTRL | SHIFT, &[K::KeyG], "Ctrl+Shift+G", Ctx::Any, Act::SwapMesh),
    bind_mod(CTRL, &[K::KeyK], "Ctrl+K", Ctx::Any, Act::CineAddCam),
    bind_mod(CTRL | SHIFT, &[K::KeyK], "Ctrl+Shift+K", Ctx::Any, Act::CineAddKey),
    bind_mod(CTRL, &[K::KeyP], "Ctrl+P", Ctx::Any, Act::CinePreview),
    // the world editor's own Ctrl+S (Ctx::World) wins while it is open
    bind_mod(CTRL, &[K::KeyS], "Ctrl+S", Ctx::Any, Act::CineSave),
    // the world editor's own Ctrl+Z / Ctrl+Y (Ctx::World) win while it is open
    bind_mod(CTRL, &[K::KeyZ], "Ctrl+Z", Ctx::Any, Act::Undo),
    bind_mod(CTRL, &[K::KeyY], "Ctrl+Y", Ctx::Any, Act::Redo),
    bind_mod(CTRL | SHIFT, &[K::KeyZ], "Ctrl+Shift+Z", Ctx::Any, Act::Redo),
    bind_mod(CTRL, &[K::KeyW], "Ctrl+W", Ctx::Any, Act::CineGizmo(fill_gizmo::Mode::Move)),
    bind_mod(CTRL, &[K::KeyT], "Ctrl+T", Ctx::Any, Act::CineGizmo(fill_gizmo::Mode::Rotate)),
    bind_mod(CTRL, &[K::KeyS], "Ctrl+S", Ctx::World, Act::World(Cmd::Save)),
    bind_mod(CTRL, &[K::KeyR], "Ctrl+R", Ctx::World, Act::World(Cmd::Reload)),
    bind_mod(CTRL, &[K::KeyZ], "Ctrl+Z", Ctx::World, Act::World(Cmd::Undo)),
    bind_mod(CTRL, &[K::KeyY], "Ctrl+Y", Ctx::World, Act::World(Cmd::Redo)),
    bind_mod(CTRL | SHIFT, &[K::KeyZ], "Ctrl+Shift+Z", Ctx::World, Act::World(Cmd::Redo)),
    bind_mod(CTRL, &[K::KeyD], "Ctrl+D", Ctx::World, Act::World(Cmd::Duplicate)),
    bind(&[K::Delete], "Delete", Ctx::World, Act::World(Cmd::Delete)),
    bind_mod(CTRL, &[K::KeyG], "Ctrl+G", Ctx::World, Act::World(Cmd::Generate)),
    bind_mod(CTRL, &[K::KeyH], "Ctrl+H", Ctx::World, Act::World(Cmd::Holes)),
    bind_mod(CTRL, &[K::KeyQ], "Ctrl+Q", Ctx::World, Act::World(Cmd::Gizmo(fill_gizmo::Mode::Handles))),
    bind_mod(CTRL, &[K::KeyW], "Ctrl+W", Ctx::World, Act::World(Cmd::Gizmo(fill_gizmo::Mode::Move))),
    bind_mod(CTRL, &[K::KeyT], "Ctrl+T", Ctx::World, Act::World(Cmd::Gizmo(fill_gizmo::Mode::Rotate))),
    bind_mod(CTRL, &[K::KeyB], "Ctrl+B", Ctx::World, Act::World(Cmd::Gizmo(fill_gizmo::Mode::Scale))),
    bind_mod(CTRL, &[K::Digit1, K::Digit2, K::Digit3, K::Digit4, K::Digit5, K::Digit6, K::Digit7, K::Digit8, K::Digit9, K::Digit0], "Ctrl+1-0", Ctx::World, Act::WorldNew),
    bind(&[K::Enter, K::NumpadEnter], "Enter", Ctx::World, Act::World(Cmd::Finish)),
    bind(&[K::Backspace], "Backspace", Ctx::World, Act::World(Cmd::Back)),
    bind_mod(CTRL, &[K::PageUp], "Ctrl+PgUp", Ctx::World, Act::World(Cmd::Step(-1))),
    bind_mod(CTRL, &[K::PageDown], "Ctrl+PgDn", Ctx::World, Act::World(Cmd::Step(1))),
    // #791 Edit Mesh of a ground (Blender's keys; Tab with a ground selected enters it, `Act::FreeCam`)
    bind(&[K::Tab], "Tab", Ctx::Mesh, Act::World(Cmd::Mesh(MeshCmd::Toggle))),
    bind_mod(SHIFT, &[K::Tab], "Shift+Tab", Ctx::Mesh, Act::World(Cmd::Mesh(MeshCmd::Magnet))),
    bind(&[K::Digit1], "1", Ctx::Mesh, Act::World(Cmd::Mesh(MeshCmd::Mode(MeshMode::Vertex)))),
    bind(&[K::Digit2], "2", Ctx::Mesh, Act::World(Cmd::Mesh(MeshCmd::Mode(MeshMode::Edge)))),
    bind(&[K::Digit3], "3", Ctx::Mesh, Act::World(Cmd::Mesh(MeshCmd::Mode(MeshMode::Face)))),
    bind(&[K::KeyA], "A", Ctx::Mesh, Act::World(Cmd::Mesh(MeshCmd::All))),
    bind_mod(ALT, &[K::KeyA], "Alt+A", Ctx::Mesh, Act::World(Cmd::Mesh(MeshCmd::None))),
    bind(&[K::KeyG], "G", Ctx::Mesh, Act::World(Cmd::Mesh(MeshCmd::Grab))),
    bind(&[K::KeyZ], "Z", Ctx::Mesh, Act::World(Cmd::Mesh(MeshCmd::Height))),
    bind(&[K::Enter, K::NumpadEnter], "Enter", Ctx::Mesh, Act::World(Cmd::Mesh(MeshCmd::Confirm))),
    bind(&[K::KeyX, K::Delete], "X / Delete", Ctx::Mesh, Act::World(Cmd::Mesh(MeshCmd::Delete))),
    bind_mod(CTRL, &[K::KeyX], "Ctrl+X", Ctx::Mesh, Act::World(Cmd::Mesh(MeshCmd::Dissolve))),
    bind(&[K::KeyK], "K", Ctx::Mesh, Act::World(Cmd::Mesh(MeshCmd::Knife))),
    bind(&[K::KeyJ], "J", Ctx::Mesh, Act::World(Cmd::Mesh(MeshCmd::Connect))),
];

/// An action's key in `BINDS` (menu shortcut text).
fn mtime(p: &Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(p).ok().and_then(|m| m.modified().ok())
}

fn key_name(act: Act) -> &'static str {
    BINDS.iter().find(|b| b.act == act).map_or("", |b| b.name)
}

/// Held keys (not in `BINDS`), for the Help menu.
const HELD_FREE: &[(&str, &str)] =
    &[("WASD", "move"), ("Q / E", "down / up"), ("Shift", "fast"), ("Shift+wheel", "speed"), ("mouse, arrows", "look"), (", /", "rewind / forward (held)")];
const HELD_RACE: &[(&str, &str)] = &[("Up/W Down/S", "throttle / brake"), ("Left/A Right/D", "steer"), ("B", "look back"), (", /", "rewind / forward (held)")];

/// The ghost window's view of the scene: every racer drawn except the one the camera sits in,
/// and the ghost unless the camera is inside it.
fn ghost_scene(parts: &mut FrameParts, sess: &Session, g: Option<&ViewerGhost>, mode: CamMode, follow: Follow) {
    let inside = mode.hides_car();
    parts.cars = sess.models_hiding(match follow {
        Follow::Car(i) if inside => Some(i),
        _ => None,
    });
    parts.hidden.clear();
    parts.ghost = g.filter(|_| !(inside && follow == Follow::Ghost)).map_or_else(Vec::new, |g| g.models(sess));
}

/// The Ghost page of the Properties pane: the saved ghosts and recordings, a path field.
fn ghost_page(ui: &mut egui::Ui, path: &mut String, msg: &str, files: &mut Option<Vec<ghost::Entry>>, cur: Option<&ViewerGhost>, load: &mut Option<PathBuf>) {
    ui.label("A Time Attack lap (.ghl) or a race recording (.mhr), drawn as a ghost car. The session switches to its track and car.");
    ui.horizontal(|ui| {
        ui.text_edit_singleline(path);
        if ui.add_enabled(!path.trim().is_empty(), egui::Button::new("load")).clicked() {
            *load = Some(PathBuf::from(path.trim()));
        }
    });
    if !msg.is_empty() {
        ui.weak(msg);
    }
    if let Some(g) = cur {
        ui.separator();
        ui.label(format!("{}: car {}, track {}, lap {:.2} s, {} poses", g.name, g.car, g.track_no.map_or("?".into(), |t| t.to_string()), g.track.lap_ms as f32 / 1000.0, g.track.poses.len()));
    }
    ui.separator();
    ui.horizontal(|ui| {
        ui.strong("saved");
        if ui.small_button("refresh").clicked() {
            *files = None;
        }
    });
    match files.as_deref() {
        Some([]) => {
            ui.weak("none in the Ghosts and Replays folders of motorhead's settings directory");
        }
        Some(list) => {
            for e in list {
                if ui.button(&e.name).clicked() {
                    *path = e.path.display().to_string();
                    *load = Some(e.path.clone());
                }
            }
        }
        None => {}
    }
}

/// Copy texture `layer` into the atlas preview slot and upload it.
fn upload_preview(gpu: &Gpu, assets: &mut Assets, slot: Rect, s: &scene::Scene, layer: usize) {
    if let Some(px) = s.layers.get(layer) {
        if let Some(r) = assets.atlas.put(slot, "preview", TEX, TEX, px) {
            gpu.update_ui(&assets.atlas, r);
        }
    }
}

/// `--car-states FILE` (#275, `re-notes/tools/pixmatch.py`): one line per grid slot, `slot x y z m0..m8 vx vy vz wx wy wz
/// ext0..ext3 steer` as a trace row of `orig_peek.py` (model origin, rotation rows, body-frame velocities, spring extensions);
/// `#` starts a comment. Set after the shot's sim seconds, with no step afterwards.
fn set_car_states(ss: &mut Session, path: &Path) -> Result<(), String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("--car-states {}: {e}", path.display()))?;
    for (ln, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let bad = || format!("--car-states line {}: slot x y z m0..m8 vx vy vz wx wy wz ext0..ext3 steer", ln + 1);
        let v: Vec<f32> = line.split_whitespace().map(|c| c.parse()).collect::<Result<_, _>>().map_err(|_| bad())?;
        if v.len() != 24 {
            return Err(bad());
        }
        let v3 = |i: usize| Vec3::new(v[i], v[i + 1], v[i + 2]);
        let slot = v[0] as usize;
        let r = ss.race.racers.get_mut(slot).ok_or_else(|| format!("--car-states line {}: no slot {slot}", ln + 1))?;
        r.car.set_traced_pose(v3(1), glam::Mat3::from_cols(v3(4), v3(7), v3(10)), v3(13), v3(16), None);
        r.car.wheel_ext = [v[19], v[20], v[21], v[22]];
        r.car.steer_smooth = v[23];
        ss.race.sync_view_pose(slot);
    }
    Ok(())
}

/// `--wgsl NAME=VALUE`: the shader overrides of this run. They count for shader modules built from now on.
fn set_wgsl(list: &[(String, String)]) -> Result<(), String> {
    for (n, v) in list {
        let e = crate::consts::CATALOG.iter().find(|e| e.kind == motor_tune::catalog::Kind::Wgsl && e.name == n).ok_or_else(|| format!("--wgsl: no shader constant {n}"))?;
        motor_tune::wgsl::set(e.file, e.name, Some(v));
    }
    Ok(())
}

fn shot(a: &Args, path: Option<&Path>, profile: Profile) -> Result<(), String> {
    // a ghost brings its own track and car along (its meshes draw it)
    let mut ghost = a.ghost.as_ref().map(|p| ViewerGhost::load(&a.root, p)).transpose()?;
    let run = a.replay.as_ref().map(|p| Recording::load(p)).transpose()?;
    // --cine FILE --cine-edit (#152): the sequence's race in the editor, its clock at --at-time
    let mut cine_file = if a.cine_edit {
        let p = cine_edit::resolve(&a.root, a.cine.as_deref().ok_or("--cine-edit needs --cine FILE")?);
        let (q, warns) = cine_edit::open(&p)?;
        for w in &warns {
            eprintln!("{}: {w}", p.display());
        }
        Some((q, p))
    } else {
        None
    };
    // the sequence's race first: a `Recording` sets its track and cars (#423)
    let mut cine_race = cine_file.as_mut().map(|(q, _)| crate::cine_render::race(&a.root, &mut q.race, q.fps, a.view().mode == RenderMode::Remaster)).transpose()?;
    let (track, car) = match (&run, &ghost, &cine_file) {
        (_, _, Some((q, _))) => (q.race.track, q.race.cars.last().copied().unwrap_or(1)),
        (Some(r), _, _) => (r.header.track, run_car(r)),
        (_, Some(g), _) => (g.track_no.unwrap_or(a.track), g.car),
        _ => (a.track, a.car),
    };
    // --paint: the followed car's slot (the last without --focus, `Session::with_field`)
    let lineup = a.lineup.clone().unwrap_or_else(|| drive::lineup(car));
    let paint = a.paint.map(|c| (a.focus.unwrap_or(lineup.len() - 1), scene::CarPaint { colours: c, finish: a.car_finish }));
    let (mut s, mut sess) = match (&run, &cine_file) {
        (_, Some(_)) => {
            let (s, ss) = cine_race.take().ok_or("no cine race")?;
            (s, Some(ss))
        }
        (Some(r), _) => {
            let (s, ss, _) = load_run(&a.root, r)?;
            (s, Some(ss))
        }
        (None, None) => load(&a.root, track, &lineup, false, a.difficulty, a.ai_style, a.weather, a.view().world_fill(), paint.as_slice(), a.world_colours.as_deref()).ok_or("could not load track")?,
    };
    // #706: the world of a network race
    if let (true, Some(ss)) = (a.net_scene, sess.as_mut()) {
        ss.race.props.drop_for_net(track);
    }
    // #712: the greatscott cheat's hovering cars
    if let Some(ss) = sess.as_mut() {
        ss.race.set_hover(a.hover);
        // #719: the podium emblem without a finish
        ss.force_emblem = a.emblem;
    }
    // a recorded run shows `--seek S` (else `--sim-seconds`); a fresh race is stepped that long
    let at = if run.is_some() { a.seek.unwrap_or(a.sim_seconds) } else { a.sim_seconds };
    // the editor: its race second at the clock (the water and wind clock)
    let at = cine_file.as_ref().map_or(at, |(q, _)| crate::cine::race_secs(q, a.at_time.unwrap_or(0.0)));
    let mut cine = cine_file.map(|(q, p)| {
        let mut ed = CineEdit::default();
        let race = q.race.clone();
        ed.set(q, Some(p));
        ed.restart(race);
        ed.preview = a.cine_preview;
        ed.gizmo = a.cine_gizmo;
        ed.sel = a.cine_sel.min(ed.seq.as_ref().map_or(0, |q| q.cameras.len().saturating_sub(1)));
        ed
    });
    // `--menu cine` alone: the editor without a sequence, so its shelf (New / Open… / Save / Close, "no sequence") can be shot
    if cine.is_none() && a.menu == Some(RTab::Cine) {
        cine = Some(CineEdit::default());
    }
    if let Some(ss) = sess.as_mut() {
        ss.cam = a.cam;
        if let Some(f) = a.focus.filter(|&f| f < ss.race.racers.len()) {
            ss.focus = f;
        }
        ss.fx.remaster = a.view().mode == crate::render::RenderMode::Remaster;
        ss.fx.car_water = a.view().remaster.car_water;
        ss.grime.force = a.car_grime;
        ss.grime.force_air = a.car_air;
        ss.water.force_accel = a.car_accel;
        ss.water.trace = a.layers.carwater;
        ss.lens.force = a.cam_wet;
        ss.lightning_force = a.lightning;
        // REMASTER rain (#641 phase 2): the lens's shelter is cast while the race is stepped, so the source is there first
        if ss.race.world.wet {
            ss.share_shelter(&s);
        }
        let dt = 1.0 / 60.0;
        if let Some(ed) = cine.as_mut() {
            // frame by frame from 0, as the render: the director's cameras have the same history (a recording brings
            // its own timeline, #423)
            if !ss.replay {
                ss.record_timeline();
            }
            let step = 1.0 / ed.seq.as_ref().map_or(60, |q| q.fps.max(1)) as f32;
            // the editor's clock stops at the sequence's End
            let to = a.at_time.unwrap_or(0.0).min(ed.seq.as_ref().and_then(|q| q.end).unwrap_or(f32::MAX));
            ed.frame(ss, 0.0);
            while ed.t + step * 0.5 < to {
                ed.frame(ss, step);
            }
            if let Some((_, slot, hide)) = ed.preview_cam() {
                ss.focus = slot;
                ss.cam = if hide { CamMode::InCar } else { CamMode::Chase };
            }
        } else if run.is_some() {
            ss.seek(at as f64);
        } else {
            if a.seek.is_some() {
                ss.record_timeline();
            }
            // #577: with the `ai` layer a headless run writes each Rivals car's change of mode with the sim time, to find
            // the moment of an attack or a side-by-side pair for a shot
            let mut said: Vec<String> = Vec::new();
            // REMASTER #703: the lens's drops reach the side edges of a shot wider than 21:9
            ss.lens.aspect = a.size.0 as f32 / a.size.1.max(1) as f32;
            for k in 0..(a.sim_seconds / dt) as usize {
                ss.step(dt, Input::default());
                if a.layers.ai && ss.race.ai_style() == AiStyle::Rivals {
                    said.resize(ss.race.racers.len(), String::new());
                    for (slot, r) in ss.race.racers.iter().enumerate().filter(|(_, r)| !r.human && r.net.is_none()) {
                        let how = debug::ai_label(&ss.race, r.ai.racecraft());
                        // the label without its metres: one line per change of mode, side or target
                        let key = how.rsplit_once(' ').filter(|(_, m)| *m == "m").map_or(how.as_str(), |(head, _)| head.rsplit_once(' ').map_or(head, |(h, _)| h)).to_string();
                        if said[slot] != key {
                            eprintln!("ai {:7.2} s  slot {slot} {}: {how}", (k + 1) as f32 * dt, r.driver.nick);
                            said[slot] = key;
                        }
                    }
                }
            }
            if let Some(to) = a.seek {
                ss.seek(to as f64);
            }
            if let Some(p) = &a.car_states {
                set_car_states(ss, p)?;
            }
        }
        println!("{}", ss.hud());
        if let Some(g) = ghost.as_mut() {
            g.sync = a.ghost_sync;
            g.clock_ms = at as f64 * 1000.0;
            if g.slot(ss).is_none() {
                eprintln!("ghost: car {} is not on the grid", g.car);
            }
        }
        if a.dump {
            println!("{}", debug::car_panel(ss, ss.focus).join("\n"));
            // DEBUG (#531): how far each tyre of the focus car, as drawn in the shot's mode, is above (+) or in (-) the road
            let gaps = ss.tyre_gaps(&s, ss.focus, a.view().generated_cars());
            println!("tyre gap cm  {}", ["FL", "FR", "BR", "BL"].iter().zip(gaps).map(|(n, g)| g.map_or(format!("{n}   -"), |g| format!("{n} {:+.1}", g * 100.0))).collect::<Vec<_>>().join("  "));
            println!("{}", debug::racers_panel(ss).join("\n"));
            // where the marks are (game coordinates, view z negated): aim --eye/--at here
            let marks = ss.skid_marks(true);
            let spots: Vec<String> = marks.chunks(6).step_by((marks.len() / 6 / 8).max(1)).map(|q| format!("kind {} ({:.0}, {:.1}, {:.0})", q[0].env, q[0].pos[0], q[0].pos[1], -q[0].pos[2])).collect();
            println!("skid marks: {} segments, e.g. {}", marks.len() / 6, spots.join(" "));
            // REMASTER (#757 phase 3): the VTOLs (aim --eye/--at here)
            for line in ss.rig_states() {
                println!("rig {line}");
            }
            // REMASTER rain (#201 phase 4): the tyre tracks in the water film, and the grass trail's footprints
            let (film, trail) = ss.film_stamps();
            println!("film stamps: {film}, trail stamps: {trail}, spray spawned: {}, spray drops: {}", ss.fx.spawned[3], ss.fx.spawned[4]);
            // REMASTER rain (#767 phase 3): the tyres' water sheets now, and the fastest sideways fan among them (a front wheel
            // in a puddle throws its side sheet many times wider than `DROP_OUT`)
            let sheets = ss.fx.sheets();
            let widest = sheets.iter().filter_map(|s| s.sheet.map(|sh| (sh.fan.length(), s.pos))).max_by(|a, b| a.0.total_cmp(&b.0));
            match widest {
                // (game coordinates, view z negated: aim --eye/--at here)
                Some((fan, at)) => println!("spray sheets: {} strips, widest fan {fan:.1} m/s at ({:.1}, {:.1}, {:.1})", sheets.len(), at.x, at.y, -at.z),
                None => println!("spray sheets: none"),
            }
            // REMASTER rain (#201 phases 5, 5b): every car's wet paint and mud, and how far (cells) and fast (m/s) its beads run
            println!("car grime (wet/dirt, rain, bead lives right/left/top/front/rear): {}", ss.grime.values().iter().enumerate().map(|(i, g)| format!("{i} {:.2}/{:.3}, {:.2}, {}", g.wet, g.dirt, g.rain, g.dose.map(|d| format!("{d:.2}")).join("/"))).collect::<Vec<_>>().join("  "));
            // REMASTER rain (#770 phase 3): the cars that carry simulated drops, and what the drops have done
            if ss.water.slots.is_empty() {
                println!("car water: no car has running drops");
            }
            for w in &ss.water.slots {
                if !w.ready() {
                    println!("car water {}: pre-rolling (#772), its still beads show", w.car);
                    continue;
                }
                let (run, stand) = w.moving();
                let r = w.runners.iter().map(|d| d.r).sum::<f32>() / w.runners.len().max(1) as f32 * 1000.0;
                let c = w.counts;
                let by = (0..5).map(|c| w.runners.iter().filter(|d| d.chart as usize == c).count().to_string()).collect::<Vec<_>>().join("/");
                // (#770 phase 4) what the body shader reads of them: the car's pair of texture layers, the drops drawn, the texels swept
                let (stamps, heads) = w.atlas.lock().map(|a| a.counts()).unwrap_or_default();
                println!("car water {}: {run} running, {stand} standing (right/left/top/front/rear {by}), mean radius {r:.2} mm; since the pre-roll {} started, {} merged, {} dripped, {} dried, {:.1} drops' worth left as trail; atlas slot {} at {:.1} mm a texel: {heads} drops drawn, {stamps} texels swept", w.car, c.spawned, c.merged, c.dripped, c.dried, c.shed, w.layer, w.charts.atlas.texel * 1000.0);
            }
            // Rain (#744 phase 1): the road's water map (built here with heavy rain's warm-up when the race is dry) and the
            // water on it now; the largest basins' places are game coordinates (aim --eye/--at there)
            let built;
            let (map, w, whose) = match ss.race.water() {
                Some((m, w)) => (m, w, "the race's"),
                None => {
                    built = dump_water_map(&ss.race.world);
                    (&built.0, &built.1, "dry race: heavy rain's warm-up")
                }
            };
            let st = map.stats;
            println!(
                "road water ({whose}): {} paved faces, {} cells of {} m ({:.0} m²), {} upper layers, {} drain sides, {} wall sides, {} sinks, {} gullies, {} basins holding {:.1} m³ full (deepest {:.3} m)",
                st.faces, st.cells, map.cell_size(), st.road_m2, st.upper_layers, st.drain_sides, st.wall_sides, st.sinks, st.gullies, st.basins, st.capacity_m3, st.deepest
            );
            let full = map.basins.iter().enumerate().filter(|(i, b)| w.volume(*i) >= b.capacity).count();
            println!(
                "road water now: {:.1} m³ standing, {full} basins full, road under water {:.2} % (1 mm+) {:.2} % (1 cm+), rain {:.1} mm/h",
                w.stored(),
                100.0 * map.wet_share(w, 0.001),
                100.0 * map.wet_share(w, 0.01),
                w.rate() * 3_600_000.0
            );
            let mut big: Vec<(usize, &motor_sim::water::Basin)> = map.basins.iter().enumerate().collect();
            big.sort_by(|a, b| b.1.capacity.total_cmp(&a.1.capacity));
            for (i, b) in big.iter().take(3) {
                println!("road water basin {i} at ({:.1}, {:.1}, {:.1}): {} cells, {:.2} of {:.2} m³, drains {:.0} m², spills into {}", b.at.x, b.at.y, b.at.z, b.cells, w.volume(*i), b.capacity, b.catchment, b.into.map_or("the roadside".to_string(), |t| format!("basin {t}")));
            }
            // REMASTER rain (#201 phase 6): the camera's lens, and how much of another car's spray it sits in
            println!("camera lens wet: {:.2}, in spray: {:.2}, under cover: {:.2}, drops: {}", ss.lens_wet(), ss.camera_spray(), 1.0 - ss.shelter_open, ss.lens_drops().len());
            // REMASTER rain (#201 phase 7): the storm's strikes in the next 90 s (race clock with the countdown, as `--lightning`)
            if let Some(c) = ss.storm_clock() {
                let rate = crate::weather::look(&a.root, ss.race.track, ss.race.weather()).map_or(0.0, |w| w.lightning);
                let strikes: Vec<String> = c.storm(rate).strikes_in(c.t, c.t + 90.0).iter().map(|k| format!("{:.1} s ({:.1} km, bearing {:.0} deg, thunder {:.1} s{})", k.t, k.km, k.az.to_degrees(), k.thunder_t(), match (k.forced, k.kind) { (true, crate::lightning::Kind::Cloud) => ", forced, sheet", (true, _) => ", forced", (false, crate::lightning::Kind::Cloud) => ", sheet", _ => "" })).collect();
                println!("lightning (rate {rate:.1}, clock {:.1} s): {}", c.t, if strikes.is_empty() { "none".into() } else { strikes.join("; ") });
            }
        }
    }
    let inst = instance();
    let adapter = pollster::block_on(inst.request_adapter(&Default::default())).map_err(|e| format!("no GPU adapter: {e}"))?;
    let (dev, queue) = pollster::block_on(device(&adapter, a.rt))?;
    let mut gpu = Gpu::new(&adapter, dev, queue, wgpu::TextureFormat::Rgba8Unorm);
    if a.shade.is_rt() && !gpu.rt_available() {
        eprintln!("ray tracing: {} (the rt-* debug views show the flat stub colour)", crate::rt::state(&adapter, a.rt, false));
    }
    // the water and wind at the sim time, not the wall clock: the shot repeats byte for byte
    gpu.pin_clock(Some(at));
    // REMASTER local light: the whole probe bake in the shot (#83)
    gpu.wait_local_light(true);
    gpu.load(&s);
    gpu.set_local_source(sess.as_mut().map(|ss| ss.shelter.clone().unwrap_or_else(|| ss.share_shelter(&s))));
    if a.wireframe.on() {
        gpu.load_wireframe(&s);
    }
    gpu.set_car_swap(sess.as_ref().filter(|_| a.swap_mesh).map(|ss| ss.focus));
    let (pos, fwd) = match &sess {
        Some(ss) => ss.pose_view(),
        None => (s.start_pos, s.start_dir),
    };
    let side = fwd.cross(Vec3::Y);
    let cam = match (a.eye, a.at) {
        // the original's camera block (#275); APPROX: the far plane stays ours (ViewDistance), not its cam_far
        _ if a.cam_pose.is_some() => a.cam_pose.map(|(e, rot, zoom)| Camera::from_rot(e, rot, zoom, 1.0)).unwrap_or_else(|| Camera::new(Vec3::ZERO, 0.0, 0.0)),
        // game -> view space: negate z
        (Some(e), Some(t)) => {
            let d = ((t - e) * Vec3::new(1.0, 1.0, -1.0)).normalize_or(Vec3::NEG_Z);
            Camera::new(e * Vec3::new(1.0, 1.0, -1.0), d.x.atan2(-d.z), d.y.asin())
        }
        _ => match (a.view.as_str(), &sess) {
        ("side", _) => Camera::new(pos + side * 5.0 + Vec3::Y * 1.0, (-side).x.atan2(side.z), -0.08),
        // close-ups of the followed car's body: broadside, and from the front three-quarter
        ("near", _) => Camera::new(pos + side * 3.4 + Vec3::Y * 0.9, (-side).x.atan2(side.z), -0.12),
        // the hood and nose from in front and above (checking faired panels, #171)
        ("hood", _) => Camera::new(pos + fwd * 2.6 + Vec3::Y * 2.2, (-fwd).x.atan2(fwd.z), -0.8),
        ("quarter", _) => {
            let d = (fwd * 0.75 + side * 0.66).normalize();
            Camera::new(pos + d * 4.2 + Vec3::Y * 1.3, (-d).x.atan2(d.z), -0.2)
        }
        ("top", _) => Camera::new(pos + Vec3::Y * 60.0, fwd.x.atan2(-fwd.z), -1.5),
        (_, Some(ss)) => chase(ss),
        _ => Camera::new(pos - fwd * 9.0 + Vec3::Y * 3.5, fwd.x.atan2(-fwd.z), -0.15),
        },
    };
    // --cine-preview: through the editor's camera
    let preview = cine.as_ref().and_then(CineEdit::preview_cam);
    let cam = preview.map_or(cam, |p| p.0);
    let mut dbg = DebugState::new(a.layers, a.panel);
    dbg.passes = a.hide;
    dbg.paused = a.paused;
    // --menu / --tune: the menu bar and the F11 window over the shot (laid out before the
    // frame borrows the session)
    let mut tune = a.tune.or(a.world_edit.then_some(Page::World)).map_or_else(Tune::default, Tune::shown);
    tune.set_pages(profile.pages());
    if let Some(t) = &a.tune_search {
        tune.set_search(t);
    }
    tune.loaded(sess.as_ref());
    if !a.tune_set.is_empty() {
        let cur = Snap::now(sess.as_ref(), s.car_colours.clone());
        let mut to = cur.clone();
        let focus = sess.as_ref().map_or(0, |ss| ss.focus);
        for (k, v) in &a.tune_set {
            if !to.set_slug(focus, k, *v) {
                eprintln!("--tune-set: no row {k}");
            }
        }
        to.apply(&cur, sess.as_mut());
    }
    let mut world = WorldEdit::default();
    if a.world_edit {
        world.begin(&a.root, track);
        world.set_objects(&s);
        world.sel = (!world.file.pieces.is_empty()).then_some(0);
        if let Some((mode, n)) = a.fill_gizmo {
            world.mode = mode;
            world.sel = (!world.file.pieces.is_empty()).then(|| n.min(world.file.pieces.len() - 1));
        }
        if let Some(sel) = a.world_select {
            world.sel = sel.filter(|_| !world.file.pieces.is_empty()).map(|n| n.min(world.file.pieces.len() - 1));
        }
        if let Some((x, z)) = a.world_capture {
            world.capture_top(&s, x, z);
            world.refresh_capture(&s);
        }
        if let Some((x, z)) = a.world_hide {
            world.hide_top(&s, x, z);
            world.refresh_capture(&s);
        }
        if let Some((x, z, rain, shade)) = a.world_cover {
            world.cover_top(&s, x, z, rain, shade);
        }
        if let Some(n) = a.world_stamp {
            world.select_stamp(Some(n));
            world.refresh_capture(&s);
        }
        if let Some(n) = a.world_glass {
            world.select_glass(Some(n));
            world.refresh_glass(&s);
        }
        if let Some(n) = a.world_water {
            world.select_water(Some(n));
        }
        if let Some(n) = a.world_grass {
            world.select_grass(Some(n));
        }
        // motorworld's Properties: the asked tab, else the selection's (#793)
        world.tab = a.world_tab.or(world.selected().map(|t| t.tab())).unwrap_or_default();
        let meshed = crate::procgen::fill::mesh_pieces(&world.file, &s);
        (world.hill_crest, world.cliff_scree) = (meshed.hills, meshed.scree);
        if a.world_mesh.is_some() || a.world_knife.is_some() {
            if world.mesh_toggle() {
                world.mesh_cmd(MeshCmd::Mode(a.world_mesh.unwrap_or_default()));
                match &a.world_knife {
                    Some(k) => {
                        if let Err(e) = world.mesh_knife_text(k) {
                            eprintln!("{e}");
                        }
                        // a cut adds points: their draped heights, as the editor's next re-mesh gives them
                        let cut = crate::procgen::fill::mesh_pieces(&world.file, &s);
                        (world.hill_crest, world.cliff_scree) = (cut.hills, cut.scree);
                    }
                    None => world.mesh_select_first(),
                }
            } else {
                eprintln!("--world-mesh / --world-knife: the selected piece is not a ground");
            }
        }
        let centre = sess.as_ref().map(|ss| TrackCache::new(&ss.race).centre).unwrap_or_default();
        if a.world_holes {
            world.run(Cmd::Holes, &s, &centre);
        }
        if let Some(k) = a.world_tool {
            world.lamp.row = a.world_lamp_row;
            world.lamp.light_open = a.world_lamp_light;
            world.run(Cmd::Start(k), &s, &centre);
            if a.world_ground_edge {
                world.set_ground_mode(GroundMode::FromEdge);
                world.world_edges(&s);
            }
        }
        // #791 phase 4: a From-edge strip, meshed for the shot as the editor's next re-mesh would
        if let Some((p0, p1, w)) = a.world_strip {
            match world.strip_between(&s, p0, p1, w) {
                Ok(()) => {
                    let fill = crate::procgen::fill::mesh_pieces(&world.file, &s);
                    let (verts, shares, _) = crate::procgen::fill::without_hidden(&fill, &|i| world.piece_hidden(i));
                    gpu.set_fill(&verts, &shares);
                    (world.hill_crest, world.cliff_scree) = (fill.hills, fill.scree);
                    // where it went, to aim the shot
                    if let Some(crate::procgen::fill::Shape::Ground { points, .. }) = world.file.pieces.last().map(|p| &p.shape) {
                        let (a, b) = (points[0], points[points.len() / 2 - 1]);
                        eprintln!("--world-strip: {}; edge from ({:.1}, {:.1}) to ({:.1}, {:.1}) at y {:.1}", world.note, a.0[0], a.0[1], b.0[0], b.0[1], a.1.unwrap_or(0.0));
                    }
                }
                Err(e) => eprintln!("{e}"),
            }
        }
        // REMASTER hide boxes (#687 phase 2): the shot shows what the editor's shown boxes hide (`--world-hide`; the
        // viewer's `hide_sync`), the scene went to the GPU before the editor opened
        let boxes = crate::procgen::fill::hides_where(&world.file, &|i| !world.piece_hidden(i));
        if boxes != s.hide_boxes {
            s.set_hide(boxes);
            gpu.set_fill_hide(&s);
            // (#699: the scene's grass is what the GPU has here, the editor rebuilds none before the shot)
            gpu.set_grass_cut(s.grass_cut.as_ref());
        }
        // REMASTER cover boxes (#649): the editor's shown boxes (`--world-cover`; the viewer's `fill_remesh`)
        let covers = crate::procgen::fill::covers_where(&world.file, &|i| !world.piece_hidden(i));
        if covers != s.covers {
            gpu.set_covers(&covers);
            if let Some(ss) = sess.as_mut() {
                ss.covers = covers.clone();
            }
            s.covers = covers;
        }
    }
    let mut base = a.view();
    // #427: the preview shows the shot's own graphics mode
    if let Some(m) = cine.as_ref().and_then(CineEdit::preview_mode) {
        base.mode = m;
        if let Some(ss) = sess.as_mut() {
            ss.fx.remaster = m == RenderMode::Remaster;
        }
    }
    if a.world_edit {
        (base.mode, base.distance) = (RenderMode::Remaster, View::MAX_DISTANCE);
    }
    // REMASTER time of day (#444 phase 7 stage B): a running day stands where the session's clock is (--sim-seconds)
    if let (Some(t), Some(ss)) = (base.remaster.time_of_day.as_mut(), sess.as_ref()) {
        t.clock = ss.sim_secs;
    }
    let view = dbg.passes.view(&View { show_line: a.racing_line && preview.is_none(), ..base });
    gpu.update_local_light(&view);
    gpu.update_sky(&view);
    let local_status = gpu.local_status();
    // #438: a dissolve on air: the outgoing camera's scene too, laid out with the session following its car (as the render)
    let dis = cine.as_ref().and_then(CineEdit::preview_dissolve).and_then(|d| {
        let dview = dbg.passes.view(&View { mode: d.mode.unwrap_or(a.view().mode), show_line: false, ..base });
        let ss = sess.as_mut()?;
        let keep = (ss.focus, ss.cam);
        (ss.focus, ss.cam) = (d.slot, if d.hide { CamMode::InCar } else { CamMode::Chase });
        let p = dbg.passes.parts(Some(ss), &d.cam, &dview);
        (ss.focus, ss.cam) = keep;
        Some((d, dview, p))
    });
    let mut parts = dbg.passes.parts(sess.as_ref(), &cam, &view);
    if let (Some(g), Some(ss)) = (&ghost, &sess) {
        parts.ghost = g.models(ss);
    }
    // REMASTER rain (#201 phase 4b): the views built on the followed car ride with it (the rain and spray streaks are drawn
    // relative to the camera); --eye / --at, --cam-pose and the cine preview stand still
    let standing = a.cam_pose.is_some() || (a.eye.is_some() && a.at.is_some()) || preview.is_some();
    parts.cam_vel = sess.as_ref().filter(|_| !standing).and_then(|ss| ss.race.racers.get(ss.focus)).map(|r| r.car.world_vel() * Vec3::new(1.0, 1.0, -1.0));
    // REMASTER rain (#201 phase 6): the chase view is the followed car's lens (and `--cam-wet` forces the drops on any view)
    if let Some(ss) = sess.as_ref().filter(|_| a.cam_wet.is_some() || (!standing && a.view == "chase")) {
        parts.lens = ss.lens_drops();
    }
    let picker = Picker::new(&s);
    let hit = picker.cast(cam.pos, cam.forward(), PICK_RANGE, &parts.cars, &parts.props);
    let face = sess.as_ref().and_then(|ss| col_hit(ss, &cam, hit)).map(|c| c.face as usize);
    let mut g = sess.as_ref().map(|ss| dbg.gizmos(ss, &view, &cam, face, Some((&s, &picker)), &parts, hit)).unwrap_or_default();
    if a.world_edit {
        world.gizmos(&mut g, cam.pos * world_edit::FLIP);
    }
    if let Some(ed) = cine.as_ref() {
        ed.gizmos(&mut g, cam.pos * world_edit::FLIP, view.fov_x, sess.as_ref().map(|s| &s.race));
    }
    let mut text = OverlayText {
        telem: a.overlay.then(|| telemetry(None, track, &cam, &picker, hit, sess.as_ref())),
        panel: dbg.panel(sess.as_ref()),
        labels: g.labels,
        label_far: label_far(s.view_distance, &view, &cam),
        ..Default::default()
    };
    if a.wireframe.on() {
        let lines = wire_lines(a.wireframe, &gpu, sess.as_ref().map(|s| s.focus), view.generated_cars());
        // the counts also go to stdout, so a run checks the mesh without reading the picture
        if a.wireframe == WireStyle::Check {
            println!("{}", lines.last().map_or(String::new(), Line::text));
        }
        if a.overlay {
            text.info.extend(lines);
        }
    }
    let mut layer = None;
    if let Some((tab, sel)) = a.browse {
        let cat = Catalog::new(&s, sess.as_ref());
        dbg.browser = Browser { tab: Some(tab), sel, jumps: 0 };
        dbg.browser.step(&s, 0);
        text.right.push(dbg.browser.lines(&s, &cat, sess.as_ref()));
        layer = dbg.browser.preview(&cat);
    }
    if let Some(h) = hit.filter(|_| a.inspect) {
        let (mut lines, l) = inspect::target_details(&s, &picker, sess.as_ref(), &h);
        lines.insert(0, format!("pinned: {}", picker.label(h.target)));
        println!("{}", lines.join("\n"));
        text.right.push(lines);
        layer = layer.or(l);
    }
    let mut gui = (a.tune.is_some() || a.command.is_some() || a.changes || a.sim_toast.is_some() || a.menu.is_some() || a.world_edit || a.confirm_exit || a.confirm_switch.is_some() || a.confirm_cine.is_some() || a.confirm_world || cine.as_ref().is_some_and(|c| c.preview_size().is_some()) || !text.is_empty()).then(|| {
        let g = Gui::new(&gpu.device, wgpu::TextureFormat::Rgba8Unorm, None);
        if profile == Profile::World {
            crate::theme::apply_flat(&g.ctx);
        }
        g
    });
    let mut tview = a.view();
    if let Some(m) = cine.as_ref().and_then(CineEdit::preview_mode) {
        tview.mode = m;
    }
    let mut bar_h = 0.0;
    let mut pane_w = 0.0;
    let mut left_w = 0.0;
    let mut status_h = 0.0;
    let mut shot_wire = a.wireframe;
    let mut shot_changes: Vec<Change> = Vec::new();
    let mut shot_cmd = a.command.as_deref().map(|t| command::CommandBox::shot(t, profile));
    let mut shot_bar_rows = Vec::new();
    // #438: the Cine preview's frame (window pixels), laid out with the panels
    let mut shot_frame = None::<[f32; 4]>;
    // #793: motorworld's view between its docked panels (window pixels)
    let mut shot_view = None::<[f32; 4]>;
    let painted = gui.as_mut().map(|g| {
        g.run_headless(a.size, |ui| {
            glass_ui::begin(ui.ctx(), a.solid_ui || profile == Profile::World);
            glass_ui::set_docked(ui.ctx(), profile == Profile::World);
            glass_ui::set_flat(ui.ctx(), profile == Profile::World);
            // first, so the panels and the toolbar lie over the preview's frame
            let slots = cine.as_ref().and_then(CineEdit::preview_size).map(|_| overlay::frame_slots(ui.ctx()));
            if a.tune.is_some() || a.menu.is_some() || a.world_edit || a.changes || a.confirm_changes || a.confirm_switch.is_some() {
            let mut st = RibbonState::default();
            if let Some(tab) = a.menu {
                st.tab = tab;
                st.pick = a.ribbon_pick.clone();
                if let Some(name) = &a.ribbon_flyout {
                    if !st.open_flyout(name, profile) {
                        eprintln!("--ribbon-flyout: no group {name} on the {} tab", tab.name());
                    }
                }
                let mut m = Ribbon { profile, st: &mut st, tune: &mut tune, shown: tview.mode, view: &mut tview, dbg: &mut dbg, sess: sess.as_mut(), free: false, drive_free: a.drive_free, overlay: a.overlay, cross: true, solid_ui: a.solid_ui, wireframe: &mut shot_wire, mirror: false, track, car, mesh_swap: a.swap_mesh, rt: gpu.rt_available(), sound: false, music: false, no_sound_device: false, engine: a.sound_prefs.engine_sound, world: a.world_edit.then_some(&mut world), ghost: ghost.as_mut(), ghost_win: a.ghost_shot.as_ref().map(|_| a.ghost_cam), ghost_cam: a.ghost_cam, ghost_follow: a.ghost_follow, scrub: &mut 0, seek: &mut None, cine: cine.as_mut(), acts: Vec::new() };
                bar_h = if profile == Profile::World { m.menu_bar(ui) } else { m.bar(ui) } * ui.ctx().pixels_per_point();
                if shot_cmd.as_ref().is_some_and(command::CommandBox::wants_harvest) {
                    shot_bar_rows = m.harvest(ui);
                    tune.request_harvest();
                }
            }
            let textures = &s.world_textures_sorted;
            let ppp = ui.ctx().pixels_per_point();
            // the World palette and options strip float under the toolbar
            let card_top = bar_h / ppp + 2.0;
            // #434: the tuning changes (the paint of `--paint` as drawn)
            let own = s.car_colours.clone();
            let mut drawn = own.clone();
            if let Some((k, p)) = &paint {
                if let Some(d) = drawn.get_mut(*k) {
                    *d = p.colours;
                }
            }
            let changes = tune.changes(&Snap::now(sess.as_ref(), drawn), &own, &tune_changes::groups(sess.as_ref()));
            shot_changes.clone_from(&changes);
            if profile == Profile::World {
                // motorworld (#793 phase 3a): the docked panels, as `App::world_dock`
                let wthr = sess.as_ref().map_or(motor_sim::Weather::Dry, |ss| ss.race.weather());
                let t = Targets { shown: tview.mode, mode_key: key_name(Act::Mode), view: &mut tview, track_fog: Some((track, s.look.fog)), track_sky: s.hdri.as_ref().map(|h| (track, h.dome())), track_atmos: Some((track, s.look.sky)), track_sun: Some(s.look.sun_dir), track_darkness: Some(s.look.darkness), track_weather: Some((track, wthr, s.look.weather)), paint: None, model: None, local_status, probe_gizmos: None, world_sub: format!("track {track} fill · {}", if world.unsaved() { "unsaved" } else { "saved" }), time_scale: &mut dbg.scale };
                let hint = world.hint(a.world_edit, false, false);
                let note = world.note.clone();
                let ws = workspace::Ws { world: &mut world, tune: &mut tune, sess: sess.as_mut(), t, textures, hint, note: &note, fps: 60.0, track, menu_h: bar_h / ppp, cam };
                let out = workspace::show(ui, ws);
                if let (Some(c), Some(dock)) = (shot_cmd.as_mut(), tune.take_harvest()) {
                    c.harvest(&shot_bar_rows, &dock);
                }
                (bar_h, pane_w, status_h, left_w) = (out.top, out.right, out.bottom, out.left);
                shot_view = Some(out.view);
            } else {
                let sb = status::StatusBar { hint: world.hint(a.world_edit, false, false), note: &world.note, tag: (a.world_edit && world.unsaved()).then(|| "unsaved".to_string()), fps: 0.0, paused: dbg.paused, speed: dbg.time_scale(), sim: profile == Profile::Dev, mode: mode_name(tview.mode), job: None, changes: unsaved_count(&changes), changes_open: a.changes };
                let shown_sb = sb.show(ui);
                let strip_h = if !st.no_transport && transport::Transport::wanted(sess.as_ref(), cine.as_ref()) {
                    transport::Transport { dbg: &mut dbg, sess: sess.as_ref(), cine: cine.as_mut(), scrub: &mut 0, seek: &mut None, acts: &mut Vec::new() }.show(ui)
                } else {
                    0.0
                };
                status_h = (shown_sb.h + strip_h) * ui.ctx().pixels_per_point();
                if a.world_edit {
                    left_w = palette::palette(ui, &mut world, card_top, status_h / ppp) * ppp;
                }
                let mut ghost_files = Some(Vec::new());
                let mut path = String::new();
                let mut none = None;
                let names = cine_edit::names(sess.as_ref());
                let world_sub = format!("track {track} fill · {}", if world.unsaved() { "unsaved" } else { "saved" });
                let mut page = |p: Page, ui: &mut egui::Ui| match p {
                    Page::World => world.panel_body(ui, textures),
                    Page::Ghost => ghost_page(ui, &mut path, "", &mut ghost_files, ghost.as_ref(), &mut none),
                    Page::Cine => {
                        if let Some(ed) = cine.as_mut() {
                            cine_edit::page(ui, ed, &a.root, &names);
                        }
                    }
                    _ => {}
                };
                let wthr = sess.as_ref().map_or(motor_sim::Weather::Dry, |ss| ss.race.weather());
                let focus = sess.as_ref().map(|ss| ss.focus);
                let paint = focus.and_then(|f| s.car_colours.get(f)).map(|&own| (paint.filter(|p| Some(p.0) == focus).map_or(own, |p| p.1.colours), own));
                let w = tune.pane(ui, sess.as_mut(), Targets { shown: tview.mode, mode_key: key_name(Act::Mode), view: &mut tview, track_fog: Some((track, s.look.fog)), track_sky: s.hdri.as_ref().map(|h| (track, h.dome())), track_atmos: Some((track, s.look.sky)), track_sun: Some(s.look.sun_dir), track_darkness: Some(s.look.darkness), track_weather: Some((track, wthr, s.look.weather)), paint, model: focus.and_then(|f| s.car_models.get(f)).and_then(Option::as_ref), local_status, probe_gizmos: None, world_sub, time_scale: &mut dbg.scale }, &mut page);
                if let (Some(c), Some(dock)) = (shot_cmd.as_mut(), tune.take_harvest()) {
                    c.harvest(&shot_bar_rows, &dock);
                }
                pane_w = w * ui.ctx().pixels_per_point();
                if a.world_edit {
                    palette::options(ui, &mut world, textures, card_top, left_w / ppp, a.size.0 as f32 / ppp - left_w / ppp - pane_w / ppp - 12.0);
                }
                if let Some(paused) = a.sim_toast {
                    status::sim_toast(ui.ctx(), paused, 0.5, (left_w / ppp, a.size.0 as f32 / ppp - pane_w / ppp), bar_h / ppp + 10.0);
                }
                if let (true, Some(chip)) = (a.changes, &shown_sb.chip) {
                    overlay::changes_card(ui.ctx(), &changes, changes_anchor(ui.ctx(), chip.rect, shown_sb.h));
                }
                }
            }
            let mut pcam = shot_view.map_or(cam, |r| crate::cine::rect_cam(cam, r, (a.size.0 as f32, a.size.1 as f32)));
            if let (Some(ed), Some(slots)) = (cine.as_ref(), &slots) {
                if let Some(video) = ed.preview_size() {
                    let rect = crate::cine::preview_frame((a.size.0 as f32, a.size.1 as f32), (bar_h, pane_w, status_h, left_w), video, overlay::FRAME_GAP * ui.ctx().pixels_per_point());
                    overlay::preview_frame(ui.ctx(), slots, a.size, rect, ed.preview_letterbox(), ed.preview_fade());
                    pcam = crate::cine::preview_cam(pcam, rect, (a.size.0 as f32, a.size.1 as f32));
                    shot_frame = Some(rect);
                }
            }
            overlay::paint(ui.ctx(), a.size, &pcam, view.fov_x, &text, a.overlay, (bar_h, pane_w, status_h, left_w));
            if let Some(c) = shot_cmd.as_mut() {
                c.show(ui.ctx(), command::Now { free: false, world: a.world_edit, mesh: a.world_mesh.is_some() || a.world_knife.is_some() });
            }
            if a.confirm_world {
                overlay::requester(ui.ctx(), &make_ask(AskKind::WorldClose, Some(format!("track {track}'s fill")), None, &[], profile));
            } else if a.confirm_cine.is_some() {
                // the Cine sequence has unsaved edits: its file name, else the name a new one gets
                let name = a.cine.as_ref().and_then(|p| p.file_name()).map_or_else(|| "track01.cine".to_string(), |n| n.to_string_lossy().into_owned());
                let kind = match a.confirm_cine.as_deref() {
                    Some("close") => AskKind::CineClose,
                    Some("new") => AskKind::CineNew,
                    Some("open") => AskKind::CineOpen(PathBuf::from("other.cine")),
                    _ => AskKind::Exit,
                };
                overlay::requester(ui.ctx(), &make_ask(kind, None, Some(name), &[], profile));
            } else if a.confirm_exit || a.confirm_switch.is_some() {
                let fill = (a.confirm_unsaved || (a.world_edit && world.unsaved())).then(|| format!("track {track}'s fill"));
                let (kind, fill) = match a.confirm_switch {
                    Some(true) => (AskKind::Track(track % 8 + 1), None),
                    Some(false) => (AskKind::Car(ribbon::next_car(car)), None),
                    None => (AskKind::Exit, fill),
                };
                let ask = make_ask(kind, fill, None, if a.confirm_changes || a.confirm_switch.is_some() { &shot_changes } else { &[] }, profile);
                overlay::requester(ui.ctx(), &ask);
            }
        })
    });
    // #438: zoomed out to the video's frame while previewing, the lens shifted to it (#441; the scene's detail levels were
    // picked at the camera's own zoom [APPROX])
    let win = (a.size.0 as f32, a.size.1 as f32);
    let cam = match (shot_frame, shot_view) {
        (Some(r), _) => crate::cine::preview_cam(cam, r, win),
        (None, Some(r)) => crate::cine::rect_cam(cam, r, win),
        _ => cam,
    };
    let mut f = parts.frame();
    f.dof = cine.as_ref().and_then(CineEdit::preview_dof);
    f.wire = a.wireframe;
    f.debug_lines = &g.lines;
    f.debug_xray = &g.xray;
    f.debug_xray_tris = &g.xray_tris;
    // the egui pass ran first, so this frame frosts the scene behind its glass panels (#395)
    f.frost = gui.as_ref().and_then(|g| glass_ui::frost(&g.ctx));
    // --wgsl: draw a frame (everything built on first use exists), set the shader values, rebuild, then the shot
    if !a.wgsl.is_empty() {
        let _ = gpu.capture(a.size.0, a.size.1, &cam, &view, &f);
        set_wgsl(&a.wgsl)?;
        gpu.rebuild_shaders()?;
        // (the rebuild dropped the Dynamic sky's capture and bound the HDRI back)
        gpu.update_sky(&view);
    }
    let px = if painted.is_some() || layer.is_some() {
        let mut assets = Assets::font_only(&a.root);
        if let (Some(l), Some(slot)) = (layer, assets.atlas.reserve("preview", TEX, TEX)) {
            text.preview = s.layers.get(l).and_then(|px| assets.atlas.put(slot, "preview", TEX, TEX, px)).is_some();
        }
        gpu.load_ui(&assets.atlas);
        let ui = text.preview.then(|| overlay::preview(&assets, a.size, &text, status_h));
        gpu.offscreen(a.size.0, a.size.1, |g, enc, target, depth| {
            g.draw(enc, target, depth, a.size, &cam, &view, &f);
            // #438: the dissolve on air, blended under the camera cut to (as `App::render`)
            if let Some((d, dview, dparts)) = &dis {
                g.queue.submit([std::mem::replace(enc, g.device.create_command_encoder(&Default::default())).finish()]);
                g.select_view(PREVIEW_DISSOLVE_VIEW);
                let (snap, sdepth) = (g.snapshot_target(a.size.0, a.size.1), g.depth_view(a.size.0, a.size.1));
                let dcam = shot_frame.map_or(d.cam, |r| crate::cine::preview_cam(d.cam, r, win));
                let df = Frame { dof: d.dof, wire: a.wireframe, ..dparts.frame() };
                g.draw(enc, &snap.view, &sdepth, a.size, &dcam, dview, &df);
                g.queue.submit([std::mem::replace(enc, g.device.create_command_encoder(&Default::default())).finish()]);
                g.select_view(0);
                g.draw_dissolve(enc, target, &snap, f64::from(1.0 - d.k));
            }
            if let Some((canvas, verts)) = &ui {
                g.draw_ui(enc, target, a.size, *canvas, verts, None, None);
            }
            if let (Some(gui), Some(p)) = (gui.as_mut(), painted) {
                gui.paint(&g.device, &g.queue, enc, target, a.size, p);
            }
        })
    } else {
        gpu.capture(a.size.0, a.size.1, &cam, &view, &f)
    };
    if let Some(path) = path {
        png::write(path, a.size.0, a.size.1, &px).map_err(|e| e.to_string())?;
        println!("wrote {}", path.display());
    }
    // DEBUG --env-cube: the Enhanced paint's env cube of that frame (#196)
    if let Some(out) = &a.env_cube {
        if !view.enhanced() || sess.is_none() {
            eprintln!("--env-cube: no env cube is drawn without --remaster (Enhanced paint) and a race");
        }
        let (w, h, px) = gpu.env_cube();
        png::write(out, w, h, &px).map_err(|e| e.to_string())?;
        println!("wrote {} ({w}x{h}, faces +X -X +Y -Y +Z -Z top to bottom)", out.display());
    }
    // --car-sheet: the focus car from four sides in one image, 2 x 2 tiles of `size` (#183):
    // broadside, front three-quarter, the nose and the tail close up. Each tile renders as its
    // own view (fresh TAA and blur histories), so the tiles do not smear into each other.
    if let Some(out) = &a.car_sheet {
        let look = |e: Vec3, t: Vec3| {
            let d = (t - e).normalize_or(Vec3::NEG_Z);
            Camera::new(e, d.x.atan2(-d.z), d.y.asin())
        };
        let centre = pos + Vec3::Y * 0.5;
        let diag = (fwd * 0.75 + side * 0.66).normalize();
        let cams = [
            Camera::new(pos + side * 5.0 + Vec3::Y * 1.0, (-side).x.atan2(side.z), -0.08),
            Camera::new(pos + diag * 4.2 + Vec3::Y * 1.3, (-diag).x.atan2(diag.z), -0.2),
            look(pos + fwd * 3.2 + side * 1.2 + Vec3::Y * 0.9, centre),
            look(pos - fwd * 3.2 - side * 1.2 + Vec3::Y * 0.9, centre),
        ];
        let (w, h) = a.size;
        let row = (w * 4) as usize;
        let mut sheet = vec![0u8; row * 2 * (h * 2) as usize];
        for (i, cam) in cams.iter().enumerate() {
            let sparts = dbg.passes.parts(sess.as_ref(), cam, &view);
            let mut sf = sparts.frame();
            sf.wire = a.wireframe;
            gpu.select_view(2 + i);
            let tile = gpu.capture(w, h, cam, &view, &sf);
            let (ox, oy) = ((i as u32 % 2) * w, (i as u32 / 2) * h);
            for y in 0..h {
                let dst = ((oy + y) as usize * 2 * w as usize + ox as usize) * 4;
                sheet[dst..dst + row].copy_from_slice(&tile[(y as usize) * row..(y as usize + 1) * row]);
            }
        }
        png::write(out, w * 2, h * 2, &sheet).map_err(|e| e.to_string())?;
        println!("wrote {}", out.display());
    }
    // --ortho-views (#513): the focus car alone, orthographic from six sides
    if let Some(dir) = &a.ortho_views {
        let ss = sess.as_ref().ok_or("--ortho-views needs a race with the car on the grid")?;
        ortho_views(a, &gpu, ss, &base, dbg.passes, dir)?;
    }
    // --ghost-shot: the scene from the ghost car, or from `--ghost-follow SLOT` (its own view state,
    // as in the window)
    if let (Some(out), Some(ss)) = (&a.ghost_shot, &sess) {
        let at = match a.ghost_follow {
            Follow::Ghost => ghost.as_ref().and_then(|g| g.pose(ss)).map(|p| (p.pos, p.rot)).ok_or("the ghost has no pose at this time (try --sim-seconds)")?,
            Follow::Car(i) => ss.race.racers.get(i).map(|r| (r.car.pos, r.car.rot)).ok_or("no such grid slot for --ghost-follow")?,
        };
        let gcam = PoseCam::new(a.ghost_cam).camera(&ss.race, &ss.base_tune(), at.0, at.1, 1.0 / 60.0);
        let gview = dbg.passes.view(&a.view());
        let mut gparts = dbg.passes.parts(Some(ss), &gcam, &gview);
        ghost_scene(&mut gparts, ss, ghost.as_ref(), a.ghost_cam, a.ghost_follow);
        let gf = gparts.frame();
        gpu.select_view(1);
        let gpx = gpu.capture(a.size.0, a.size.1, &gcam, &gview, &gf);
        png::write(out, a.size.0, a.size.1, &gpx).map_err(|e| e.to_string())?;
        println!("wrote {}", out.display());
    }
    Ok(())
}

/// `--ortho-views` (#513): seconds the race runs before the views without `--sim-seconds` (the car settled on its wheels).
const ORTHO_SETTLE: f32 = 3.0;
/// `--ortho-views`: metres from the car's body origin to the camera (well outside any car, inside every far plane).
const ORTHO_BACK: f32 = 20.0;
/// `--ortho-views` backdrop without `--backdrop`: the grey of the remodeling reference shots.
const ORTHO_BACKDROP: [u8; 3] = [70, 76, 86];
/// `--ortho-views`: per view its file suffix, the direction the camera looks from and its up, in the car's axes
/// (x right, y up, z forward).
const ORTHO_SIDES: [(&str, Vec3, Vec3); 6] = [
    ("front", Vec3::Z, Vec3::Y),
    ("rear", Vec3::NEG_Z, Vec3::Y),
    ("left", Vec3::NEG_X, Vec3::Y),
    ("right", Vec3::X, Vec3::Y),
    ("top", Vec3::Y, Vec3::Z),
    ("bottom", Vec3::NEG_Y, Vec3::Z),
];

/// The orthographic camera of one `ORTHO_SIDES` entry for a car body matrix `body` (car mesh space, x right, y up,
/// -z forward, to view space), `half` metres from the centre to the frame's edge, centred on the body origin.
fn ortho_camera(body: glam::Mat4, from: Vec3, up: Vec3, half: f32) -> Camera {
    // the car's axes in view space: mesh -z is its forward
    let axis = |v: Vec3| body.transform_vector3(v * Vec3::new(1.0, 1.0, -1.0)).normalize_or(Vec3::Y);
    let (side, up) = (axis(from), axis(up));
    let flip = Vec3::new(1.0, 1.0, -1.0);
    let eye = body.w_axis.truncate() + side * ORTHO_BACK;
    let fwd = -side;
    // `from_rot` takes game axes (columns right, up, forward; it negates z back)
    let rot = glam::Mat3::from_cols(fwd.cross(up) * flip, up * flip, fwd * flip);
    Camera { ortho: half, ..Camera::from_rot(eye * flip, rot, 1.0, 1.0) }
}

/// `--ortho-views DIR` (#513): the focus car alone on a flat backdrop in the studio light (`Frame::studio`), seen
/// orthographically from front, rear, left, right, top and bottom: `carNN_<side>.png`, all one square frame of
/// `--ortho-frame` metres at `--ortho-scale` pixels per metre centred on the body origin, plus `carNN_ortho.txt`
/// with the numbers to place them as Blender reference images.
fn ortho_views(a: &Args, gpu: &Gpu, ss: &Session, base: &View, hide: Passes, dir: &Path) -> Result<(), String> {
    let car_id = ss.race.racers.get(ss.focus).map_or(a.car, |r| r.car_id);
    // the car only: the user's --hide still picks bodies / wheels
    let passes = Passes { world: false, sky: false, props: false, sprites: false, skids: false, shadows: false, blades: false, shafts: false, sunbeams: false, halos: false, wet: false, rain: false, ..hide };
    let mut view = passes.view(base).for_ortho();
    view.debug.backdrop = Some(a.backdrop.unwrap_or(ORTHO_BACKDROP));
    let body = ss.models_hiding(None).into_iter().find(|&(m, _)| m == ss.focus * scene::CAR_MESHES).map(|(_, m)| m).ok_or("--ortho-views: the focus car is not drawn")?;
    let px = (a.ortho_frame * a.ortho_scale).round().max(16.0) as u32;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for (i, &(name, from, up)) in ORTHO_SIDES.iter().enumerate() {
        if !a.ortho_sides.is_empty() && !a.ortho_sides.iter().any(|s| s == name) {
            continue;
        }
        let cam = ortho_camera(body, from, up, a.ortho_frame * 0.5);
        let mut parts = passes.parts(Some(ss), &cam, &view);
        parts.cars.retain(|&(m, _)| m / scene::CAR_MESHES == ss.focus);
        (parts.hidden, parts.ghost, parts.trail, parts.film, parts.light_walls) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let mut f = parts.frame();
        (f.studio, f.wire) = (true, a.wireframe);
        // each view its own view state (fresh TAA history), as --car-sheet
        gpu.select_view(6 + i);
        let img = gpu.capture(px, px, &cam, &view, &f);
        let out = dir.join(format!("car{car_id:02}_{name}.png"));
        png::write(&out, px, px, &img).map_err(|e| e.to_string())?;
        println!("wrote {}", out.display());
    }
    gpu.select_view(0);
    let note = format!(
        "car {car_id:02} orthographic views (motorview --ortho-views, #513), {mode} graphics\n\
         image: {px} x {px} px = {frame} x {frame} m, {scale} px per metre\n\
         centre of every image: the car body's origin as drawn in the race (Remaster: with the recipe's ride-height drop,\n\
         which --export-body leaves out, so that body sits higher by the drop)\n\
         \n\
         front   seen from ahead, the car's right on the image's left    rear    seen from behind\n\
         left    the car's left side, nose to the image's left            right   the car's right side, nose to the right\n\
         top     from above, nose up the image                            bottom  from below, nose up (the car's left on the right)\n\
         \n\
         Blender (model nose towards -Y, as --export-blueprint): Add > Image > Reference in each view, Size {frame} m,\n\
         centred on the origin: Front (numpad 1) front, Back (ctrl 1) rear, Right (numpad 3) left,\n\
         Left (ctrl 3) right, Top (numpad 7) top turned 180 degrees, Bottom (ctrl 7) bottom\n",
        mode = if view.mode == RenderMode::Remaster { "Remaster" } else { "Classic" },
        frame = a.ortho_frame,
        scale = a.ortho_scale,
    );
    let txt = dir.join(format!("car{car_id:02}_ortho.txt"));
    std::fs::write(&txt, note).map_err(|e| format!("{}: {e}", txt.display()))?;
    println!("wrote {}", txt.display());
    Ok(())
}

/// DEBUG the ghost view window: a second OS window drawing the scene from the ghost car (view 1
/// of the `Gpu`).
struct GhostWin {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    depth: wgpu::TextureView,
    cam: PoseCam,
    follow: Follow,
    last: Instant,
    title_at: Instant,
    /// the camera of the last frame with a pose (held while the ghost is between laps)
    held: Option<Camera>,
}

struct App {
    /// which program hosts the viewer (#793)
    profile: Profile,
    args: Args,
    track: u32,
    car: u32,
    /// the loaded line-up (a recorded run brings its own)
    cars: Vec<u32>,
    window: Option<Arc<Window>>,
    surface: Option<wgpu::Surface<'static>>,
    config: Option<wgpu::SurfaceConfiguration>,
    gpu: Option<Gpu>,
    /// #201: the scene's weather changed (F11 > Weather > Rain): `frame` hands its look and wet road to the GPU
    weather_to_gpu: bool,
    depth: Option<wgpu::TextureView>,
    sess: Option<Session>,
    free: bool,
    /// free camera: the arrow keys drive the followed car (`Act::DriveFree`, #60)
    drive_free: bool,
    cam: Camera,
    start: (Vec3, Vec3),
    view: View,
    /// `FOV_X` as `view.fov_x` last took it (#827)
    fov_seen: f32,
    keys: HashSet<KeyCode>,
    steer_keys: SteerKeys,
    /// CLASSIC (#376): the game's pedals for the arrow-key driving
    pedals: Pedals,
    looking: bool,
    /// right-drag look holds the cursor: where it was when the button went down (restored on release)
    look_at: Option<(f32, f32)>,
    last: Instant,
    title_at: Instant,
    /// debug overlay font, crosshair picking
    assets: Option<Assets>,
    picker: Option<Picker>,
    overlay: bool,
    /// the target cross is drawn (View > Show)
    cross: bool,
    /// F4: the wire style (wire.rs)
    wireframe: WireStyle,
    /// F5 rear-view mirror strip (as in the game)
    mirror: bool,
    /// free camera owns the mouse (hidden, locked or confined to the window)
    grabbed: bool,
    /// the requester is up: exit, or a car / track switch that would lose tuning changes (#434)
    ask: Option<Ask>,
    /// Open…'s file dialog is up (#438): its answer comes here
    cine_dialog: Option<std::sync::mpsc::Receiver<Option<PathBuf>>>,
    /// the requester's answer ends the viewer
    exit_now: bool,
    /// Solid panels (View > Show, `--solid-ui`): opaque glass, no scene frost
    solid_ui: bool,
    /// the scene frost behind the last egui pass's glass panels (#395), used by the next frame's scene
    glass: Option<SceneFrost>,
    /// this frame's overlay text and crosshair, painted by the egui pass
    ov: Option<(OverlayText, bool)>,
    /// (frames per second, frames counted, counting since)
    fps: (f32, u32, Instant),
    /// when the next frame is due (FPS_LIMIT)
    next_frame: Instant,
    /// free-camera speed multiplier
    speed: f32,
    dbg: DebugState,
    /// F12: render the next frame to a PNG as well
    screenshot: bool,
    /// rendering an F12 screenshot: no overlay text, crosshair or panels
    clean: bool,
    /// kept alive: on X11 the clipboard contents live in this process
    clipboard: Option<arboard::Clipboard>,
    /// short message under the overlay info (text, since)
    note: Option<(String, Instant)>,
    /// the sim's paused flag as last seen, and when it changed (the top-middle toast)
    sim_state: bool,
    sim_toast: Option<Instant>,
    /// the loaded track (inspector, browser, light gizmos, texture preview)
    scene: Option<scene::Scene>,
    /// atlas slot of the texture preview and the layer in it
    preview_slot: Option<Rect>,
    preview: Option<usize>,
    /// F11 tuning window (egui) and its host
    tune: Tune,
    /// the status bar's tuning Changes card is open (#434)
    changes_open: bool,
    ribbon: RibbonState,
    /// F1: the command search (#436)
    command: command::CommandBox,
    inst: Option<wgpu::Instance>,
    adapter: Option<wgpu::Adapter>,
    ghost: Option<ViewerGhost>,
    ghost_win: Option<GhostWin>,
    /// open the window when the event loop is next at hand (`about_to_wait`)
    ghost_open: bool,
    /// the camera a new ghost window starts with
    ghost_cam: CamMode,
    ghost_follow: Follow,
    /// #438: the Cine preview's frame this egui pass laid out (window pixels; the view is zoomed out to it, `shown_cam`)
    frame_rect: Option<[f32; 4]>,
    /// #793: motorworld's 3D view between its docked panels this egui pass laid out (window pixels; `shown_cam` frames the
    /// view in it, `cine::rect_cam`); None in motorview
    view_rect: Option<[f32; 4]>,
    /// #438: the camera the last preview dissolve frame came from, and the window-sized picture it was drawn into (with its depth)
    dis_from: Option<usize>,
    dis_snap: Option<(crate::render::Snapshot, wgpu::TextureView)>,
    /// Rewind (-1) / Forward (1) held in the ribbon this frame
    scrub: i8,
    /// timeline slider position asked for this frame (sim seconds)
    seek: Option<f64>,
    /// the Ghost page: path field, last result, listed files, load request (run after the frame)
    ghost_path: String,
    ghost_msg: String,
    ghost_files: Option<Vec<ghost::Entry>>,
    ghost_load: Option<PathBuf>,
    gui: Option<Gui>,
    /// the top bar and shelf's height (the shelf hides with `\`) in pixels (last frame)
    bar_h: f32,
    /// the Properties dock (right) and the status bar (bottom), in pixels
    pane_w: f32,
    /// width of the World Editor's tool palette (left edge), pixels
    left_w: f32,
    status_h: f32,
    /// menu items clicked in the egui pass, run after the frame
    pending: Vec<(Act, usize)>,
    /// held modifiers (`CTRL` | `SHIFT`)
    mods: u8,
    /// world-fill editor (Ctrl+E) and the mouse position in window pixels
    world: WorldEdit,
    cursor: (f32, f32),
    last_mesh: Instant,
    /// REMASTER the body recipe file of every car on the grid and when it last changed (#183)
    body_watch: Vec<(PathBuf, Option<std::time::SystemTime>)>,
    body_checked: Instant,
    /// the water bodies as last uploaded in full (`set_water`; None: unknown, after a scene load); `water_preview`: the
    /// GPU shows a drag's surface-only preview since (`set_water_surface`)
    last_water: Option<Vec<crate::procgen::water::Body>>,
    water_preview: bool,
    /// REMASTER glass (#626 phase 2): the styles as last applied (`glass_sync`; None: unknown, after a scene load)
    last_glass: Option<Vec<crate::procgen::glass::Style>>,
    /// what the grass was last built from (`grass::input_key`; None: unknown, after a scene load)
    last_grass: Option<(Vec<crate::procgen::grass::Body>, Vec<u8>, Vec<crate::procgen::fill::HideBox>)>,
    /// the World Editor re-meshed light during a drag (no grass, water surface only): the full re-mesh is still due
    remesh_full: bool,
    /// CustomCarColours per car slot (Properties > Car > Paint), until the line-up changes
    paints: HashMap<usize, [[u8; 3]; 3]>,
    /// the followed car drawn with the other model, original <-> generated (Ctrl+Shift+G)
    mesh_swap: bool,
    /// the speaker button's sound and music (#495)
    vsound: crate::view_sound::ViewSound,
    /// the wall-clock seconds the sim ran forward at normal pace this frame, for `vsound` (None: paused, scrubbing, no race)
    snd_play: Option<f32>,
    /// a paint edit waits for the end of the frame (`repaint` needs the GPU back)
    repaint_due: bool,
    /// REMASTER local light: `Gpu::local_status` of the last frame (the F11 page; the GPU is
    /// taken out of the app while egui runs)
    local_status: &'static str,
    /// the Cine editor (#152): while a sequence is open its clock drives the race
    cine: CineEdit,
}

/// #438: the view slot (`Gpu::select_view`) the Cine preview's outgoing dissolve camera keeps its TAA and blur history in
/// (0 = the window, 1 = the ghost window).
const PREVIEW_DISSOLVE_VIEW: usize = 4;

impl App {
    /// The graphics view drawn: `self.view`, but while a cine camera is previewed the mode of the shot under the clock
    /// wins when it has one (#427; F9 / the flags decide for shots without a `Mode`).
    fn shown_view(&self) -> View {
        View { mode: self.cine.preview_mode().unwrap_or(self.view.mode), ..self.view }
    }

    /// The camera the view is drawn, projected and picked with: `self.cam`, but while a Cine camera is previewed zoomed out
    /// and its lens shifted so the video's frame fits beside the panels (#438, #441, `cine::preview_cam`). `self.cam` keeps the camera's own zoom (Add key reads it).
    fn shown_cam(&self) -> Camera {
        let win = self.config.as_ref().map_or((1.0, 1.0), |c| (c.width as f32, c.height as f32));
        match self.frame_rect.filter(|_| self.cine.preview_cam().is_some()) {
            Some(r) => crate::cine::preview_cam(self.cam, r, win),
            // motorworld (#793): the view between the docked panels; F12's clean shot keeps the whole window
            None => match self.view_rect.filter(|_| !self.clean) {
                Some(r) => crate::cine::rect_cam(self.cam, r, win),
                None => self.cam,
            },
        }
    }

    /// #438: the on-air preview's dissolve this frame: the outgoing camera (zoomed out as `shown_cam`), the view it is drawn in
    /// (the graphics mode before the cut) and its scene, laid out with the session following its car as the render does.
    fn preview_dissolve(&mut self, size: (u32, u32)) -> Option<(cine_edit::PreviewDissolve, Camera, View, FrameParts)> {
        let d = self.cine.preview_dissolve()?;
        let r = self.frame_rect?;
        let cam = crate::cine::preview_cam(d.cam, r, (size.0 as f32, size.1 as f32));
        let mut view = self.dbg.passes.view(&View { mode: d.mode.unwrap_or(self.view.mode), ..self.view });
        view.show_line = false;
        let ss = self.sess.as_mut()?;
        let keep = (ss.focus, ss.cam);
        (ss.focus, ss.cam) = (d.slot, if d.hide { CamMode::InCar } else { CamMode::Chase });
        let parts = self.dbg.passes.parts(Some(ss), &cam, &view);
        (ss.focus, ss.cam) = keep;
        Some((d, cam, view, parts))
    }

    fn switch(&mut self, track: u32, car: u32) {
        if self.world.open && track != self.track && self.world.unsaved() {
            self.note("fill editor: Ctrl+S saves, Ctrl+R discards, before switching track");
            return;
        }
        if (track, car) != (self.track, self.car) {
            self.paints.clear();
        }
        let paint: Vec<_> = self.paints.iter().map(|(&k, &c)| (k, scene::CarPaint { colours: c, finish: self.args.car_finish })).collect();
        let Some((s, sess)) = load(&self.args.root, track, &drive::lineup(car), true, self.args.difficulty, self.args.ai_style, self.args.weather, self.view.world_fill(), &paint, self.args.world_colours.as_deref()) else { return };
        self.install(track, car, drive::lineup(car), s, sess);
    }

    /// Put a loaded scene and session in place (the race restarts, the camera resets).
    fn install(&mut self, track: u32, car: u32, cars: Vec<u32>, s: scene::Scene, sess: Option<Session>) {
        (self.track, self.car, self.cars) = (track, car, cars);
        self.start = (s.start_pos, s.start_dir);
        self.sess = sess;
        if let Some(ss) = self.sess.as_mut() {
            ss.race.set_hover(self.args.hover); // #712
        }
        if let Some(ss) = self.sess.as_mut().filter(|ss| ss.timeline.is_none()) {
            ss.record_timeline();
        }
        self.dbg.reset();
        self.reset_camera();
        self.picker = Some(Picker::new(&s));
        if let Some(g) = &mut self.gpu {
            g.load(&s);
            g.set_local_source(self.sess.as_mut().map(|ss| ss.share_shelter(&s)));
            g.load_wireframe(&s);
        }
        self.dbg.catalog = Some(Catalog::new(&s, self.sess.as_ref()));
        self.tune.loaded(self.sess.as_ref());
        (self.scene, self.preview) = (Some(s), None);
        self.body_watch = self
            .cars
            .iter()
            // REMASTER (#478): the model file too, whether it exists yet or not
            .flat_map(|&c| {
                let [glb, gltf] = crate::procgen::carmodel::candidates(&self.args.root, c);
                [crate::procgen::bodyfile::path(&self.args.root, c), crate::procgen::bodyfix::path(&self.args.root, c), glb, gltf]
            })
            .map(|p| {
                let m = mtime(&p);
                (p, m)
            })
            .collect();
        // the GPU holds the scene's own water and grass now
        (self.last_water, self.last_grass, self.last_glass) = (None, None, None);
        if self.world.open {
            self.world.begin(&self.args.root, track);
            self.world.scene_changed();
        }
    }

    /// Sim > Car, C: `switch` to another car on the same track with the camera kept: the free
    /// camera and the pause as they are, the race camera's mode, chase follow setting and followed slot too
    /// (the camera values are the live tunables, so they stay anyway).
    /// The race restarts, the new car on the grid.
    fn switch_car(&mut self, car: u32) {
        let keep = (self.cam, self.free, self.dbg.paused);
        let old = self.sess.as_ref().map(|ss| (ss.cam, ss.follow, ss.focus));
        self.switch(self.track, car);
        (self.cam, self.free, self.dbg.paused) = keep;
        if let (Some((cam, follow, focus)), Some(ss)) = (old, self.sess.as_mut()) {
            (ss.cam, ss.follow) = (cam, follow);
            if focus < ss.race.racers.len() {
                ss.focus = focus;
            }
        }
    }

    /// Run the Cine editor's requests (#152) after the frame: a sequence opened or started loads its race, the
    /// rest edit it from the free camera.
    fn cine_apply(&mut self) {
        if let Some(n) = self.cine.poll_job() {
            self.note(n);
        }
        self.poll_cine_dialog();
        let mut load = false;
        for req in std::mem::take(&mut self.cine.reqs) {
            // #438 a step that drops the sequence asks first while it has unsaved edits (one question at a time)
            if matches!(req, Req::New | Req::Open(_) | Req::Close) {
                if self.ask.is_some() {
                    break;
                }
                if let Some(name) = self.cine.unsaved_name() {
                    let kind = match req {
                        Req::New => AskKind::CineNew,
                        Req::Open(p) => AskKind::CineOpen(p),
                        _ => AskKind::CineClose,
                    };
                    self.ask = Some(make_ask(kind, None, Some(name), &[], self.profile));
                    break;
                }
            }
            match req {
                Req::Close => self.cine.close(),
                Req::Pick => self.pick_cine(),
                Req::Open(p) => match cine_edit::open(&p) {
                    Ok((seq, warns)) => {
                        for w in &warns {
                            eprintln!("{}: {w}", p.display());
                        }
                        self.cine.msg = if warns.is_empty() { format!("opened {}", p.display()) } else { format!("{} warnings: {}", warns.len(), warns.join("; ")) };
                        // a file of the install's old folder is saved (and rendered) in the sequences folder
                        let home = cine_edit::home(&self.args.root, &p);
                        let moved = home != p && !home.exists();
                        self.cine.set(seq, Some(home));
                        if moved {
                            self.cine.dirty = true;
                            self.cine.msg += " (old folder: Ctrl+S saves a copy to the Cine folder)";
                        }
                        load = true;
                    }
                    Err(e) => {
                        self.note(e.clone());
                        self.cine.msg = e;
                    }
                },
                Req::New => {
                    let cam = self.cine.saved.map_or(self.cam, |s| s.2);
                    let p = cine_edit::new_path(&self.args.root, self.track);
                    self.cine.set(cine_edit::new_seq(self.track, &cam), Some(p));
                    self.cine.dirty = true;
                    self.cine.msg = "new sequence: Ctrl+K adds a camera where you stand".into();
                    load = true;
                }
                Req::ApplyRace => load = true,
                Req::Render => self.cine.render(&self.args.root, self.view, self.dbg.passes, self.args.rt),
                r => self.cine.edit(r, &self.cam, self.sess.as_ref()),
            }
        }
        // #348 one undo step per finished edit (a drag with the pointer down waits for its release)
        let held = self.gui.as_ref().is_some_and(|g| g.ctx.input(|i| i.pointer.any_down()));
        self.cine.settle(held);
        if load {
            self.cine_race();
        }
    }

    /// Open…: the system file dialog for a `.cine`, in the Cine folder. It runs on a thread so the viewer keeps drawing;
    /// the picked file comes back through `poll_cine_dialog` as an `Open` request, which meets the unsaved guard.
    fn pick_cine(&mut self) {
        let Some(w) = self.window.clone() else { return };
        if self.cine_dialog.is_some() {
            return;
        }
        let dir = cine_edit::dir(&self.args.root);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut d = rfd::FileDialog::new().set_title("Open a Cine sequence").add_filter("Cine sequence (.cine)", &["cine", "CINE"]).set_parent(&*w);
            if dir.is_dir() {
                d = d.set_directory(&dir);
            }
            let _ = tx.send(d.pick_file());
        });
        self.cine_dialog = Some(rx);
    }

    /// The file dialog answered (or its thread ended): a picked file is opened.
    fn poll_cine_dialog(&mut self) {
        let Some(rx) = &self.cine_dialog else { return };
        let p = match rx.try_recv() {
            Ok(p) => p,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => None,
        };
        self.cine_dialog = None;
        if let Some(p) = p {
            self.cine.reqs.push(Req::Open(p));
        }
    }

    /// The open sequence's race becomes the viewer's (all AI, the render's start: `cine_render::race`); the clock
    /// goes back to 0, paused, free camera. The camera stays where it is on the same track.
    fn cine_race(&mut self) {
        let Some(seq) = self.cine.seq.as_ref() else { return };
        let (mut r, fps) = (seq.race.clone(), seq.fps);
        if self.world.open && r.track != self.track && self.world.unsaved() && r.recording.is_none() {
            return self.note("fill editor: Ctrl+S saves, Ctrl+R discards, before switching track");
        }
        let remaster = self.view.mode == crate::render::RenderMode::Remaster;
        match crate::cine_render::race(&self.args.root, &mut r, fps, remaster) {
            Ok((s, mut sess)) => {
                // a recording's frames do not start at the race load: no repro file of them (#423)
                if !sess.replay {
                    sess.setup = Some(run_setup(&self.args.root, r.track, &r.cars, &sess, r.difficulty));
                } else if self.world.open && r.track != self.track && self.world.unsaved() {
                    return self.note("fill editor: Ctrl+S saves, Ctrl+R discards, before switching track");
                }
                // the recorded track and cars show in the editor (and the race is the one loaded)
                self.cine.set_race(r.clone());
                let keep = (r.track == self.track).then(|| self.cine.saved.map_or(self.cam, |s| s.2));
                self.paints.clear();
                self.install(r.track, r.cars.last().copied().unwrap_or(1), r.cars.clone(), s, Some(sess));
                if let Some(c) = keep {
                    self.cam = c;
                }
                (self.free, self.dbg.paused) = (true, true);
                self.cine.restart(r);
            }
            Err(e) => {
                self.note(format!("cine race: {e}"));
                self.cine.msg = e;
            }
        }
    }

    /// The Cine editor's frame (#152): its clock drives the race (the Sim tab's timeline slider moves the clock), and
    /// the view looks through the previewed camera. True when the free camera flies.
    fn cine_update(&mut self, dt: f32) -> bool {
        if let Some(to) = self.seek.take() {
            let v = self.cine.video_secs(to as f32);
            self.cine.seek(v);
        }
        self.scrub = 0;
        let play = if self.dbg.paused { 0.0 } else { dt * self.dbg.time_scale() };
        let remaster = self.view.mode == crate::render::RenderMode::Remaster;
        let Some(sess) = self.sess.as_mut() else { return true };
        sess.fx.remaster = remaster;
        sess.fx.car_water = self.view.remaster.car_water;
        sess.grime.force = self.args.car_grime;
        sess.grime.force_air = self.args.car_air;
        sess.water.force_accel = self.args.car_accel;
        sess.water.trace = self.dbg.layers.carwater;
        sess.lens.force = self.args.cam_wet;
        sess.lightning_force = self.args.lightning;
        self.cine.frame(sess, play);
        self.cine.listen(&self.args.root, self.args.sound_device.as_deref(), sess, play);
        match self.cine.preview_cam() {
            Some((cam, slot, hide)) => {
                self.cine.saved.get_or_insert((sess.cam, sess.focus, self.cam));
                // as the render: the shown car is followed, a camera inside it leaves its body out
                sess.focus = slot;
                sess.cam = if hide { CamMode::InCar } else { CamMode::Chase };
                self.cam = cam;
                false
            }
            None => {
                self.cine_unpreview();
                if self.free {
                    return true;
                }
                if let Some(sess) = self.sess.as_ref() {
                    self.cam = chase(sess);
                }
                false
            }
        }
    }

    /// A Cine preview ended: the session's camera mode and followed car and the viewer's camera as they were.
    fn cine_unpreview(&mut self) {
        let Some((mode, focus, cam)) = self.cine.saved.take() else { return };
        if let Some(sess) = self.sess.as_mut() {
            sess.cam = mode;
            sess.focus = focus.min(sess.race.racers.len() - 1);
        }
        self.cam = cam;
    }

    /// Sim > Playback > Open run (#60 phase 2): a recorded `.mhr` becomes the race, its whole run on
    /// the timeline at 0:00. False when it could not be opened (nothing changes).
    fn open_run(&mut self, path: &Path) -> bool {
        let rec = match Recording::load(path) {
            Ok(r) => r,
            Err(e) => {
                self.note(format!("{}: {e}", path.display()));
                return false;
            }
        };
        if self.world.open && rec.header.track != self.track && self.world.unsaved() {
            self.note("fill editor: Ctrl+S saves, Ctrl+R discards, before switching track");
            return false;
        }
        let (s, sess, paint) = match load_run(&self.args.root, &rec) {
            Ok(x) => x,
            Err(e) => {
                self.note(format!("{}: {e}", path.display()));
                return false;
            }
        };
        self.paints = paint.into_iter().collect();
        self.install(rec.header.track, run_car(&rec), rec.header.cars.clone(), s, Some(sess));
        let secs = self.sess.as_ref().and_then(|ss| ss.timeline.as_ref()).map_or(0.0, |t| t.span().2);
        self.note(format!("{}: {} frames, {}", path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned()), rec.frames.len(), ribbon::clock(secs)));
        true
    }

    /// Sim > Playback > Save run: the recorded run as `Replays/<Track>-<time>.mhr`, the game's folder.
    fn save_run(&mut self) {
        let Some(dir) = ghost::replay_dir() else { return self.note("no settings folder to save into") };
        let rec = match self.sess.as_mut().map(Session::recording) {
            Some(Ok(r)) => r,
            Some(Err(e)) => return self.note(format!("run not saved: {e}")),
            None => return self.note("no race loaded"),
        };
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let name: String = rec.header.track_name.chars().filter(char::is_ascii_alphanumeric).collect();
        let path = dir.join(format!("{name}-{secs}.mhr"));
        match rec.save(&path) {
            Ok(()) => {
                self.note(format!("run saved: {} ({} frames)", path.display(), rec.frames.len()));
                self.ghost_files = None;
            }
            Err(e) => self.note(format!("run not saved: {e}")),
        }
    }

    /// REMASTER (#292): the followed car's generated body, with the recipes as loaded now, to
    /// `Exports/carNN.obj` in the settings folder (the same file each time: Blender re-imports it),
    /// its `carNN.mtl` and textures beside it (#540).
    fn export_body(&mut self) {
        self.export_car("obj", "body", crate::procgen::bodyobj::export);
    }

    /// REMASTER (#540): the followed car as a model-file blueprint (`procgen::blueprint`, as
    /// `--export-blueprint`) to `Exports/carNN.glb`.
    fn export_blueprint(&mut self) {
        self.export_car("glb", "blueprint", crate::procgen::blueprint::export);
    }

    /// the followed car through `export` to `Exports/carNN.<ext>`, the summary as a note
    fn export_car(&mut self, ext: &str, what: &str, export: fn(&Path, u32, u32, &Path) -> Result<String, String>) {
        let Some(dir) = ghost::export_dir() else { return self.note("no settings folder to export into") };
        let car = self.sess.as_ref().and_then(|ss| self.cars.get(ss.focus).copied()).unwrap_or(self.car);
        let path = dir.join(format!("car{car:02}.{ext}"));
        match export(&self.args.root, self.track, car, &path) {
            Ok(m) => {
                println!("{m}");
                self.note(m);
            }
            Err(e) => self.note(format!("{what} not exported: {e}")),
        }
    }

    /// Put the camera in front of a view-space point, `r` its size, looking down at it from
    /// the current heading (free camera, race paused).
    fn look_at(&mut self, c: Vec3, r: f32) {
        let f = self.cam.forward();
        let dir = (Vec3::new(f.x, 0.0, f.z).normalize_or(Vec3::NEG_Z) - Vec3::Y * 0.5).normalize();
        let eye = c - dir * (r * 2.0 + 4.0);
        let d = (c - eye).normalize();
        self.cam = Camera::new(eye, d.x.atan2(-d.z), d.y.asin());
        if !self.free {
            self.free = true;
            self.dbg.paused = true;
        }
    }

    /// Ctrl+E: the fill editor forces Remaster, the longest view distance and the paused free
    /// camera; closing puts the view back (in `fill_update`).
    fn fill_toggle(&mut self) {
        // motorworld: the editor is the program, it does not close (Esc asks to exit)
        if self.world.open && self.profile == Profile::World {
            return;
        }
        if self.world.open {
            // #473: closing would drop the unsaved pieces (reopening reloads the file), so ask first
            if let Some(fill) = self.unsaved_fill() {
                self.ask = Some(make_ask(AskKind::WorldClose, Some(fill), None, &[], self.profile));
            } else {
                self.fill_close();
            }
            return;
        }
        if self.scene.is_none() {
            return;
        }
        self.world.prev = Some((self.view.mode, self.view.distance));
        self.view.mode = RenderMode::Remaster;
        self.view.distance = View::MAX_DISTANCE;
        self.view.remaster.world_fill = true;
        self.view.remaster.water = true;
        self.free = true;
        self.dbg.paused = true;
        self.grab(false);
        self.world.begin(&self.args.root, self.track);
        if let Some(s) = &self.scene {
            self.world.set_objects(s);
        }
    }

    /// Close the World Editor and drop its dock page.
    fn fill_close(&mut self) {
        self.world.open = false;
        if self.tune.page == Some(Page::World) {
            self.tune.page = None;
        }
    }

    /// The Sky page's 'save for track': write sky.cfg, then fold the F11 values into the loaded
    /// dome so the picture does not change.
    fn sky_update(&mut self) {
        let Some((n, yaw, exposure, sun)) = self.tune.sky_saved.take() else { return };
        // #639: a wet race saves its `TrackNNRain` line, without light rain's lift (the shown exposure has it)
        let rain = self.scene.as_ref().is_some_and(|s| s.look.weather.is_some());
        let lift = self.scene.as_ref().and_then(|s| s.hdri.as_ref()).map_or(0.0, |h| h.lift);
        match crate::sky::save(&self.args.root, n, rain, yaw, exposure - lift, sun) {
            Ok(p) => {
                eprintln!("sky saved: {}", p.display());
                self.view.remaster.sky_tune = Default::default();
                if let Some(h) = self.scene.as_mut().and_then(|s| s.hdri.as_mut()) {
                    (h.yaw, h.exposure, h.follow_sun) = (yaw, exposure - lift, sun);
                }
                if let Some(g) = self.gpu.as_mut() {
                    g.set_dome_cfg(yaw, exposure, sun);
                }
            }
            Err(e) => eprintln!("sky not saved: {e}"),
        }
    }

    /// Ctrl+Shift+R or a changed recipe or `.fix` file: the cars rebuilt from their body recipes
    /// (`bodyfile`, #183) and hand fixes (`bodyfix`, #292) by reloading the scene (0.6 s), the camera staying where it is. A
    /// recipe that does not parse is reported in the status bar and nothing changes.
    fn reload_cars(&mut self, manual: bool) {
        for (p, _) in &self.body_watch {
            // REMASTER (#478): a model file is checked by loading it (one Blender is still writing does not load: the next save retries)
            if p.extension().is_some_and(|e| e == "glb" || e == "gltf") {
                if p.is_file() {
                    if let Err(e) = crate::procgen::carmodel::load(p) {
                        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        self.note(format!("{name}: {e}"));
                        return;
                    }
                }
                continue;
            }
            let Ok(text) = std::fs::read_to_string(p) else { continue };
            // REMASTER (#292): a `.fix` is checked with its own parser
            let checked = if p.extension().is_some_and(|e| e == "fix") { crate::procgen::bodyfix::parse(&text).map(drop) } else { crate::procgen::bodyfile::from_text(&text).map(drop) };
            if let Err(e) = checked {
                let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                self.note(format!("{name}: {e}"));
                return;
            }
        }
        self.switch_car(self.car);
        self.note(if manual { "car recipes and models reloaded" } else { "car recipe or model changed: cars reloaded" });
    }

    /// Properties > Car > Paint: the render scene reloaded with `paints` (0.6 s); unlike `switch`
    /// the race, the camera and the followed car stay.
    fn repaint(&mut self) {
        let paint: Vec<_> = self.paints.iter().map(|(&k, &c)| (k, scene::CarPaint { colours: c, finish: self.args.car_finish })).collect();
        let s = match scene::load(&self.args.root, self.track, &self.cars, &paint) {
            Ok(s) => s,
            Err(e) => return self.note(format!("paint: {e}")),
        };
        if let Some(ss) = self.sess.as_mut() {
            ss.set_wheels(&s);
        }
        self.picker = Some(Picker::new(&s));
        if let Some(g) = &mut self.gpu {
            g.load(&s);
            g.set_local_source(self.sess.as_mut().map(|ss| ss.share_shelter(&s)));
            g.load_wireframe(&s);
        }
        self.dbg.catalog = Some(Catalog::new(&s, self.sess.as_ref()));
        (self.scene, self.preview) = (Some(s), None);
        (self.last_water, self.last_grass, self.last_glass) = (None, None, None);
        if self.world.open {
            self.world.scene_changed();
            if let Some(s) = &self.scene {
                self.world.set_objects(s);
            }
        }
    }

    /// Swap mesh: which model the followed car shows now.
    fn mesh_note(&self) -> String {
        let (Some(s), Some(ss)) = (&self.scene, &self.sess) else { return "no race loaded".into() };
        let name = s.car_names.get(ss.focus).map_or("car", String::as_str);
        let has = s.remaster_cars.get(ss.focus * scene::CAR_MESHES).is_some_and(|m| !m.is_empty());
        let generated = self.view.generated_cars() != self.mesh_swap;
        let swapped = if self.mesh_swap { " (swapped)" } else { "" };
        match (has, generated) {
            (false, _) => format!("{name}: no generated mesh"),
            (true, true) => format!("{name}: generated mesh{swapped}"),
            (true, false) => format!("{name}: original mesh{swapped}"),
        }
    }

    /// Twice a second: a body recipe file that changed (or appeared) reloads the cars.
    fn body_poll(&mut self) {
        if self.body_checked.elapsed().as_millis() < 500 {
            return;
        }
        self.body_checked = Instant::now();
        let mut changed = false;
        for (p, m) in &mut self.body_watch {
            let now = mtime(p);
            if now != *m {
                (*m, changed) = (now, true);
            }
        }
        if changed {
            self.reload_cars(false);
        }
    }

    /// Run the editor's commands, restore the view when it closed, upload the re-meshed fill.
    fn fill_update(&mut self) {
        if !self.world.open {
            if let Some((mode, distance)) = self.world.prev.take() {
                (self.view.mode, self.view.distance) = (mode, distance);
            }
            return;
        }
        let cmds = std::mem::take(&mut self.world.cmds);
        if let Some(s) = &self.scene {
            // the road's centreline keeps the hole finder to the interior
            let centre = if cmds.contains(&Cmd::Holes) { self.sess.as_ref().map(|s| TrackCache::new(&s.race).centre).unwrap_or_default() } else { Vec::new() };
            for c in cmds {
                self.world.run(c, s, &centre);
            }
            // the selected stamp's cut triangles (re-cut only when its box changed), the selected glass style's faces
            self.world.refresh_capture(s);
            self.world.refresh_glass(s);
        }
        // meshing walks every world vertex: while dragging, at most ~7 times a second
        let ready = !self.world.dragging() || self.last_mesh.elapsed().as_millis() > 150;
        // the light re-mesh of a drag leaves the grass and the water's bed for the release
        if (self.world.dirty_mesh && ready) || (self.remesh_full && !self.world.dragging()) {
            self.fill_remesh();
        }
    }

    /// Rebuild what the fill draws (pieces, clouds, picking, water, grass) from the editor's file. While the mouse holds a
    /// drag it is light [design choice]: the pieces, picking and the water's surface (flat, `water::preview`); the grass
    /// (~0.5 s on a whole track, more under a big grass plane) and the full water follow on release, each only when what it is
    /// built from changed.
    fn fill_remesh(&mut self) {
        self.hide_sync();
        self.glass_sync();
        let (Some(g), Some(s)) = (self.gpu.as_mut(), &self.scene) else { return };
        let light = self.world.dragging();
        let t0 = Instant::now(); // TIMING temporary
        let fill = crate::procgen::fill::mesh_pieces(&self.world.file, s);
        // pieces hidden by an eye or a layer are not drawn, picked or grown over with grass (#477); the hill crests stay
        // from the whole file: the gizmos of the pieces that show need them
        let w = &self.world;
        let (verts, shares, pieces) = crate::procgen::fill::without_hidden(&fill, &|i| w.piece_hidden(i));
        g.set_fill(&verts, &shares);
        g.set_clouds(&crate::procgen::fill::clouds_where(&w.file, &|i| !w.piece_hidden(i)));
        // REMASTER cover boxes (#649): the shaders' list and the session's (lens drops, rain sound)
        let covers = crate::procgen::fill::covers_where(&w.file, &|i| !w.piece_hidden(i));
        g.set_covers(&covers);
        if let Some(ss) = self.sess.as_mut() {
            ss.covers = covers;
        }
        // REMASTER planted lamp posts (#673): their lights and head halos
        g.set_fill_lamps(&s.fill_lamps(&crate::procgen::fill::lamps_where(&w.file, &|i| !w.piece_hidden(i))));
        // the viewport click picks the fill's pieces
        if let Some(p) = &mut self.picker {
            p.set_fill(&verts, &pieces);
        }
        (self.world.hill_crest, self.world.cliff_scree) = (fill.hills, fill.scree);
        let t_fill = t0.elapsed();
        let water = &self.world.file.water;
        let water_changed = self.last_water.as_ref() != Some(water);
        if light {
            if water_changed {
                g.set_water_surface(&crate::procgen::water::preview(water, s));
                self.water_preview = true;
            }
        } else if water_changed || self.water_preview {
            g.set_water(s, &crate::procgen::water::build(water, s));
            (self.last_water, self.water_preview) = (Some(water.clone()), false);
        }
        let t_water = t0.elapsed() - t_fill;
        // the grass grows on the fill's ground pieces too
        let mut grass = false;
        if !light {
            let bodies = crate::procgen::grass::track_bodies(&self.world.file, &s.world_textures);
            let key = crate::procgen::grass::input_key(&bodies, s, &verts);
            if self.last_grass.as_ref() != Some(&key) {
                // (#699: and its cut, without what the hide boxes hide)
                let m = crate::procgen::grass::build(&bodies, s, &verts, &shares);
                g.set_grass(&m, m.cut(s).as_ref());
                (self.last_grass, grass) = (Some(key), true);
            }
        }
        let ms = |d: std::time::Duration| d.as_secs_f64() * 1e3;
        eprintln!("TIMING remesh {} {:.0} ms: fill {:.0}, water {:.0}, grass {:.0}{}", if light { "light" } else { "full" }, ms(t0.elapsed()), ms(t_fill), ms(t_water), ms(t0.elapsed() - t_fill - t_water), if grass { " (rebuilt)" } else { "" });
        self.remesh_full = light;
        self.world.dirty_mesh = false;
        self.last_mesh = Instant::now();
    }

    /// REMASTER hide boxes (#687 phase 2): the shown hide boxes onto the world; the GPU's cut worlds and light masks are
    /// rebuilt only when the boxes changed.
    fn hide_sync(&mut self) {
        use crate::procgen::fill;
        let (Some(g), Some(s)) = (self.gpu.as_mut(), self.scene.as_mut()) else { return };
        let w = &self.world;
        let boxes = fill::hides_where(&w.file, &|i| !w.piece_hidden(i));
        if boxes == s.hide_boxes {
            return;
        }
        s.set_hide(boxes);
        g.set_fill_hide(s);
    }

    /// REMASTER glass (#626 phase 2): the editor's `Glass` styles onto the world. A changed scope (a style added, removed,
    /// reordered or re-scoped) re-tags the world and uploads it again, before the pieces are meshed (a stamp copies the
    /// tags) and with the water's world variant rebuilt; a changed look only replaces the styles' rows.
    fn glass_sync(&mut self) {
        use crate::procgen::glass;
        let (Some(g), Some(s)) = (self.gpu.as_mut(), self.scene.as_mut()) else { return };
        let styles = &self.world.file.glass;
        if self.last_glass.as_ref() == Some(styles) {
            return;
        }
        let scope = |v: &[glass::Style]| v.iter().map(|st| (st.name.clone(), st.piece, st.max)).collect::<Vec<_>>();
        // (#694 the motortex frameless styles follow the editor's, which keep their indices)
        let all = glass::with_pack(styles, &s.pack_glass);
        let params = if self.last_glass.as_deref().is_none_or(|l| scope(l) != scope(styles)) {
            let (params, _) = glass::retag(&all, s);
            g.set_world_env(s, &params);
            // the world without the water is cut from `Scene::tris` too
            self.last_water = None;
            params
        } else {
            all.iter().take(glass::MAX_STYLES).map(glass::Style::packed).collect()
        };
        g.set_glass(&params);
        s.glass_params = params;
        self.last_glass = Some(styles.clone());
    }

    /// The point under the mouse in game space: the world surface (Shift: its nearest triangle
    /// vertex), else the working-height plane.
    fn fill_cast(&self) -> Option<Vec3> {
        let c = self.config.as_ref()?;
        let dir = debug::cursor_ray(&self.shown_cam(), (c.width, c.height), self.view.fov_x, self.cursor);
        let pk = self.picker.as_ref()?;
        let world = pk.cast(self.cam.pos, dir, 3000.0, &[], &[]);
        // ground the user added (fill pieces) counts as well as the original world
        let skip = self.world.ground_skip(None);
        let fill = pk.cast_fill(self.cam.pos, dir, 3000.0, &|i| skip.get(i).copied().unwrap_or(true)).map(|(_, t)| t);
        if let Some(t) = fill.filter(|&t| world.is_none_or(|h| t < h.t)) {
            return Some((self.cam.pos + dir * t) * world_edit::FLIP);
        }
        if let Some(h) = world {
            let mut p = h.point;
            if let (true, Target::World { .. }, Some(s)) = (self.mods & SHIFT != 0, h.target, &self.scene) {
                if let Some(t) = s.tris.get(h.tri * 3..h.tri * 3 + 3) {
                    p = t.iter().map(|v| Vec3::from(v.pos)).min_by(|a, b| a.distance(h.point).total_cmp(&b.distance(h.point))).unwrap_or(p);
                }
            }
            return Some(p * world_edit::FLIP);
        }
        let t = (self.world.work_y - self.cam.pos.y) / dir.y;
        (dir.y.abs() > 1e-4 && (0.0..3000.0).contains(&t)).then(|| (self.cam.pos + dir * t) * world_edit::FLIP)
    }

    /// REMASTER glass (#626 phase 2): the world triangle under the mouse (the original world only, not the fill's pieces)
    fn world_tri_under(&self) -> Option<usize> {
        let c = self.config.as_ref()?;
        let dir = debug::cursor_ray(&self.shown_cam(), (c.width, c.height), self.view.fov_x, self.cursor);
        self.picker.as_ref()?.cast(self.cam.pos, dir, 3000.0, &[], &[]).filter(|h| matches!(h.target, Target::World { .. })).map(|h| h.tri)
    }

    /// LMB in the editor: add a point while drawing, else grab a handle of the selected piece.
    fn fill_press(&mut self) {
        // REMASTER hide boxes (#687 phase 2): the object under the mouse (the ray's own triangle)
        if self.world.armed() == Some(Kind::Hide) {
            let tri = self.world_tri_under();
            if let (Some(at), Some(s)) = (self.fill_cast(), &self.scene) {
                self.world.hide_click(s, tri, at);
            }
            return;
        }
        if self.world.armed() == Some(Kind::Glass) {
            let (tri, shift) = (self.world_tri_under(), self.mods & SHIFT != 0);
            if let Some(s) = &self.scene {
                self.world.glass_click(s, tri, shift);
            }
            return;
        }
        if self.world.drawing() {
            if let (Some(p), Some(s), Some(pk)) = (self.fill_cast(), &self.scene, &self.picker) {
                if self.world.capture {
                    // "New stamp": the building under the cursor (the ray's own triangle, not the snapped point's)
                    let tri = self.config.as_ref().and_then(|c| {
                        let dir = debug::cursor_ray(&self.shown_cam(), (c.width, c.height), self.view.fov_x, self.cursor);
                        pk.cast(self.cam.pos, dir, 3000.0, &[], &[]).filter(|h| matches!(h.target, Target::World { .. })).map(|h| h.tri)
                    });
                    self.world.set_capture_fit(s, tri);
                }
                // the lamp tool (#673) turns each post's arm to the road: the AI nodes, once per track
                if self.world.armed() == Some(Kind::Lamp) && self.world.road.is_empty() {
                    if let Some(se) = &self.sess {
                        self.world.road = TrackCache::new(&se.race).nodes;
                    }
                }
                let skip = self.world.ground_skip(None);
                self.world.add_point(p, s, &|q| ground_below(pk, q, &skip));
            }
            return;
        }
        // Edit Mesh (#791): keep a grab, a gizmo axis, else select by the mode
        if self.world.mesh_grabbing() {
            self.world.mesh_cmd(MeshCmd::Confirm);
            return;
        }
        if self.fill_gizmo_press() {
            return;
        }
        if self.world.mesh_active() {
            let (Some(c), Some(ray)) = (&self.config, self.fill_ray()) else { return };
            let (cam, size, fov) = (&self.shown_cam(), (c.width, c.height), self.view.fov_x);
            self.world.mesh_press(&|p| debug::project(cam, size, fov, p * world_edit::FLIP), self.cursor, ray, self.mods & SHIFT != 0);
            return;
        }
        let Some(c) = &self.config else { return };
        let size = (c.width, c.height);
        let cam = self.shown_cam();
        let near = |(i, h): (usize, Vec3)| {
            let (x, y) = debug::project(&cam, size, self.view.fov_x, h * world_edit::FLIP)?;
            let d = (x - self.cursor.0).hypot(y - self.cursor.1);
            (d <= world_edit::PICK_PX).then_some((i, d))
        };
        let nearest = |hs: Vec<Vec3>| hs.into_iter().enumerate().filter_map(near).min_by(|a, b| a.1.total_cmp(&b.1));
        let (point, scree) = (nearest(self.world.sel_handles()), nearest(self.world.scree_handles()));
        // a cliff's scree handles (#726): whichever of the two kinds is nearer the cursor
        if let Some((i, d)) = scree {
            if point.is_none_or(|(_, p)| d < p) {
                if let Some(ray) = self.fill_ray() {
                    self.world.scree_press(i, self.cursor, ray);
                }
                return;
            }
        }
        if let Some((i, _)) = point {
            self.world.begin_drag(i);
            return;
        }
        // REMASTER clouds (#470): a click on a cloud's centre marker selects it (and a drag moves it)
        let marker = self.world.cloud_markers().into_iter().filter_map(|(i, h)| near((i, h)).map(|(i, d)| (i, h, d))).min_by(|a, b| a.2.total_cmp(&b.2));
        if let Some((i, h, _)) = marker {
            self.world.piece_press(i, h, self.cursor);
            return;
        }
        // a click on a fill piece selects it (and a drag moves it); on bare world or sky the piece stays
        let (Some(ray), Some(pk)) = (self.fill_ray(), self.picker.as_ref()) else { return };
        let dir = ray.1 * world_edit::FLIP;
        let world_t = pk.cast(self.cam.pos, dir, 3000.0, &[], &[]).map_or(f32::MAX, |h| h.t);
        // pieces that lie on the world (draped ground, patches) win over it within half a metre
        let piece = pk.cast_fill(self.cam.pos, dir, 3000.0, &|i| !self.world.pickable(i)).filter(|&(_, t)| t <= world_t + 0.5);
        if let Some((i, t)) = piece {
            self.world.piece_press(i, (self.cam.pos + dir * t) * world_edit::FLIP, self.cursor);
        } else {
            self.world.clear_vertex();
        }
    }

    /// A held piece follows the mouse (`WorldEdit::piece_drag`); blocks and plants find the ground under
    /// them with a ray straight down the world [APPROX: the first surface below, a roof if the piece is under one].
    fn fill_piece_move(&mut self) {
        let (Some(ray), Some(pk)) = (self.fill_ray(), self.picker.as_ref()) else { return };
        let skip = self.world.ground_skip(self.world.dragged());
        self.world.piece_drag(ray, self.cursor, &|p| ground_below(pk, p, &skip));
    }

    /// The plant brush stroke follows the held mouse, stamping on the ground under the path.
    fn fill_paint_move(&mut self) {
        let (Some(p), Some(pk), Some(s)) = (self.fill_cast(), self.picker.as_ref(), self.scene.as_ref()) else { return };
        self.world.cursor_ground = Some(p);
        let skip = self.world.ground_skip(None);
        self.world.stroke_to(p, s, &|q| ground_below(pk, q, &skip));
    }

    /// The world edge under the cursor for the magnet and the Ground tool's From edge (#791 phase 4,
    /// `WorldEdit::edge_hover`); the edge graph is built the first time it is wanted.
    fn fill_edge_hover(&mut self) {
        if !self.world.open {
            return;
        }
        let (Some(c), Some(ray), Some(s)) = (&self.config, self.fill_ray(), &self.scene) else { return };
        if self.world.snap_wanted(self.mods & CTRL != 0) {
            self.world.world_edges(s);
        }
        let (cam, size, fov) = (&self.shown_cam(), (c.width, c.height), self.view.fov_x);
        self.world.edge_hover(&|p| debug::project(cam, size, fov, p * world_edit::FLIP), self.cursor, ray, self.mods & CTRL != 0);
    }

    /// The mouse ray in game space: origin, direction.
    fn fill_ray(&self) -> Option<(Vec3, Vec3)> {
        let c = self.config.as_ref()?;
        Some((self.cam.pos * world_edit::FLIP, debug::cursor_ray(&self.shown_cam(), (c.width, c.height), self.view.fov_x, self.cursor) * world_edit::FLIP))
    }

    /// Hover highlight of the transform gizmo's axes, or the held axis following the mouse.
    fn fill_gizmo_move(&mut self) {
        let (Some(c), Some(ray)) = (&self.config, self.fill_ray()) else { return };
        if self.world.gizmo_dragging() {
            self.world.gizmo_drag(ray);
            return;
        }
        let (cam, size, fov) = (&self.shown_cam(), (c.width, c.height), self.view.fov_x);
        self.world.gizmo_hover(ray.0, &|p| debug::project(cam, size, fov, p * world_edit::FLIP), self.cursor);
    }

    /// LMB on a gizmo axis starts a move or rotation.
    fn fill_gizmo_press(&mut self) -> bool {
        let (Some(c), Some(ray)) = (&self.config, self.fill_ray()) else { return false };
        let (cam, size, fov) = (&self.shown_cam(), (c.width, c.height), self.view.fov_x);
        self.world.gizmo_press(ray.0, &|p| debug::project(cam, size, fov, p * world_edit::FLIP), self.cursor, ray)
    }

    /// The Cine editor has the left mouse button (#152): a sequence open, its ribbon tab up, the World editor closed
    /// and the free camera not holding the mouse.
    fn cine_mouse(&self) -> bool {
        self.cine.active() && self.ribbon.tab == RTab::Cine && !self.world.open && !self.grabbed && self.sess.is_some()
    }

    /// The Cine editor's lines are drawn: a sequence open and its tab or page shown.
    fn cine_gizmos(&self) -> bool {
        self.cine.active() && !self.world.open && (self.ribbon.tab == RTab::Cine || self.tune.page == Some(Page::Cine))
    }

    /// LMB in the Cine editor: a gizmo arrow, else pick a camera, key or aim point.
    fn cine_press(&mut self) {
        let (Some(c), Some(ray)) = (&self.config, self.fill_ray()) else { return };
        let (cam, size, fov) = (&self.shown_cam(), (c.width, c.height), self.view.fov_x);
        self.cine.press(&|p| debug::project(cam, size, fov, p * world_edit::FLIP), self.cursor, ray, self.sess.as_ref().map(|s| &s.race));
    }

    /// The mouse moved in the Cine editor: the held point follows it, else the arrows light up under it.
    fn cine_move(&mut self) {
        let (Some(c), Some(ray)) = (&self.config, self.fill_ray()) else { return };
        let (cam, size, fov) = (&self.shown_cam(), (c.width, c.height), self.view.fov_x);
        self.cine.mouse_move(&|p| debug::project(cam, size, fov, p * world_edit::FLIP), self.cursor, ray, self.sess.as_ref().map(|s| &s.race));
    }

    /// Take or release the mouse for free-camera look.
    fn grab(&mut self, on: bool) {
        let Some(w) = &self.window else { return };
        let ok = if on {
            // Locked is not available on X11 / Windows; Confined still gives raw motion
            w.set_cursor_grab(CursorGrabMode::Locked).or_else(|_| w.set_cursor_grab(CursorGrabMode::Confined)).is_ok()
        } else {
            let _ = w.set_cursor_grab(CursorGrabMode::None);
            false
        };
        w.set_cursor_visible(!ok);
        self.grabbed = ok;
    }

    /// Right-drag look: while the button is down the cursor is hidden and held in the window, so the
    /// drag can't run off it; on release it comes back where the drag began. `grab` (the free camera's
    /// own grab, which keeps the mouse until Esc) is not involved and needs none of this.
    fn look_grab(&mut self, on: bool) {
        self.looking = on;
        let Some(w) = &self.window else { return };
        if on {
            if self.free && !self.grabbed && self.look_at.is_none() {
                // Locked is not available on X11 / Windows; Confined still gives raw motion
                if w.set_cursor_grab(CursorGrabMode::Locked).or_else(|_| w.set_cursor_grab(CursorGrabMode::Confined)).is_ok() {
                    w.set_cursor_visible(false);
                    self.look_at = Some(self.cursor);
                }
            }
        } else if let Some(at) = self.look_at.take() {
            // put the cursor back before letting go (Wayland only honours it while locked)
            let _ = w.set_cursor_position(winit::dpi::PhysicalPosition::new(at.0 as f64, at.1 as f64));
            let _ = w.set_cursor_grab(CursorGrabMode::None);
            w.set_cursor_visible(true);
            self.cursor = at;
        }
    }

    fn reset_camera(&mut self) {
        let fwd = Vec3::new(self.start.1.x, 0.0, self.start.1.z).normalize_or(Vec3::NEG_Z);
        self.cam = Camera::looking(self.start.0 - fwd * 9.0 + Vec3::Y * 3.5, fwd);
        self.cam.pitch = -0.15;
    }

    fn resize(&mut self, w: u32, h: u32) {
        let (Some(s), Some(c), Some(g)) = (&self.surface, &mut self.config, &self.gpu) else { return };
        c.width = w.max(1);
        c.height = h.max(1);
        s.configure(&g.device, c);
        self.depth = Some(g.depth_view(c.width, c.height));
    }

    fn key(&self, codes: &[KeyCode]) -> bool {
        codes.iter().any(|c| self.keys.contains(c))
    }

    fn note(&mut self, msg: impl Into<String>) {
        self.note = Some((msg.into(), Instant::now()));
    }

    /// What the crosshair points at.
    fn target(&self) -> Option<Hit> {
        let p = self.picker.as_ref()?;
        let cars = self.sess.as_ref().map(Session::models).unwrap_or_default();
        let props = self.sess.as_ref().map(Session::prop_models).unwrap_or_default();
        p.cast(self.cam.pos, self.cam.forward(), PICK_RANGE, &cars, &props)
    }

    /// The crosshair target's overlay lines from "object:" on, or None.
    fn target_lines(&self) -> Option<Vec<String>> {
        let p = self.picker.as_ref()?;
        let lines = info_lines(None, self.track, &self.cam, p, self.target(), self.sess.as_ref());
        let i = lines.iter().position(|l| l.starts_with("object:"))?;
        Some(lines[i..].to_vec())
    }

    /// Copy `text` to the clipboard (the F3 card's copy button).
    fn copy_text(&mut self, text: String) {
        if self.clipboard.is_none() {
            self.clipboard = arboard::Clipboard::new().map_err(|e| eprintln!("clipboard: {e}")).ok();
        }
        let ok = self.clipboard.as_mut().is_some_and(|c| c.set_text(text).map_err(|e| eprintln!("clipboard: {e}")).is_ok());
        self.note(if ok { "copied to clipboard" } else { "clipboard unavailable" });
    }

    /// I: a targeted car becomes the followed car (with the sim panel on); anything else is
    /// pinned to the overlay. With nothing targeted, unpin.
    fn inspect(&mut self) {
        if let (Some(Hit { target: Target::Car { slot, .. }, .. }), Some(s)) = (self.target(), self.sess.as_mut()) {
            s.focus = slot;
            self.dbg.panel = self.dbg.panel.max(1);
            let msg = format!("following {}", s.racer_label(slot));
            self.note(msg);
            return;
        }
        let hit = self.target();
        let details = match (hit, &self.picker, &self.scene) {
            (Some(h), Some(p), Some(s)) => Some(inspect::target_details(s, p, self.sess.as_ref(), &h)),
            _ => None,
        };
        self.dbg.pinned_layer = details.as_ref().and_then(|d| d.1);
        self.dbg.pinned = self.target_lines().map(|l| [vec!["pinned (I: again / unpin):".to_string()], l, details.map(|d| d.0).unwrap_or_default()].concat());
        if self.dbg.pinned.is_none() {
            self.note("unpinned");
        }
    }

    /// Load a .ghl or .mhr into the viewer. The ghost's track and car must be loaded to draw
    /// it (its own meshes): the session switches to them when they are not.
    fn load_ghost(&mut self, path: &Path) {
        match ViewerGhost::load(&self.args.root, path) {
            Ok(mut g) => {
                g.sync = self.args.ghost_sync;
                let track = g.track_no.unwrap_or(self.track);
                if track != self.track || !self.cars.contains(&g.car) {
                    self.switch(track, g.car);
                }
                self.ghost_msg = format!("loaded {} ({:.2} s, car {}{})", g.name, g.track.lap_ms as f32 / 1000.0, g.car, g.track_no.map_or(", track unknown".into(), |t| format!(", track {t}")));
                self.ghost = Some(g);
            }
            Err(e) => self.ghost_msg = format!("{}: {e}", path.display()),
        }
        eprintln!("ghost: {}", self.ghost_msg);
    }

    /// The ghost view window: a second surface on the same device and format.
    fn open_ghost_window(&mut self, el: &ActiveEventLoop) {
        let (Some(inst), Some(adapter), Some(gpu), Some(main)) = (&self.inst, &self.adapter, &self.gpu, &self.config) else { return };
        let window = match el.create_window(self.profile.app_icon(Window::default_attributes()).with_title("motorview — ghost").with_inner_size(winit::dpi::LogicalSize::new(960, 540))) {
            Ok(w) => Arc::new(w),
            Err(e) => return eprintln!("ghost window: {e}"),
        };
        let Ok(surface) = inst.create_surface(window.clone()) else { return eprintln!("ghost window: no surface") };
        let size = window.inner_size();
        let Some(mut config) = surface.get_default_config(adapter, size.width.max(1), size.height.max(1)) else { return eprintln!("ghost window: no surface config") };
        // the pipelines are built for the main surface's format
        if !surface.get_capabilities(adapter).formats.contains(&main.format) {
            return eprintln!("ghost window: the surface does not support {:?}", main.format);
        }
        config.format = main.format;
        config.present_mode = wgpu::PresentMode::AutoNoVsync;
        surface.configure(&gpu.device, &config);
        let depth = gpu.depth_view(config.width, config.height);
        let now = Instant::now();
        let follow = match (self.ghost_follow, &self.ghost, &self.sess) {
            (Follow::Ghost, None, Some(s)) => Follow::Car(s.focus),
            (f, ..) => f,
        };
        self.ghost_win = Some(GhostWin { window, surface, config, depth, cam: PoseCam::new(self.ghost_cam), follow, last: now, title_at: now, held: None });
    }

    fn ghost_event(&mut self, ev: WindowEvent) {
        match ev {
            WindowEvent::CloseRequested => self.ghost_win = None,
            WindowEvent::Resized(s) => {
                if let (Some(gw), Some(g)) = (self.ghost_win.as_mut(), &self.gpu) {
                    gw.config.width = s.width.max(1);
                    gw.config.height = s.height.max(1);
                    gw.surface.configure(&g.device, &gw.config);
                    gw.depth = g.depth_view(gw.config.width, gw.config.height);
                }
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed && !event.repeat => {
                if let PhysicalKey::Code(code) = event.physical_key {
                    match code {
                        KeyCode::KeyC | KeyCode::Tab | KeyCode::KeyY => self.act(Act::GhostCam, 0),
                        KeyCode::Escape => self.ghost_win = None,
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    /// Draw the ghost window after the main one (own targets: `Gpu::select_view`).
    fn ghost_frame(&mut self) {
        let Some(mut gw) = self.ghost_win.take() else { return };
        self.draw_ghost_window(&mut gw);
        // kept while there is a race to show
        if self.sess.is_some() {
            self.ghost_win = Some(gw);
        }
    }

    fn draw_ghost_window(&self, gw: &mut GhostWin) {
        let (Some(gpu), Some(sess)) = (&self.gpu, &self.sess) else { return };
        let g = self.ghost.as_ref();
        let now = Instant::now();
        let dt = (now - gw.last).as_secs_f32().min(0.1);
        gw.last = now;
        let frame = match gw.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t) | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => return gw.surface.configure(&gpu.device, &gw.config),
            _ => return,
        };
        let at = match gw.follow {
            Follow::Ghost => g.and_then(|g| g.pose(sess)).map(|p| (p.pos, p.rot)),
            Follow::Car(i) => sess.race.racers.get(i).map(|r| (r.car.pos, r.car.rot)),
        };
        let cam = match at {
            Some((pos, rot)) => {
                let c = gw.cam.camera(&sess.race, &sess.base_tune(), pos, rot, dt);
                gw.held = Some(c);
                c
            }
            None => gw.held.unwrap_or_else(|| sess.camera()),
        };
        if gw.title_at.elapsed().as_millis() > 250 {
            gw.title_at = now;
            let mode = tune::CAM_MODES.iter().find(|m| m.0 == gw.cam.mode).map_or("?", |m| m.1);
            let who = match gw.follow {
                Follow::Ghost => g.map_or("ghost".to_string(), |g| g.name.clone()),
                Follow::Car(i) => sess.race.racers.get(i).map_or("?".to_string(), |r| format!("#{i} {}", r.driver.name)),
            };
            let state = if at.is_some() { String::new() } else { " (waiting for the ghost's lap)".into() };
            gw.window.set_title(&format!("motorview — {who} — {mode} camera{state}"));
        }
        let size = (gw.config.width, gw.config.height);
        let target = frame.texture.create_view(&Default::default());
        let view = self.dbg.passes.view(&self.view);
        let mut parts = self.dbg.passes.parts(Some(sess), &cam, &view);
        ghost_scene(&mut parts, sess, g, gw.cam.mode, gw.follow);
        let f = parts.frame();
        gpu.select_view(1);
        let mut enc = gpu.device.create_command_encoder(&Default::default());
        gpu.draw(&mut enc, &target, &gw.depth, size, &cam, &view, &f);
        gpu.queue.submit([enc.finish()]);
        gpu.queue.present(frame);
        gpu.select_view(0);
    }

    /// The held driving keys as a car input: the arrows, and WASD too when `wasd` (the race camera).
    /// Digital steering with the game's half-lock-then-ramp keyboard behaviour.
    fn key_input(&mut self, wasd: bool, dt: f32) -> Input {
        let ctrl = self.mods & CTRL != 0;
        let held = |arrow: KeyCode, letter: KeyCode| !ctrl && (self.keys.contains(&arrow) || wasd && self.keys.contains(&letter));
        let (left, right) = (held(KeyCode::ArrowLeft, KeyCode::KeyA), held(KeyCode::ArrowRight, KeyCode::KeyD));
        let (throttle, brake) = (held(KeyCode::ArrowUp, KeyCode::KeyW), held(KeyCode::ArrowDown, KeyCode::KeyS));
        let racing = self.sess.as_ref().is_none_or(|s| s.race.started());
        let (throttle, brake) = self.pedals.update(throttle as u8 as f32, brake as u8 as f32, racing, dt);
        Input { throttle, brake, steer: self.steer_keys.update(left, right, dt), ..Default::default() }
    }

    /// One frame: the sim and cameras (`update_frame`), then the viewer's sound (#495).
    fn update(&mut self, dt: f32) {
        self.snd_play = None;
        self.update_frame(dt);
        self.sound_tick();
    }

    /// The speaker button's Sound and Music, heard from the camera on screen. Hushed while the Cine editor is open (it has
    /// its own sound) or there is no race.
    fn sound_tick(&mut self) {
        let Some(sess) = self.sess.as_ref().filter(|_| !self.cine.active()) else { return self.vsound.hush() };
        let in_car = !self.free && sess.cam == CamMode::InCar;
        let enclosed = !self.free && matches!(sess.cam, CamMode::InCar | CamMode::Bumper);
        let f = crate::view_sound::Frame { sess, cam: self.cam, in_car, enclosed, track: self.track, car: self.car, mode: self.view.mode, world_fill: self.view.world_fill(), play: self.snd_play };
        self.vsound.update(&f);
    }

    fn update_frame(&mut self, dt: f32) {
        self.body_poll();
        self.fill_update();
        self.sky_update();
        if self.cine.active() && self.sess.is_some() {
            if self.cine_update(dt) {
                self.fly(dt);
            }
            return;
        }
        // the editor closed while previewing: the viewer's camera back, its sound off
        self.cine_unpreview();
        self.cine.hush();
        // Rewind / Forward act only while held (ribbon buttons, `,` and `/`); the sim then goes back
        // to what it was doing, playing or paused
        let held = std::mem::take(&mut self.scrub);
        let scrub = match held {
            0 if self.key(&[KeyCode::Comma]) => -1,
            0 if self.key(&[KeyCode::Slash]) => 1,
            h => h,
        };
        let wall_dt = dt;
        let scale = self.dbg.time_scale();
        let mut sim_dt = self.dbg.sim_dt(dt);
        let mut reps = 1;
        match scrub {
            -1 => {
                let back = dt * scale;
                if self.sess.as_mut().is_some_and(|s| s.rewind(back)) {
                    if let Some(g) = self.ghost.as_mut() {
                        g.advance(-back);
                    }
                }
                sim_dt = None;
            }
            1 => {
                sim_dt = Some(sim_dt.unwrap_or(dt * scale));
                reps = FORWARD_STEPS;
            }
            _ => {}
        }
        if let (Some(g), Some(dt)) = (self.ghost.as_mut(), sim_dt) {
            g.advance(dt * reps as f32);
        }
        // the timeline slider
        if let Some(to) = self.seek.take() {
            if let Some(moved) = self.sess.as_mut().and_then(|s| s.seek(to)) {
                if let Some(g) = self.ghost.as_mut() {
                    g.advance(moved as f32);
                }
            }
        }
        let view_mode = self.shown_view().mode;
        let car_water = self.shown_view().remaster.car_water;
        // REMASTER #703: the lens's drops reach the side edges of a window wider than 21:9 (`grime::Lens::area_x`)
        if let (Some(sess), Some(c)) = (self.sess.as_mut(), self.config.as_ref()) {
            sess.lens.aspect = c.width as f32 / c.height.max(1) as f32;
        }
        if self.free {
            // #60: with hand driving the arrows steer, accelerate and brake the followed car (the
            // WASD keys keep flying the camera)
            let driving = self.drive_free && self.sess.is_some();
            let input = if driving { self.key_input(false, sim_dt.unwrap_or(0.0)) } else { Input::default() };
            if let (Some(sess), Some(dt)) = (self.sess.as_mut(), sim_dt) {
                sess.fx.remaster = view_mode == crate::render::RenderMode::Remaster;
                sess.fx.car_water = car_water;
                let hand = if driving { sess.hand_slot() } else { None };
                for _ in 0..reps {
                    sess.step_as(dt, input, hand);
                }
                self.snd_play = (reps == 1).then_some(wall_dt);
            }
        } else if self.sess.is_some() {
            let input = self.key_input(true, sim_dt.unwrap_or(0.0));
            let look_back = self.keys.contains(&KeyCode::KeyB);
            let Some(sess) = self.sess.as_mut() else { return };
            sess.look_back = look_back;
            sess.fx.remaster = view_mode == crate::render::RenderMode::Remaster;
            sess.fx.car_water = car_water;
            if let Some(dt) = sim_dt {
                for _ in 0..reps {
                    sess.step(dt, input);
                }
                self.snd_play = (reps == 1).then_some(wall_dt);
            }
            self.cam = chase(sess);
            if self.title_at.elapsed().as_millis() > 150 {
                self.title_at = Instant::now();
                if let Some(w) = &self.window {
                    w.set_title(&format!("{} — {}", self.profile.title(), sess.hud()));
                }
            }
            return;
        }
        self.fly(dt);
    }

    /// The free camera flies: WASD / QE, Shift fast, the arrows turn (not while they drive the car).
    fn fly(&mut self, dt: f32) {
        let speed = if self.key(&[KeyCode::ShiftLeft, KeyCode::ShiftRight]) { 60.0 } else { 15.0 } * self.speed * dt;
        let (f, r) = (self.cam.forward(), self.cam.right());
        let dirs = [(KeyCode::KeyW, f), (KeyCode::KeyS, -f), (KeyCode::KeyD, r), (KeyCode::KeyA, -r), (KeyCode::KeyE, Vec3::Y), (KeyCode::KeyQ, -Vec3::Y)];
        // Ctrl+key is a shortcut (Ctrl+S saves), not movement; in Edit Mesh (#791) the letters are its keys unless RMB looks
        let m: Vec3 = if self.mods & CTRL != 0 || (self.world.mesh_active() && !self.looking) { Vec3::ZERO } else { dirs.iter().filter(|(k, _)| self.keys.contains(k)).map(|(_, d)| *d).sum() };
        self.cam.pos += m * speed;
        let turn = if self.drive_free { 0.0 } else { 1.5 * dt };
        if self.key(&[KeyCode::ArrowLeft]) {
            self.cam.yaw -= turn;
        }
        if self.key(&[KeyCode::ArrowRight]) {
            self.cam.yaw += turn;
        }
        if self.key(&[KeyCode::ArrowUp]) {
            self.cam.pitch += turn;
        }
        if self.key(&[KeyCode::ArrowDown]) {
            self.cam.pitch -= turn;
        }
        self.cam.pitch = self.cam.pitch.clamp(-1.5, 1.5);
    }

    /// Draw the scene, rear mirror and overlay of this frame into `target`.
    fn render(&mut self, gpu: &Gpu, enc: &mut wgpu::CommandEncoder, target: &wgpu::TextureView, depth: &wgpu::TextureView, size: (u32, u32)) {
        let dis = self.preview_dissolve(size);
        let sess = self.sess.as_ref();
        let mut view = self.dbg.passes.view(&self.shown_view());
        // looking through a cine camera: the video's picture, no AI racing line (as `cine_render`)
        let previewing = self.cine.preview_cam().is_some();
        if previewing {
            view.show_line = false;
        }
        // #438: zoomed out to the video's frame while previewing
        let cam = self.shown_cam();
        let mut parts = self.dbg.passes.parts(sess, &cam, &view);
        // REMASTER rain (#201 phase 6): the followed car's lens, not through the free camera or a Cine camera
        if let Some(s) = sess.filter(|_| !self.free && !previewing) {
            parts.lens = s.lens_drops();
        }
        if let (Some(g), Some(s)) = (self.ghost.as_ref().filter(|g| g.show_main), sess) {
            parts.ghost = g.models(s);
        }
        let hit = self.picker.as_ref().and_then(|p| p.cast(self.cam.pos, self.cam.forward(), PICK_RANGE, &parts.cars, &parts.props));
        let face = sess.and_then(|s| col_hit(s, &self.cam, hit)).map(|c| c.face as usize);
        let mut g = sess.map(|s| self.dbg.gizmos(s, &view, &cam, face, self.scene.as_ref().zip(self.picker.as_ref()), &parts, hit)).unwrap_or_default();
        if self.world.open {
            self.world.gizmos(&mut g, self.cam.pos * world_edit::FLIP);
        }
        if self.cine_gizmos() {
            self.cine.gizmos(&mut g, self.cam.pos * world_edit::FLIP, self.view.fov_x, sess.map(|s| &s.race));
        }
        let mut f = parts.frame();
        f.dof = self.cine.preview_dof();
        f.wire = self.wireframe;
        f.debug_lines = &g.lines;
        f.debug_xray = &g.xray;
        f.debug_xray_tris = &g.xray_tris;
        // the scene blurred behind the glass panels, never in an F12 shot (#395)
        f.frost = self.glass.filter(|_| !self.clean);
        gpu.draw(enc, target, depth, size, &cam, &view, &f);
        // #438: a dissolve on air, blended under the camera cut to (as the render, `cine_render`)
        match dis {
            Some((d, dcam, dview, dparts)) => {
                // the outgoing camera is a second scene pass: the shared uniforms take their values at submit
                gpu.queue.submit([std::mem::replace(enc, gpu.device.create_command_encoder(&Default::default())).finish()]);
                gpu.select_view(PREVIEW_DISSOLVE_VIEW);
                if self.dis_from != Some(d.from) {
                    gpu.cut();
                }
                if self.dis_snap.as_ref().is_none_or(|(s, _)| s.size != size) {
                    self.dis_snap = Some((gpu.snapshot_target(size.0, size.1), gpu.depth_view(size.0, size.1)));
                }
                if let Some((snap, sdepth)) = &self.dis_snap {
                    let df = Frame { dof: d.dof, wire: self.wireframe, ..dparts.frame() };
                    gpu.draw(enc, &snap.view, sdepth, size, &dcam, &dview, &df);
                    gpu.queue.submit([std::mem::replace(enc, gpu.device.create_command_encoder(&Default::default())).finish()]);
                    gpu.select_view(0);
                    gpu.draw_dissolve(enc, target, snap, f64::from(1.0 - d.k));
                }
                gpu.select_view(0);
                self.dis_from = Some(d.from);
            }
            None => self.dis_from = None,
        }
        // no mirror over a cine camera's picture (as the render)
        if let (true, false, Some(ss)) = (self.mirror, previewing, sess.filter(|s| !s.look_back)) {
            // the mirror is a second scene pass: the shared uniforms take their values at submit
            gpu.queue.submit([std::mem::replace(enc, gpu.device.create_command_encoder(&Default::default())).finish()]);
            let [x, top, w, h] = mirror_rect(size, self.bar_h);
            let (eye, at) = ss.mirror_view();
            let look = (at - eye).normalize_or(Vec3::Z);
            let cam = Camera::new(eye, look.x.atan2(-look.z), look.y.asin());
            let mcars = ss.models_hiding(Some(ss.focus));
            let mhidden = ss.hidden_bodies(Some(ss.focus));
            let mut mf = Frame::new(&mcars, &[]);
            mf.props = &parts.props;
            mf.prop_glow = &parts.glows;
            mf.car_brake = &parts.brakes;
            mf.car_tint = &parts.car_tints;
            mf.prop_tint = &parts.prop_tints;
            mf.car_spin = &parts.spins;
            mf.car_odo = &parts.odo;
            mf.car_blur = &parts.blurs;
            mf.light_cars = &mhidden;
            mf.sprites = &parts.sprites;
            mf.mirror = true;
            mf.viewport = Some([x, top, w, h]);
            gpu.draw(enc, target, depth, size, &cam, &view, &mf);
        }
        let crosshair = !self.clean && self.cross && ((self.free && !self.world.open) || self.overlay);
        // texture preview: the browsed texture, else the pinned target's
        let want = self.dbg.catalog.as_ref().and_then(|c| self.dbg.browser.preview(c)).or(self.dbg.pinned_layer);
        if want != self.preview {
            if let (Some(l), Some(a), Some(slot), Some(s)) = (want, self.assets.as_mut(), self.preview_slot, self.scene.as_ref()) {
                upload_preview(gpu, a, slot, s, l);
            }
            self.preview = want;
        }
        let sess = self.sess.as_ref();
        let mut text = OverlayText {
            panel: self.dbg.panel(sess),
            labels: g.labels,
            preview: want.is_some(),
            label_far: self.scene.as_ref().and_then(|s| label_far(s.view_distance, &self.view, &self.cam)),
            label_hide: (self.mirror && sess.is_some_and(|s| !s.look_back)).then(|| mirror_rect(size, self.bar_h)),
            ..Default::default()
        };
        if let (Some(s), Some(c)) = (&self.scene, &self.dbg.catalog) {
            text.right.push(self.dbg.browser.lines(s, c, sess));
        }
        text.right.extend(self.dbg.pinned.clone());
        text.right.push(self.dbg.render_lines(&self.view));
        if let (Some(p), true) = (&self.picker, self.overlay) {
            let mut t = telemetry(Some(self.fps.0), self.track, &self.cam, p, hit, sess);
            if self.free {
                t.rows.insert(1, Row { cap: "speed", val: Val::Text(format!("x{:.2} · {:.1} m/s", self.speed, 15.0 * self.speed)), line: String::new() });
            }
            text.telem = Some(t);
        }
        if self.view.debug.shade != DebugShade::Off {
            text.info.push(format!("shading view: {} (F10)", self.view.debug.shade.name()).into());
        }
        // `gpu` is the parameter: `self.gpu` is taken out while a frame renders
        if self.wireframe.on() {
            text.info.extend(wire_lines(self.wireframe, gpu, self.sess.as_ref().map(|s| s.focus), self.view.generated_cars()));
        }
        // before the note: the copy button copies the card, not its own "copied" message
        if let Some(t) = &text.telem {
            text.copy_md = t.markdown(&text.info);
        }
        if let Some((n, _)) = self.note.as_ref().filter(|(_, t)| !self.clean && t.elapsed().as_secs_f32() < 2.0) {
            text.info.push(n.clone().into());
        }
        if self.clean {
            self.ov = None;
            return;
        }
        // the egui pass paints the text (`egui`); the texture preview is a UI atlas image
        if let (Some(assets), true) = (&self.assets, text.preview) {
            let (canvas, verts) = overlay::preview(assets, size, &text, self.status_h);
            gpu.draw_ui(enc, target, size, canvas, &verts, None, None);
        }
        self.ov = (crosshair || !text.is_empty()).then_some((text, crosshair));
    }

    fn frame(&mut self) {
        let (Some(surface), Some(mut gpu), Some(depth), Some(cfg)) = (self.surface.take(), self.gpu.take(), self.depth.take(), self.config.clone()) else { return };
        gpu.set_car_swap(self.sess.as_ref().filter(|_| self.mesh_swap).map(|s| s.focus));
        // DEBUG (#827): a live `FOV_X` edit (F11 Constants) reaches the view's copy; the ribbon's FOV slider holds until then
        let fov = crate::render::FOV_X.get();
        if std::mem::replace(&mut self.fov_seen, fov) != fov {
            self.view.fov_x = fov;
        }
        if std::mem::take(&mut self.weather_to_gpu) {
            if let Some(s) = &self.scene {
                gpu.set_weather(s);
            }
        }
        // REMASTER time of day (#444 phase 7 stage B): a running day goes with the session's clock
        if let (Some(t), Some(ss)) = (self.view.remaster.time_of_day.as_mut(), &self.sess) {
            t.clock = ss.sim_secs;
        }
        gpu.update_local_light(&self.shown_view());
        gpu.update_sky(&self.shown_view());
        self.local_status = gpu.local_status();
        self.frame_with(&surface, &gpu, &depth, &cfg);
        (self.surface, self.gpu, self.depth) = (Some(surface), Some(gpu), Some(depth));
        for (act, i) in std::mem::take(&mut self.pending) {
            self.act(act, i);
        }
        self.cine_apply();
        if std::mem::take(&mut self.repaint_due) {
            self.repaint();
        }
        if let Some(p) = self.ghost_load.take() {
            self.load_ghost(&p);
        }
        self.ghost_frame();
    }

    /// The dock's tuning now (#434): the state (`Snap`, the paints as drawn), the racers' own paints and the changes.
    fn tuning(&self) -> (Snap, Vec<tune::Paint>, Vec<Change>) {
        let own = self.scene.as_ref().map_or_else(Vec::new, |s| s.car_colours.clone());
        let mut drawn = own.clone();
        for (&k, &c) in self.paints.iter().chain(self.tune.paint_req.as_ref().map(|(k, c)| (k, c))) {
            if let Some(d) = drawn.get_mut(k) {
                *d = c;
            }
        }
        let now = Snap::now(self.sess.as_ref(), drawn);
        let changes = self.tune.changes(&now, &own, &tune_changes::groups(self.sess.as_ref()));
        (now, own, changes)
    }

    /// The Changes card's button: Copy as Markdown, a row's reset, close.
    fn changes_act(&mut self, act: overlay::CardAct, now: &Snap, own: &[tune::Paint]) {
        match act {
            overlay::CardAct::Close => self.changes_open = false,
            overlay::CardAct::Copy => self.copy_changes(),
            overlay::CardAct::Reset(key) => {
                let mut to = now.clone();
                tune_changes::reset(key, &mut to, &self.tune.orig_snap(own));
                self.put_snap(&to, now, own);
            }
        }
    }

    /// Put the tuning state `to` in place where it differs from `now` (a reset, an undo): the racers, gravity and
    /// camera values at once, the paints through a scene reload after the frame. `own` = the racers' own paints.
    fn put_snap(&mut self, to: &Snap, now: &Snap, own: &[tune::Paint]) {
        for (slot, c) in to.apply(now, self.sess.as_mut()) {
            if own.get(slot) == Some(&c) {
                self.paints.remove(&slot);
            } else {
                self.paints.insert(slot, c);
            }
            self.repaint_due = true;
        }
    }

    /// Ctrl+Z / Ctrl+Y on the dock's edits (#434).
    fn tune_undo(&mut self, back: bool) {
        let (now, own, _) = self.tuning();
        match self.tune.undo.step(&now, back) {
            Some(to) => {
                self.put_snap(&to, &now, &own);
                self.note(if back { "undo" } else { "redo" });
            }
            None => self.note(if back { "nothing to undo" } else { "nothing to redo" }),
        }
    }

    /// The World Editor's fill file name while it holds edits that are not saved (the exit requester's three-way ask).
    fn unsaved_fill(&self) -> Option<String> {
        (self.world.open && self.world.unsaved()).then(|| format!("track {}'s fill", self.track))
    }

    /// The requester is up: keys and the mouse belong to it.
    fn asking(&self) -> bool {
        self.ask.is_some()
    }

    /// Escape / the toolbar's Exit (`always`: an Esc too many must not close the viewer) and the window's close
    /// button: the exit requester; without `always`, straight out when nothing would be lost.
    fn ask_exit(&mut self, always: bool) {
        let (_, _, changes) = self.tuning();
        let ask = make_ask(AskKind::Exit, self.unsaved_fill(), self.cine.unsaved_name(), &changes, self.profile);
        if always || ask.has_loss() {
            self.ask = Some(ask);
        } else {
            self.exit_now = true;
        }
    }

    /// A car or track switch (#434): asks first when a tuning change would be lost. True = the requester is up and the
    /// switch waits for the answer. A different track with an unsaved fill is refused by `switch` itself.
    fn guard_switch(&mut self, kind: AskKind) -> bool {
        let differs = match kind {
            AskKind::Track(t) => t != self.track,
            AskKind::Car(c) => c != self.car,
            _ => false,
        };
        if !differs || (matches!(kind, AskKind::Track(_)) && self.world.open && self.world.unsaved()) {
            return false;
        }
        let (_, _, changes) = self.tuning();
        let ask = make_ask(kind, None, None, &changes, self.profile);
        if !ask.has_loss() {
            return false;
        }
        self.ask = Some(ask);
        true
    }

    /// The tuning changes copied as Markdown (the Changes card's Copy).
    fn copy_changes(&mut self) {
        let (_, _, changes) = self.tuning();
        let car = self.sess.as_ref().and_then(|ss| ss.race.racers.iter().find(|r| r.human)).map_or_else(|| format!("{:02}", self.car), |r| scene::car_label(r.car_id, &r.car.p.name));
        let md = tune_changes::markdown(&changes, self.track, &car);
        self.copy_text(md);
    }

    /// The requester was answered. Copy puts the tuning changes on the clipboard first, then the step goes on; Save
    /// writes the fill first (and copies the changes too) and goes on only when that worked.
    fn ask_choice(&mut self, c: overlay::Exit) {
        let Some(ask) = self.ask.take() else { return };
        if c == overlay::Exit::Cancel {
            return;
        }
        if c == overlay::Exit::Save {
            if ask.fill.is_some() {
                if let Some(s) = &self.scene {
                    self.world.run(Cmd::Save, s, &[]);
                }
                if self.world.unsaved() {
                    // the save failed: stay, the editor's note says why
                    return;
                }
            }
            if ask.seq.is_some() {
                self.cine.save_msg();
                if self.cine.dirty {
                    // the save failed: stay, the editor's message says why
                    let m = self.cine.msg.clone();
                    self.note(m);
                    return;
                }
            }
        }
        if c == overlay::Exit::Discard && ask.kind == AskKind::WorldClose {
            // back to the file on disk, and drawn so: `fill_update` no longer meshes once the editor is closed
            if let Some(s) = &self.scene {
                self.world.run(Cmd::Reload, s, &[]);
            }
            self.fill_remesh();
        }
        if c == overlay::Exit::Discard && ask.kind.is_cine() {
            // the guard lets the step through once the edits are given up
            self.cine.dirty = false;
        }
        if matches!(c, overlay::Exit::Copy | overlay::Exit::Save) && ask.changes > 0 {
            self.copy_changes();
        }
        match ask.kind {
            AskKind::Exit => self.exit_now = true,
            AskKind::Track(t) => self.switch(t, self.car),
            AskKind::Car(n) => self.switch_car(n),
            AskKind::WorldClose => self.fill_close(),
            AskKind::CineClose => self.cine.close(),
            AskKind::CineNew => self.cine.reqs.push(Req::New),
            AskKind::CineOpen(p) => self.cine.reqs.push(Req::Open(p)),
        }
    }

    /// The egui pass: the ribbon and the Properties pane.
    fn egui(&mut self, ui: &mut egui::Ui) {
        // (motorworld's docked panels are opaque, #793)
        glass_ui::begin(ui.ctx(), self.solid_ui || self.profile == Profile::World);
        glass_ui::set_docked(ui.ctx(), self.profile == Profile::World);
        glass_ui::set_flat(ui.ctx(), self.profile == Profile::World);
        self.bar_h = 0.0;
        self.status_h = 0.0;
        self.pane_w = 0.0;
        self.left_w = 0.0;
        self.view_rect = None;
        // #438: the Cine preview's frame takes its place first, so the panels and the toolbar lie over it
        let slots = self.cine.preview_size().map(|_| overlay::frame_slots(ui.ctx()));
        if self.egui_shown() {
            self.panels(ui);
        }
        let size = self.config.as_ref().map_or((1, 1), |c| (c.width, c.height));
        self.frame_rect = self.cine.preview_size().zip(slots).map(|(video, slots)| {
            let ppp = ui.ctx().pixels_per_point();
            let rect = crate::cine::preview_frame((size.0 as f32, size.1 as f32), (self.bar_h, self.pane_w, self.status_h, self.left_w), video, overlay::FRAME_GAP * ppp);
            overlay::preview_frame(ui.ctx(), &slots, size, rect, self.cine.preview_letterbox(), self.cine.preview_fade());
            rect
        });
        if let Some((text, crosshair)) = &self.ov {
            let size = self.config.as_ref().map_or((1, 1), |c| (c.width, c.height));
            if overlay::paint(ui.ctx(), size, &self.shown_cam(), self.view.fov_x, text, *crosshair, (self.bar_h, self.pane_w, self.status_h, self.left_w)) {
                let md = text.copy_md.clone();
                self.copy_text(md);
            }
        }
        if let Some(c) = self.ask.as_ref().and_then(|ask| overlay::requester(ui.ctx(), ask)) {
            self.ask_choice(c);
        }
        self.glass = glass_ui::frost(ui.ctx());
    }

    /// The ribbon, status bar, Properties pane and World Editor panels.
    fn panels(&mut self, ui: &mut egui::Ui) {
        // outliner double-click: frame the piece
        if let Some((c, r)) = self.world.focus.take() {
            self.look_at(c * world_edit::FLIP, r);
        }
        let ppp = ui.ctx().pixels_per_point();
        let harvest = self.command.wants_harvest();
        let mut bar_rows = Vec::new();
        {
            let shown = self.shown_view().mode;
            let rt = self.gpu.as_ref().is_some_and(|g| g.rt_available());
            let mut m = Ribbon {
                profile: self.profile,
                st: &mut self.ribbon,
                tune: &mut self.tune,
                view: &mut self.view,
                shown,
                dbg: &mut self.dbg,
                sess: self.sess.as_mut(),
                free: self.free,
                drive_free: self.drive_free,
                overlay: self.overlay,
                cross: self.cross,
                solid_ui: self.solid_ui,
                wireframe: &mut self.wireframe,
                mirror: self.mirror,
                track: self.track,
                car: self.car,
                mesh_swap: self.mesh_swap,
                rt,
                sound: self.vsound.switches.sound,
                music: self.vsound.switches.music,
                no_sound_device: self.vsound.no_device(),
                engine: self.vsound.engine(),
                world: Some(&mut self.world),
                ghost: self.ghost.as_mut(),
                ghost_win: self.ghost_win.as_ref().map(|g| g.cam.mode),
                ghost_cam: self.ghost_cam,
                ghost_follow: self.ghost_win.as_ref().map_or(self.ghost_follow, |g| g.follow),
                scrub: &mut self.scrub, seek: &mut self.seek,
                cine: Some(&mut self.cine),
                acts: Vec::new(),
            };
            // motorworld (#793 phase 3a): the menu bar instead of the ribbon
            self.bar_h = if m.profile == Profile::World { m.menu_bar(ui) } else { m.bar(ui) } * ppp;
            // the command search opened: its toolbar rows (the dock's come from the pane below)
            if harvest {
                bar_rows = m.harvest(ui);
            }
            self.pending.extend(m.acts);
        }
        let (snap, own, changes) = self.tuning();
        let unsaved = unsaved_count(&changes);
        let held = ui.ctx().input(|i| i.pointer.any_down());
        self.tune.undo.settle(&snap, held);
        self.changes_open &= unsaved > 0;
        let card_act = if self.profile == Profile::World {
            self.world_dock(ui, harvest, &bar_rows);
            None
        } else {
            self.dev_dock(ui, harvest, &bar_rows, &changes, unsaved)
        };
        if let Some(act) = card_act {
            self.changes_act(act, &snap, &own);
        }
        // a picker drag reloads the scene once, when the button is let go
        if self.tune.paint_req.is_some() && !ui.ctx().input(|i| i.pointer.any_down()) {
            if let Some((slot, c)) = self.tune.paint_req.take() {
                let own = self.scene.as_ref().and_then(|s| s.car_colours.get(slot)).copied();
                if own == Some(c) {
                    self.paints.remove(&slot);
                } else {
                    self.paints.insert(slot, c);
                }
                // after the frame: the frame holds the GPU the new scene is uploaded to
                self.repaint_due = true;
            }
        }
        // the Constants page's Reload: values read when the track loads (after the frame, like a paint edit)
        if std::mem::take(&mut self.tune.consts.reload_req) {
            self.repaint_due = true;
        }
        // the Constants page's Rebuild shaders: the shader values set there apply
        if std::mem::take(&mut self.tune.consts.shader_req) {
            if let Some(g) = self.gpu.as_mut() {
                let r = g.rebuild_shaders();
                if let Err(e) = &r {
                    eprintln!("shaders not rebuilt: {e}");
                }
                self.tune.consts.rebuilt(r);
            }
        }
        if let Some((n, f)) = self.tune.fog_saved.take() {
            match crate::fog::save(&self.args.root, n, &f) {
                Ok(p) => {
                    eprintln!("fog saved: {}", p.display());
                    if let Some(s) = self.scene.as_mut() {
                        s.look.fog = f;
                    }
                }
                Err(e) => eprintln!("fog not saved: {e}"),
            }
        }
        // #201: the Rain switch of F11 > Weather wets or dries the running race (no restart: the cars keep going on the new grip)
        if let Some(w) = self.tune.weather_set.take() {
            if let Some(ss) = self.sess.as_mut() {
                ss.race.switch_weather(w);
            }
            // (the GPU is `frame`'s local while the UI runs: it takes the scene's new look at the next frame's start)
            if let Some(s) = self.scene.as_mut() {
                s.set_weather(&self.args.root, self.track, w, self.sess.as_ref().map(|x| &x.race.world));
                self.weather_to_gpu = true;
            }
        }
        if let Some((n, w)) = self.tune.weather_saved.take() {
            match crate::weather::save(&self.args.root, n, &w) {
                Ok(p) => {
                    eprintln!("rain saved: {}", p.display());
                    if let Some(s) = self.scene.as_mut().filter(|s| s.look.weather.is_some()) {
                        s.look.weather = Some(w);
                    }
                }
                Err(e) => eprintln!("rain not saved: {e}"),
            }
        }
        if let Some((n, r)) = self.tune.atmos_saved.take() {
            match crate::sky_dyn::save(&self.args.root, n, &r) {
                Ok(p) => {
                    eprintln!("sky recipe saved: {}", p.display());
                    if let Some(s) = self.scene.as_mut() {
                        s.look.sky = r;
                    }
                }
                Err(e) => eprintln!("sky recipe not saved: {e}"),
            }
        }
        // last: the command search lies over every panel (#436)
        if let Some((run, why)) = self.command.show(ui.ctx(), command::Now { free: self.free, world: self.world.open, mesh: self.world.mesh_active() }) {
            match why {
                Some(n) => self.note(n),
                None => self.command_run(run),
            }
        }
    }

    /// motorview's panels (the ribbon is drawn): the status bar and transport strip, the World palette, the Properties dock
    /// and the tool options strip, the sim toast. The changes card's choice, if any.
    fn dev_dock(&mut self, ui: &mut egui::Ui, harvest: bool, bar_rows: &[(RTab, usize, glass_ui::Harvested)], changes: &[Change], unsaved: usize) -> Option<overlay::CardAct> {
        let ppp = ui.ctx().pixels_per_point();
        let textures: &[String] = self.scene.as_ref().map_or(&[], |s| &s.world_textures_sorted);
        // the World palette and options strip float under the toolbar
        let card_top = self.bar_h / ppp + 2.0;
        let note = self.note.as_ref().filter(|(_, t)| t.elapsed().as_secs_f32() < 4.0).map_or("", |(n, _)| n.as_str());
        let note = if note.is_empty() { self.world.note.as_str() } else { note };
        let hint = if self.cine_mouse() { glass_ui::hint(cine_edit::HINT) } else { self.world.hint(self.world.open, self.free, self.sess.is_some()) };
        let tag = (self.world.open && self.world.unsaved()).then(|| "unsaved".to_string());
        let sb = status::StatusBar { hint, note, tag, fps: self.fps.0, paused: self.dbg.paused, speed: self.dbg.time_scale(), sim: self.profile == Profile::Dev, mode: mode_name(self.shown_view().mode), job: self.cine.job_status(), changes: unsaved, changes_open: self.changes_open };
        let shown_sb = sb.show(ui);
        // the transport strip (#435) sits above the status bar and counts into its height
        let strip_h = if !self.ribbon.no_transport && transport::Transport::wanted(self.sess.as_ref(), Some(&self.cine)) {
            let mut acts = Vec::new();
            let h = transport::Transport { dbg: &mut self.dbg, sess: self.sess.as_ref(), cine: Some(&mut self.cine), scrub: &mut self.scrub, seek: &mut self.seek, acts: &mut acts }.show(ui);
            self.pending.extend(acts);
            h
        } else {
            0.0
        };
        self.status_h = (shown_sb.h + strip_h) * ppp;
        if shown_sb.chip.as_ref().is_some_and(egui::Response::clicked) {
            self.changes_open ^= true;
        }
        self.left_w = if self.world.open { palette::palette(ui, &mut self.world, card_top, self.status_h / ppp) * ppp } else { 0.0 };
        let shown = self.shown_view().mode;
        let track_fog = self.scene.as_ref().map(|s| (self.track, s.look.fog));
        let track_sky = self.scene.as_ref().and_then(|s| s.hdri.as_ref()).map(|h| (self.track, h.dome()));
        let track_atmos = self.scene.as_ref().map(|s| (self.track, s.look.sky));
        let track_sun = self.scene.as_ref().map(|s| s.look.sun_dir);
        let track_darkness = self.scene.as_ref().map(|s| s.look.darkness);
        let wthr = self.sess.as_ref().map_or(motor_sim::Weather::Dry, |ss| ss.race.weather());
        let track_weather = self.scene.as_ref().map(|s| (self.track, wthr, s.look.weather));
        if self.tune.page == Some(Page::Ghost) {
            self.ghost_files.get_or_insert_with(ghost::list);
        }
        let world_sub = format!("track {} fill · {}", self.track, if self.world.unsaved() { "unsaved" } else { "saved" });
        let world = &mut self.world;
        let (cine, root, names) = (&mut self.cine, &self.args.root, cine_edit::names(self.sess.as_ref()));
        let mut page = |p: Page, ui: &mut egui::Ui| match p {
            Page::World => world.panel_body(ui, textures),
            Page::Ghost => ghost_page(ui, &mut self.ghost_path, &self.ghost_msg, &mut self.ghost_files, self.ghost.as_ref(), &mut self.ghost_load),
            Page::Cine => cine_edit::page(ui, cine, root, &names),
            _ => {}
        };
        let paint = self.sess.as_ref().and_then(|ss| {
            let own = *self.scene.as_ref()?.car_colours.get(ss.focus)?;
            Some((self.paints.get(&ss.focus).copied().unwrap_or(own), own))
        });
        // REMASTER (#478): the followed car's model file check
        let model = self.sess.as_ref().and_then(|ss| self.scene.as_ref()?.car_models.get(ss.focus)).and_then(Option::as_ref);
        if harvest {
            self.tune.request_harvest();
        }
        self.pane_w = self.tune.pane(ui, self.sess.as_mut(), Targets { shown, mode_key: key_name(Act::Mode), view: &mut self.view, track_fog, track_sky, track_atmos, track_sun, track_darkness, track_weather, paint, model, local_status: self.local_status, probe_gizmos: Some(&mut self.dbg.layers.probes), world_sub, time_scale: &mut self.dbg.scale }, &mut page) * ppp;
        if let Some(dock) = self.tune.take_harvest() {
            self.command.harvest(bar_rows, &dock);
        }
        // applied after the World palette (it borrows the scene's texture names)
        let card_act = shown_sb.chip.as_ref().filter(|_| self.changes_open).and_then(|chip| overlay::changes_card(ui.ctx(), changes, changes_anchor(ui.ctx(), chip.rect, shown_sb.h)));
        // the sim was paused or resumed (by any writer of `dbg.paused`): a toast at the top middle of the viewport
        if self.dbg.paused != self.sim_state {
            self.sim_state = self.dbg.paused;
            // (motorworld shows no sim state, #793)
            self.sim_toast = (self.profile == Profile::Dev).then(Instant::now);
        }
        if let Some(t) = self.sim_toast {
            let right = ui.ctx().content_rect().width() - self.pane_w / ppp;
            if !status::sim_toast(ui.ctx(), self.dbg.paused, t.elapsed().as_secs_f32(), (self.left_w / ppp, right), self.bar_h / ppp + 10.0) {
                self.sim_toast = None;
            }
        }
        if self.world.open {
            let room = ui.ctx().content_rect().width() - self.left_w / ppp - self.pane_w / ppp - 12.0;
            palette::options(ui, &mut self.world, textures, card_top, self.left_w / ppp, room);
        }
        card_act
    }

    /// motorworld's docked panels (#793 phase 3a, `workspace::show`; the menu bar is drawn): the margins and the view's
    /// rect it leaves, which frames the camera (`shown_cam`).
    fn world_dock(&mut self, ui: &mut egui::Ui, harvest: bool, bar_rows: &[(RTab, usize, glass_ui::Harvested)]) {
        let ppp = ui.ctx().pixels_per_point();
        let textures: &[String] = self.scene.as_ref().map_or(&[], |s| &s.world_textures_sorted);
        let note = self.note.as_ref().filter(|(_, t)| t.elapsed().as_secs_f32() < 4.0).map_or("", |(n, _)| n.as_str());
        let note = if note.is_empty() { self.world.note.clone() } else { note.to_string() };
        let hint = self.world.hint(self.world.open, self.free, self.sess.is_some());
        let wthr = self.sess.as_ref().map_or(motor_sim::Weather::Dry, |ss| ss.race.weather());
        let t = Targets {
            shown: self.shown_view().mode,
            mode_key: key_name(Act::Mode),
            view: &mut self.view,
            track_fog: self.scene.as_ref().map(|s| (self.track, s.look.fog)),
            track_sky: self.scene.as_ref().and_then(|s| s.hdri.as_ref()).map(|h| (self.track, h.dome())),
            track_atmos: self.scene.as_ref().map(|s| (self.track, s.look.sky)),
            track_sun: self.scene.as_ref().map(|s| s.look.sun_dir),
            track_darkness: self.scene.as_ref().map(|s| s.look.darkness),
            track_weather: self.scene.as_ref().map(|s| (self.track, wthr, s.look.weather)),
            paint: None,
            model: None,
            local_status: self.local_status,
            probe_gizmos: Some(&mut self.dbg.layers.probes),
            world_sub: format!("track {} fill · {}", self.track, if self.world.unsaved() { "unsaved" } else { "saved" }),
            time_scale: &mut self.dbg.scale,
        };
        if harvest {
            self.tune.request_harvest();
        }
        let ws = workspace::Ws { world: &mut self.world, tune: &mut self.tune, sess: self.sess.as_mut(), t, textures, hint, note: &note, fps: self.fps.0, track: self.track, menu_h: self.bar_h / ppp, cam: self.cam };
        let out = workspace::show(ui, ws);
        if let Some(dock) = self.tune.take_harvest() {
            self.command.harvest(bar_rows, &dock);
        }
        (self.bar_h, self.pane_w, self.status_h, self.left_w) = (out.top, out.right, out.bottom, out.left);
        self.view_rect = Some(out.view);
        self.sim_toast = None;
    }

    /// Run a row of the command search (#436): an action after the pass, else open its toolbar group or dock page.
    fn command_run(&mut self, run: command::Run) {
        use command::Run;
        match run {
            Run::Act(a, i) => self.pending.push((a, i)),
            Run::Held => {}
            Run::Toolbar(tab, gi) => {
                self.ribbon.tab = tab;
                self.ribbon.minimised = false;
                // (motorworld: every group sits in a menu, which opens, #793)
                self.ribbon.fly = (ribbon::groups(tab, self.profile)[gi].fly || self.profile == Profile::World).then_some(gi);
            }
            Run::Dock(page, text) => {
                self.tune.page = Some(page);
                self.tune.set_search(&text);
            }
            Run::Const(name) => {
                self.tune.page = Some(Page::Constants);
                self.tune.set_search(name);
            }
        }
    }

    /// The top bar is always up (egui gets the window input).
    fn egui_shown(&self) -> bool {
        true
    }

    /// egui has something to draw: panels, the exit dialog or the overlay text.
    fn egui_paints(&self) -> bool {
        self.egui_shown() || self.ov.is_some()
    }

    fn frame_with(&mut self, surface: &wgpu::Surface<'static>, gpu: &Gpu, depth: &wgpu::TextureView, cfg: &wgpu::SurfaceConfiguration) {
        let frame = match surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t) | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                surface.configure(&gpu.device, cfg);
                return;
            }
            _ => return,
        };
        let view = frame.texture.create_view(&Default::default());
        let size = (cfg.width, cfg.height);
        let mut enc = gpu.device.create_command_encoder(&Default::default());
        self.render(gpu, &mut enc, &view, depth, size);
        // only take the egui host while it shows something (a tuple would take it every frame)
        let shown = self.egui_paints();
        if !shown {
            self.glass = None;
        }
        if let Some((w, mut gui)) = self.window.clone().filter(|_| shown).zip(self.gui.take_if(|_| shown)) {
            if let Some(p) = gui.run(&w, |ui| self.egui(ui)) {
                gui.paint(&gpu.device, &gpu.queue, &mut enc, &view, size, p);
            }
            self.gui = Some(gui);
        }
        gpu.queue.submit([enc.finish()]);
        gpu.queue.present(frame);
        if std::mem::take(&mut self.screenshot) {
            // no menu bar in the shot: the overlay and mirror go back to the top
            let bar_h = std::mem::take(&mut self.bar_h);
            self.clean = true;
            let mut px = gpu.offscreen(size.0, size.1, |g, enc, target, depth| self.render(g, enc, target, depth, size));
            self.bar_h = bar_h;
            self.clean = false;
            self.save_screenshot(cfg.format, size, &mut px);
        }
    }

    /// F12: `screenshots/motorview-NNNN.png` (first free number) under the working directory.
    fn save_screenshot(&mut self, format: wgpu::TextureFormat, size: (u32, u32), px: &mut [u8]) {
        match format {
            wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb => px.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p.swap(0, 2)),
            // packed 10:10:10:2 (r in the low bits): the surface can pick it when it is the first non-sRGB format
            wgpu::TextureFormat::Rgb10a2Unorm => px.as_chunks_mut::<4>().0.iter_mut().for_each(|p| {
                let v = u32::from_le_bytes(*p);
                *p = [(v & 0x3ff) >> 2, (v >> 10 & 0x3ff) >> 2, (v >> 20 & 0x3ff) >> 2, 255].map(|c| c as u8);
            }),
            _ => {}
        }
        let dir = Path::new("screenshots");
        let Some(path) = (0..10000).map(|n| dir.join(format!("motorview-{n:04}.png"))).find(|p| !p.exists()) else { return };
        let msg = match std::fs::create_dir_all(dir).and_then(|_| png::write(&path, size.0, size.1, px)) {
            Ok(()) => format!("screenshot: {}", path.display()),
            Err(e) => format!("screenshot: {}: {e}", path.display()),
        };
        println!("{msg}");
        self.note(msg);
    }

    /// A key press (not a repeat) outside the exit requester.
    fn press(&mut self, code: KeyCode) {
        // Shift+F1 render panel: the digits toggle passes (1-9) and the unlimited distance (0)
        if self.dbg.render_panel && self.mods == 0 {
            let digits = [K::Digit1, K::Digit2, K::Digit3, K::Digit4, K::Digit5, K::Digit6, K::Digit7, K::Digit8, K::Digit9, K::Digit0];
            if let Some(i) = digits.iter().position(|&k| k == code) {
                match self.dbg.passes.get(i) {
                    Some(p) => *p ^= true,
                    None => self.view.debug.unlimited ^= true,
                }
                return;
            }
        }
        // Edit Mesh (#791): WASD / QE fly only while RMB looks, and then they are no shortcuts
        let fly = [K::KeyW, K::KeyA, K::KeyS, K::KeyD, K::KeyQ, K::KeyE];
        if self.world.mesh_active() && self.looking && self.mods & (CTRL | ALT) == 0 && fly.contains(&code) {
            return;
        }
        let ctx = if self.free { Ctx::Free } else { Ctx::Race };
        let Some(b) = find_bind(code, self.mods, ctx, self.world.open, self.world.mesh_active()) else { return };
        self.act(b.act, b.keys.iter().position(|&k| k == code).unwrap_or(0));
    }

    /// Run a key's or menu item's action; `i` is the key's position in its bind (track) or the
    /// menu's choice (track, car).
    fn act(&mut self, act: Act, i: usize) {
        // #793: an action the program lacks (a key, a command search row) does nothing
        if !self.profile.allows(act) {
            return;
        }
        match act {
            Act::Escape if self.command.open => self.command.close(),
            Act::Escape if self.grabbed => self.grab(false),
            // a dropdown or combo list is open: egui closes it on this Esc
            Act::Escape if self.gui.as_ref().is_some_and(|g| g.popup_open()) => {}
            // a flyout of the shelf is up: Esc closes it first
            Act::Escape if self.ribbon.fly.take().is_some() => {}
            Act::Escape if self.world.mesh_escape() => {}
            Act::Escape if self.world.open && self.world.cancel() => self.note("piece cancelled"),
            Act::Escape => self.ask_exit(true),
            // #791: Tab with a ground selected in the world editor enters Edit Mesh instead
            Act::FreeCam if self.world.mesh_toggle() => {}
            // motorworld keeps the free camera (Tab only enters Edit Mesh)
            Act::FreeCam if self.profile == Profile::World => {}
            Act::FreeCam => {
                self.free ^= true;
                // the race pauses in free camera and runs again in the race camera
                self.dbg.paused = self.free;
                self.grab(self.free);
            }
            Act::Command => {
                self.command.toggle();
                if self.command.open && self.grabbed {
                    self.grab(false);
                }
            }
            Act::Overlay => self.overlay ^= true,
            Act::Cross => self.cross ^= true,
            Act::Wireframe => self.wireframe = self.wireframe.next(),
            Act::WireframeBack => self.wireframe = self.wireframe.prev(),
            Act::Mirror => self.mirror ^= true,
            Act::Pause => self.dbg.paused ^= true,
            Act::Step => {
                self.dbg.paused = true;
                self.dbg.steps += 1;
            }
            Act::Slower => self.dbg.scale = self.dbg.scale.saturating_sub(1),
            Act::Faster => self.dbg.scale = (self.dbg.scale + 1).min(TIME_SCALES.len() - 1),
            Act::Focus => {
                if let Some(s) = self.sess.as_mut() {
                    s.cycle_focus();
                    let msg = format!("following {}", s.racer_label(s.focus));
                    self.note(msg);
                }
            }
            Act::Inspect => self.inspect(),
            Act::Panel => self.dbg.panel = (self.dbg.panel + 1) % 3,
            Act::CarGizmos => {
                let l = &mut self.dbg.layers;
                (l.car, l.all_cars) = match (l.car, l.all_cars) {
                    (false, _) => (true, false),
                    (true, false) => (true, true),
                    _ => (false, false),
                };
            }
            Act::TrackGizmos => self.dbg.layers.track ^= true,
            Act::ColGizmos => self.dbg.layers.collision ^= true,
            Act::BoundGizmos => self.dbg.layers.bounds ^= true,
            Act::LightGizmos => self.dbg.layers.lights ^= true,
            Act::ProbeGizmos => self.dbg.layers.probes ^= true,
            Act::Shade => self.view.debug.shade = self.view.debug.shade.next(),
            Act::RenderPanel => self.dbg.render_panel ^= true,
            Act::Browse => self.dbg.browser.cycle(),
            Act::BrowseUp | Act::BrowseDown | Act::BrowseFirst | Act::BrowseLast => {
                let Some(s) = &self.scene else { return };
                let d = match act {
                    Act::BrowseUp => -1,
                    Act::BrowseDown => 1,
                    Act::BrowseFirst => isize::MIN / 2,
                    _ => isize::MAX / 2,
                };
                self.dbg.browser.step(s, d);
            }
            Act::Jump => {
                let (Some(p), Some(c)) = (&self.picker, &self.dbg.catalog) else { return };
                match self.dbg.browser.jump(p, c, self.sess.as_mut()) {
                    Some((at, r, what)) => {
                        self.look_at(at, r);
                        self.note(format!("jumped to {what}"));
                    }
                    None => self.note("nothing to jump to"),
                }
            }
            Act::Screenshot => self.screenshot = true,
            Act::ReloadCars => self.reload_cars(true),
            Act::ExportBody => self.export_body(),
            Act::ExportBlueprint => self.export_blueprint(),
            Act::CineAddCam | Act::CineAddKey | Act::CinePreview | Act::CineSave | Act::CineCut | Act::CineUndo | Act::CineRedo | Act::CineGizmo(_) if !self.cine.active() => self.note("Cine: open or start a sequence first (toolbar Cine tab)"),
            Act::CineAddCam => self.cine.reqs.push(Req::AddStatic),
            Act::CineAddKey => self.cine.reqs.push(Req::AddKey),
            Act::CineSave => self.cine.save_msg(),
            Act::CineGizmo(m) => self.cine.gizmo = m,
            Act::CineCut => self.cine.reqs.push(Req::Cut),
            Act::CineUndo => self.cine.undo(),
            Act::CineRedo => self.cine.redo(),
            // the dock's edits when it shows Car or Camera or no Cine sequence is open, else the sequence's
            Act::Undo | Act::Redo => {
                let back = act == Act::Undo;
                if self.cine.active() && !matches!(self.tune.page, Some(Page::Car | Page::Camera)) {
                    if back { self.cine.undo() } else { self.cine.redo() }
                } else {
                    self.tune_undo(back);
                }
            }
            Act::CinePreview => {
                self.cine.preview = self.cine.preview.next();
                self.note(format!("cine preview: {}", self.cine.preview.name()));
            }
            Act::SwapMesh => {
                self.mesh_swap ^= true;
                self.note(self.mesh_note());
            }
            Act::Tune => {
                self.tune.toggle();
                // the pane needs the mouse
                if self.tune.page.is_some() && self.grabbed {
                    self.grab(false);
                }
            }
            Act::RacingLine => self.view.show_line ^= true,
            Act::Fog => self.view.fog ^= true,
            Act::Shadows => self.view.shadows ^= true,
            Act::CarShading => self.view.car_shading = self.view.car_shading.cycle(true),
            Act::Halos => self.view.halos ^= true,
            Act::Camera => {
                if let Some(ss) = self.sess.as_mut() {
                    ss.cam = ss.cam.next();
                }
            }
            Act::Mode => self.view.mode = self.view.mode.toggle(),
            Act::Paint => self.view.remaster.enhanced_paint ^= true,
            Act::Lights => self.view.remaster.dynamic_lights ^= true,
            Act::Flashlight => {
                self.view.debug.flashlight ^= true;
                self.note(if self.view.debug.flashlight { "flashlight on" } else { "flashlight off" });
            }
            Act::Msaa => {
                let l = RemasterView::MSAA_LEVELS;
                let i = l.iter().position(|&n| n == self.view.remaster.msaa()).unwrap_or(0);
                self.view.remaster.render_aa = RenderAa::msaa(l[(i + 1) % l.len()]);
            }
            Act::Grade => {
                let r = &mut self.view.remaster;
                let p = if r.post() { 0 } else { 50 };
                (r.grade, r.vignette, r.grain) = (p, p, p);
            }
            Act::Respawn => {
                if let Some(s) = &mut self.sess {
                    s.respawn_focus();
                }
            }
            Act::DriveFree => {
                self.drive_free ^= true;
                if self.drive_free {
                    // the race runs while the arrows drive
                    self.dbg.paused = false;
                    let msg = format!("driving {} by hand (arrows)", self.sess.as_ref().map_or(String::new(), |s| s.racer_label(s.focus)));
                    self.note(msg);
                } else {
                    self.note("hand driving off");
                }
            }
            Act::ResetCamera => self.reset_camera(),
            Act::Restart => {
                if let Some(s) = &mut self.sess {
                    s.restart();
                }
            }
            Act::Darker => self.view.brightness = (self.view.brightness - 0.1).max(0.1),
            Act::Brighter => self.view.brightness += 0.1,
            Act::NextCar | Act::Car => {
                let car = if act == Act::NextCar { ribbon::next_car(self.car) } else { ribbon::car_at(i) };
                if !self.guard_switch(AskKind::Car(car)) {
                    self.switch_car(car);
                }
            }
            Act::Track => {
                let track = i as u32 + 1;
                if !self.guard_switch(AskKind::Track(track)) {
                    self.switch(track, self.car);
                }
            }
            Act::GhostWindow if self.ghost_win.is_some() => self.ghost_win = None,
            Act::GhostWindow if self.sess.is_some() => self.ghost_open = true,
            Act::GhostWindow => self.note("no race loaded"),
            Act::GhostFollow => {
                let follow = if i == 0 { Follow::Ghost } else { Follow::Car(i - 1) };
                if follow == Follow::Ghost && self.ghost.is_none() {
                    self.note("load a ghost first (toolbar Ghost tab)");
                } else {
                    self.ghost_follow = follow;
                    if let Some(gw) = self.ghost_win.as_mut() {
                        (gw.follow, gw.held) = (follow, None);
                    }
                }
            }
            Act::GhostCam => {
                if let Some(gw) = self.ghost_win.as_mut() {
                    gw.cam.next();
                    self.ghost_cam = gw.cam.mode;
                }
            }
            Act::GhostCamSet => {
                self.ghost_cam = PoseCam::MODES[i.min(PoseCam::MODES.len() - 1)];
                if let Some(gw) = self.ghost_win.as_mut() {
                    gw.cam = PoseCam::new(self.ghost_cam);
                }
            }
            Act::SaveRun => self.save_run(),
            Act::OpenRun => {
                if let Some(e) = ghost::runs().get(i) {
                    self.open_run(&e.path);
                }
            }
            Act::GhostClear => {
                self.ghost = None;
                // a window that followed the ghost follows the car under the camera instead
                let focus = self.sess.as_ref().map_or(0, |s| s.focus);
                if self.ghost_follow == Follow::Ghost {
                    self.ghost_follow = Follow::Car(focus);
                }
                if let Some(gw) = self.ghost_win.as_mut().filter(|g| g.follow == Follow::Ghost) {
                    (gw.follow, gw.held) = (Follow::Car(focus), None);
                }
            }
            Act::WorldToggle => {
                self.fill_toggle();
                // the editor's controls are the pane's World page (a close that asks keeps the editor open)
                if self.world.open {
                    self.tune.page = Some(Page::World);
                }
            }
            Act::World(c) if self.world.open => self.world.cmds.push(c),
            Act::WorldNew if self.world.open => self.world.cmds.push(Cmd::Start(Kind::ALL[i.min(Kind::ALL.len() - 1)])),
            Act::World(_) | Act::WorldNew => {}
            Act::SolidUi => self.solid_ui ^= true,
            // the shelf under the top bar (the bar itself stays)
            Act::MenuBar => self.ribbon.minimised ^= true,
            // the transport strip above the status bar (#435)
            Act::Transport => self.ribbon.no_transport ^= true,
            // the speaker button (#495)
            Act::Sound => self.vsound.toggle_sound(),
            Act::Music => self.vsound.toggle_music(),
            Act::Engine => self.vsound.toggle_engine(),
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let window = Arc::new(
            el.create_window({
                let attrs = self.profile.app_icon(Window::default_attributes()).with_title(self.profile.title()).with_inner_size(winit::dpi::LogicalSize::new(1280, 720));
                match self.profile.min_size() {
                    Some((w, h)) => attrs.with_min_inner_size(winit::dpi::LogicalSize::new(w, h)),
                    None => attrs,
                }
            })
            .expect("create window"),
        );
        let inst = instance();
        let surface = inst.create_surface(window.clone()).expect("create surface");
        let adapter = pollster::block_on(inst.request_adapter(&wgpu::RequestAdapterOptions {
            compatible_surface: Some(&surface),
            ..Default::default()
        }))
        .expect("no GPU adapter");
        println!("adapter: {}", adapter.get_info().name);
        let (dev, queue) = pollster::block_on(device(&adapter, self.args.rt)).unwrap_or_else(|e| crate::exit_unsupported(&e));
        let size = window.inner_size();
        let mut cfg = surface.get_default_config(&adapter, size.width.max(1), size.height.max(1)).expect("surface config");
        // no vsync: FPS_LIMIT paces the frames
        cfg.present_mode = wgpu::PresentMode::AutoNoVsync;
        // gamma-space output, like the original: no sRGB encode on write
        if let Some(f) = surface.get_capabilities(&adapter).formats.into_iter().find(|f| !f.is_srgb()) {
            cfg.format = f;
        }
        surface.configure(&dev, &cfg);
        let mut gpu = Gpu::new(&adapter, dev, queue, cfg.format);
        println!("ray tracing: {}", crate::rt::state(&adapter, self.args.rt, gpu.rt_available()));
        (self.inst, self.adapter) = (Some(inst), Some(adapter));
        let mut assets = Assets::font_only(&self.args.root);
        self.preview_slot = assets.atlas.reserve("preview", TEX, TEX);
        gpu.load_ui(&assets.atlas);
        self.assets = Some(assets);
        let gui = Gui::new(&gpu.device, cfg.format, Some(&window));
        if self.profile == Profile::World {
            // #793: motorworld's flat Blender-style look
            crate::theme::apply_flat(&gui.ctx);
        }
        self.gui = Some(gui);
        self.gpu = Some(gpu);
        self.depth = Some(self.gpu.as_ref().unwrap().depth_view(cfg.width, cfg.height));
        self.config = Some(cfg);
        self.surface = Some(surface);
        self.window = Some(window);
        if let Some(p) = self.args.cine.clone().filter(|_| self.args.cine_edit) {
            self.cine.reqs.push(Req::Open(cine_edit::resolve(&self.args.root, &p)));
            self.cine_apply();
        }
        if !self.cine.active() && !self.args.replay.clone().is_some_and(|p| self.open_run(&p)) {
            self.switch(self.track, self.car);
        }
        if let Some(p) = self.args.ghost.clone() {
            self.load_ghost(&p);
        }
        self.ghost_open = self.args.ghost_window;
        if self.profile == Profile::World {
            // motorworld (#793): straight into the World Editor and its dock page, the mouse free
            self.fill_toggle();
            if self.world.open {
                self.tune.page = Some(Page::World);
            }
        } else if self.free {
            self.grab(true);
        }
        self.last = Instant::now();
    }

    fn window_event(&mut self, el: &ActiveEventLoop, id: WindowId, ev: WindowEvent) {
        if self.ghost_win.as_ref().is_some_and(|g| g.window.id() == id) {
            self.ghost_event(ev);
            return;
        }
        // the menu bar and tuning window take clicks, wheel and typing over them; key releases
        // always pass, and so does the mouse while the free camera holds it
        // egui-winit reports every Tab press as consumed (egui moves its widget focus); with no text field
        // being edited it goes to the key table (free camera) instead and egui never sees it
        let tab_to_keys = matches!(&ev, WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed && event.physical_key == PhysicalKey::Code(KeyCode::Tab))
            && !self.gui.as_ref().is_some_and(|g| g.wants_keys());
        if let (true, false, Some(g), Some(w)) = (self.egui_shown(), tab_to_keys, self.gui.as_mut(), self.window.as_ref()) {
            let used = g.on_event(w, &ev);
            let take = match &ev {
                WindowEvent::KeyboardInput { event, .. } => event.state == ElementState::Pressed && (used || g.wants_keys()),
                WindowEvent::MouseInput { state: ElementState::Pressed, .. } | WindowEvent::MouseWheel { .. } => !self.grabbed && (used || g.wants_pointer()),
                _ => false,
            };
            if take {
                return;
            }
        }
        match ev {
            WindowEvent::CloseRequested => self.ask_exit(false),
            WindowEvent::Resized(s) => self.resize(s.width, s.height),
            // RMB cancels an Edit Mesh grab (#791) instead of looking
            WindowEvent::MouseInput { state: ElementState::Pressed, button: MouseButton::Right, .. } if self.world.mesh_cancel() => {}
            WindowEvent::MouseInput { state, button: MouseButton::Right, .. } => self.look_grab(state == ElementState::Pressed),
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor = (position.x as f32, position.y as f32);
                // motorworld (#793): over a docked panel the view's hover rests (a drag that left the view goes on)
                let (c, r) = (self.cursor, self.view_rect.unwrap_or([0.0, 0.0, f32::INFINITY, f32::INFINITY]));
                let off_view = !(r[0]..r[0] + r[2]).contains(&c.0) || !(r[1]..r[1] + r[3]).contains(&c.1);
                let dragging = self.world.drag.is_some() || self.world.scree_dragging() || self.world.piece_dragging() || self.world.painting() || self.world.gizmo_dragging() || self.world.mesh_active();
                // #791 phase 4: the magnet's target under the cursor first (handle drag, grab, Ground tool)
                if !off_view || dragging {
                    self.fill_edge_hover();
                }
                if self.world.drag.is_some() {
                    if let Some(p) = self.fill_cast() {
                        self.world.drag_to(p);
                    }
                } else if self.world.scree_dragging() {
                    if let Some(ray) = self.fill_ray() {
                        self.world.scree_move(self.cursor, ray);
                    }
                } else if self.world.piece_dragging() {
                    self.fill_piece_move();
                } else if self.world.painting() {
                    self.fill_paint_move();
                } else if self.world.mesh_active() && !self.world.gizmo_dragging() {
                    // Edit Mesh (#791): a G grab follows the ray, the gizmo axes light up under the cursor
                    if let Some(ray) = self.fill_ray() {
                        self.world.mesh_mouse(ray);
                        // the knife's next cut follows the cursor
                        if let (true, Some(c)) = (self.world.mesh_knifing(), &self.config) {
                            let (cam, size, fov) = (&self.shown_cam(), (c.width, c.height), self.view.fov_x);
                            self.world.mesh_hover(&|p| debug::project(cam, size, fov, p * world_edit::FLIP), self.cursor, ray);
                        }
                    }
                    self.fill_gizmo_move();
                } else if self.world.open && off_view {
                    self.world.cursor_ground = None;
                } else if self.world.open {
                    self.fill_gizmo_move();
                    // the plant brush ring follows the cursor; the glass tool outlines what a click would paint
                    self.world.cursor_ground = if self.world.armed() == Some(Kind::Plant) { self.fill_cast() } else { None };
                    if let (Some(Kind::Glass), Some(s)) = (self.world.armed(), &self.scene) {
                        let tri = self.world_tri_under();
                        self.world.glass_hover(s, tri, self.mods & SHIFT != 0);
                    }
                } else if self.cine_mouse() || self.cine.dragging() {
                    self.cine_move();
                }
            }
            WindowEvent::MouseInput { state, button: MouseButton::Left, .. } if self.world.open && !self.asking() => {
                if state == ElementState::Pressed {
                    self.fill_press();
                } else {
                    self.world.drag = None;
                    self.world.stroke_end();
                    self.world.gizmo_release();
                }
            }
            // the Cine tab: LMB picks and drags (a miss does nothing: RMB drag looks, as in the World editor)
            WindowEvent::MouseInput { state, button: MouseButton::Left, .. } if (self.cine_mouse() || self.cine.dragging()) && !self.asking() => {
                if state == ElementState::Pressed {
                    self.cine_press();
                } else {
                    self.cine.release(self.sess.as_ref().map(|s| &s.race));
                }
            }
            WindowEvent::MouseInput { state: ElementState::Pressed, button: MouseButton::Left, .. } if !self.asking() => {
                if self.free && !self.grabbed {
                    self.grab(true);
                }
            }
            WindowEvent::ModifiersChanged(m) => {
                let m = m.state();
                self.mods = if m.control_key() { CTRL } else { 0 } | if m.shift_key() { SHIFT } else { 0 } | if m.alt_key() { ALT } else { 0 };
                // Ctrl flips the magnet at once, without a mouse move
                if self.world.open {
                    self.fill_edge_hover();
                }
            }
            WindowEvent::Focused(false) => {
                self.mods = 0;
                self.keys.clear();
                self.look_grab(false);
                if self.grabbed {
                    self.grab(false);
                }
            }
            WindowEvent::MouseWheel { delta, .. } if self.free && self.key(&[KeyCode::ShiftLeft, KeyCode::ShiftRight]) => {
                let notches = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(p) => p.y as f32 / 40.0,
                };
                self.speed = (self.speed * 1.25f32.powf(notches)).clamp(SPEED_RANGE.0, SPEED_RANGE.1);
            }
            WindowEvent::KeyboardInput { event, .. } => {
                let PhysicalKey::Code(code) = event.physical_key else { return };
                if event.state == ElementState::Released {
                    self.keys.remove(&code);
                    return;
                }
                // the command search has the keys: egui took what it uses, Esc closes it
                if self.command.open {
                    if code == KeyCode::Escape && !event.repeat {
                        self.command.close();
                    }
                    return;
                }
                if event.repeat {
                    // held . steps the sim frame by frame, held PgUp / PgDn scroll the browser
                    if code == KeyCode::Period && !self.asking() {
                        self.dbg.steps += 1;
                    }
                    if matches!(code, KeyCode::PageUp | KeyCode::PageDown) && !self.asking() {
                        self.press(code);
                    }
                    return;
                }
                self.keys.insert(code);
                if let Some(ask) = self.ask.clone() {
                    match code {
                        KeyCode::KeyY | KeyCode::Enter | KeyCode::NumpadEnter => self.ask_choice(ask.default_choice()),
                        KeyCode::KeyD if ask.has_loss() => self.ask_choice(overlay::Exit::Discard),
                        KeyCode::KeyN | KeyCode::Escape => self.ask_choice(overlay::Exit::Cancel),
                        _ => {}
                    }
                    if self.exit_now {
                        el.exit();
                    }
                    return;
                }
                self.press(code);
            }
            WindowEvent::RedrawRequested => {
                let now = Instant::now();
                let dt = (now - self.last).as_secs_f32().min(0.1);
                self.last = now;
                self.fps.1 += 1;
                let counted = (now - self.fps.2).as_secs_f32();
                if counted >= 0.5 {
                    self.fps = (self.fps.1 as f32 / counted, 0, now);
                }
                self.update(dt);
                self.frame();
                if self.exit_now {
                    el.exit();
                }
            }
            _ => {}
        }
    }

    /// Frame pacing: redraw now, or wait for the next FPS_LIMIT slot (as the game does).
    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        if std::mem::take(&mut self.ghost_open) {
            self.open_ghost_window(el);
        }
        let Some(w) = &self.window else { return };
        let period = Duration::from_secs_f64(1.0 / FPS_LIMIT);
        let now = Instant::now();
        if now >= self.next_frame {
            // keep a steady cadence; after a stall start counting again from now
            self.next_frame = if self.next_frame + period < now { now + period } else { self.next_frame + period };
            w.request_redraw();
        }
        el.set_control_flow(ControlFlow::WaitUntil(self.next_frame));
    }

    fn device_event(&mut self, _: &ActiveEventLoop, _: DeviceId, ev: DeviceEvent) {
        if let (DeviceEvent::MouseMotion { delta }, true, true) = (ev, self.looking || self.grabbed, self.free && !self.asking()) {
            self.cam.yaw += delta.0 as f32 * 0.003;
            self.cam.pitch = (self.cam.pitch - delta.1 as f32 * 0.003).clamp(-1.5, 1.5);
        }
    }
}

/// The ground height under a game-space point: a ray straight down from 30 m above it, hitting the
/// original world or a fill piece (not those `skip`ped) [APPROX: the first surface below, a roof if the
/// point is under one].
fn ground_below(pk: &Picker, p: Vec3, skip: &[bool]) -> Option<f32> {
    let o = Vec3::new(p.x, p.y + 30.0, -p.z);
    let t = pk.ground_t(o, Vec3::NEG_Y, 600.0, &|i| skip.get(i).copied().unwrap_or(true))?;
    Some(o.y - t)
}

/// `--cine FILE` (cine.rs, re-notes/20-cine.md): render the camera sequence to a video (`--render`) or one frame (`--shot` + `--at-time`).
fn cine(a: &Args) -> Result<(), String> {
    use crate::cine_render::{self, Out, RenderOpts};
    let arg = a.cine.as_deref().ok_or("--cine FILE")?;
    // a bare name is looked for in the Cine folder of the config, then in the install's old remaster/cine
    let path = cine_edit::resolve(&a.root, arg);
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let (mut seq, warnings) = crate::cine::parse(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    for w in &warnings {
        eprintln!("{}: {w}", path.display());
    }
    // #201: `--weather` wets an all-AI race (a `Recording` brings its own)
    seq.race.weather = a.weather;
    if a.export_tv {
        println!("{}", crate::cine::export_tv(&a.root, &seq)?);
        return Ok(());
    }
    // CLASSIC or REMASTER as in `--shot`; the AI racing line is never drawn
    let view = View { show_line: false, ..a.view() };
    let opts = RenderOpts { view, passes: a.hide, size: if a.size_set { a.size } else { seq.size }, fps: a.fps.unwrap_or(seq.fps), from: a.from.or(a.at_time).unwrap_or(0.0), to: a.to, codec: a.codec, watch: None, audio: !a.no_audio, rt: a.rt };
    let out = match (&a.render, &a.shot) {
        (Some(p), None) => Out::Video(p),
        (None, Some(p)) => {
            if a.at_time.is_none() {
                return Err("--cine with --shot needs --at-time S".into());
            }
            Out::Still(p)
        }
        _ => return Err("--cine FILE needs --render OUT, or --shot OUT --at-time S".into()),
    };
    // (set before the render builds its device's shaders: no rebuild needed, unlike in `shot`)
    set_wgsl(&a.wgsl)?;
    cine_render::render(&a.root, &opts, &seq, out)
}

/// Which program runs the viewer's host (#793): `motorview` (every tool) or `motorworld` (the World Editor alone).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Profile {
    /// `motorview`: the developer viewer with every panel.
    #[default]
    Dev,
    /// `motorworld`: the World Editor for players and modders: always open, Remaster, the free camera, the race loaded but
    /// paused; tabs World, View, Help; no sim, ghost, Cine or debug panels and keys.
    World,
}

/// The dock pages of `motorworld`: the editor, the camera, time of day (Sky), weather, fog and street-lamp shadows.
const WORLD_PAGES: [Page; 6] = [Page::Camera, Page::Fog, Page::Sky, Page::Weather, Page::Lamps, Page::World];

impl Profile {
    /// The main window's title (also the race camera's title prefix).
    fn title(self) -> &'static str {
        match self {
            Profile::Dev => "motorview",
            Profile::World => "Motorhead World Editor",
        }
    }

    /// The top bar's brand after its orange M.
    pub(crate) fn brand(self) -> &'static str {
        match self {
            Profile::Dev => "OTORVIEW",
            Profile::World => "OTORWORLD",
        }
    }

    /// The window icon and the Wayland / X11 app id (assets/icon/tools/<bin>, #407).
    fn app_icon(self, attrs: winit::window::WindowAttributes) -> winit::window::WindowAttributes {
        match self {
            Profile::Dev => crate::app_icon::apply_with(attrs, "motorhead-motorview", include_bytes!("../../../assets/icon/tools/motorview/motorview-256.png")),
            Profile::World => crate::app_icon::apply_with(attrs, "motorhead-motorworld", include_bytes!("../../../assets/icon/tools/motorworld/motorworld-256.png")),
        }
    }

    /// The ribbon's tabs, in order.
    pub(crate) fn tabs(self) -> &'static [RTab] {
        match self {
            Profile::Dev => &RTab::ALL,
            Profile::World => &[RTab::World, RTab::View, RTab::Help],
        }
    }

    /// The dock's pages, in `Page::ALL` order.
    pub(crate) fn pages(self) -> &'static [Page] {
        match self {
            Profile::Dev => &Page::ALL,
            Profile::World => &WORLD_PAGES,
        }
    }

    /// The action runs in this program, by key, toolbar or command search. `motorworld` lists what it keeps, so an action
    /// added later stays developer-only until it is named here. (`FreeCam` is Tab: in `motorworld` only its Edit Mesh step.)
    fn allows(self, act: Act) -> bool {
        match self {
            Profile::Dev => true,
            Profile::World => matches!(
                act,
                Act::World(_) | Act::WorldNew | Act::FreeCam | Act::ResetCamera | Act::Screenshot | Act::Tune | Act::Track | Act::Escape | Act::Command | Act::Undo | Act::Redo
            ),
        }
    }

    /// The action is listed in the command search (`FreeCam` is not a free camera switch in `motorworld`).
    fn lists(self, act: Act) -> bool {
        self.allows(act) && !(self == Profile::World && act == Act::FreeCam)
    }

    /// The smallest window the program's layout is checked at (logical points).
    fn min_size(self) -> Option<(u32, u32)> {
        match self {
            Profile::Dev => None,
            Profile::World => Some(WORLD_MIN_SIZE),
        }
    }

    /// The short usage text of the program (`-h`, a usage error).
    fn usage(self) -> &'static str {
        match self {
            Profile::Dev => USAGE,
            Profile::World => WORLD_USAGE,
        }
    }
}

/// `motorworld`'s smallest window: the top bar keeps its tabs and track dropdown, the dock and the palette fit beside the view.
const WORLD_MIN_SIZE: (u32, u32) = (1024, 640);

/// `motorworld`'s usage text (`Profile::usage`).
const WORLD_USAGE: &str = "usage: motorworld [INSTALL] [--track N] [--no-settings] [--shot out.png [--size WxH] [--menu world|view|help] [--tune PAGE] [--world-tab piece|mesh|water|glass|grass|stamps|file] [--command TEXT] [--world-tool KIND] [--world-* ...]]\n\
  The Motorhead World Editor: places the Remaster world fill of a track (grass, plants, cliffs, water, lamps, glass, cover)\n\
  and saves it to INSTALL/remaster/fill/trackNN.fill, which the game reads at the next track load. INSTALL defaults to the\n\
  folder holding the program, else the working folder. Keys: F1 lists every key and action.";

/// The viewer's whole program: `argv` as `std::env::args` gives it (program name first). The caller has printed `--version`
/// and set the log up; a usage error exits with status 2.
pub fn run(argv: Vec<String>, profile: Profile) {
    let mut args = match parse_args(&argv) {
        Ok(a) => a,
        Err(e) => {
            // (the errors that carry the usage text carry motorview's: the program's own instead)
            eprintln!("{}", e.replace(USAGE, profile.usage()));
            std::process::exit(2);
        }
    };
    if profile == Profile::World {
        // motorworld starts in the World Editor: Remaster, the free camera, the race paused; a shot draws the top bar and
        // the editor as `--world-edit --menu world` does in motorview
        args.mode = RenderMode::Remaster;
        args.free = true;
        args.drive_free = false;
        args.world_edit = true;
        if args.menu.is_none_or(|t| !profile.tabs().contains(&t)) {
            args.menu = Some(RTab::World);
        }
        if args.tune.is_some_and(|p| !profile.pages().contains(&p)) {
            args.tune = None;
        }
    }
    if let Some(d) = &args.cars_dir {
        crate::procgen::bodyfile::set_dir(d.clone());
    }
    ribbon::init_cars(&args.root);
    if args.fill_auto {
        // REMASTER world fill, automatic pass (procgen/fill.rs `auto`); keeps hand-edited files unless --force
        let tracks: Vec<u32> = if args.all_tracks { (1..=8).collect() } else { vec![args.track] };
        let mut failed = false;
        for t in tracks {
            let path = args.root.join(format!("remaster/fill/track{t:02}.fill"));
            if path.exists() && !args.force {
                println!("track {t}: {} exists (--force to overwrite)", path.display());
                continue;
            }
            let res = scene::load(&args.root, t, &[], &[]).map_err(|e| e.to_string()).and_then(|s| {
                let mut f = crate::procgen::fill::auto(&s, args.fill_seed);
                // the water, grass, stamp and glass lines are hand-made: they survive a regenerated fill (as the editor's
                // Generate keeps them)
                let old = crate::procgen::fill::load(&args.root, t);
                (f.water, f.stamps, f.grass, f.grass_none, f.glass) = (old.water, old.stamps, old.grass, old.grass_none, old.glass);
                if let Some(d) = path.parent() {
                    std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
                }
                std::fs::write(&path, crate::procgen::fill::to_text(&f)).map_err(|e| e.to_string())?;
                Ok(format!("track {t}: {} -> {}", world_edit::pieces_text(f.pieces.len()), path.display()))
            });
            match res {
                Ok(m) => println!("{m}"),
                Err(e) => {
                    eprintln!("track {t}: {e}");
                    failed = true;
                }
            }
        }
        std::process::exit(failed as i32);
    }
    if let Some((car, out)) = &args.export_body {
        // REMASTER (#292): the generated body for Blender (procgen/bodyobj.rs)
        match crate::procgen::bodyobj::export(&args.root, args.track, *car, out) {
            Ok(m) => println!("{m}"),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        return;
    }
    if let Some((car, out)) = &args.export_blueprint {
        // REMASTER (#478): the car as a model-file blueprint for Blender (procgen/blueprint.rs)
        match crate::procgen::blueprint::export(&args.root, args.track, *car, out) {
            Ok(m) => println!("{m}"),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        return;
    }
    if let Some(car) = args.check_model {
        // REMASTER (#478): the loader's report on car N's model file, the same one the Car page shows
        match scene::load_showroom(&args.root, args.track, car) {
            Ok(c) => match &c.model {
                Some(m) => {
                    m.lines().iter().for_each(|l| println!("{l}"));
                    std::process::exit(m.error.is_some() as i32);
                }
                None => {
                    println!("car {car}: no model file ({})", crate::procgen::carmodel::candidates(&args.root, car)[0].display());
                    std::process::exit(1);
                }
            },
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
    }
    if args.bake_shelter {
        // Rain (#736): the shelter map the sim grips by, from the Remaster shelter test and the fill's cover boxes
        let dir = std::path::Path::new("assets/weather/shelter");
        if !dir.is_dir() {
            eprintln!("--bake-shelter writes {}: run it from the repository's root", dir.display());
            std::process::exit(2);
        }
        let tracks: Vec<u32> = if args.all_tracks { (1..=8).collect() } else { vec![args.track] };
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
        let mut failed = false;
        for t in tracks {
            let res = scene::load(&args.root, t, &[], &[]).map_err(|e| e.to_string()).and_then(|s| {
                let w = motor_sim::world::World::load(&args.root, t)?;
                let src = crate::probes::BakeSource::new(&s, &w);
                let (map, r) = crate::shelter_bake::bake(&w, &src, &s.covers, threads);
                let path = dir.join(format!("track{t:02}.txt"));
                let note = format!("track {t}, written by `motorview --bake-shelter` (#736, crates/motorview/src/shelter_bake.rs) from the drawn world, its fill and {} cover boxes", s.covers.len());
                std::fs::write(&path, map.to_text(&note)).map_err(|e| format!("{}: {e}", path.display()))?;
                Ok(format!("track {t}: {} road columns tested, {} m² under cover, {} m² partly open, {:.0} ms -> {}", r.tested, r.covered, r.partly, r.ms, path.display()))
            });
            match res {
                Ok(m) => println!("{m}"),
                Err(e) => {
                    eprintln!("track {t}: {e}");
                    failed = true;
                }
            }
        }
        std::process::exit(failed as i32);
    }
    if args.probes_stats {
        // REMASTER irradiance probes (probes.rs, #83): bake the road's bricks, print what it took
        let tracks: Vec<u32> = if args.all_tracks { (1..=8).collect() } else { vec![args.track] };
        let mut failed = false;
        for t in tracks {
            let res = scene::load(&args.root, t, &[], &[]).map_err(|e| e.to_string()).and_then(|s| {
                let w = motor_sim::world::World::load(&args.root, t)?;
                // the sun the GPU volume bakes for in Remaster (#198)
                let sun = crate::render::view_look(&View { mode: RenderMode::Remaster, ..args.view() }, &s).sun_dir;
                let v = crate::probes::ProbeVolume::bake_scene(&s, &w, glam::Vec3::from(sun));
                // the most enclosed probe (least sky overhead), game coordinates: a place to aim a shot at
                let dark = v.points(|_| true).filter(|(_, p)| p.valid()).min_by(|a, b| a.1.eval(glam::Vec3::Y).0.total_cmp(&b.1.eval(glam::Vec3::Y).0));
                let dark = dark.map_or(String::new(), |(p, pr)| format!("; least sky {:.2} at {:.1},{:.1},{:.1}", pr.eval(glam::Vec3::Y).0, p.x, p.y, -p.z));
                // #641 the most covered spot (least open sky above; of those, the one seeing the most sky round it, so
                // near a tunnel's mouth or under a bridge rather than deep in a cave): a place to aim a rain shot at
                let key = |p: &crate::probes::Probe| (p.open, -p.vis[0]);
                let cover = v.points(|_| true).filter(|(_, p)| p.valid() && p.open < 0.5).min_by(|a, b| key(&a.1).partial_cmp(&key(&b.1)).unwrap_or(std::cmp::Ordering::Equal));
                let cover = cover.map_or("; nothing under cover".to_string(), |(p, pr)| format!("; most covered {:.2} at {:.1},{:.1},{:.1}", pr.open, p.x, p.y, -p.z));
                Ok(format!("track {t}: {} bricks, sun {:.2},{:.2},{:.2} (MYW {:.2},{:.2},{:.2}), {}{dark}{cover}", v.bricks.len(), sun[0], sun[1], sun[2], s.look.sun_dir[0], s.look.sun_dir[1], s.look.sun_dir[2], v.stats))
            });
            match res {
                Ok(m) => println!("{m}"),
                Err(e) => {
                    eprintln!("track {t}: {e}");
                    failed = true;
                }
            }
        }
        std::process::exit(failed as i32);
    }
    if args.cine.is_some() && !args.cine_edit {
        if let Err(e) = cine(&args) {
            eprintln!("{e}");
            std::process::exit(1);
        }
        return;
    }
    if args.shot.is_some() || args.car_sheet.is_some() || args.ortho_views.is_some() {
        if let Err(e) = shot(&args, args.shot.as_deref(), profile) {
            eprintln!("{e}");
            std::process::exit(1);
        }
        return;
    }
    let view = args.view();
    let el = EventLoop::new().expect("event loop");
    let mut dbg = DebugState::new(args.layers, args.panel);
    // the race is paused in free camera (Space runs it)
    dbg.paused = args.free;
    let swap_mesh = args.swap_mesh;
    let paused0 = dbg.paused;
    let vsound = crate::view_sound::ViewSound::new(&args.root, args.sound_device.clone(), args.sound_prefs.clone());
    let mut app = App {
        profile,
        track: args.track,
        car: args.car,
        cars: drive::lineup(args.car),
        free: args.free,
        drive_free: args.drive_free,
        solid_ui: args.solid_ui,
        args,
        window: None,
        surface: None,
        config: None,
        gpu: None,
        weather_to_gpu: false,
        depth: None,
        sess: None,
        cam: Camera::looking(Vec3::ZERO, Vec3::NEG_Z),
        start: (Vec3::ZERO, Vec3::NEG_Z),
        view,
        fov_seen: crate::render::FOV_X.get(),
        keys: HashSet::new(),
        steer_keys: SteerKeys::default(),
        pedals: Pedals::default(),
        looking: false,
        look_at: None,
        last: Instant::now(),
        title_at: Instant::now(),
        assets: None,
        picker: None,
        overlay: false,
        wireframe: WireStyle::Off,
        mirror: false,
        cross: true,
        grabbed: false,
        ask: None,
        cine_dialog: None,
        exit_now: false,
        ov: None,
        fps: (0.0, 0, Instant::now()),
        next_frame: Instant::now(),
        speed: 1.0,
        dbg,
        screenshot: false,
        clean: false,
        clipboard: None,
        note: None,
        sim_state: paused0,
        sim_toast: None,
        scene: None,
        preview_slot: None,
        preview: None,
        tune: {
            // the camera values tune.cfg holds: what start-up loaded (#434)
            let mut t = Tune::default();
            t.cam_saved = crate::drive::CamTune::live();
            t.set_pages(profile.pages());
            t
        },
        changes_open: false,
        ribbon: match profile {
            Profile::Dev => RibbonState::default(),
            // motorworld (#793): the World tab, no transport strip (the race stays paused)
            Profile::World => RibbonState { tab: RTab::World, no_transport: true, ..RibbonState::default() },
        },
        command: command::CommandBox::new(profile),
        inst: None,
        adapter: None,
        ghost: None,
        ghost_win: None,
        ghost_open: false,
        ghost_cam: CamMode::Chase,
        ghost_follow: Follow::Ghost,
        frame_rect: None,
        view_rect: None,
        dis_from: None,
        dis_snap: None,
        scrub: 0,
        seek: None,
        ghost_path: String::new(),
        ghost_msg: String::new(),
        ghost_files: None,
        ghost_load: None,
        pane_w: 0.0,
        left_w: 0.0,
        status_h: 0.0,
        gui: None,
        glass: None,
        bar_h: 0.0,
        pending: Vec::new(),
        mods: 0,
        world: WorldEdit::default(),
        cursor: (0.0, 0.0),
        last_mesh: Instant::now(),
        body_watch: Vec::new(),
        body_checked: Instant::now(),
        last_water: None,
        water_preview: false,
        last_glass: None,
        last_grass: None,
        remesh_full: false,
        paints: HashMap::new(),
        mesh_swap: swap_mesh,
        vsound,
        snd_play: None,
        repaint_due: false,
        local_status: "",
        cine: CineEdit::default(),
    };
    el.run_app(&mut app).expect("event loop");
}

/// The changes an exit would lose (camera values that tune.cfg holds are kept): the status bar chip's count (#434).
/// The question of the requester: what `kind` loses of `changes` (an exit: every change not in tune.cfg; a switch: the
/// physics, gravity and paint ones, the camera values stay live) and the unsaved fill.
fn make_ask(kind: AskKind, fill: Option<String>, seq: Option<String>, changes: &[Change], profile: Profile) -> Ask {
    let n = match kind {
        AskKind::Exit => unsaved_count(changes),
        AskKind::Track(_) | AskKind::Car(_) => changes.iter().filter(|c| c.on_switch()).count(),
        // the Cine and World Editor steps keep the race and the tuning
        _ => 0,
    };
    Ask { kind, fill, seq, changes: n, profile }
}

fn unsaved_count(changes: &[Change]) -> usize {
    changes.iter().filter(|c| !c.saved).count()
}

/// Where the Changes card's bottom left goes: over the status bar, from the chip's left, kept on screen.
fn changes_anchor(ctx: &egui::Context, chip: egui::Rect, status_h: f32) -> egui::Pos2 {
    let screen = ctx.content_rect();
    egui::pos2((chip.left() - 14.0).min(screen.right() - 472.0).max(12.0), screen.bottom() - status_h + 2.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #513: each ortho view looks at the body origin from its side, with the image axes the .txt names, for a car
    /// standing turned and tilted.
    #[test]
    fn ortho_views_face_their_sides() {
        let rot = glam::Mat3::from_rotation_y(0.7) * glam::Mat3::from_rotation_x(0.05);
        let body = glam::Mat4::from_translation(Vec3::new(10.0, 2.0, -30.0)) * glam::Mat4::from_mat3(rot);
        // the car's axes in view space (mesh -z is forward)
        let (right, up, fwd) = (rot * Vec3::X, rot * Vec3::Y, rot * Vec3::NEG_Z);
        let close = |a: Vec3, b: Vec3| a.distance(b) < 1e-3;
        // (side, the car axis the camera looks along, the car axis to the image's right, the car axis up the image)
        let want = [("front", -fwd, -right, up), ("rear", fwd, right, up), ("left", right, -fwd, up), ("right", -right, fwd, up), ("top", -up, right, fwd), ("bottom", up, -right, fwd)];
        for ((name, from, upv), (wname, look, img_r, img_u)) in ORTHO_SIDES.iter().zip(want) {
            assert_eq!(*name, wname);
            let c = ortho_camera(body, *from, *upv, 3.0);
            assert_eq!(c.ortho, 3.0);
            assert!(close(c.forward(), look), "{name}: looks along {}", c.forward());
            assert!(close(c.up(), img_u), "{name}: up {}", c.up());
            assert!(close(c.forward().cross(c.up()), img_r), "{name}: right {}", c.forward().cross(c.up()));
            assert!(close(c.pos + c.forward() * ORTHO_BACK, body.w_axis.truncate()), "{name}: centre");
        }
    }

    /// #791: the Edit Mesh keys win only while it is on; Alt+key runs the plain key elsewhere.
    #[test]
    fn edit_mesh_keys_shadow_only_in_edit_mesh() {
        let act = |code, mods, mesh| find_bind(code, mods, Ctx::Free, true, mesh).map(|b| b.act);
        assert!(act(K::KeyG, 0, false) == Some(Act::Halos));
        assert!(act(K::KeyG, 0, true) == Some(Act::World(Cmd::Mesh(MeshCmd::Grab))));
        assert!(act(K::Digit2, 0, true) == Some(Act::World(Cmd::Mesh(MeshCmd::Mode(MeshMode::Edge)))));
        assert!(act(K::Digit2, 0, false) == Some(Act::Track));
        assert!(act(K::KeyA, ALT, true) == Some(Act::World(Cmd::Mesh(MeshCmd::None))));
        assert!(act(K::KeyA, 0, true) == Some(Act::World(Cmd::Mesh(MeshCmd::All))));
        assert!(act(K::KeyX, CTRL, true) == Some(Act::World(Cmd::Mesh(MeshCmd::Dissolve))));
        assert!(act(K::Delete, 0, true) == Some(Act::World(Cmd::Mesh(MeshCmd::Delete))));
        assert!(act(K::Delete, 0, false) == Some(Act::World(Cmd::Delete)));
        assert!(act(K::Tab, 0, false) == Some(Act::FreeCam));
        assert!(act(K::KeyF, ALT, false) == Some(Act::Fog));
        assert!(act(K::KeyZ, SHIFT, true) == Some(Act::World(Cmd::Mesh(MeshCmd::Height))));
        assert!(act(K::KeyK, 0, true) == Some(Act::World(Cmd::Mesh(MeshCmd::Knife))));
        assert!(act(K::KeyK, 0, false) == Some(Act::Paint));
        assert!(act(K::KeyJ, 0, true) == Some(Act::World(Cmd::Mesh(MeshCmd::Connect))));
        // #791 phase 4: Shift+Tab is the magnet in Edit Mesh, Tab still leaves it
        assert!(act(K::Tab, SHIFT, true) == Some(Act::World(Cmd::Mesh(MeshCmd::Magnet))));
        assert!(act(K::Tab, 0, true) == Some(Act::World(Cmd::Mesh(MeshCmd::Toggle))));
        assert!(act(K::KeyK, CTRL, true) == Some(Act::CineAddCam));
    }

    /// #793: motorworld has the World, View and Help tabs and its six dock pages; its actions are the editor's, the camera
    /// reset, the track switch and the app's own (Tab only as Edit Mesh), nothing of the sim, Cine, ghost or debug tools.
    #[test]
    fn world_profile_gates() {
        let w = Profile::World;
        assert_eq!(w.tabs(), &[RTab::World, RTab::View, RTab::Help]);
        assert!(w.pages().iter().all(|p| Page::ALL.contains(p)) && !w.pages().contains(&Page::Constants) && w.pages().contains(&Page::World));
        // (#793 phase 3a: the docked panels have no ribbon to hide and are always solid: no MenuBar, SolidUi)
        for a in [Act::Pause, Act::Step, Act::Mode, Act::WorldToggle, Act::CineAddCam, Act::CineSave, Act::GhostWindow, Act::Inspect, Act::Overlay, Act::Car, Act::NextCar, Act::Transport, Act::Sound, Act::MenuBar, Act::SolidUi] {
            assert!(!w.allows(a), "motorworld runs {}", Bind { keys: &[], name: "", ctx: Ctx::Any, act: a, mods: 0 }.label());
        }
        for a in [Act::World(Cmd::Save), Act::World(Cmd::Mesh(MeshCmd::Toggle)), Act::WorldNew, Act::Track, Act::Escape, Act::Tune, Act::Command, Act::Undo, Act::ResetCamera] {
            assert!(w.allows(a));
        }
        assert!(w.allows(Act::FreeCam) && !w.lists(Act::FreeCam));
        // motorview keeps everything
        assert!(BINDS.iter().all(|b| Profile::Dev.allows(b.act) && Profile::Dev.lists(b.act)));
        assert_eq!(Profile::Dev.tabs(), &RTab::ALL);
        // the command search lists only what motorworld has
        let rows = command::entries(w);
        assert!(rows.iter().all(|e| !matches!(e.run, command::Run::Const(_) | command::Run::Act(Act::Car, _))));
        assert!(rows.iter().all(|e| match &e.run {
            command::Run::Act(a, _) => w.allows(*a),
            command::Run::Toolbar(t, _) => w.tabs().contains(t),
            command::Run::Dock(p, _) => w.pages().contains(p),
            _ => true,
        }));
        assert!(rows.iter().any(|e| e.name == "world editor page") && !rows.iter().any(|e| e.name == "constants page"));
        // (#793 3a part B) `--world-tab` opens a fill tab of Properties by its word; each tab has one
        use crate::world_edit::WorldTab;
        assert_eq!(WorldTab::parse("sky"), None);
        let words = ["piece", "mesh", "water", "glass", "grass", "stamps", "file"];
        assert!(WorldTab::ALL.iter().zip(words).all(|(&t, w)| WorldTab::parse(w) == Some(t)));
    }

    /// No two bindings may fire for the same key + modifiers in overlapping contexts.
    #[test]
    fn binds_do_not_conflict() {
        for (i, a) in BINDS.iter().enumerate() {
            for b in &BINDS[i + 1..] {
                // a World bind deliberately shadows the same key in the other contexts
                // (and an Edit Mesh bind every other context's, #791)
                let layer = |c: Ctx| matches!(c, Ctx::World | Ctx::Mesh);
                let overlap = a.ctx == b.ctx || (!layer(a.ctx) && !layer(b.ctx) && (a.ctx == Ctx::Any || b.ctx == Ctx::Any));
                let shared = a.keys.iter().any(|k| b.keys.contains(k));
                assert!(!(overlap && shared && a.mods == b.mods), "conflict: {} and {}", a.name, b.name);
            }
        }
    }
}

