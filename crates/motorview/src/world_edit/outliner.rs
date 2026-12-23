//! motorworld's Outliner (#793 phase 3a, the mockup's right pane): one tree of the whole fill. The pieces by kind (as
//! motorview's outliner card), then the fill-wide groups: water bodies, glass styles, stamps, grass. Any row sets the one
//! selection (`WorldEdit::select`) and tells the Properties pane which tab shows it. motorview keeps its own outliner
//! card (`WorldEdit::outliner`).

use super::{kind_icon, kind_of, piece_meta, pieces_text, Kind, WorldEdit};
use crate::glass_ui;
use crate::icons as ic;
use crate::procgen::fill::{FillFile, Shape};
use crate::procgen::water::Source;
use egui::Ui;
use glam::Vec3;

/// What one selection points at (one at a time in motorworld).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Target {
    Piece(usize),
    Water(usize),
    Glass(usize),
    Stamp(usize),
    Grass(usize),
}

/// The Properties pane's fill tabs (motorworld): the selected item's (Piece, Edit mesh, Water, Glass, Stamps) and the
/// fill-wide ones (Grass, File).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum WorldTab {
    #[default]
    Piece,
    Mesh,
    Water,
    Glass,
    Grass,
    Stamps,
    File,
}

impl WorldTab {
    pub const ALL: [WorldTab; 7] = [WorldTab::Piece, WorldTab::Mesh, WorldTab::Water, WorldTab::Glass, WorldTab::Grass, WorldTab::Stamps, WorldTab::File];

    pub fn name(self) -> &'static str {
        ["Piece", "Edit mesh", "Water", "Glass", "Grass", "Stamps", "File"][self as usize]
    }

    pub fn icon(self) -> &'static str {
        [ic::BOX, ic::PEN_TOOL, ic::WAVES, ic::APP, ic::SHRUB, ic::BUILDING, ic::SAVE][self as usize]
    }

    /// `--world-tab`'s word: piece, mesh, water, glass, grass, stamps, file.
    pub fn parse(s: &str) -> Option<WorldTab> {
        let words = ["piece", "mesh", "water", "glass", "grass", "stamps", "file"];
        words.iter().position(|w| w.eq_ignore_ascii_case(s)).map(|i| WorldTab::ALL[i])
    }
}

impl Target {
    /// The Properties tab that shows it.
    pub fn tab(self) -> WorldTab {
        match self {
            Target::Piece(_) => WorldTab::Piece,
            Target::Water(_) => WorldTab::Water,
            Target::Glass(_) => WorldTab::Glass,
            Target::Stamp(_) => WorldTab::Stamps,
            Target::Grass(_) => WorldTab::Grass,
        }
    }
}

/// A group of the tree (its open state is kept per group).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Group {
    /// the root, "Fill · track N", over the piece kinds
    Fill,
    Kind(Kind),
    Water,
    Glass,
    Stamps,
    Grass,
}

impl Group {
    /// The Properties tab a click on the group row opens (None: only folds it).
    pub fn tab(self) -> Option<WorldTab> {
        match self {
            Group::Fill => Some(WorldTab::File),
            Group::Kind(_) => None,
            Group::Water => Some(WorldTab::Water),
            Group::Glass => Some(WorldTab::Glass),
            Group::Stamps => Some(WorldTab::Stamps),
            Group::Grass => Some(WorldTab::Grass),
        }
    }
}

/// What a row of the tree stands for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Node {
    Group(Group),
    Item(Target),
}

/// One row of the tree, in drawing order.
#[derive(Clone, PartialEq, Debug)]
pub struct Row {
    pub depth: u8,
    pub node: Node,
    pub icon: &'static str,
    pub name: String,
    /// a group's item count (beside its name)
    pub count: Option<usize>,
    /// the right-hand text (a piece's size, a water level...)
    pub meta: String,
    /// a group: open or folded; None: an item
    pub open: Option<bool>,
}

/// The kind's name with a capital ("Block"), as the mockup's group rows.
fn title(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// The tree of `file` for `track`, filtered by `filter` (any case, on the name and the meta text) and folded by `open`.
/// A filter opens every group it matches and drops the items and groups it does not (the root stays); without one, empty
/// kind groups are left out, the four fill-wide groups always show.
pub fn tree_rows(file: &FillFile, track: u32, filter: &str, open: &dyn Fn(Group) -> bool) -> Vec<Row> {
    let needle = filter.trim().to_lowercase();
    let hit = |name: &str, meta: &str| needle.is_empty() || format!("{name} {meta}").to_lowercase().contains(&needle);
    let mut rows = Vec::new();
    // pushes the group row and, when open (or filtered), its items; a filter that matches nothing drops the group
    let group = |rows: &mut Vec<Row>, depth: u8, g: Group, icon: &'static str, name: String, count: Option<usize>, meta: String, items: Vec<Row>, keep: bool| {
        if !needle.is_empty() && items.is_empty() && !keep {
            return;
        }
        let is_open = !needle.is_empty() || open(g);
        rows.push(Row { depth, node: Node::Group(g), icon, name, count, meta, open: Some(is_open) });
        if is_open {
            rows.extend(items);
        }
    };
    // the root and its piece kinds
    let mut kinds = Vec::new();
    for kind in Kind::ALL.into_iter().filter(|k| !matches!(k, Kind::Water | Kind::Glass)) {
        let all: Vec<usize> = (0..file.pieces.len()).filter(|&i| kind_of(&file.pieces[i]) == kind).collect();
        if all.is_empty() {
            continue;
        }
        let items: Vec<Row> = all
            .iter()
            .map(|&i| {
                let p = &file.pieces[i];
                // (the texture is searched too, as motorview's outliner)
                (Row { depth: 2, node: Node::Item(Target::Piece(i)), icon: kind_icon(kind), name: format!("{} #{i}", kind.name()), count: None, meta: piece_meta(p), open: None }, p.texture.clone())
            })
            .filter(|(r, tex)| hit(&r.name, &format!("{} {tex}", r.meta)))
            .map(|(r, _)| r)
            .collect();
        group(&mut kinds, 1, Group::Kind(kind), kind_icon(kind), title(kind.name()), Some(all.len()), String::new(), items, false);
    }
    group(&mut rows, 0, Group::Fill, ic::MOUNTAIN, format!("Fill · track {track}"), None, pieces_text(file.pieces.len()), kinds, true);
    // water bodies
    let items = file
        .water
        .iter()
        .enumerate()
        .map(|(i, b)| {
            let meta = match &b.source {
                Source::Area { level, .. } => format!("level {level:.1} m"),
                Source::Texture { name, piece: None } => name.clone(),
                Source::Texture { name, piece: Some(_) } => format!("{name}, piece"),
            };
            Row { depth: 1, node: Node::Item(Target::Water(i)), icon: ic::WAVES, name: format!("water #{i}"), count: None, meta, open: None }
        })
        .filter(|r| hit(&r.name, &r.meta))
        .collect();
    group(&mut rows, 0, Group::Water, ic::WAVES, "Water".into(), Some(file.water.len()), String::new(), items, false);
    // glass styles (by texture name)
    let items = file
        .glass
        .iter()
        .enumerate()
        .map(|(i, st)| Row { depth: 1, node: Node::Item(Target::Glass(i)), icon: ic::APP, name: st.name.clone(), count: None, meta: if st.piece.is_some() { "piece".into() } else { String::new() }, open: None })
        .filter(|r| hit(&r.name, &r.meta))
        .collect();
    group(&mut rows, 0, Group::Glass, ic::APP, "Glass".into(), Some(file.glass.len()), String::new(), items, false);
    // stamps, with their copies
    let items = file
        .stamps
        .iter()
        .enumerate()
        .map(|(i, st)| {
            let copies = file.pieces.iter().filter(|p| matches!(&p.shape, Shape::Stamp { name, .. } if name.eq_ignore_ascii_case(&st.name))).count();
            Row { depth: 1, node: Node::Item(Target::Stamp(i)), icon: ic::BUILDING, name: st.name.clone(), count: None, meta: format!("{copies} cop{}", if copies == 1 { "y" } else { "ies" }), open: None }
        })
        .filter(|r| hit(&r.name, &r.meta))
        .collect();
    group(&mut rows, 0, Group::Stamps, ic::BUILDING, "Stamps".into(), Some(file.stamps.len()), String::new(), items, false);
    // grass: its bodies, else the built-in rule or none
    let items = file
        .grass
        .iter()
        .enumerate()
        .map(|(i, b)| Row { depth: 1, node: Node::Item(Target::Grass(i)), icon: ic::SHRUB, name: format!("grass #{i}"), count: None, meta: format!("{} {}", b.params.style.name(), b.textures.join("+")), open: None })
        .filter(|r| hit(&r.name, &r.meta))
        .collect();
    let (count, meta) = match (file.grass_none, file.grass.len()) {
        (true, _) => (None, "none".to_string()),
        (false, 0) => (None, "auto".to_string()),
        (false, n) => (Some(n), String::new()),
    };
    group(&mut rows, 0, Group::Grass, ic::SHRUB, "Grass".into(), count, meta, items, false);
    rows
}

/// A box round points (game space): its centre and the size to frame (as `WorldEdit::extent`).
fn frame_of(pts: impl Iterator<Item = Vec3>) -> Option<(Vec3, f32)> {
    let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
    let mut any = false;
    for p in pts {
        (lo, hi, any) = (lo.min(p), hi.max(p), true);
    }
    any.then(|| ((lo + hi) * 0.5, (hi - lo).length().max(4.0)))
}

impl WorldEdit {
    /// Make `t` the one selection (None: nothing): every other selection is cleared, glass and grass included, unlike
    /// motorview's own paths, which keep their assignments. A stale index selects nothing.
    pub fn select(&mut self, t: Option<Target>) {
        (self.sel, self.water_sel, self.stamp_sel, self.grass_sel) = (None, None, None, None);
        (self.sel_handle, self.water_corner, self.hot) = (None, None, None);
        (self.glass_sel, self.glass_piece) = (None, false);
        match t {
            Some(Target::Piece(i)) => self.sel = Some(i).filter(|&i| i < self.file.pieces.len()),
            Some(Target::Water(i)) => self.select_water(Some(i)),
            Some(Target::Glass(i)) => self.select_glass(Some(i)),
            Some(Target::Stamp(i)) => self.select_stamp(Some(i)),
            Some(Target::Grass(i)) => self.select_grass(Some(i)),
            None => {}
        }
    }

    /// What is selected, in the order the view's gizmos take it: a piece, a water body, a glass style, a stamp, a grass body.
    pub fn selected(&self) -> Option<Target> {
        let ok = |s: Option<usize>, n: usize| s.filter(|&i| i < n);
        ok(self.sel, self.file.pieces.len())
            .map(Target::Piece)
            .or(ok(self.water_sel, self.file.water.len()).map(Target::Water))
            .or(ok(self.glass_sel, self.file.glass.len()).map(Target::Glass))
            .or(self.stamp_active().map(Target::Stamp))
            .or(ok(self.grass_sel, self.file.grass.len()).map(Target::Grass))
    }

    /// The Properties breadcrumb for `tab`: Fill, the group, the selected item when the tab shows it.
    pub fn crumb(&self, tab: WorldTab) -> Vec<String> {
        let mut v = vec!["Fill".to_string()];
        let item = match (tab, self.selected()) {
            (WorldTab::Piece | WorldTab::Mesh, Some(Target::Piece(i))) => {
                let k = kind_of(&self.file.pieces[i]);
                v.push(title(k.name()));
                Some(format!("{} #{i}", k.name()))
            }
            (WorldTab::Water, Some(Target::Water(i))) => {
                v.push("Water".into());
                Some(format!("water #{i}"))
            }
            (WorldTab::Glass, Some(Target::Glass(i))) => {
                v.push("Glass".into());
                Some(self.file.glass[i].name.clone())
            }
            (WorldTab::Stamps, Some(Target::Stamp(i))) => {
                v.push("Stamps".into());
                Some(self.file.stamps[i].name.clone())
            }
            (WorldTab::Grass, Some(Target::Grass(i))) => {
                v.push("Grass".into());
                Some(format!("grass #{i}"))
            }
            _ => None,
        };
        v.push(item.unwrap_or_else(|| tab.name().to_string()));
        v
    }

    /// Where a double-click frames the camera: a piece's extent, a drawn water area's or a stamp's box.
    fn frame_target(&self, t: Target) -> Option<(Vec3, f32)> {
        match t {
            Target::Piece(i) => self.file.pieces.get(i).map(|p| self.extent(p)),
            Target::Water(i) => match &self.file.water.get(i)?.source {
                Source::Area { level, points } => frame_of(points.iter().map(|q| Vec3::new(q[0], *level, q[1]))),
                Source::Texture { piece, .. } => piece.map(|p| (Vec3::from(p), 30.0)),
            },
            Target::Stamp(i) => {
                let st = self.file.stamps.get(i)?;
                frame_of([super::stamp_lo(st), super::stamp_hi(st)].into_iter())
            }
            Target::Glass(_) | Target::Grass(_) => None,
        }
    }

    /// The Outliner (#793): header (title, filter, add, delete) over the tree, filling `ui`. Returns the Properties tab a
    /// click asked for.
    pub fn outliner_tree(&mut self, ui: &mut Ui) -> Option<WorldTab> {
        self.sync_hidden();
        let mut tab = None;
        // the header (`.head`, 26 tall, the editor header's grey with the area edge under it)
        let (head, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 26.0), egui::Sense::hover());
        ui.painter().rect_filled(head, 0.0, crate::theme::flat::PANEL);
        ui.painter().hline(head.x_range(), head.bottom() - 0.5, egui::Stroke::new(1.0, crate::theme::flat::EDGE));
        let mut hui = ui.new_child(egui::UiBuilder::new().max_rect(head.shrink2(egui::vec2(6.0, 3.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
        hui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.label(egui::RichText::new(ic::LIST).size(13.0).color(crate::theme::flat::LABEL));
            ui.label(egui::RichText::new("Outliner").font(crate::theme::inter_semi(12.0)).color(egui::Color32::from_rgb(0xe0, 0xe0, 0xe0)));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let del = self.selected().is_some_and(|t| !matches!(t, Target::Water(_) | Target::Grass(_)));
                if ui.add_enabled(del, egui::Button::new(ic::TRASH).frame(false)).on_hover_text("delete the selected piece, stamp or glass style (Del)").clicked() {
                    self.cmds.push(super::Cmd::Delete);
                }
                ui.menu_button(ic::PLUS, |ui| {
                    for kind in Kind::ALL {
                        if ui.button(format!("{}  {}", kind_icon(kind), title(kind.name()))).clicked() {
                            self.cmds.push(super::Cmd::Start(kind));
                            ui.close();
                        }
                    }
                })
                .response
                .on_hover_text("place a new piece");
                ui.add_space(4.0);
                glass_ui::search_with(ui, &mut self.filter, "filter pieces", ic::SEARCH);
            });
        });
        // the groups' open state; the selection's group starts open
        let sel = self.selected();
        let sel_group = match sel {
            Some(Target::Piece(i)) => Some(Group::Kind(kind_of(&self.file.pieces[i]))),
            Some(Target::Water(_)) => Some(Group::Water),
            Some(Target::Glass(_)) => Some(Group::Glass),
            Some(Target::Stamp(_)) => Some(Group::Stamps),
            Some(Target::Grass(_)) => Some(Group::Grass),
            None => None,
        };
        let base = egui::Id::unique("mw_outliner");
        let ctx = ui.ctx().clone();
        let open = |g: Group| ctx.data(|d| d.get_temp::<bool>(base.with(g))).unwrap_or(g == Group::Fill || Some(g) == sel_group);
        let rows = tree_rows(&self.file, self.track, &self.filter, &open);
        let mut focus = None;
        let list = ui.available_rect_before_wrap();
        ui.painter().rect_filled(list, 0.0, glass_ui::TREE_BG);
        egui::ScrollArea::vertical().id_salt("mw_outliner_rows").auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for (n, row) in rows.iter().enumerate() {
                let (sel_row, eye) = match row.node {
                    Node::Item(t) => (Some(t) == sel, if let Target::Piece(i) = t { Some(self.hidden_pieces.contains(&i)) } else { None }),
                    Node::Group(Group::Kind(k)) => (false, Some(self.hidden[k as usize])),
                    Node::Group(_) => (false, None),
                };
                let hit = glass_ui::tree_row(ui, &glass_ui::TreeRow { depth: row.depth, open: row.open, icon: row.icon, name: &row.name, count: row.count, meta: &row.meta, hidden: eye, sel: sel_row, zebra: n % 2 == 1 });
                match row.node {
                    Node::Group(g) => {
                        if hit.eye {
                            if let Group::Kind(k) = g {
                                self.hidden[k as usize] = !self.hidden[k as usize];
                            }
                        } else if hit.tri || hit.row.clicked() {
                            ctx.data_mut(|d| d.insert_temp(base.with(g), !row.open.unwrap_or(false)));
                            if !hit.tri {
                                tab = tab.or(g.tab());
                            }
                        }
                    }
                    Node::Item(t) => {
                        if hit.eye {
                            if let Target::Piece(i) = t {
                                // the hidden piece leaves the drawing too (#477): re-mesh
                                self.dirty_mesh = true;
                                if self.hidden_pieces.contains(&i) {
                                    self.hidden_pieces.retain(|&h| h != i);
                                } else {
                                    self.hidden_pieces.push(i);
                                }
                            }
                        } else if hit.row.clicked() {
                            self.select(Some(t));
                            tab = Some(t.tab());
                        }
                        if hit.row.double_clicked() {
                            focus = self.frame_target(t);
                        }
                    }
                }
            }
        });
        if focus.is_some() {
            self.focus = focus;
        }
        tab
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::procgen::fill::Piece;
    use crate::procgen::water::{Body, Params, Style};

    fn file() -> FillFile {
        let block = |w: f32| Piece { shape: Shape::Block { centre: [0.0; 3], size: [w, 2.0, 3.0], yaw: 0.0, pitch: 0.0, roll: 0.0, roof: None }, texture: "concrete".into(), uv_scale: 8.0, solid: true, surface: None };
        let wall = Piece { shape: Shape::Wall { from: [0.0; 3], to: [10.0, 0.0, 0.0], height: 2.0 }, texture: "brick".into(), uv_scale: 8.0, solid: true, surface: None };
        FillFile {
            pieces: vec![block(24.0), wall, block(12.0)],
            water: vec![Body { source: Source::Area { level: 14.2, points: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]] }, params: Params::new(Style::Still), bed: None }],
            ..Default::default()
        }
    }

    fn names(rows: &[Row]) -> Vec<String> {
        rows.iter().map(|r| format!("{}{}", "  ".repeat(r.depth as usize), r.name)).collect()
    }

    #[test]
    fn tree_rows_group_count_and_filter() {
        let f = file();
        // folded: only the root open
        let rows = tree_rows(&f, 2, "", &|g| g == Group::Fill);
        assert_eq!(names(&rows), ["Fill · track 2", "  Block", "  Wall", "Water", "Glass", "Stamps", "Grass"]);
        assert_eq!(rows[0].meta, "3 pieces");
        assert_eq!((rows[1].count, rows[2].count, rows[3].count), (Some(2), Some(1), Some(1)));
        assert_eq!(rows[6].meta, "auto");
        // all open: the items under their groups
        let rows = tree_rows(&f, 2, "", &|_| true);
        assert_eq!(names(&rows), ["Fill · track 2", "  Block", "    block #0", "    block #2", "  Wall", "    wall #1", "Water", "  water #0", "Glass", "Stamps", "Grass"]);
        assert_eq!(rows[2].node, Node::Item(Target::Piece(0)));
        assert_eq!(rows[7].meta, "level 14.2 m");
        // a filter opens what it matches and drops the rest (the root stays); the texture counts
        let rows = tree_rows(&f, 2, "BRICK", &|_| false);
        assert_eq!(names(&rows), ["Fill · track 2", "  Wall", "    wall #1"]);
        let rows = tree_rows(&f, 2, "level", &|_| false);
        assert_eq!(names(&rows), ["Fill · track 2", "Water", "  water #0"]);
    }

    #[test]
    fn select_keeps_one_selection() {
        let mut e = WorldEdit { file: file(), ..Default::default() };
        e.file.grass.push(crate::procgen::grass::Body { textures: vec!["gras1".into()], params: crate::procgen::grass::Params::new(crate::procgen::grass::Style::Meadow) });
        e.select(Some(Target::Grass(0)));
        assert_eq!(e.selected(), Some(Target::Grass(0)));
        e.select(Some(Target::Piece(1)));
        assert_eq!((e.selected(), e.grass_sel), (Some(Target::Piece(1)), None));
        e.select(Some(Target::Water(0)));
        assert_eq!((e.selected(), e.sel), (Some(Target::Water(0)), None));
        e.select(Some(Target::Piece(9)));
        assert_eq!((e.selected(), e.water_sel), (None, None));
        e.select(Some(Target::Water(0)));
        e.select(None);
        assert_eq!(e.selected(), None);
        assert_eq!(e.crumb(WorldTab::Piece), ["Fill", "Piece"]);
        e.select(Some(Target::Piece(2)));
        assert_eq!(e.crumb(WorldTab::Piece), ["Fill", "Block", "block #2"]);
        assert_eq!(e.crumb(WorldTab::Water), ["Fill", "Water"]);
    }

    impl WorldEdit {
        fn undo_once(&mut self) {
            assert_eq!(self.undo.len(), 1);
            self.file = self.undo.pop().unwrap();
        }
    }

    #[test]
    fn a_tab_edit_is_one_undo_step() {
        let mut e = WorldEdit { file: file(), ..Default::default() };
        let ctx = egui::Context::default();
        // (no pointer held: the step is taken at once)
        e.edit_scope(&ctx, |w| w.file.pieces[0].uv_scale = 13.0);
        e.edit_scope(&ctx, |_| {});
        assert!(e.can_undo() && e.dirty_mesh);
        e.undo_once();
        assert_eq!(e.file.pieces[0].uv_scale, 8.0);
    }
}
