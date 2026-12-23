# Changelog

What changed in each release, newest first. Game data is never part of a release.

## Unreleased

### Graphics (Remaster)

- New R-Build 2: a modelled high-poly car replaces the generated body, with its own wheels and brake calipers, lamps, mirrors and winglets. It takes the same two custom paint colours and finishes as before. Classic and the way the car drives are unchanged, and your own `remaster/cars/car09.glb` or `car09.body` still wins.

## v0.9.6 - 2026-12-08

#### This is small update addressing Multiplayer only.

### Multiplayer

- Players on the 1998 data and on the patch 3.0 data now race together as equals: both get official times (leaderboard, weekly challenge), show as "same files" on the server and can join each other's strict sessions. A server gives official times as soon as it starts; `daily pin` is now only needed for custom data, and an earlier pin keeps working.
- Reserved names (server setting `ReserveNames On`, off by default): your name is yours on that server, and anyone else using it is refused with a NAME TAKEN screen. The default name `Player` stays free. If you lose your `player.key` (new PC, reinstall), the NAME TAKEN screen shows a short code: give it to the server admin, who moves your name, weekly standing, ghosts and times to your new key. A name nobody has used for 90 days becomes free again.
- On servers without reserved names, the weekly NAME TAKEN screen no longer says "weekly challenge only".

## v0.9.5 - 2026-12-07

### Gameplay

- Wet roads (Remaster): water collects on the road as the rain goes on. Puddles and streams fill the dips over the first minutes and slow the wheels that run through them, and deep water at speed makes a car aquaplane. The AI plans its bends and braking around the water on its line.

### Graphics (Classic)

- Scenery outside the view is no longer drawn, for faster frames. The picture is unchanged.

### Graphics (Remaster)

- **Rain, second pass**: rain has depth now, with near drops of mixed sizes lit by the sky, distant rain in layers, grey wet air that shortens the view, a low mist over the road and splashes on the ground. Drops stream past at speed and look like glass. A new Rain option (Simple / Full) keeps only the near drops on slower machines.
- **Wet cars**: water beads bend the paint's reflection and shiver in the wind. With Car water: Full, single drops run over the nearby cars with the wind, the braking and the corners, and leave a wet streak.
- **Wheel spray** rebuilt: clusters of droplets, a mist plume that joins into one haze behind the cars, and a sheet of water off the tyres.
- Puddles and streams are drawn where the water really lies on the road, with ripples flowing down slopes.
- Lightning: a leader grows down before the strike, the clouds glow round the bolt, and a third of the strikes are sheet lightning.
- **God rays**: beams of sunlight fan out from the sun past the cloud edges of the Dynamic sky (God rays, 0-200 %).
- **Sun beams**: slanted beams of sunlight in the dusty air of tunnels and covered stretches, cut by passing cars (Sun beams, 0-200 %).
- **Glass glare (ray tracing)**: sunlit glass fronts throw a bright patch of their panes onto the road and walls, and headlights bounce off them. Sunlit car windows throw a small patch beside the car. Without ray tracing, lamps and car lights still glint in building glass and car windows glint in the sun.
- **Sign and window light (ray tracing)**: at night, lit windows and neon signs light the road, the walls and the cars in their own colours, with shadows (RT sign/window light).
- Softer ray-traced sun shadows whose edges widen away from what casts them; lamp and headlight shadows stay soft without TAA, and cost less at night.
- Headlights and tail lights come on in the rain on every track, headlights reach 35 m again, and walls and barriers block the nearest headlights.
- Olympos has warmer sunlight.
- Sparks fly as a flat fan with a glowing, fountain-like colour ramp, and no longer show black or white specks with MSAA.
- Less shimmer in glass, grass and reflections.
- Generated rims look the same on every track.
- Motion blur no longer shows a faint copy of the car's rear under the car.
- Faster frames: scenery outside the view and the shadow areas is skipped, and glass glare skips dark areas.

### Audio

- Water sounds in wet races: splashes, swish, the wash of deep water and plunges, for your car and the others.
- Sheet lightning rumbles more quietly than a strike.

### Menus and HUD

- FPS counter: the original's ~ overlay (FPS, average FPS, wheel, throttle and brake) on a key of your choice, held or toggled. In Remaster it is a HUD piece you can move in the HUD editor.
- Frame limit "Screen" (the new default) follows the monitor's refresh rate. 
- V-Sync On no longer tears when a frame is late.
- The loading screen says when shaders are being built and keeps moving meanwhile.
- Rankings and race results mark laps driven in the rain with a WET flag.
- New Remaster graphics rows: Rain, Car water, God rays, Sun beams, Ray-traced glass glare, Ray-traced car glass glare and RT sign/window light. Rows that cannot be used say why.

### Multiplayer

- Online races start together: each game reports itself loaded only after it has built its shaders and drawn the race once, and the players card shows who is still building.
- The CAR row and hologram offer only the cars every player in the room has.
- The Port field of ADD / EDIT SERVER takes typing again (it went to the player name).
- Server records: official race times and weekly laps are kept, with a public leaderboard API, and can be published with their recordings to a website.
- Discord feed: a server can post the weekly challenge, the week's roll, a new leader and big climbs to a Discord channel as picture cards.
- Server web page: a console command line under the log, and a button to pin the weekly challenge files.
- motornetbot: Rivals AI bots at a chosen difficulty join a room and race every race; its window adds and removes bots while racing.
- A FreeBSD x86-64 server package.

### Tools

- `motorhead --film` records a replay or demo with its sound to a video, for trailers.

## v0.9.4 - 2026-12-01

### Gameplay

- Rain (Remaster): the Personal option Random weather (off by default) makes some races wet, in light or heavy rain. Paved roads have less grip in the wet, but stay dry under roofs, bridges and in tunnels. Recordings and ghosts keep the weather they were driven in.
- Rivals AI: New AI subsystem, AI drivers now try to attack, dive-bomb and defend positions. Hard is set per track against a real player's laps, drivers' form varies so their laps differ. Opponents plan their corners and braking for the wet and keep their dry speed under cover.
- Network cars no longer sink into the road after a jump.

### Graphics (Classic)

- Glenz car shading from patch 3.1 as a fourth Car shading choice.
- The HUD position reads OUT when the car you follow is knocked out in Knockout.

### Graphics (Remaster)

- **Ray tracing (experimental)**: traced sun and lamp shadows with adjustable softness, reflections on car paint, glass, signs and the wet road, ambient occlusion, and light beams in fog. Each has its own switch or slider (Graphics > Lighting, off by default, needs a ray-tracing GPU).
- **Rain**: falling streaks lit by lamps and headlights, wet roads with puddles and reflections, ripples, wheel spray and tyre tracks in the water, a darker overcast sky, and lightning with thunder in heavy rain. Cars get water beads and mud that the rain washes off. Rain drops gather on the camera lens and run off the edges (Graphics > Effects > Camera droplets), and the lens dries under cover.
- Dynamic sky is the new default sky: a real atmosphere with drifting volumetric clouds whose shadows cross the track and cars, per-track moods, city glow on the clouds at night.
- World sun shadows: buildings, bridges, cliffs and trees cast sharp shadows on the track and cars, in three distance steps. Street lamps light the road per pixel near the camera.
- Glass: building windows reflect the sky and the world, and some panes are see-through. Windows of the night tracks glow after dark.
- Podium: the place number is a 3D hologram with emitter rings and panels for race time, gap, best lap and place.
- The Rankings screen's hologram car drives.
- The 3D tree models option is removed; trees are the original cards until better models exist.
- Motion blur no longer leaves a ghost of the car shadow.

### Audio

- Acoustics (Remaster option): tunnels, bridges, halls and street walls give the sound their own reverb, and other cars sound muffled behind walls and hills, their horns too.
- Rain sound: a new rain loop that is quieter and duller under cover, and thunder.
- Atlantika's trains rumble as they pass, louder and higher as they speed up.

### Menus and HUD

- Remaster graphics options are split into seven sub-pages with a tab bar. Anti-aliasing is two dropdowns (render and post), water is Off / On / Reflective, Detail presets fill in the rest, and rows that cannot be used say why.
- Ultra-wide screens: 21:9 and 32:9 ratios with their resolutions, a HUD width option, and the race views fit them.
- Alt+Enter switches windowed mode (it was F11).
- Text fields in menu have a caret, selection, clipboard and undo.
- Races start faster: the first frame after loading is drawn at once, and the Remaster main menu shows your selected car first.
- Screenshots are saved in their own screenshots folder.
- A debug log (Options > Personal > Driver > Log detail) beside the settings file; after a crash the next start says so. Personal data is kept out of it.
- OpenGL-only systems get a plain message instead of a crash.

### Multiplayer

- Wet online races: the host picks the weather in the room (WEATHER row), Random is rolled by the server, and the room chat says each change. Weekly runs roll their own weather, shown on the weekly card and results.
- Weekly runs: other players fade out close to you and best-lap ghosts glow faintly.
- Rooms: one READY button that glows green, a confirmation before you leave, and a message when you are removed from a room during loading or a race. Rooms offer every installed car.
- Saved servers: several of them, each showing whether it is online without joining, with a separate Port field.
- Server: daily log files, zipped after midnight, with per-race summaries; the web settings page groups recording and weekly keys.
- RuhrStadt's crane load is left out of online races, so every player sees the same track.

### Tools

- World Editor: lamp posts and rows of them along the road that light the road and cars at night, procedural cliffs with rock and scree, hide boxes that take original objects out of the Remaster world, cover boxes that set rain shelter and shade by hand, a Glass tool, and a Solid switch for pieces.
- Texture Workshop (motortex): night glow and glass panes drawn by hand per texture, and a Photo Off mode that keeps the original art.
- Viewer (motorview): Space pauses, F1 searches commands, the top bar fits narrow windows.
- Developer options: a time of day and a running day for the Dynamic sky (`--time`, `--day-minutes`), so the night tracks can be seen by day.

## v0.9.3 - 2026-11-17

### Gameplay

- The race start runs the original's one-second first frame, so the grid drop is not drawn, and cars spawn at the centreline height and settle onto their springs (no 7 cm hover).
- AI: after a reset the throttle follows the original's (checked against 65 resets). Opponents start spread out, are put back on track at the right place, each car has its own contact size, and finished cars behave as in the original.
- Physics: roll damping, the push that lifts a resting car, and the locked-wheels state are closer to the original.

### Graphics (Remaster)

- Tyres on generated wheels have baked tread and sidewall maps, and the tread is groove-shaded for skid marks. Remaster wheels sit inside the classic octagons and the car is drawn lower by the gap.
- Huge ocean areas now draw.
- Headlamps are brighter by day (glow only, no light on the road); night is unchanged.
- Pack textures can be laid level in world space, so they line up across faces.
- Car bodies: the Kobra X3 front gets a level LED band, two intakes a side, a round nose and a fender that is crisp at the lamp and rounds off by the mirror. The Adder Mk2 gets one smooth skin, a curved windscreen and a round lower lip edge. The ASC gets a flush rear bumper, a scoop crease that fades to the rear arch and a convex front. The Python V12 and ASC wheel arches follow the fitted tyres and have no doubled-back outlines.
- Loading is faster: the garage is built from the intro, the tree pack and car bodies load side by side, textures resize in parallel and the studio pipelines are warmed at start-up.

### Audio

- Enhanced engine sound (Remaster): each car has its own character (pitch, tone, level) guided by its power, with body and air layers built from the samples; the Titan is a high-revving V12. An Engine sound row is in the Remaster menus. It replaces the earlier simulated (Baked / Live) engine sound, which is removed.
- Tyre, hit and bump sounds follow the patch 3.0 rules and are built in.

### Menus and HUD

- New HUD layout editor: move, scale and hide HUD pieces with the mouse, keys or pad (snapping, corner handle, wheel) in a frozen race. The HUD tab shows a thumbnail of your layout.
- Units setting: Metric or Imperial (mph label, all speed and distance readouts).
- The Remaster Car screen never waits: the garage is ready at once, the floor is scanned and the car revealed from the top, with the classic photo fade.
- Patch 3.0 front-end screens are back at the 1998 positions (Graphics, Sound, Controls, Multi, Ghost).

### Tools

- Texture Workshop (motortex) is rebuilt in the Glass look, with a Remaster tab: all textures, an On object stage (props and track pieces, in its own window), presets, Copy / Paste look, hand-drawn markings, world mapping, road maps forged from a photo material, and Shot on track.
- Rim Workshop: Glass layout with a car preview stage (On car / Rim only).
- World Editor: smoother gizmo drags and re-meshing.
- Orthographic car views (front, rear, sides, top, bottom) for remodelling blueprints, a telemetry card (F3) that widens to fit long texture names, and audio recording that can be repeated.

## v0.9.2 - 2026-11-10

### Gameplay

- Keyboard steering: holding both steering keys steers right, as in the original.
- Gamepad: the stick keeps proportional steering, and its dead zone now defaults to 5 %.
- AI: a stuck opponent is only reset once it is out of your sight (150 m from the camera), so RedRock stalls play out like the original. The AI also sees across the finish line and passes cars that are level beside it.
- The camera you pick in a race is remembered. Holding the d-pad or stick repeats in menus. The Time Attack ghost stands steady on the grid.
- Attract demo: after 2 minutes idle on the main menu a 25-lap AI race starts; any key returns to the menu.
- League: after a race that is not the last of the season, Classic shows the standings table. The default name, the order of the New screens, and the way back to the main menu and the current league after the final follow the original.
- Hidden extras: RuhrStadt's club message with a hidden Credits page, and Atlantika's roof scroller, are in. The NeoCity sky road and Okkun's helicopter were checked against the track data and are both there.

### Graphics (Classic)

- Classic is closer to the original's Direct3D look: car and scene-object shading, depth fog on the world and on objects (distant things fade to silhouettes), larger world halos, and the original's lens flares. Cars and loose props are lit by the track's centreline tint.
- Textures are scaled up smoothly instead of blocky, like the original's linear filtering.
- Ghost cars (Ghost mode, the Time Attack ghost and the casper cheat) look like the original's remote cars: a soft additive glow with no shadow or halos.
- Widescreen: the view keeps the original's height of view and shows more to the sides (106° across at 16:9) instead of stretching.
- In-car views no longer draw the shadow of the car you are in.

### Graphics (Remaster)

- Widescreen works the same way as in Classic. The main view keeps the original's height of view, and the Cine cameras keep their field of view.
- Olympos: the whole far part of the sea is water (waves, reflections, shore foam and fog).
- Car bodies: the Kobra X3 gets rounded front fenders, a domed bonnet and nose, rear quarters and honeycomb intakes. The Serpent gets a smoother front arch and a tail with level lamp and grille edges and louvres. The ASC gets faired-in lamps, a filled and domed bonnet, and a tail with a diffuser and outlet.
- Headlight reflector bowls follow the lens edge at folds on the Avalanche and the ASC.

### Audio

- Engine echo follows the track data like the original.

### Menus and HUD

- Classic menus: every screen slides in from the original's start positions and slides out before the next one comes in, with the original's per-row effects. The title and box and the halftone dots panel match the original on every screen. Fixed glitches in the slot drawer, the title/box flip-over and value rolls.
- New Lap Analysis screen: compare two laps (your ghosts, replays or demos) with driver cards, a track map coloured by the faster stretch, a speed chart, a time delta and a lap picker. Open it with ANALYSE on the Ghost screen, or browse and drag in files from outside the game.
- Proximity arrows no longer flicker along their axis.

### Tools

- Car models can be loaded from .glb files (body, wheels per corner, lamp halos), and the generated car body can be exported for editing in Blender.


## v0.9.1-alpha - 2026-11-06

### Gameplay

- AI: opponents drive much closer to the original. Their acceleration curve and top speed match it, they look ahead across the finish line, brake in the original's straight-line window, see cars just ahead when they overtake, and use the same lane-shift steering. Every car counts as the same size in traffic.
- Physics: handling is now computed at a fixed rate and the picture is interpolated between steps, so a car drives the same at any frame rate. One-shot sounds and gamepad rumble play once per hit.
- Physics: wall scrapes follow the original's rule (our own extra wall drag is gone), car-to-car contacts also push cars apart, and sideswipes drag the car like the original.
- Physics: jumps land like the original (the car is only levelled in the air above 30 degrees of tilt), and a car that ends up upside down freezes and is put back on its wheels after 2 seconds, as in the original.
- Physics: key and button braking ramps up from 70 % to full at the original's speed, and analog pedals have the original's 10 % boost.
- Physics: animated props that you hit lose their motion, and how they tumble follows the original.
- Cheats: the name plates of "ramlosa" and "h2o" follow the wobble of the picture; the Tron cheat has a Remaster neon grid with glowing edges, light walls and a cyan night sky.
- Replays record the physics step; replays made before this version still play.

### Graphics (Remaster)

- Trees and bushes can be drawn as 3D models instead of flat cards (Detail > Tree models). They take the ground's light and the track's tree look.
- Atlantika's sea is real water.
- Car bodies: small gaps and open seams closed on the Kobra X3, Python V12, Serpent, ASC II and Avalanche. The Serpent gets a new rear diffuser and centre exhaust, a straighter front arch and a sealed diffuser with no see-through slit. The Avalanche's front arches fit under the bonnet and its bonnet slot is closed.
- The Titan's grilles use half the triangles (20 000 instead of 42 000) with the same look.
- Headlight reflector bowls no longer show a staircase edge on slanted lenses.
- New app icon (a glass M) for the game window, the Windows programs and the Linux desktop entry. The installer and the viewer have their own icons.

### Menus and HUD

- Modern HUD: sector delta. At the checkpoints it shows the time difference for sectors 1 and 2, and a lap delta against your best earlier lap. The on-screen time has its own option.
- Demo play: sparks from the recorded spark slots, and mouse control of the demo controls (click buttons and chips, drag the bar and the diagram, hover bubbles, Glass pointer; the system arrow is hidden in races).
- League: in the middle of a season Classic skips the final league results screen, like the original.
- Classic minimap: other racers use the original's other-racer marker and you keep yours.

### Tools and downloads

- The installer (`motorinstall`) is now a separate download next to the game packages, and the Remaster data (fog, world fill, rims, skies, track pictures and the simulated engine sound) is an optional zip: unzip it over the install folder.
