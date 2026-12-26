//! Reusable per-player open menu tracker for safe inventory click dispatch.
//!
//! Soulshale's `events::inventory::ClickEvent` carries `menu_type` and `menu_flag::PLUGIN`, but
//! omits `container_id`. Plugins that open custom chest/container menus track active sessions
//! keyed by player UUID here and guard close cleanup with [`OpenMenuTracker::close_if_container`]
//! (or [`OpenMenuTracker::close_if_session`]) so a `REPLACED` close event for an old menu never
//! clobbers the newly opened menu session.

use std::collections::HashMap;
use std::sync::RwLock;
use std::sync::atomic::{AtomicU64, Ordering};

use soulshale_plugin::abi::Uuid;

/// Hashable wrapper around [`soulshale_plugin::abi::Uuid`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PlayerKey {
    /// Most significant 64 bits.
    pub hi: u64,
    /// Least significant 64 bits.
    pub lo: u64,
}

impl From<Uuid> for PlayerKey {
    #[inline]
    fn from(u: Uuid) -> Self {
        Self { hi: u.hi, lo: u.lo }
    }
}

impl From<PlayerKey> for Uuid {
    #[inline]
    fn from(k: PlayerKey) -> Self {
        Self { hi: k.hi, lo: k.lo }
    }
}

/// Active plugin menu session associated with a player.
#[derive(Clone, Debug)]
pub struct MenuSession<T = ()> {
    /// Monotonic session identifier assigned by [`OpenMenuTracker::open`].
    pub session_id: u64,
    /// Host container id returned by `open_menu` (or `INVENTORY_OPEN`).
    pub container_id: u32,
    /// Plugin-defined menu id (e.g. `"shop_main"`).
    pub menu_id: String,
    /// Minecraft menu type string (e.g. `"minecraft:generic_9x6"`).
    pub menu_type: String,
    /// Plugin-specific session state (page index, target player, etc.).
    pub data: T,
}

/// Thread-safe map tracking each player's currently open plugin menu.
#[derive(Debug)]
pub struct OpenMenuTracker<T = ()> {
    next_id: AtomicU64,
    sessions: RwLock<HashMap<PlayerKey, MenuSession<T>>>,
}

impl<T> Default for OpenMenuTracker<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> OpenMenuTracker<T> {
    /// Creates an empty tracker.
    pub fn new() -> Self {
        Self {
            next_id: AtomicU64::new(1),
            sessions: RwLock::new(HashMap::new()),
        }
    }

    fn read_guard(&self) -> std::sync::RwLockReadGuard<'_, HashMap<PlayerKey, MenuSession<T>>> {
        self.sessions.read().unwrap_or_else(|e| e.into_inner())
    }

    fn write_guard(&self) -> std::sync::RwLockWriteGuard<'_, HashMap<PlayerKey, MenuSession<T>>> {
        self.sessions.write().unwrap_or_else(|e| e.into_inner())
    }

    /// Records a newly opened menu session for `player`, replacing any previous session.
    ///
    /// Returns the unique monotonic `session_id`.
    pub fn open(
        &self,
        player: Uuid,
        container_id: u32,
        menu_id: impl Into<String>,
        menu_type: impl Into<String>,
        data: T,
    ) -> u64 {
        let session_id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let session = MenuSession {
            session_id,
            container_id,
            menu_id: menu_id.into(),
            menu_type: menu_type.into(),
            data,
        };
        self.write_guard().insert(PlayerKey::from(player), session);
        session_id
    }

    /// Removes and returns the active session for `player`, if any.
    pub fn close(&self, player: Uuid) -> Option<MenuSession<T>> {
        self.write_guard().remove(&PlayerKey::from(player))
    }

    /// Removes and returns the session for `player` only if its `container_id` matches.
    ///
    /// Use this inside `INVENTORY_CLOSE` handlers so a late/replaced close event for an older
    /// container never drops the player's newly opened menu.
    pub fn close_if_container(&self, player: Uuid, container_id: u32) -> Option<MenuSession<T>> {
        let key = PlayerKey::from(player);
        let mut guard = self.write_guard();
        if guard.get(&key).is_some_and(|s| s.container_id == container_id) {
            guard.remove(&key)
        } else {
            None
        }
    }

    /// Removes and returns the session for `player` only if its `session_id` matches.
    pub fn close_if_session(&self, player: Uuid, session_id: u64) -> Option<MenuSession<T>> {
        let key = PlayerKey::from(player);
        let mut guard = self.write_guard();
        if guard.get(&key).is_some_and(|s| s.session_id == session_id) {
            guard.remove(&key)
        } else {
            None
        }
    }

    /// Runs `f` with a shared reference to `player`'s active session, if any.
    pub fn with_session<R>(&self, player: Uuid, f: impl FnOnce(&MenuSession<T>) -> R) -> Option<R> {
        let guard = self.read_guard();
        guard.get(&PlayerKey::from(player)).map(f)
    }

    /// Runs `f` with a mutable reference to `player`'s active session, if any.
    pub fn with_session_mut<R>(
        &self,
        player: Uuid,
        f: impl FnOnce(&mut MenuSession<T>) -> R,
    ) -> Option<R> {
        let mut guard = self.write_guard();
        guard.get_mut(&PlayerKey::from(player)).map(f)
    }

    /// Returns a clone of `player`'s active session, if any.
    pub fn get_cloned(&self, player: Uuid) -> Option<MenuSession<T>>
    where
        T: Clone,
    {
        self.read_guard().get(&PlayerKey::from(player)).cloned()
    }

    /// Returns `true` when `player` has an open session whose `menu_type` matches `menu_type`.
    ///
    /// Useful as a fast guard in `INVENTORY_CLICK` handlers alongside `menu_flag::PLUGIN`.
    pub fn matches_menu_type(&self, player: Uuid, menu_type: &str) -> bool {
        self.read_guard()
            .get(&PlayerKey::from(player))
            .is_some_and(|s| s.menu_type == menu_type)
    }

    /// Returns `true` when `player` has any tracked open menu session.
    pub fn is_open(&self, player: Uuid) -> bool {
        self.read_guard().contains_key(&PlayerKey::from(player))
    }

    /// Number of currently tracked open menu sessions.
    pub fn len(&self) -> usize {
        self.read_guard().len()
    }

    /// Returns `true` when no sessions are tracked.
    pub fn is_empty(&self) -> bool {
        self.read_guard().is_empty()
    }

    /// Retains only sessions satisfying `predicate`.
    pub fn retain(&self, predicate: impl FnMut(&PlayerKey, &mut MenuSession<T>) -> bool) {
        self.write_guard().retain(predicate);
    }

    /// Clears all tracked sessions.
    pub fn clear(&self) {
        self.write_guard().clear();
    }
}

/// Defers `ctx.player(player).close_menu()` onto the entity's owner at delay 0.
///
/// Inside `InventoryClick` callbacks Soulshale lends a restricted `LevelView` whose
/// `InventoriesWrite` does not implement `open_menu` or `close_menu` (calling them
/// directly fails with `WrongOwner`). Scheduling on `Owner::of_entity(player)` at
/// delay `0` executes safely immediately after the event completes.
pub fn defer_close_menu(player: Uuid) {
    let _ = soulshale_plugin::scheduler::run_on(
        soulshale_plugin::Owner::of_entity(player),
        0,
        move |ctx| {
            let _ = ctx.player(player).close_menu();
            Ok(())
        },
    );
}

/// Defers a menu-opening or menu-switching callback onto `player`'s owner at delay 0.
///
/// Safe to call from `InventoryClick`, `PlayerCommand`, or any restricted event context
/// where direct `ctx.player(player).open(&menu)` returns `WrongOwner`.
pub fn defer_on_player<F>(player: Uuid, f: F)
where
    F: FnOnce(&soulshale_plugin::Ctx<'_>) -> soulshale_plugin::Result<()> + Send + 'static,
{
    let _ = soulshale_plugin::scheduler::run_on(
        soulshale_plugin::Owner::of_entity(player),
        0,
        f,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn player(id: u64) -> Uuid {
        Uuid { hi: 1, lo: id }
    }

    #[test]
    fn open_read_mutate_and_close_session() {
        let tracker = OpenMenuTracker::<u32>::new();
        assert!(tracker.is_empty());

        let s1 = tracker.open(player(1), 10, "main", "minecraft:generic_9x3", 0);
        let s2 = tracker.open(player(2), 11, "shop", "minecraft:generic_9x6", 2);
        assert!(s2 > s1);
        assert_eq!(tracker.len(), 2);
        assert!(tracker.is_open(player(1)));
        assert!(tracker.matches_menu_type(player(1), "minecraft:generic_9x3"));
        assert!(!tracker.matches_menu_type(player(1), "minecraft:generic_9x6"));

        let updated = tracker.with_session_mut(player(1), |s| {
            s.data += 1;
            s.data
        });
        assert_eq!(updated, Some(1));
        assert_eq!(tracker.get_cloned(player(1)).map(|s| s.data), Some(1));

        let closed = tracker.close(player(1)).expect("session 1 existed");
        assert_eq!(closed.session_id, s1);
        assert_eq!(closed.menu_id, "main");
        assert_eq!(tracker.len(), 1);
    }

    #[test]
    fn close_if_container_guards_replaced_menu_race() {
        let tracker = OpenMenuTracker::<&'static str>::new();
        let _old = tracker.open(player(7), 100, "menu_a", "minecraft:generic_9x3", "a");
        let new_id = tracker.open(player(7), 101, "menu_b", "minecraft:generic_9x6", "b");

        // Late close event for container 100 must NOT remove container 101.
        assert!(tracker.close_if_container(player(7), 100).is_none());
        assert_eq!(
            tracker.with_session(player(7), |s| (s.session_id, s.menu_id.clone())),
            Some((new_id, "menu_b".to_owned()))
        );

        // Matching close event removes it.
        assert!(tracker.close_if_container(player(7), 101).is_some());
        assert!(tracker.is_empty());
    }

    #[test]
    fn close_if_session_and_retain_and_clear() {
        let tracker = OpenMenuTracker::<u8>::new();
        let s1 = tracker.open(player(1), 1, "m1", "minecraft:generic_9x1", 10);
        let s2 = tracker.open(player(1), 1, "m2", "minecraft:generic_9x1", 20);
        assert!(tracker.close_if_session(player(1), s1).is_none());
        assert_eq!(tracker.len(), 1);
        assert!(tracker.close_if_session(player(1), s2).is_some());
        assert!(tracker.is_empty());

        tracker.open(player(1), 1, "keep", "minecraft:generic_9x1", 1);
        tracker.open(player(2), 2, "drop", "minecraft:generic_9x1", 2);
        tracker.retain(|_, s| s.data == 1);
        assert_eq!(tracker.len(), 1);
        assert!(tracker.is_open(player(1)));
        assert!(!tracker.is_open(player(2)));

        tracker.clear();
        assert!(tracker.is_empty());
    }

    #[test]
    fn concurrent_access_is_safe() {
        use std::sync::Arc;
        use std::thread;

        let tracker = Arc::new(OpenMenuTracker::<u64>::new());
        let mut handles = Vec::new();
        for t in 0u64..8 {
            let tr = Arc::clone(&tracker);
            handles.push(thread::spawn(move || {
                for i in 0u64..200 {
                    let p = player(t * 1000 + i);
                    let sid = tr.open(p, i as u32, "bench", "minecraft:generic_9x3", i);
                    assert!(tr.matches_menu_type(p, "minecraft:generic_9x3"));
                    assert!(tr.close_if_session(p, sid).is_some());
                }
            }));
        }
        for h in handles {
            h.join().expect("thread panicked");
        }
        assert!(tracker.is_empty());
    }
}
