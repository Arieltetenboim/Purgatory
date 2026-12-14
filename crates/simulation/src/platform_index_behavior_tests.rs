//! Per-address platform list (Phase 1, review M2 and #12).
//!
//! FOOTNOTE and NPC physics read platforms from a list kept per world address
//! instead of scanning every world slot each tick into a 64-entry stack array
//! that silently dropped the rest.

use crate::{
    ChannelId, EntityId, Platform, PlayerInput, PlayerState, Transform, World, WorldAddress,
    WorldBounds,
};

fn open_world() -> World {
    let mut world = World::new();
    world.set_bounds(WorldBounds {
        min_x: -200.0,
        max_x: 200.0,
        min_y: -50.0,
        max_y: 50.0,
    });
    world
}

fn other_address() -> WorldAddress {
    let a = WorldAddress::DEV;
    WorldAddress::new(a.map, ChannelId::from_raw(7), a.instance)
}

#[test]
fn a_player_stands_on_a_platform_beyond_the_old_cap_of_64() {
    let mut world = open_world();
    // 100 platforms exist before the floor, so the floor is platform 101 at
    // this address. The old stack scratch kept only the first 64.
    for i in 0..100 {
        world.spawn_platform(
            Transform::from_position([-150.0 + i as f32 * 1.5, 40.0]),
            Platform::solid([0.5, 0.1]),
        );
    }
    let floor = world.spawn_platform(
        Transform::from_position([0.0, 0.0]),
        Platform::solid([6.0, 0.45]),
    );
    let top = world
        .get_platform(floor)
        .map(|(t, p)| p.top_surface(*t))
        .unwrap();
    let (t, s) = PlayerState::standing_on_at(floor, top, 0.0);
    let player = world.spawn_player(t, s);
    assert_eq!(world.platform_count_at(WorldAddress::DEV), 101);

    let start_y = world.transform_of(player).unwrap().position[1];
    let dt = 1.0 / 30.0;
    for _ in 0..60 {
        world.tick_player(player, dt, PlayerInput::idle());
    }
    let body = world.player_body_of(player).expect("player");
    assert!(body.grounded, "player must stay on the floor");
    assert_eq!(body.grounded_on, Some(floor));
    assert!(
        (body.position[1] - start_y).abs() < 1e-3,
        "player fell through: {} -> {}",
        start_y,
        body.position[1]
    );
}

#[test]
fn platform_list_follows_spawn_address_change_and_despawn() {
    let mut world = open_world();
    let a = WorldAddress::DEV;
    let b = other_address();
    let p1 = world.spawn_platform_at(
        a,
        Transform::from_position([0.0, 0.0]),
        Platform::solid([1.0, 0.1]),
    );
    let p2 = world.spawn_platform_at(
        b,
        Transform::from_position([0.0, 0.0]),
        Platform::solid([1.0, 0.1]),
    );
    let p3 = world.spawn_platform_at(
        a,
        Transform::from_position([3.0, 0.0]),
        Platform::solid([1.0, 0.1]),
    );
    let ids_at = |world: &World, addr| world.platforms_at(addr).map(|v| v.id).collect::<Vec<_>>();
    assert_eq!(ids_at(&world, a), vec![p1, p3]);
    assert_eq!(ids_at(&world, b), vec![p2]);

    assert!(world.set_address(p1, b));
    assert_eq!(ids_at(&world, a), vec![p3]);
    assert_eq!(ids_at(&world, b), vec![p1, p2]);

    assert!(world.despawn(p2));
    assert_eq!(ids_at(&world, b), vec![p1]);

    // A reused slot gets a new generation; the stale id never comes back.
    let reused = world.spawn_platform_at(
        a,
        Transform::from_position([6.0, 0.0]),
        Platform::solid([1.0, 0.1]),
    );
    assert_eq!(reused.index(), p2.index());
    assert_ne!(reused, p2);
    assert_eq!(ids_at(&world, a), vec![reused, p3]);
    assert!(!ids_at(&world, b).contains(&p2));
}

#[test]
fn platform_list_matches_the_slot_scan_order_per_address() {
    let mut world = World::footnote_test_stage();
    let a = WorldAddress::DEV;
    let b = other_address();
    for i in 0..10 {
        let addr = if i % 3 == 0 { b } else { a };
        world.spawn_platform_at(
            addr,
            Transform::from_position([i as f32, 5.0]),
            Platform::solid([0.2, 0.1]),
        );
    }
    let first = world.iter_platforms().next().map(|v| v.id).unwrap();
    assert!(world.despawn(first));
    for addr in [a, b] {
        let scan: Vec<EntityId> = world
            .iter_platforms()
            .filter(|v| world.address_of(v.id) == Some(addr))
            .map(|v| v.id)
            .collect();
        let listed: Vec<EntityId> = world.platforms_at(addr).map(|v| v.id).collect();
        assert_eq!(listed, scan, "address {addr:?}");
    }
}

#[test]
fn a_mover_only_reads_platforms_at_its_own_address() {
    let mut world = open_world();
    let b = other_address();
    // A floor at the other address under the player must not hold it up.
    world.spawn_platform_at(
        b,
        Transform::from_position([0.0, 0.0]),
        Platform::solid([6.0, 0.45]),
    );
    let floor = world.spawn_platform(
        Transform::from_position([0.0, -10.0]),
        Platform::solid([6.0, 0.45]),
    );
    let (mut t, mut s) = PlayerState::standing_on_at(floor, -9.55, 0.0);
    t.position[1] = 2.0;
    s.grounded = false;
    s.grounded_on = None;
    let player = world.spawn_player(t, s);
    let dt = 1.0 / 30.0;
    for _ in 0..90 {
        world.tick_player(player, dt, PlayerInput::idle());
    }
    let body = world.player_body_of(player).unwrap();
    assert_eq!(
        body.grounded_on,
        Some(floor),
        "lands on its own address's floor"
    );
}
