//! Uniform grid spatial index per live [`WorldAddress`].
//!
//! Cell size is configuration, not an architectural invariant. Initial
//! development value: [`SPATIAL_CELL_SIZE_WU`].
//!
//! Phase 1 (review M1): maps use FxHash (keys are trusted, server-allocated
//! ids and cell coordinates), queries fill a caller-owned buffer instead of
//! allocating a `HashSet` and a `Vec` per call, and the scanned cell range is
//! clamped to the cells this address has ever occupied, so a query box larger
//! than the map does not probe empty cells.

use rustc_hash::FxHashMap;

use crate::aabb::Aabb;
use crate::entity::EntityId;
use purgatory_common::WorldAddress;

/// Initial uniform-grid cell size in world units. Tunable; not an invariant.
pub const SPATIAL_CELL_SIZE_WU: f32 = 4.0;

/// Integer cell coordinate.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct CellCoord {
    pub x: i32,
    pub y: i32,
}

/// Map a world position to a cell for `cell_size`.
#[must_use]
pub fn cell_of(position: [f32; 2], cell_size: f32) -> CellCoord {
    debug_assert!(cell_size > 0.0);
    CellCoord {
        x: (position[0] / cell_size).floor() as i32,
        y: (position[1] / cell_size).floor() as i32,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
struct Membership {
    address: WorldAddress,
    cell: CellCoord,
}

/// Inclusive cell range an address has ever occupied. It only grows, so it is
/// a safe (possibly loose) bound: no entity of that address lies outside it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct CellExtent {
    min: CellCoord,
    max: CellCoord,
}

impl CellExtent {
    fn of(cell: CellCoord) -> Self {
        Self {
            min: cell,
            max: cell,
        }
    }

    fn grow(&mut self, cell: CellCoord) {
        self.min.x = self.min.x.min(cell.x);
        self.min.y = self.min.y.min(cell.y);
        self.max.x = self.max.x.max(cell.x);
        self.max.y = self.max.y.max(cell.y);
    }
}

/// Per-address uniform grid. Stores [`EntityId`] only.
///
/// Every id is in at most one cell, so a cell scan never yields duplicates.
pub struct SpatialIndex {
    cell_size: f32,
    cells: FxHashMap<(WorldAddress, CellCoord), Vec<EntityId>>,
    membership: FxHashMap<EntityId, Membership>,
    extents: FxHashMap<WorldAddress, CellExtent>,
}

impl SpatialIndex {
    #[must_use]
    pub fn new(cell_size: f32) -> Self {
        Self {
            cell_size: cell_size.max(0.0001),
            cells: FxHashMap::default(),
            membership: FxHashMap::default(),
            extents: FxHashMap::default(),
        }
    }

    #[must_use]
    pub fn cell_size(&self) -> f32 {
        self.cell_size
    }

    #[must_use]
    pub fn cell_of_pos(&self, position: [f32; 2]) -> CellCoord {
        cell_of(position, self.cell_size)
    }

    pub fn insert(&mut self, id: EntityId, address: WorldAddress, position: [f32; 2]) {
        self.remove(id);
        let cell = self.cell_of_pos(position);
        self.cells.entry((address, cell)).or_default().push(id);
        self.membership.insert(id, Membership { address, cell });
        self.extents
            .entry(address)
            .and_modify(|extent| extent.grow(cell))
            .or_insert_with(|| CellExtent::of(cell));
    }

    pub fn remove(&mut self, id: EntityId) {
        let Some(prev) = self.membership.remove(&id) else {
            return;
        };
        if let Some(list) = self.cells.get_mut(&(prev.address, prev.cell)) {
            list.retain(|&existing| existing != id);
            if list.is_empty() {
                self.cells.remove(&(prev.address, prev.cell));
            }
        }
    }

    /// Move an entity to a (possibly new) address and position.
    pub fn relocate(&mut self, id: EntityId, address: WorldAddress, position: [f32; 2]) {
        let cell = self.cell_of_pos(position);
        if let Some(prev) = self.membership.get(&id)
            && prev.address == address
            && prev.cell == cell
        {
            return;
        }
        self.insert(id, address, position);
    }

    #[must_use]
    pub fn contains(&self, id: EntityId, address: WorldAddress, position: [f32; 2]) -> bool {
        self.membership
            .get(&id)
            .is_some_and(|m| m.address == address && m.cell == self.cell_of_pos(position))
    }

    #[must_use]
    pub fn query_aabb(&self, address: WorldAddress, aabb: Aabb) -> Vec<EntityId> {
        let mut out = Vec::new();
        self.query_aabb_into(address, aabb, &mut out);
        out.sort_by_key(|id| (id.index(), id.generation()));
        out
    }

    /// Cell-overlap candidates without the deterministic sort (caller may filter/sort).
    #[must_use]
    pub fn query_aabb_unsorted(&self, address: WorldAddress, aabb: Aabb) -> Vec<EntityId> {
        let mut out = Vec::new();
        self.query_aabb_into(address, aabb, &mut out);
        out
    }

    /// Append cell-overlap candidates to `out` (unsorted, no duplicates).
    ///
    /// Does not clear `out`. The scanned cell range is clamped to the cells
    /// this address has occupied, which is exact: no entity of `address`
    /// lives outside that range.
    pub fn query_aabb_into(&self, address: WorldAddress, aabb: Aabb, out: &mut Vec<EntityId>) {
        let Some(extent) = self.extents.get(&address) else {
            return;
        };
        let lo = self.cell_of_pos([aabb.min_x(), aabb.min_y()]);
        let hi = self.cell_of_pos([aabb.max_x(), aabb.max_y()]);
        let min_x = lo.x.max(extent.min.x);
        let min_y = lo.y.max(extent.min.y);
        let max_x = hi.x.min(extent.max.x);
        let max_y = hi.y.min(extent.max.y);
        if min_x > max_x || min_y > max_y {
            return;
        }
        for x in min_x..=max_x {
            for y in min_y..=max_y {
                if let Some(list) = self.cells.get(&(address, CellCoord { x, y })) {
                    out.extend_from_slice(list);
                }
            }
        }
    }

    #[must_use]
    pub fn query_point(&self, address: WorldAddress, position: [f32; 2]) -> Vec<EntityId> {
        let cell = self.cell_of_pos(position);
        let mut out = self
            .cells
            .get(&(address, cell))
            .cloned()
            .unwrap_or_default();
        out.sort_by_key(|id| (id.index(), id.generation()));
        out
    }

    /// Cell-overlap candidates for a radius. World applies the distance filter.
    #[must_use]
    pub fn query_radius(
        &self,
        address: WorldAddress,
        position: [f32; 2],
        radius: f32,
    ) -> Vec<EntityId> {
        let r = radius.max(0.0);
        self.query_aabb_unsorted(address, Aabb::new(position, [r, r]))
    }
}

impl Default for SpatialIndex {
    fn default() -> Self {
        Self::new(SPATIAL_CELL_SIZE_WU)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::EntityId;

    fn id(index: u32) -> EntityId {
        EntityId::from_raw(index, 1)
    }

    #[test]
    fn cell_size_is_initial_tunable() {
        assert!((SPATIAL_CELL_SIZE_WU - 4.0).abs() < f32::EPSILON);
    }

    #[test]
    fn relocate_across_cell_updates_membership() {
        let mut grid = SpatialIndex::new(4.0);
        let a = WorldAddress::DEV;
        let e = id(1);
        grid.insert(e, a, [0.5, 0.5]);
        assert!(grid.contains(e, a, [0.5, 0.5]));
        grid.relocate(e, a, [20.0, 0.5]);
        assert!(
            !grid
                .query_aabb(a, Aabb::new([0.5, 0.5], [1.0, 1.0]))
                .contains(&e)
        );
        assert!(grid.contains(e, a, [20.0, 0.5]));
        assert!(
            grid.query_aabb(a, Aabb::new([20.0, 0.5], [1.0, 1.0]))
                .contains(&e)
        );
    }

    #[test]
    fn query_is_deterministic() {
        let mut grid = SpatialIndex::new(4.0);
        let a = WorldAddress::DEV;
        grid.insert(id(3), a, [0.0, 0.0]);
        grid.insert(id(1), a, [0.1, 0.0]);
        grid.insert(id(2), a, [0.2, 0.0]);
        let found = grid.query_aabb(a, Aabb::new([0.0, 0.0], [2.0, 2.0]));
        assert_eq!(found, vec![id(1), id(2), id(3)]);
    }

    #[test]
    fn query_scans_only_the_occupied_extent_and_has_no_duplicates() {
        let mut grid = SpatialIndex::new(4.0);
        let a = WorldAddress::DEV;
        for i in 0..32 {
            grid.insert(id(i), a, [i as f32 * 0.5, 1.0]);
        }
        // A box far larger than the occupied cells, even an unbounded one,
        // returns every entity exactly once.
        let huge = Aabb::from_min_max(-1.0e9, -1.0e9, 1.0e9, 1.0e9);
        let mut out = Vec::new();
        grid.query_aabb_into(a, huge, &mut out);
        assert_eq!(out.len(), 32);
        out.sort_by_key(|id| id.index());
        out.dedup();
        assert_eq!(out.len(), 32, "no duplicates");
        // A box outside the extent finds nothing without scanning.
        let mut empty = Vec::new();
        grid.query_aabb_into(a, Aabb::new([500.0, 500.0], [1.0, 1.0]), &mut empty);
        assert!(empty.is_empty());
        // Another address is isolated.
        let other = WorldAddress::new(
            purgatory_common::MapId::DEV,
            purgatory_common::ChannelId::DEFAULT,
            purgatory_common::InstanceId::from_raw(2),
        );
        let mut none = Vec::new();
        grid.query_aabb_into(other, huge, &mut none);
        assert!(none.is_empty());
    }

    #[test]
    fn query_into_appends_and_reuses_the_buffer() {
        let mut grid = SpatialIndex::new(4.0);
        let a = WorldAddress::DEV;
        grid.insert(id(1), a, [0.0, 0.0]);
        let mut buf = Vec::with_capacity(8);
        grid.query_aabb_into(a, Aabb::new([0.0, 0.0], [1.0, 1.0]), &mut buf);
        let cap = buf.capacity();
        buf.clear();
        grid.query_aabb_into(a, Aabb::new([0.0, 0.0], [1.0, 1.0]), &mut buf);
        assert_eq!(buf, vec![id(1)]);
        assert_eq!(buf.capacity(), cap);
    }
}
