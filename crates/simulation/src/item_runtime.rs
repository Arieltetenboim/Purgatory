//! Authoritative runtime item state owned by simulation [`crate::World`].

use std::collections::HashMap;

use crate::entity::EntityId;
use purgatory_common::{ContentId, ItemInstanceId};

pub const INVENTORY_CAPACITY: usize = 20;

/// Exclusive authoritative item location for the currently implemented slice.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ItemLocation {
    WorldDrop(EntityId),
    Inventory {
        owner: EntityId,
        slot: u16,
    },
    Equipped {
        owner: EntityId,
        slot: crate::equipment::EquipmentSlot,
    },
}

/// Canonical runtime item record keyed by [`ItemInstanceId`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ItemRecord {
    pub definition: ContentId,
    pub quantity: u32,
    pub location: ItemLocation,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ItemRuntimeError {
    SpawnFailed,
    InvalidStackLimit,
    InvalidQuantity {
        quantity: u32,
        stack_limit: u32,
    },
    DuplicateInstance(ItemInstanceId),
    MissingItem(ItemInstanceId),
    MissingWorldDropEntity(EntityId),
    WorldDropAlreadyClaimed(EntityId),
    InvalidPickupActor,
    InvalidInventoryOwner,
    PickupTargetMissing(EntityId),
    PickupWrongAddress,
    PickupOutOfRange,
    InventoryFull(EntityId),
    InsufficientInventoryQuantity {
        owner: EntityId,
        definition: ContentId,
        requested: u32,
        available: u32,
    },
    ItemNotInInventory {
        owner: EntityId,
        item: ItemInstanceId,
    },
    EquipmentEmpty {
        owner: EntityId,
        slot: crate::equipment::EquipmentSlot,
    },
}

#[derive(Debug)]
pub(crate) struct ItemRuntimeState {
    records: HashMap<ItemInstanceId, ItemRecord>,
    world_drops: HashMap<EntityId, ItemInstanceId>,
    inventories: HashMap<EntityId, Vec<Option<ItemInstanceId>>>,
    mint_epoch: u32,
    next_counter: u32,
}

/// Mint epoch for a [`World`](crate::World) that was not given one. Fixed so the
/// simulation never reads the wall clock or process state; the server
/// composition root injects an unpredictable epoch via
/// [`ItemRuntimeState::with_mint_epoch`] (`World::with_item_mint_epoch`).
const DEFAULT_MINT_EPOCH: u32 = 1;

impl Default for ItemRuntimeState {
    fn default() -> Self {
        Self::with_mint_epoch(DEFAULT_MINT_EPOCH)
    }
}

impl ItemRuntimeState {
    /// Empty state minting ids as `(epoch << 32) | counter`. Epoch `0` is
    /// reserved and is coerced to `1`, matching the rollover rule in
    /// [`Self::mint_item_instance_id`].
    #[must_use]
    pub(crate) fn with_mint_epoch(epoch: u32) -> Self {
        Self {
            records: HashMap::new(),
            world_drops: HashMap::new(),
            inventories: HashMap::new(),
            mint_epoch: epoch.max(1),
            next_counter: 1,
        }
    }

    #[must_use]
    pub(crate) fn len(&self) -> usize {
        self.records.len()
    }

    #[must_use]
    pub(crate) fn record(&self, id: ItemInstanceId) -> Option<ItemRecord> {
        self.records.get(&id).copied()
    }

    #[must_use]
    pub(crate) fn world_drop_item(&self, entity: EntityId) -> Option<ItemInstanceId> {
        self.world_drops.get(&entity).copied()
    }

    #[must_use]
    pub(crate) fn world_drop_entity_for_item(&self, id: ItemInstanceId) -> Option<EntityId> {
        let record = self.records.get(&id)?;
        match record.location {
            ItemLocation::WorldDrop(entity) => Some(entity),
            ItemLocation::Inventory { .. } | ItemLocation::Equipped { .. } => None,
        }
    }

    #[must_use]
    pub(crate) fn inventory_slot(&self, owner: EntityId, slot: u16) -> Option<ItemInstanceId> {
        self.inventories
            .get(&owner)
            .and_then(|slots| slots.get(usize::from(slot)))
            .copied()
            .flatten()
    }

    #[must_use]
    pub(crate) fn inventory_count(&self, owner: EntityId) -> usize {
        self.inventories
            .get(&owner)
            .map(|slots| slots.iter().filter(|slot| slot.is_some()).count())
            .unwrap_or(0)
    }

    pub(crate) fn inventory_snapshot(
        &self,
        owner: EntityId,
    ) -> Vec<(u16, ItemInstanceId, ItemRecord)> {
        self.inventories
            .get(&owner)
            .into_iter()
            .flat_map(|slots| slots.iter().enumerate())
            .filter_map(|(slot, item)| {
                let id = (*item)?;
                let slot = u16::try_from(slot).ok()?;
                Some((slot, id, self.records.get(&id).copied()?))
            })
            .collect()
    }

    pub(crate) fn inventory_contains(&self, owner: EntityId, id: ItemInstanceId) -> bool {
        self.inventories
            .get(&owner)
            .is_some_and(|slots| slots.iter().flatten().any(|candidate| *candidate == id))
    }

    #[must_use]
    pub(crate) fn equipped_item(
        &self,
        owner: EntityId,
        slot: crate::equipment::EquipmentSlot,
    ) -> Option<ItemInstanceId> {
        self.records.iter().find_map(|(id, record)| {
            (record.location == ItemLocation::Equipped { owner, slot }).then_some(*id)
        })
    }

    #[must_use]
    pub(crate) fn first_inventory_slot(&self, owner: EntityId) -> Option<u16> {
        let slots = self
            .inventories
            .get(&owner)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        slots
            .iter()
            .position(Option::is_none)
            .and_then(|slot| u16::try_from(slot).ok())
            .or_else(|| (slots.len() < INVENTORY_CAPACITY).then_some(slots.len() as u16))
            .filter(|slot| usize::from(*slot) < INVENTORY_CAPACITY)
    }

    pub(crate) fn mint_item_instance_id(&mut self) -> ItemInstanceId {
        loop {
            if self.next_counter == 0 {
                self.next_counter = 1;
                self.mint_epoch = self.mint_epoch.wrapping_add(1).max(1);
            }
            let raw = (u64::from(self.mint_epoch) << 32) | u64::from(self.next_counter);
            self.next_counter = self.next_counter.wrapping_add(1);
            let id = ItemInstanceId::from_raw(raw);
            if !self.records.contains_key(&id) {
                return id;
            }
        }
    }

    pub(crate) fn validate_quantity(
        quantity: u32,
        stack_limit: u32,
    ) -> Result<(), ItemRuntimeError> {
        if stack_limit == 0 {
            return Err(ItemRuntimeError::InvalidStackLimit);
        }
        if quantity == 0 || quantity > stack_limit {
            return Err(ItemRuntimeError::InvalidQuantity {
                quantity,
                stack_limit,
            });
        }
        Ok(())
    }

    pub(crate) fn bind_world_drop(
        &mut self,
        id: ItemInstanceId,
        definition: ContentId,
        quantity: u32,
        stack_limit: u32,
        world_drop_entity: EntityId,
        entity_exists: bool,
    ) -> Result<(), ItemRuntimeError> {
        Self::validate_quantity(quantity, stack_limit)?;
        if self.records.contains_key(&id) {
            return Err(ItemRuntimeError::DuplicateInstance(id));
        }
        if !entity_exists {
            return Err(ItemRuntimeError::MissingWorldDropEntity(world_drop_entity));
        }
        if self.world_drops.contains_key(&world_drop_entity) {
            return Err(ItemRuntimeError::WorldDropAlreadyClaimed(world_drop_entity));
        }
        let record = ItemRecord {
            definition,
            quantity,
            location: ItemLocation::WorldDrop(world_drop_entity),
        };
        self.records.insert(id, record);
        self.world_drops.insert(world_drop_entity, id);
        Ok(())
    }

    pub(crate) fn bind_inventory(
        &mut self,
        id: ItemInstanceId,
        definition: ContentId,
        quantity: u32,
        stack_limit: u32,
        owner: EntityId,
        slot: u16,
    ) -> Result<(), ItemRuntimeError> {
        Self::validate_quantity(quantity, stack_limit)?;
        if self.records.contains_key(&id) {
            return Err(ItemRuntimeError::DuplicateInstance(id));
        }
        let slots = self
            .inventories
            .entry(owner)
            .or_insert_with(|| vec![None; INVENTORY_CAPACITY]);
        let Some(destination) = slots.get_mut(usize::from(slot)) else {
            return Err(ItemRuntimeError::InventoryFull(owner));
        };
        if destination.is_some() {
            return Err(ItemRuntimeError::InventoryFull(owner));
        }
        *destination = Some(id);
        self.records.insert(
            id,
            ItemRecord {
                definition,
                quantity,
                location: ItemLocation::Inventory { owner, slot },
            },
        );
        Ok(())
    }

    pub(crate) fn bind_equipped(
        &mut self,
        id: ItemInstanceId,
        definition: ContentId,
        quantity: u32,
        stack_limit: u32,
        owner: EntityId,
        slot: crate::equipment::EquipmentSlot,
    ) -> Result<(), ItemRuntimeError> {
        Self::validate_quantity(quantity, stack_limit)?;
        if self.records.contains_key(&id) {
            return Err(ItemRuntimeError::DuplicateInstance(id));
        }
        if self.equipped_item(owner, slot).is_some() {
            return Err(ItemRuntimeError::EquipmentEmpty { owner, slot });
        }
        self.records.insert(
            id,
            ItemRecord {
                definition,
                quantity,
                location: ItemLocation::Equipped { owner, slot },
            },
        );
        Ok(())
    }

    pub(crate) fn set_quantity(
        &mut self,
        id: ItemInstanceId,
        quantity: u32,
        stack_limit: u32,
    ) -> Result<(), ItemRuntimeError> {
        Self::validate_quantity(quantity, stack_limit)?;
        let Some(record) = self.records.get_mut(&id) else {
            return Err(ItemRuntimeError::MissingItem(id));
        };
        record.quantity = quantity;
        Ok(())
    }

    /// Drop inventory and equipment records owned by a despawned or reconciled actor.
    /// World-drop rows stay with their manifestation entity.
    pub(crate) fn take_owner_items(&mut self, owner: EntityId) -> Vec<ItemInstanceId> {
        let mut removed = Vec::new();
        if let Some(slots) = self.inventories.remove(&owner) {
            for id in slots.into_iter().flatten() {
                self.records.remove(&id);
                removed.push(id);
            }
        }
        let equipped: Vec<ItemInstanceId> = self
            .records
            .iter()
            .filter_map(|(id, record)| match record.location {
                ItemLocation::Equipped {
                    owner: item_owner, ..
                } if item_owner == owner => Some(*id),
                _ => None,
            })
            .collect();
        for id in equipped {
            self.records.remove(&id);
            removed.push(id);
        }
        removed
    }

    pub(crate) fn remove_by_world_drop(
        &mut self,
        entity: EntityId,
    ) -> Option<(ItemInstanceId, ItemRecord)> {
        let id = self.world_drops.remove(&entity)?;
        let record = self.records.remove(&id)?;
        Some((id, record))
    }

    pub(crate) fn move_world_drop_to_inventory(
        &mut self,
        entity: EntityId,
        owner: EntityId,
        slot: u16,
    ) -> Result<ItemInstanceId, ItemRuntimeError> {
        let id = self
            .world_drops
            .get(&entity)
            .copied()
            .ok_or(ItemRuntimeError::PickupTargetMissing(entity))?;
        let Some(record) = self.records.get_mut(&id) else {
            return Err(ItemRuntimeError::MissingItem(id));
        };
        if record.location != ItemLocation::WorldDrop(entity) {
            return Err(ItemRuntimeError::PickupTargetMissing(entity));
        }
        let slots = self
            .inventories
            .entry(owner)
            .or_insert_with(|| vec![None; INVENTORY_CAPACITY]);
        let Some(destination) = slots.get_mut(usize::from(slot)) else {
            return Err(ItemRuntimeError::InventoryFull(owner));
        };
        if destination.is_some() {
            return Err(ItemRuntimeError::InventoryFull(owner));
        }
        *destination = Some(id);
        self.world_drops.remove(&entity);
        record.location = ItemLocation::Inventory { owner, slot };
        Ok(id)
    }

    pub(crate) fn move_inventory_item(
        &mut self,
        owner: EntityId,
        from: u16,
        to: u16,
    ) -> Result<ItemInstanceId, ItemRuntimeError> {
        let slots = self
            .inventories
            .get_mut(&owner)
            .ok_or(ItemRuntimeError::InventoryFull(owner))?;
        let from_index = usize::from(from);
        let to_index = usize::from(to);
        let Some(Some(id)) = slots.get(from_index).copied() else {
            return Err(ItemRuntimeError::MissingItem(ItemInstanceId::from_raw(0)));
        };
        let Some(destination) = slots.get(to_index) else {
            return Err(ItemRuntimeError::InventoryFull(owner));
        };
        if destination.is_some() {
            return Err(ItemRuntimeError::InventoryFull(owner));
        }
        slots[from_index] = None;
        slots[to_index] = Some(id);
        if let Some(record) = self.records.get_mut(&id) {
            record.location = ItemLocation::Inventory { owner, slot: to };
        }
        Ok(id)
    }

    pub(crate) fn move_inventory_to_equipment(
        &mut self,
        owner: EntityId,
        item: ItemInstanceId,
        slot: crate::equipment::EquipmentSlot,
    ) -> Result<Option<ItemInstanceId>, ItemRuntimeError> {
        let slots = self
            .inventories
            .get(&owner)
            .ok_or(ItemRuntimeError::ItemNotInInventory { owner, item })?;
        let source = slots
            .iter()
            .position(|candidate| *candidate == Some(item))
            .ok_or(ItemRuntimeError::ItemNotInInventory { owner, item })?;
        let replaced = self.equipped_item(owner, slot);
        let source_slot = u16::try_from(source).expect("inventory capacity fits u16");
        // The incoming item vacates this slot. The displaced item takes that
        // same slot, which is also the only free slot when the inventory is full.
        let slots = self
            .inventories
            .get_mut(&owner)
            .expect("inventory presence checked above");
        slots[source] = None;
        if let Some(old_item) = replaced {
            slots[source] = Some(old_item);
            let record = self
                .records
                .get_mut(&old_item)
                .expect("equipped item has a canonical record");
            record.location = ItemLocation::Inventory {
                owner,
                slot: source_slot,
            };
        }
        let record = self
            .records
            .get_mut(&item)
            .expect("inventory item has a canonical record");
        record.location = ItemLocation::Equipped { owner, slot };
        Ok(replaced)
    }

    pub(crate) fn move_equipment_to_inventory(
        &mut self,
        owner: EntityId,
        slot: crate::equipment::EquipmentSlot,
    ) -> Result<ItemInstanceId, ItemRuntimeError> {
        let item = self
            .equipped_item(owner, slot)
            .ok_or(ItemRuntimeError::EquipmentEmpty { owner, slot })?;
        let destination = self
            .first_inventory_slot(owner)
            .ok_or(ItemRuntimeError::InventoryFull(owner))?;
        let slots = self
            .inventories
            .entry(owner)
            .or_insert_with(|| vec![None; INVENTORY_CAPACITY]);
        if usize::from(destination) == slots.len() {
            slots.push(Some(item));
        } else {
            slots[usize::from(destination)] = Some(item);
        }
        let record = self
            .records
            .get_mut(&item)
            .expect("equipped item has a canonical record");
        record.location = ItemLocation::Inventory {
            owner,
            slot: destination,
        };
        Ok(item)
    }

    pub(crate) fn move_inventory_to_world_drop(
        &mut self,
        owner: EntityId,
        item: ItemInstanceId,
        world_drop_entity: EntityId,
        entity_exists: bool,
    ) -> Result<(), ItemRuntimeError> {
        let slots = self
            .inventories
            .get(&owner)
            .ok_or(ItemRuntimeError::ItemNotInInventory { owner, item })?;
        let source = slots
            .iter()
            .position(|candidate| *candidate == Some(item))
            .ok_or(ItemRuntimeError::ItemNotInInventory { owner, item })?;
        if !entity_exists {
            return Err(ItemRuntimeError::MissingWorldDropEntity(world_drop_entity));
        }
        if self.world_drops.contains_key(&world_drop_entity) {
            return Err(ItemRuntimeError::WorldDropAlreadyClaimed(world_drop_entity));
        }
        let slots = self
            .inventories
            .get_mut(&owner)
            .expect("inventory presence checked above");
        slots[source] = None;
        self.world_drops.insert(world_drop_entity, item);
        let record = self
            .records
            .get_mut(&item)
            .expect("inventory item has a canonical record");
        record.location = ItemLocation::WorldDrop(world_drop_entity);
        Ok(())
    }
    pub(crate) fn remove_inventory_item(
        &mut self,
        owner: EntityId,
        slot: u16,
    ) -> Option<(ItemInstanceId, ItemRecord)> {
        let slots = self.inventories.get_mut(&owner)?;
        let id = slots.get_mut(usize::from(slot))?.take()?;
        let record = self.records.remove(&id)?;
        Some((id, record))
    }

    pub(crate) fn remove_inventory_quantity(
        &mut self,
        owner: EntityId,
        definition: ContentId,
        quantity: u32,
    ) -> Result<Vec<ItemInstanceId>, ItemRuntimeError> {
        if quantity == 0 {
            return Err(ItemRuntimeError::InvalidQuantity {
                quantity,
                stack_limit: u32::MAX,
            });
        }
        let matching: Vec<(u16, ItemInstanceId, u32)> = self
            .inventory_snapshot(owner)
            .into_iter()
            .filter_map(|(slot, id, record)| {
                (record.definition == definition).then_some((slot, id, record.quantity))
            })
            .collect();
        let available = matching
            .iter()
            .fold(0u32, |total, (_, _, amount)| total.saturating_add(*amount));
        if available < quantity {
            return Err(ItemRuntimeError::InsufficientInventoryQuantity {
                owner,
                definition,
                requested: quantity,
                available,
            });
        }

        let mut remaining = quantity;
        let mut destroyed = Vec::new();
        for (slot, id, amount) in matching {
            if remaining == 0 {
                break;
            }
            if amount <= remaining {
                remaining -= amount;
                let removed = self
                    .remove_inventory_item(owner, slot)
                    .expect("preflight inventory record remains present");
                debug_assert_eq!(removed.0, id);
                destroyed.push(id);
            } else {
                self.records
                    .get_mut(&id)
                    .expect("preflight inventory record remains present")
                    .quantity = amount - remaining;
                remaining = 0;
            }
        }
        debug_assert_eq!(remaining, 0);
        Ok(destroyed)
    }
}

#[cfg(test)]
mod mint_epoch_tests {
    use super::*;

    #[test]
    fn default_epoch_is_deterministic() {
        let mut a = ItemRuntimeState::default();
        let mut b = ItemRuntimeState::default();
        for _ in 0..4 {
            assert_eq!(a.mint_item_instance_id(), b.mint_item_instance_id());
        }
        assert_eq!(
            ItemRuntimeState::default().mint_item_instance_id().raw(),
            (u64::from(DEFAULT_MINT_EPOCH) << 32) | 1
        );
    }

    #[test]
    fn injected_epoch_lands_in_high_bits_and_counter_increments() {
        let mut state = ItemRuntimeState::with_mint_epoch(0xABCD_0001);
        let first = state.mint_item_instance_id().raw();
        let second = state.mint_item_instance_id().raw();
        assert_eq!(first, (0xABCD_0001_u64 << 32) | 1);
        assert_eq!(second, (0xABCD_0001_u64 << 32) | 2);
    }

    #[test]
    fn zero_epoch_is_coerced_to_one() {
        let mut state = ItemRuntimeState::with_mint_epoch(0);
        assert_eq!(state.mint_item_instance_id().raw() >> 32, 1);
    }

    #[test]
    fn different_epochs_never_collide_at_same_counter() {
        let mut a = ItemRuntimeState::with_mint_epoch(7);
        let mut b = ItemRuntimeState::with_mint_epoch(8);
        assert_ne!(a.mint_item_instance_id(), b.mint_item_instance_id());
    }
}
