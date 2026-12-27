//! Per-player `EditSession` holding selection mode/shape, clipboard, brushes, super-pickaxe,
//! fast mode, CUI toggle, and compact gzipped palette-indexed undo/redo stacks.

use std::collections::{HashMap, VecDeque};

use crate::bulk::CompressedDiff;
use crate::clipboard::Clipboard;
use crate::geometry::{Cuboid, SelectionMode, Vec3i};
use crate::tools::{BrushBinding, SuperPickaxeMode};

/// Legacy single reversible block change kept for callers using small direct diffs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockChange {
    /// Block X coordinate.
    pub x: i32,
    /// Block Y coordinate.
    pub y: i32,
    /// Block Z coordinate.
    pub z: i32,
    /// Previous block state text before the edit.
    pub old_state: String,
    /// New block state text applied by the edit.
    pub new_state: String,
}

/// Per-player editing state (selection, clipboard, brushes, super-pickaxe, history stacks).
#[derive(Clone, Debug)]
pub struct EditSession {
    /// World name associated with the current selection.
    pub world: Option<String>,
    /// Active selection mode (`cuboid`, `extend`, `poly`, `ellipsoid`, `sphere`, `cyl`, `convex`).
    pub selection_mode: SelectionMode,
    /// Primary corner / center / first vertex.
    pub pos1: Option<Vec3i>,
    /// Secondary corner / radius anchor / last vertex.
    pub pos2: Option<Vec3i>,
    /// Extra vertices for `poly` and `convex` selections.
    pub extra_points: Vec<Vec3i>,
    /// Optional clipboard populated by `//copy`, `//cut`, or `//schem load`.
    pub clipboard: Option<Clipboard>,
    /// Per-item-ID brush bindings (`minecraft:wooden_shovel` -> BrushBinding).
    pub brushes: HashMap<String, BrushBinding>,
    /// Active super-pickaxe mode (`//sp`).
    pub super_pickaxe: SuperPickaxeMode,
    /// Whether FAWE fast mode (skip Vanilla neighbour updates on bulk write) is active (`//fast`).
    pub fast_mode: bool,
    /// Whether WorldEdit CUI plugin messages are sent to this client (`//cui`).
    pub cui_enabled: bool,
    /// Bounded undo stack (back = most recent).
    pub undo_stack: VecDeque<CompressedDiff>,
    /// Redo stack (back = most recently undone).
    pub redo_stack: VecDeque<CompressedDiff>,
}

impl Default for EditSession {
    fn default() -> Self {
        Self {
            world: None,
            selection_mode: SelectionMode::Cuboid,
            pos1: None,
            pos2: None,
            extra_points: Vec::new(),
            clipboard: None,
            brushes: HashMap::new(),
            super_pickaxe: SuperPickaxeMode::Off,
            fast_mode: true,
            cui_enabled: false,
            undo_stack: VecDeque::new(),
            redo_stack: VecDeque::new(),
        }
    }
}

impl EditSession {
    /// Creates an empty session.
    pub fn new() -> Self {
        Self::default()
    }

    /// Switches the active selection mode and clears incompatible vertices.
    pub fn set_selection_mode(&mut self, mode: SelectionMode) {
        self.selection_mode = mode;
        self.extra_points.clear();
    }

    /// Sets `pos1` in `world`, honoring `selection_mode` (`poly`/`convex` start a fresh vertex list).
    pub fn set_pos1(&mut self, world: &str, pos: Vec3i) -> Option<Cuboid> {
        if self.world.as_deref() != Some(world) {
            self.world = Some(world.to_owned());
            self.pos2 = None;
            self.extra_points.clear();
        }
        self.pos1 = Some(pos);
        if matches!(self.selection_mode, SelectionMode::Poly | SelectionMode::Convex) {
            self.extra_points.clear();
            self.extra_points.push(pos);
            self.pos2 = Some(pos);
        }
        self.cuboid()
    }

    /// Sets `pos2` in `world`, honoring `extend` (expands bounding box) and `poly`/`convex` (appends vertex).
    pub fn set_pos2(&mut self, world: &str, pos: Vec3i) -> Option<Cuboid> {
        if self.world.as_deref() != Some(world) {
            self.world = Some(world.to_owned());
            self.pos1 = None;
            self.extra_points.clear();
        }
        match self.selection_mode {
            SelectionMode::Extend => {
                if let Some(cur) = self.cuboid() {
                    let expanded = Cuboid::from_corners(
                        Vec3i::new(
                            cur.min.x.min(pos.x),
                            cur.min.y.min(pos.y),
                            cur.min.z.min(pos.z),
                        ),
                        Vec3i::new(
                            cur.max.x.max(pos.x),
                            cur.max.y.max(pos.y),
                            cur.max.z.max(pos.z),
                        ),
                    );
                    self.pos1 = Some(expanded.min);
                    self.pos2 = Some(expanded.max);
                } else {
                    self.pos2 = Some(pos);
                }
            }
            SelectionMode::Poly | SelectionMode::Convex => {
                if self.pos1.is_none() {
                    self.pos1 = Some(pos);
                }
                if self.extra_points.is_empty()
                    && let Some(p1) = self.pos1
                {
                    self.extra_points.push(p1);
                }
                self.extra_points.push(pos);
                self.pos2 = Some(pos);
            }
            _ => {
                self.pos2 = Some(pos);
            }
        }
        self.cuboid()
    }

    /// Updates both corners from a normalized cuboid.
    pub fn set_cuboid(&mut self, world: &str, cuboid: Cuboid) {
        self.world = Some(world.to_owned());
        self.pos1 = Some(cuboid.min);
        self.pos2 = Some(cuboid.max);
        self.extra_points.clear();
    }

    /// Clears the active selection corners and extra vertices.
    pub fn clear_selection(&mut self) {
        self.pos1 = None;
        self.pos2 = None;
        self.extra_points.clear();
    }

    /// Returns the axis-aligned bounding cuboid for the active selection.
    pub fn cuboid(&self) -> Option<Cuboid> {
        if matches!(self.selection_mode, SelectionMode::Poly | SelectionMode::Convex)
            && !self.extra_points.is_empty()
        {
            if self.extra_points.len() < 2 {
                return None;
            }
            let mut min = self.extra_points[0];
            let mut max = self.extra_points[0];
            for &p in &self.extra_points[1..] {
                min.x = min.x.min(p.x);
                min.y = min.y.min(p.y);
                min.z = min.z.min(p.z);
                max.x = max.x.max(p.x);
                max.y = max.y.max(p.y);
                max.z = max.z.max(p.z);
            }
            return Some(Cuboid::from_corners(min, max));
        }
        Some(Cuboid::from_corners(self.pos1?, self.pos2?))
    }

    /// Evaluates whether `pos` falls inside the active selection shape (honoring `selection_mode`).
    pub fn selection_contains(&self, pos: Vec3i) -> bool {
        let Some(bounds) = self.cuboid() else {
            return false;
        };
        if !bounds.contains(pos) {
            return false;
        }
        match self.selection_mode {
            SelectionMode::Cuboid | SelectionMode::Extend => true,
            SelectionMode::Poly => {
                crate::geometry::point_in_polygon_xz(pos.x, pos.z, &self.extra_points)
            }
            SelectionMode::Convex => {
                crate::geometry::point_in_convex_hull_3d(pos, &self.extra_points)
            }
            SelectionMode::Ellipsoid => crate::geometry::point_in_ellipsoid(pos, bounds),
            SelectionMode::Sphere => {
                let (Some(c), Some(edge)) = (self.pos1, self.pos2) else {
                    return false;
                };
                crate::geometry::point_in_sphere(pos, c, edge)
            }
            SelectionMode::Cyl => {
                let (Some(c), Some(edge)) = (self.pos1, self.pos2) else {
                    return false;
                };
                crate::geometry::point_in_cylinder(pos, c, edge)
            }
        }
    }

    /// Collects all positions included in the active selection shape.
    pub fn selected_positions(&self) -> Option<Vec<Vec3i>> {
        let bounds = self.cuboid()?;
        if matches!(self.selection_mode, SelectionMode::Cuboid | SelectionMode::Extend) {
            return Some(bounds.iter_blocks().collect());
        }
        let mut out = Vec::new();
        for pos in bounds.iter_blocks() {
            if self.selection_contains(pos) {
                out.push(pos);
            }
        }
        Some(out)
    }

    /// Records a completed edit onto the undo stack, enforcing `max_history` and clearing redo.
    pub fn push_history(&mut self, entry: CompressedDiff, max_history: usize) {
        if entry.changed_blocks == 0 || max_history == 0 {
            return;
        }
        self.redo_stack.clear();
        while self.undo_stack.len() >= max_history {
            self.undo_stack.pop_front();
        }
        self.undo_stack.push_back(entry);
    }

    /// Pops up to `count` entries from the undo stack for reversal.
    pub fn pop_undo(&mut self, count: usize) -> Vec<CompressedDiff> {
        let mut popped = Vec::with_capacity(count);
        for _ in 0..count {
            if let Some(entry) = self.undo_stack.pop_back() {
                popped.push(entry);
            } else {
                break;
            }
        }
        popped
    }

    /// Pushes an undone entry onto the redo stack (enforcing `max_history`).
    pub fn push_redo(&mut self, entry: CompressedDiff, max_history: usize) {
        if max_history == 0 {
            return;
        }
        while self.redo_stack.len() >= max_history {
            self.redo_stack.pop_front();
        }
        self.redo_stack.push_back(entry);
    }

    /// Pops up to `count` entries from the redo stack for re-application.
    pub fn pop_redo(&mut self, count: usize) -> Vec<CompressedDiff> {
        let mut popped = Vec::with_capacity(count);
        for _ in 0..count {
            if let Some(entry) = self.redo_stack.pop_back() {
                popped.push(entry);
            } else {
                break;
            }
        }
        popped
    }

    /// Pushes a re-applied entry back onto the undo stack without clearing redo.
    pub fn restore_undo(&mut self, entry: CompressedDiff, max_history: usize) {
        if max_history == 0 {
            return;
        }
        while self.undo_stack.len() >= max_history {
            self.undo_stack.pop_front();
        }
        self.undo_stack.push_back(entry);
    }

    /// Clears both undo and redo stacks.
    pub fn clear_history(&mut self) {
        self.undo_stack.clear();
        self.redo_stack.clear();
    }
}
