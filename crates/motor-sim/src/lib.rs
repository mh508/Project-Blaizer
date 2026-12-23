//! Car physics and race rules reimplemented from the model recovered from motor.exe.
//!
//! Every constant and rule cites the original function in `re-notes/03-physics.md` and
//! `re-notes/04-track-car-data.md`; places where this port simplifies or guesses are marked
//! `APPROX`. All vectors use the game's own axes: x right, y up, z forward.

pub mod ai;
pub mod autopilot;
pub mod body;
pub mod car;
pub mod cheats;
pub mod demo;
pub mod demo_stats;
pub mod eggs;
pub mod fingerprint;
pub mod flights;
pub mod ground;
pub mod lap_compare;
pub mod levels;
pub mod netcar;
pub mod practice;
pub mod props;
pub mod race;
pub mod racecraft;
pub mod racelog;
pub mod raceline;
pub mod replay;
pub mod routes;
pub mod session;
pub mod sheet;
pub mod shelter;
pub mod solids;
pub mod standin;
pub mod startcam;
pub mod tvcam;
pub mod water;
pub mod world;

pub use car::{Car, CarParams, Input, Pedals, SteerKeys, WorldHit};
pub use session::{AiRow, AiStyle, Difficulty, Driver, Race, Rules, ViewPose, Weather};
pub use world::World;
