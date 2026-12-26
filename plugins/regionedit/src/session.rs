//! Per-player `EditSession` holding cuboid selection, clipboard, and bounded undo/redo stacks.

use std::collections::VecDeque;

use crate::clipboard::Clipboard;
use crate::geometry::{Cuboid, Vec3i};

/// A single reversible block change captured for undo/redo.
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

/// One atomic edit batch stored on the undo/redo stack.
#[derive(Clone, Debug)]
pub struct HistoryEntry {
    /// World name where the edit occurred.
    pub world: String,
    /// Short operation label (e.g. `//set`, `//paste`).
    pub label: String,
    /// Reversible per-block diffs.
    pub changes: Vec<BlockChange>,
}

/// Per-player editing state (selection corners, clipboard, history stacks).
#[derive(Clone, Debug, Default)]
pub struct EditSession {
    /// World name associated with `pos1`/`pos2`.
    pub world: Option<String>,
    /// Primary cuboid corner.
    pub pos1: Option<Vec3i>,
    /// Secondary cuboid corner.
    pub pos2: Option<Vec3i>,
    /// Optional clipboard populated by `//copy`, `//cut`, or `//schem load`.
    pub clipboard: Option<Clipboard>,
    /// Bounded undo stack (back = most recent).
    pub undo_stack: VecDeque<HistoryEntry>,
    /// Redo stack (back = most recently undone).
    pub redo_stack: VecDeque<HistoryEntry>,
}

impl EditSession {
    /// Creates an empty session.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets `pos1` in `world`, clearing the opposite corner if the player switched worlds.
    pub fn set_pos1(&mut self, world: &str, pos: Vec3i) -> Option<Cuboid> {
        if self.world.as_deref() != Some(world) {
            self.world = Some(world.to_owned());
            self.pos2 = None;
        }
        self.pos1 = Some(pos);
        self.cuboid()
    }

    /// Sets `pos2` in `world`, clearing the opposite corner if the player switched worlds.
    pub fn set_pos2(&mut self, world: &str, pos: Vec3i) -> Option<Cuboid> {
        if self.world.as_deref() != Some(world) {
            self.world = Some(world.to_owned());
            self.pos1 = None;
        }
        self.pos2 = Some(pos);
        self.cuboid()
    }

    /// Updates both corners from a normalized cuboid.
    pub fn set_cuboid(&mut self, world: &str, cuboid: Cuboid) {
        self.world = Some(world.to_owned());
        self.pos1 = Some(cuboid.min);
        self.pos2 = Some(cuboid.max);
    }

    /// Clears the active selection corners.
    pub fn clear_selection(&mut self) {
        self.pos1 = None;
        self.pos2 = None;
    }

    /// Returns the active normalized cuboid if both `pos1` and `pos2` are set.
    pub fn cuboid(&self) -> Option<Cuboid> {
        Some(Cuboid::from_corners(self.pos1?, self.pos2?))
    }

    /// Records a completed edit onto the undo stack, enforcing `max_history` and clearing redo.
    pub fn push_history(&mut self, entry: HistoryEntry, max_history: usize) {
        if entry.changes.is_empty() || max_history == 0 {
            return;
        }
        self.redo_stack.clear();
        while self.undo_stack.len() >= max_history {
            self.undo_stack.pop_front();
        }
        self.undo_stack.push_back(entry);
    }

    /// Pops up to `count` entries from the undo stack for reversal.
    pub fn pop_undo(&mut self, count: usize) -> Vec<HistoryEntry> {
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
    pub fn push_redo(&mut self, entry: HistoryEntry, max_history: usize) {
        if max_history == 0 {
            return;
        }
        while self.redo_stack.len() >= max_history {
            self.redo_stack.pop_front();
        }
        self.redo_stack.push_back(entry);
    }

    /// Pops up to `count` entries from the redo stack for re-application.
    pub fn pop_redo(&mut self, count: usize) -> Vec<HistoryEntry> {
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
    pub fn restore_undo(&mut self, entry: HistoryEntry, max_history: usize) {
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
