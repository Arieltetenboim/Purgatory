//! PostgreSQL integration tests.
//!
//! They are `#[ignore]`d so the default quality gate does not treat a missing
//! database as a pass. Run them with `PURGATORY_TEST_DATABASE_URL` pointed at a
//! dedicated database (not `Purgatory_dev`):
//!
//! `cargo test -p purgatory-persistence --lib postgres_tests -- --ignored --nocapture`

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use purgatory_common::{CharacterId, ContentId, DevLogin, ItemInstanceId, RestoreIntent};

use crate::postgres::{self, PostgresSettings};
use crate::{
    ChannelClaim, CharacterItemLocation, DurableCommand, DurableContentRules, DurableEquipmentSlot,
    ItemContentRule, ItemOwner, LearnedAbilityWrite, LeaseAuthority, LeaseBarrier, LiveDestination,
    MoveItem, NarrativeWrite, PersistError, PersistenceService, PersistentCharacterSnapshot,
    PlaceNewItem, ReservedItemOutcome, ReservedItemUse, SessionAdmission,
};

static DB_LOCK: Mutex<()> = Mutex::new(());
static SCHEMA_SEQ: AtomicU64 = AtomicU64::new(0);

fn test_settings() -> PostgresSettings {
    let url = std::env::var("PURGATORY_TEST_DATABASE_URL").unwrap_or_default();
    if url.trim().is_empty() {
        panic!("PURGATORY_TEST_DATABASE_URL is unset, so this PostgreSQL test was not executed");
    }
    let schema = format!(
        "p12a_{}_{}",
        std::process::id(),
        SCHEMA_SEQ.fetch_add(1, Ordering::Relaxed)
    );
    PostgresSettings::for_tests(url, schema).expect("dedicated test database and disposable schema")
}

fn unique_dir() -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "purgatory-pg-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn with_db(test: impl FnOnce(&Path, &PostgresSettings)) {
    let settings = test_settings();
    let _guard = DB_LOCK.lock().unwrap_or_else(|err| err.into_inner());
    let dir = unique_dir();
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| test(&dir, &settings)));
    let dropped = postgres::drop_test_schema(&settings);
    let _ = std::fs::remove_dir_all(&dir);
    if let Err(err) = dropped {
        eprintln!("PURGATORY postgres test schema cleanup failed: {err}");
    }
    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic);
    }
}

fn rules() -> DurableContentRules {
    let mut rules = DurableContentRules::new();
    rules
        .insert_item(ItemContentRule {
            content_id: ContentId::from_raw(30_011),
            stack_limit: 20,
            equip_slot: None,
            retired: false,
        })
        .unwrap();
    rules
        .insert_item(ItemContentRule {
            content_id: ContentId::from_raw(30_001),
            stack_limit: 1,
            equip_slot: Some(DurableEquipmentSlot::Weapon),
            retired: false,
        })
        .unwrap();
    rules
        .insert_ability(ContentId::from_raw(40_001), false)
        .unwrap();
    rules
}

fn login(name: &str) -> DevLogin {
    DevLogin::parse(name).unwrap()
}

fn place(owner: CharacterId, slot: u16) -> PlaceNewItem {
    PlaceNewItem {
        owner,
        definition_content_id: ContentId::from_raw(30_011),
        quantity: 1,
        location: CharacterItemLocation::Inventory { slot },
    }
}

fn allow_players(service: &mut PersistenceService) {
    for name in ["alice", "bob", "zed"] {
        service.provision_dev_user(&login(name)).unwrap();
    }
}

fn open(_dir: &Path, settings: &PostgresSettings) -> PersistenceService {
    if let Err(err) = PersistenceService::bootstrap_postgresql(settings) {
        assert!(err.to_string().contains("already bootstrapped"), "{err}");
    }
    let mut service = PersistenceService::open_postgresql(settings).unwrap();
    service.set_durable_content_rules(rules());
    allow_players(&mut service);
    service
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn revision_conflict_rolls_the_loser_back() {
    with_db(|dir, settings| {
        let mut first = open(dir, settings);
        let alice = login("alice");
        let entry = first.create_character(&alice, "Alice").unwrap();
        let mut second = PersistenceService::open_postgresql(settings).unwrap();
        second.set_durable_content_rules(rules());
        let winner = DurableCommand {
            key: "winner".into(),
            expected_revisions: vec![(entry.character_id, 1)],
            place_new: vec![place(entry.character_id, 0)],
            moves: Vec::new(),
            retire: Vec::new(),
            narrative: Vec::new(),
            learned: Vec::new(),

            reserved_uses: Vec::new(),
        };
        let mut loser = winner.clone();
        loser.key = "loser".into();
        let committed = first.commit_durable(&winner).unwrap();
        let err = second.commit_durable(&loser).unwrap_err();
        assert!(matches!(err, PersistError::Conflict { .. }), "{err}");
        assert_eq!(committed.minted_item_ids.len(), 1);
        assert!(second.item(committed.minted_item_ids[0]).unwrap().is_some());
        assert_eq!(
            postgres::count_table(settings, "item_instances").unwrap(),
            1
        );
        assert_eq!(
            postgres::count_table(settings, "durable_commands").unwrap(),
            1
        );
        assert_eq!(
            first
                .load_owned_character(&alice, entry.character_id)
                .unwrap()
                .unwrap()
                .persistence_revision,
            2
        );
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn same_slot_conflict_rolls_back_the_whole_command() {
    with_db(|dir, settings| {
        let mut service = open(dir, settings);
        let alice = login("alice");
        let entry = service.create_character(&alice, "Alice").unwrap();
        let err = service
            .commit_durable(&DurableCommand {
                key: "double-slot".into(),
                expected_revisions: vec![(entry.character_id, 1)],
                place_new: vec![place(entry.character_id, 0), place(entry.character_id, 0)],
                moves: Vec::new(),
                retire: Vec::new(),
                narrative: vec![NarrativeWrite::SetFact {
                    character_id: entry.character_id,
                    fact_key: "fact.road".into(),
                    value: true,
                }],
                learned: Vec::new(),

                reserved_uses: Vec::new(),
            })
            .unwrap_err();
        assert!(matches!(err, PersistError::Conflict { .. }), "{err}");
        assert_eq!(
            postgres::count_table(settings, "item_instances").unwrap(),
            0
        );
        assert_eq!(
            postgres::count_table(settings, "character_facts").unwrap(),
            0
        );
        assert_eq!(
            postgres::count_table(settings, "durable_commands").unwrap(),
            0
        );
        assert_eq!(
            service
                .load_owned_character(&alice, entry.character_id)
                .unwrap()
                .unwrap()
                .persistence_revision,
            1
        );
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn retired_ids_survive_reconnect_and_are_not_reused() {
    with_db(|dir, settings| {
        let mut service = open(dir, settings);
        let alice = login("alice");
        let entry = service.create_character(&alice, "Alice").unwrap();
        let minted = service
            .commit_durable(&DurableCommand {
                key: "mint".into(),
                expected_revisions: vec![(entry.character_id, 1)],
                place_new: vec![place(entry.character_id, 0)],
                moves: Vec::new(),
                retire: Vec::new(),
                narrative: Vec::new(),
                learned: Vec::new(),

                reserved_uses: Vec::new(),
            })
            .unwrap();
        let item_id = minted.minted_item_ids[0];
        service.claim_channel(0, None).unwrap();
        service
            .commit_durable(&DurableCommand {
                key: "drop".into(),
                expected_revisions: vec![(entry.character_id, 2)],
                place_new: Vec::new(),
                moves: vec![MoveItem {
                    item_instance_id: item_id,
                    to: LiveDestination::Ground,
                }],
                retire: Vec::new(),
                narrative: Vec::new(),
                learned: Vec::new(),

                reserved_uses: Vec::new(),
            })
            .unwrap();
        service
            .commit_durable(&DurableCommand {
                key: "expire".into(),
                expected_revisions: Vec::new(),
                place_new: Vec::new(),
                moves: Vec::new(),
                retire: vec![item_id],
                narrative: Vec::new(),
                learned: Vec::new(),

                reserved_uses: Vec::new(),
            })
            .unwrap();
        drop(service);
        let mut service = open(dir, settings);
        if let crate::ChannelClaim::Busy { generation, .. } =
            service.claim_channel(0, None).unwrap()
        {
            service.remember_channel_for_test(0, generation);
        }
        let retired = service.item(item_id).unwrap().unwrap();
        assert_eq!(retired.owner, ItemOwner::Retired);
        let again = service
            .commit_durable(&DurableCommand {
                key: "mint-again".into(),
                expected_revisions: vec![(entry.character_id, 3)],
                place_new: vec![place(entry.character_id, 0)],
                moves: Vec::new(),
                retire: Vec::new(),
                narrative: Vec::new(),
                learned: Vec::new(),

                reserved_uses: Vec::new(),
            })
            .unwrap();
        assert_ne!(again.minted_item_ids[0], item_id);
        assert_eq!(
            service.item(item_id).unwrap().unwrap().owner,
            ItemOwner::Retired
        );
        let err = service
            .commit_durable(&DurableCommand {
                key: "reuse".into(),
                expected_revisions: Vec::new(),
                place_new: Vec::new(),
                moves: vec![MoveItem {
                    item_instance_id: item_id,
                    to: LiveDestination::Ground,
                }],
                retire: Vec::new(),
                narrative: Vec::new(),
                learned: Vec::new(),

                reserved_uses: Vec::new(),
            })
            .unwrap_err();
        assert!(matches!(err, PersistError::Conflict { .. }), "{err}");
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn lost_reply_retry_returns_the_committed_result() {
    with_db(|dir, settings| {
        let mut service = open(dir, settings);
        let alice = login("alice");
        let entry = service.create_character(&alice, "Alice").unwrap();
        let command = DurableCommand {
            key: "grant-once".into(),
            expected_revisions: vec![(entry.character_id, 1)],
            place_new: vec![place(entry.character_id, 1)],
            moves: Vec::new(),
            retire: Vec::new(),
            narrative: vec![NarrativeWrite::MarkDialogueHeard {
                character_id: entry.character_id,
                npc_content_id: ContentId::from_raw(20_002),
                beat_id: "intro".into(),
            }],
            learned: vec![LearnedAbilityWrite {
                character_id: entry.character_id,
                ability_content_id: ContentId::from_raw(40_001),
            }],

            reserved_uses: Vec::new(),
        };
        let first = service.commit_durable(&command).unwrap();
        let second = service.commit_durable(&command).unwrap();
        assert_eq!(first, second);
        assert_eq!(
            postgres::count_table(settings, "item_instances").unwrap(),
            1
        );
        assert_eq!(
            postgres::count_table(settings, "character_learned_abilities").unwrap(),
            1
        );
        let mut changed = command.clone();
        changed.place_new[0].location = CharacterItemLocation::Inventory { slot: 2 };
        let err = service.commit_durable(&changed).unwrap_err();
        assert!(matches!(err, PersistError::Integrity { .. }), "{err}");
        assert_eq!(
            postgres::count_table(settings, "item_instances").unwrap(),
            1
        );
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn ownership_is_isolated_and_restore_does_not_erase_items() {
    with_db(|dir, settings| {
        let mut service = open(dir, settings);
        let alice = login("alice");
        let bob = login("bob");
        let alice_entry = service.create_character(&alice, "Alice").unwrap();
        let bob_entry = service.create_character(&bob, "Bobby").unwrap();
        let committed = service
            .commit_durable(&DurableCommand {
                key: "alice-kit".into(),
                expected_revisions: vec![(alice_entry.character_id, 1)],
                place_new: vec![place(alice_entry.character_id, 0)],
                moves: Vec::new(),
                retire: Vec::new(),
                narrative: vec![NarrativeWrite::SetFact {
                    character_id: alice_entry.character_id,
                    fact_key: "fact.road".into(),
                    value: true,
                }],
                learned: vec![LearnedAbilityWrite {
                    character_id: alice_entry.character_id,
                    ability_content_id: ContentId::from_raw(40_001),
                }],

                reserved_uses: Vec::new(),
            })
            .unwrap();
        assert!(
            service
                .load_owned_character(&bob, alice_entry.character_id)
                .unwrap()
                .is_none()
        );
        let err = service
            .commit_durable(&DurableCommand {
                key: "bob-takes".into(),
                expected_revisions: vec![(bob_entry.character_id, 1)],
                place_new: Vec::new(),
                moves: vec![MoveItem {
                    item_instance_id: committed.minted_item_ids[0],
                    to: LiveDestination::Character {
                        character_id: bob_entry.character_id,
                        location: CharacterItemLocation::Inventory { slot: 0 },
                    },
                }],
                retire: Vec::new(),
                narrative: Vec::new(),
                learned: Vec::new(),

                reserved_uses: Vec::new(),
            })
            .unwrap_err();
        assert!(matches!(err, PersistError::Conflict { .. }), "{err}");
        let item = service.item(committed.minted_item_ids[0]).unwrap().unwrap();
        assert_eq!(
            item.owner,
            ItemOwner::Character {
                character_id: alice_entry.character_id,
                location: CharacterItemLocation::Inventory { slot: 0 },
            }
        );
        service
            .save_snapshot(crate::PersistentCharacterSnapshot {
                character_id: alice_entry.character_id,
                persistence_revision: 3,
                restore: RestoreIntent {
                    map_authored: "map.map2".into(),
                    point_id: "gate".into(),
                    checkpoint_id: None,
                },
                instance_exit: None,
                current_health_milli: None,
                health_revision: 0,
                ability_cooldowns: None,
            })
            .unwrap();
        let restored = service
            .load_owned_character(&alice, alice_entry.character_id)
            .unwrap()
            .unwrap();
        assert_eq!(restored.restore.map_authored, "map.map2");
        assert_eq!(restored.persistence_revision, 3);
        assert_eq!(
            service
                .item(committed.minted_item_ids[0])
                .unwrap()
                .unwrap()
                .owner,
            item.owner
        );
        let narrative = service.narrative(alice_entry.character_id).unwrap();
        assert_eq!(narrative.facts.get("fact.road"), Some(&true));
        assert!(narrative.learned_abilities.contains(&40_001));
        assert!(
            service
                .narrative(bob_entry.character_id)
                .unwrap()
                .facts
                .is_empty()
        );
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn representative_command_workload_is_measured_not_a_capacity_claim() {
    with_db(|dir, settings| {
        let mut service = open(dir, settings);
        let alice = login("alice");
        let entry = service.create_character(&alice, "Alice").unwrap();
        let cycles = 30u64;
        let started = Instant::now();
        let mut revision = 1u64;
        let mut seen = BTreeSet::new();
        service.claim_channel(0, None).unwrap();
        for index in 0..cycles {
            let minted = service
                .commit_durable(&DurableCommand {
                    key: format!("work-mint-{index}"),
                    expected_revisions: vec![(entry.character_id, revision)],
                    place_new: vec![place(entry.character_id, 0)],
                    moves: Vec::new(),
                    retire: Vec::new(),
                    narrative: Vec::new(),
                    learned: Vec::new(),

                    reserved_uses: Vec::new(),
                })
                .unwrap();
            revision += 1;
            let item_id = minted.minted_item_ids[0];
            assert!(seen.insert(item_id.raw()));
            service
                .commit_durable(&DurableCommand {
                    key: format!("work-ground-{index}"),
                    expected_revisions: vec![(entry.character_id, revision)],
                    place_new: Vec::new(),
                    moves: vec![MoveItem {
                        item_instance_id: item_id,
                        to: LiveDestination::Ground,
                    }],
                    retire: Vec::new(),
                    narrative: Vec::new(),
                    learned: Vec::new(),

                    reserved_uses: Vec::new(),
                })
                .unwrap();
            revision += 1;
            service
                .commit_durable(&DurableCommand {
                    key: format!("work-retire-{index}"),
                    expected_revisions: Vec::new(),
                    place_new: Vec::new(),
                    moves: Vec::new(),
                    retire: vec![item_id],
                    narrative: Vec::new(),
                    learned: Vec::new(),

                    reserved_uses: Vec::new(),
                })
                .unwrap();
            assert_eq!(
                service.item(item_id).unwrap().unwrap().owner,
                ItemOwner::Retired
            );
        }
        let elapsed = started.elapsed();
        let commands = cycles * 3;
        eprintln!(
            "PURGATORY 12A workload: {commands} commits, {cycles} place/ground/retire cycles, total_ms={}, mean_us={}, debug_or_current_profile, not a production capacity claim",
            elapsed.as_millis(),
            elapsed.as_micros() / u128::from(commands)
        );
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn moving_a_non_equippable_item_into_weapon_is_rejected() {
    with_db(|dir, settings| {
        let mut service = open(dir, settings);
        let alice = login("alice");
        let entry = service.create_character(&alice, "Alice").unwrap();
        let placed = service
            .commit_durable(&DurableCommand {
                key: "stack".into(),
                expected_revisions: vec![(entry.character_id, 1)],
                place_new: vec![place(entry.character_id, 0)],
                moves: Vec::new(),
                retire: Vec::new(),
                narrative: Vec::new(),
                learned: Vec::new(),

                reserved_uses: Vec::new(),
            })
            .unwrap();
        let item_id = placed.minted_item_ids[0];
        let err = service
            .commit_durable(&DurableCommand {
                key: "equip-stack".into(),
                expected_revisions: vec![(entry.character_id, 2)],
                place_new: Vec::new(),
                moves: vec![MoveItem {
                    item_instance_id: item_id,
                    to: LiveDestination::Character {
                        character_id: entry.character_id,
                        location: CharacterItemLocation::Equipped {
                            slot: DurableEquipmentSlot::Weapon,
                        },
                    },
                }],
                retire: Vec::new(),
                narrative: Vec::new(),
                learned: Vec::new(),

                reserved_uses: Vec::new(),
            })
            .unwrap_err();
        assert!(matches!(err, PersistError::ContentRejected { .. }), "{err}");
        assert_eq!(
            service.item(item_id).unwrap().unwrap().owner,
            ItemOwner::Character {
                character_id: entry.character_id,
                location: CharacterItemLocation::Inventory { slot: 0 },
            }
        );
        assert_eq!(
            service
                .load_owned_character(&alice, entry.character_id)
                .unwrap()
                .unwrap()
                .persistence_revision,
            2
        );
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn gameplay_save_at_the_command_revision_keeps_its_restore() {
    with_db(|dir, settings| {
        let mut service = open(dir, settings);
        let alice = login("alice");
        let entry = service.create_character(&alice, "Alice").unwrap();
        service
            .commit_durable(&DurableCommand {
                key: "advance".into(),
                expected_revisions: vec![(entry.character_id, 1)],
                place_new: vec![place(entry.character_id, 0)],
                moves: Vec::new(),
                retire: Vec::new(),
                narrative: Vec::new(),
                learned: Vec::new(),

                reserved_uses: Vec::new(),
            })
            .unwrap();
        // Gameplay loads revision 1, then detach and request_save both emit
        // loaded+1. A durable command consumes that same next revision.
        service
            .save_snapshot(crate::PersistentCharacterSnapshot {
                character_id: entry.character_id,
                persistence_revision: 2,
                restore: RestoreIntent {
                    map_authored: "map.map2".into(),
                    point_id: "gate".into(),
                    checkpoint_id: None,
                },
                instance_exit: None,
                current_health_milli: None,
                health_revision: 0,
                ability_cooldowns: None,
            })
            .unwrap();
        let loaded = service
            .load_owned_character(&alice, entry.character_id)
            .unwrap()
            .unwrap();
        assert_eq!(loaded.persistence_revision, 2);
        assert_eq!(loaded.restore.point_id, "gate");
        service
            .save_snapshot(crate::PersistentCharacterSnapshot {
                character_id: entry.character_id,
                persistence_revision: 1,
                restore: RestoreIntent {
                    map_authored: "map.map1".into(),
                    point_id: "stale".into(),
                    checkpoint_id: None,
                },
                instance_exit: None,
                current_health_milli: None,
                health_revision: 0,
                ability_cooldowns: None,
            })
            .unwrap();
        let loaded = service
            .load_owned_character(&alice, entry.character_id)
            .unwrap()
            .unwrap();
        assert_eq!(loaded.restore.point_id, "gate");
        assert_eq!(loaded.persistence_revision, 2);
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn lost_commit_reply_and_later_rule_change_return_the_stored_result() {
    with_db(|dir, settings| {
        let mut service = open(dir, settings);
        let alice = login("alice");
        let entry = service.create_character(&alice, "Alice").unwrap();
        let command = DurableCommand {
            key: "grant-once".into(),
            expected_revisions: vec![(entry.character_id, 1)],
            place_new: vec![place(entry.character_id, 1)],
            moves: Vec::new(),
            retire: Vec::new(),
            narrative: Vec::new(),
            learned: vec![LearnedAbilityWrite {
                character_id: entry.character_id,
                ability_content_id: ContentId::from_raw(40_001),
            }],

            reserved_uses: Vec::new(),
        };
        service.hide_next_commit_reply_for_test();
        let hidden = service.commit_durable(&command).unwrap();
        assert_eq!(hidden.minted_item_ids.len(), 1);
        assert!(service.item(hidden.minted_item_ids[0]).unwrap().is_some());
        let mut retired = rules();
        retired
            .insert_item(ItemContentRule {
                content_id: ContentId::from_raw(30_011),
                stack_limit: 20,
                equip_slot: None,
                retired: true,
            })
            .unwrap();
        retired
            .insert_ability(ContentId::from_raw(40_001), true)
            .unwrap();
        service.set_durable_content_rules(retired);
        let retry = service.commit_durable(&command).unwrap();
        assert_eq!(hidden, retry);
        let err = service
            .commit_durable(&DurableCommand {
                key: "after-rule-change".into(),
                expected_revisions: vec![(entry.character_id, retry.revisions[0].1)],
                place_new: vec![place(entry.character_id, 2)],
                moves: Vec::new(),
                retire: Vec::new(),
                narrative: Vec::new(),
                learned: Vec::new(),

                reserved_uses: Vec::new(),
            })
            .unwrap_err();
        assert!(matches!(err, PersistError::ContentRejected { .. }), "{err}");
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn retire_and_reward_can_share_a_slot_and_two_items_can_swap() {
    with_db(|dir, settings| {
        let mut service = open(dir, settings);
        let alice = login("alice");
        let entry = service.create_character(&alice, "Alice").unwrap();
        let first = service
            .commit_durable(&DurableCommand {
                key: "two".into(),
                expected_revisions: vec![(entry.character_id, 1)],
                place_new: vec![place(entry.character_id, 0), place(entry.character_id, 1)],
                moves: Vec::new(),
                retire: Vec::new(),
                narrative: Vec::new(),
                learned: Vec::new(),

                reserved_uses: Vec::new(),
            })
            .unwrap();
        let left = first.minted_item_ids[0];
        let right = first.minted_item_ids[1];
        service
            .commit_durable(&DurableCommand {
                key: "swap".into(),
                expected_revisions: vec![(entry.character_id, 2)],
                place_new: Vec::new(),
                moves: vec![
                    MoveItem {
                        item_instance_id: left,
                        to: LiveDestination::Character {
                            character_id: entry.character_id,
                            location: CharacterItemLocation::Inventory { slot: 1 },
                        },
                    },
                    MoveItem {
                        item_instance_id: right,
                        to: LiveDestination::Character {
                            character_id: entry.character_id,
                            location: CharacterItemLocation::Inventory { slot: 0 },
                        },
                    },
                ],
                retire: Vec::new(),
                narrative: Vec::new(),
                learned: Vec::new(),

                reserved_uses: Vec::new(),
            })
            .unwrap();
        assert_eq!(
            service.item(left).unwrap().unwrap().owner,
            ItemOwner::Character {
                character_id: entry.character_id,
                location: CharacterItemLocation::Inventory { slot: 1 },
            }
        );
        assert_eq!(
            service.item(right).unwrap().unwrap().owner,
            ItemOwner::Character {
                character_id: entry.character_id,
                location: CharacterItemLocation::Inventory { slot: 0 },
            }
        );
        let replaced = service
            .commit_durable(&DurableCommand {
                key: "replace-slot".into(),
                expected_revisions: vec![(entry.character_id, 3)],
                place_new: vec![place(entry.character_id, 0)],
                moves: Vec::new(),
                retire: vec![right],
                narrative: Vec::new(),
                learned: Vec::new(),

                reserved_uses: Vec::new(),
            })
            .unwrap();
        assert_eq!(
            service.item(right).unwrap().unwrap().owner,
            ItemOwner::Retired
        );
        assert_eq!(
            service
                .item(replaced.minted_item_ids[0])
                .unwrap()
                .unwrap()
                .owner,
            ItemOwner::Character {
                character_id: entry.character_id,
                location: CharacterItemLocation::Inventory { slot: 0 },
            }
        );
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn distinct_runtime_role_can_commit_and_cannot_create_tables() {
    with_db(|_dir, settings| {
        let roles = postgres::provision_ephemeral_roles(settings).expect("distinct test roles");
        PersistenceService::bootstrap_postgresql(&roles.runtime).expect("migration-role bootstrap");
        let migration = PostgresSettings {
            url: roles.runtime.migration_url.clone().expect("migration url"),
            migration_url: None,
            schema: roles.runtime.schema.clone(),
            deployment_id: roles.runtime.deployment_id.clone(),
        };
        {
            let mut admin = PersistenceService::open_postgresql(&migration).expect("migrator");
            assert!(admin.provision_dev_user(&login("alice")).unwrap());
        }
        let mut service = PersistenceService::open_postgresql(&roles.runtime).unwrap();
        service.set_durable_content_rules(rules());
        let alice = login("alice");
        let denied = service.provision_dev_user(&login("bob")).unwrap_err();
        assert!(
            denied
                .to_string()
                .to_ascii_lowercase()
                .contains("permission denied"),
            "{denied}"
        );
        let entry = service.create_character(&alice, "Alice").unwrap();
        let committed = service
            .commit_durable(&DurableCommand {
                key: "runtime".into(),
                expected_revisions: vec![(entry.character_id, 1)],
                place_new: vec![place(entry.character_id, 0)],
                moves: Vec::new(),
                retire: Vec::new(),
                narrative: vec![NarrativeWrite::SetFact {
                    character_id: entry.character_id,
                    fact_key: "fact.road".into(),
                    value: true,
                }],
                learned: Vec::new(),

                reserved_uses: Vec::new(),
            })
            .unwrap();
        assert_eq!(committed.minted_item_ids.len(), 1);
        assert!(postgres::runtime_cannot_create_table(&roles.runtime).unwrap());
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn fresh_database_admits_only_provisioned_users() {
    with_db(|_dir, settings| {
        PersistenceService::bootstrap_postgresql(settings).unwrap();
        let mut service = PersistenceService::open_postgresql(settings).unwrap();
        let probe = login("dev.probe");
        assert!(!service.user_registered(&probe).unwrap());
        let err = service.provision_dev_user(&probe).unwrap_err();
        assert!(err.to_string().contains("not a player account"), "{err}");
        let created = service.create_character(&probe, "Probe").unwrap_err();
        assert!(
            matches!(
                created,
                PersistError::CreateRejected(crate::error::CreateCharacterRejection::Unregistered)
            ),
            "{created}"
        );
        assert_eq!(postgres::count_table(settings, "dev_users").unwrap(), 0);
        let player = login("dev.player");
        assert!(!service.user_registered(&player).unwrap());
        let rejected = service.create_character(&player, "Player").unwrap_err();
        assert!(
            matches!(
                rejected,
                PersistError::CreateRejected(crate::error::CreateCharacterRejection::Unregistered)
            ),
            "{rejected}"
        );
        assert!(service.provision_dev_user(&player).unwrap());
        assert!(service.create_character(&player, "Player").is_ok());
        assert_eq!(postgres::count_table(settings, "dev_users").unwrap(), 1);
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn later_equal_revision_restore_does_not_replace_the_recorded_one() {
    with_db(|dir, settings| {
        let mut service = open(dir, settings);
        let alice = login("alice");
        let entry = service.create_character(&alice, "Alice").unwrap();
        service
            .commit_durable(&DurableCommand {
                key: "advance".into(),
                expected_revisions: vec![(entry.character_id, 1)],
                place_new: vec![place(entry.character_id, 0)],
                moves: Vec::new(),
                retire: Vec::new(),
                narrative: Vec::new(),
                learned: Vec::new(),

                reserved_uses: Vec::new(),
            })
            .unwrap();
        service
            .save_snapshot(crate::PersistentCharacterSnapshot {
                character_id: entry.character_id,
                persistence_revision: 2,
                restore: RestoreIntent {
                    map_authored: "map.map2".into(),
                    point_id: "gate".into(),
                    checkpoint_id: None,
                },
                instance_exit: None,
                current_health_milli: None,
                health_revision: 0,
                ability_cooldowns: None,
            })
            .unwrap();
        service
            .save_snapshot(crate::PersistentCharacterSnapshot {
                character_id: entry.character_id,
                persistence_revision: 2,
                restore: RestoreIntent {
                    map_authored: "map.map1".into(),
                    point_id: "default".into(),
                    checkpoint_id: None,
                },
                instance_exit: None,
                current_health_milli: None,
                health_revision: 0,
                ability_cooldowns: None,
            })
            .unwrap();
        let loaded = service
            .load_owned_character(&alice, entry.character_id)
            .unwrap()
            .unwrap();
        assert_eq!(loaded.restore.point_id, "gate");
        assert_eq!(loaded.persistence_revision, 2);
        service
            .save_snapshot(crate::PersistentCharacterSnapshot {
                character_id: entry.character_id,
                persistence_revision: 3,
                restore: RestoreIntent {
                    map_authored: "map.map3".into(),
                    point_id: "town".into(),
                    checkpoint_id: None,
                },
                instance_exit: None,
                current_health_milli: None,
                health_revision: 0,
                ability_cooldowns: None,
            })
            .unwrap();
        let loaded = service
            .load_owned_character(&alice, entry.character_id)
            .unwrap()
            .unwrap();
        assert_eq!(loaded.restore.point_id, "town");
        assert_eq!(loaded.persistence_revision, 3);
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn unusable_connection_at_the_commit_reply_stays_unknown_until_retry() {
    with_db(|dir, settings| {
        let mut service = open(dir, settings);
        let alice = login("alice");
        let entry = service.create_character(&alice, "Alice").unwrap();
        let command = DurableCommand {
            key: "once".into(),
            expected_revisions: vec![(entry.character_id, 1)],
            place_new: vec![place(entry.character_id, 0)],
            moves: Vec::new(),
            retire: Vec::new(),
            narrative: Vec::new(),
            learned: Vec::new(),

            reserved_uses: Vec::new(),
        };
        // Scope: COMMIT has already succeeded. The hook then closes that
        // connection before the reply is read. This does not fail during COMMIT.
        // The worker returns this Result on its oneshot and does not decide
        // whether the command was applied.
        service.discard_connection_after_next_commit_for_test();
        let err = service.commit_durable(&command).unwrap_err();
        let text = err.to_string();
        assert!(text.contains("commit outcome unknown"), "{text}");
        assert!(!text.contains("not committed"), "{text}");
        let result = service.commit_durable(&command).unwrap();
        assert_eq!(result.revisions, vec![(entry.character_id, 2)]);
        assert_eq!(result.minted_item_ids.len(), 1);
        let loaded = service
            .load_owned_character(&alice, entry.character_id)
            .unwrap()
            .unwrap();
        assert_eq!(loaded.persistence_revision, 2);
        assert_eq!(
            postgres::count_table(settings, "item_instances").unwrap(),
            1
        );
        assert_eq!(
            postgres::count_table(settings, "durable_commands").unwrap(),
            1
        );
        let repeated = service.commit_durable(&command).unwrap();
        assert_eq!(repeated, result);
        assert_eq!(
            postgres::count_table(settings, "item_instances").unwrap(),
            1
        );
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn same_worker_reconnects_after_a_lost_commit_reply() {
    with_db(|dir, settings| {
        let mut service = open(dir, settings);
        let alice = login("alice");
        let entry = service.create_character(&alice, "Alice").unwrap();
        let command = DurableCommand {
            key: "same-worker".into(),
            expected_revisions: vec![(entry.character_id, 1)],
            place_new: vec![place(entry.character_id, 0)],
            moves: Vec::new(),
            retire: Vec::new(),
            narrative: Vec::new(),
            learned: Vec::new(),

            reserved_uses: Vec::new(),
        };
        service.discard_connection_after_next_commit_for_test();
        let lost = service.commit_durable(&command).unwrap_err();
        let lost_text = lost.to_string();
        assert!(lost_text.contains("commit outcome unknown"), "{lost_text}");
        assert!(!lost_text.contains("not committed"), "{lost_text}");
        service.fail_next_reconnects_for_test(1);
        let blocked = service.commit_durable(&command).unwrap_err();
        let blocked_text = blocked.to_string();
        assert!(
            blocked_text.contains("commit outcome unknown"),
            "a committed command was rejected as a definite failure: {blocked_text}"
        );
        assert!(
            !matches!(blocked, PersistError::Conflict { .. }),
            "{blocked_text}"
        );
        let result = service
            .commit_durable(&command)
            .expect("the same worker must reconnect and return the committed result");
        assert_eq!(result.revisions, vec![(entry.character_id, 2)]);
        assert_eq!(result.minted_item_ids.len(), 1);
        assert_eq!(
            postgres::count_table(settings, "item_instances").unwrap(),
            1
        );
        assert_eq!(
            postgres::count_table(settings, "durable_commands").unwrap(),
            1
        );
        let repeated = service.commit_durable(&command).unwrap();
        assert_eq!(repeated, result);
        let bogus = LeaseAuthority {
            login: login("alice"),
            character_id: entry.character_id,
            generation: 99,
        };
        let leased = service
            .commit_durable_leased(&command, Some(&bogus))
            .expect("a stored command is not re-rejected by a later lease");
        assert_eq!(leased, result);
        let mut changed = command.clone();
        changed.place_new[0].location = CharacterItemLocation::Inventory { slot: 4 };
        let mismatch = service.commit_durable(&changed).unwrap_err();
        assert!(
            mismatch
                .to_string()
                .contains("reused for a different command"),
            "{mismatch}"
        );
        assert_eq!(
            postgres::count_table(settings, "item_instances").unwrap(),
            1
        );
    });
}

fn granted(admission: SessionAdmission) -> (LeaseAuthority, crate::OwnedRestore) {
    match admission {
        SessionAdmission::Granted {
            authority: Some(authority),
            restore,
        } => (authority, *restore),
        other => panic!("expected a granted lease, got {other:?}"),
    }
}

fn mint(id: CharacterId, revision: u64, key: &str) -> DurableCommand {
    DurableCommand {
        key: key.into(),
        expected_revisions: vec![(id, revision)],
        place_new: vec![place(id, 0)],
        moves: Vec::new(),
        retire: Vec::new(),
        narrative: Vec::new(),
        learned: Vec::new(),
        reserved_uses: Vec::new(),
    }
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn one_user_has_one_live_character_across_connections() {
    with_db(|dir, settings| {
        let mut holder = open(dir, settings);
        let mut other = open(dir, settings);
        let alice = login("alice");
        let bob = login("bob");
        let alpha = holder.create_character(&alice, "Alpha").unwrap();
        let beta = holder.create_character(&alice, "Beta").unwrap();
        let outsider = holder.create_character(&bob, "Other").unwrap();
        let started = Instant::now();
        let (alpha_lease, _) = granted(holder.admit(&alice, alpha.character_id).unwrap());
        eprintln!("12B_LIFECYCLE admit_us={}", started.elapsed().as_micros());
        assert!(matches!(
            other.admit(&alice, beta.character_id).unwrap(),
            SessionAdmission::Held
        ));
        assert!(matches!(
            other.admit(&alice, alpha.character_id).unwrap(),
            SessionAdmission::Held
        ));
        let (bob_lease, _) = granted(other.admit(&bob, outsider.character_id).unwrap());
        assert_ne!(alpha_lease.login, bob_lease.login);
        holder.release_lease(&alpha_lease).unwrap();
        let (beta_lease, _) = granted(other.admit(&alice, beta.character_id).unwrap());
        assert_eq!(beta_lease.character_id, beta.character_id);
        assert!(beta_lease.generation > alpha_lease.generation);
        let crashed_holder = other
            .server_process_id()
            .expect("postgres process id")
            .to_string();
        other.expire_lease_for_test(&alice).unwrap();
        assert!(matches!(
            holder.admit(&alice, alpha.character_id).unwrap(),
            SessionAdmission::Unresolved(_)
        ));
        // Recover the unresolved beta row first; expiry alone cannot free the login.
        holder.set_crash_recovery_token_for_test("test-recovery-token");
        let (recovery, _) = holder
            .begin_crash_recovery(&crate::CrashRecoveryRequest {
                login: alice.clone(),
                character_id: beta.character_id,
                expected_holder_process_id: crashed_holder,
                recovery_token: "test-recovery-token".into(),
            })
            .unwrap();
        holder.finish_crash_recovery_settlement(&recovery).unwrap();
        let (after_recovery, _) = granted(holder.admit(&alice, alpha.character_id).unwrap());
        assert_eq!(after_recovery.character_id, alpha.character_id);
        assert!(after_recovery.generation > beta_lease.generation);
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn stale_generation_cannot_renew_release_commit_or_save() {
    with_db(|dir, settings| {
        let mut holder = open(dir, settings);
        let mut rival = open(dir, settings);
        let alice = login("alice");
        let entry = holder.create_character(&alice, "Alpha").unwrap();
        let (lease, restore) = granted(holder.admit(&alice, entry.character_id).unwrap());
        let (next, _) = holder.supersede(&lease).unwrap();
        assert!(matches!(
            rival.renew_lease(&lease),
            Err(PersistError::LeaseLost)
        ));
        assert!(matches!(
            rival.release_lease(&lease),
            Err(PersistError::LeaseLost)
        ));
        let err = holder
            .commit_durable_leased(&mint(entry.character_id, 1, "stale"), Some(&lease))
            .unwrap_err();
        assert!(matches!(err, PersistError::LeaseLost), "{err}");
        assert_eq!(
            postgres::count_table(settings, "item_instances").unwrap(),
            0
        );
        let mut snapshot = PersistentCharacterSnapshot::from_character(&restore.character);
        snapshot.persistence_revision = restore.character.persistence_revision + 1;
        snapshot.restore.point_id = "moved".into();
        assert!(matches!(
            holder.save_snapshot_leased(snapshot, Some(&lease)),
            Err(PersistError::LeaseLost)
        ));
        let committed = holder
            .commit_durable_leased(&mint(entry.character_id, 1, "fresh"), Some(&next))
            .unwrap();
        assert_eq!(committed.revisions, vec![(entry.character_id, 2)]);
        let retry = rival
            .commit_durable_leased(&mint(entry.character_id, 1, "fresh"), Some(&lease))
            .unwrap();
        assert_eq!(retry, committed);
        assert_eq!(
            postgres::count_table(settings, "item_instances").unwrap(),
            1
        );
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn superseded_generation_rejects_a_command_that_was_waiting_on_the_lock() {
    with_db(|dir, settings| {
        let mut holder = open(dir, settings);
        let alice = login("alice");
        let entry = holder.create_character(&alice, "Alpha").unwrap();
        let (lease, _) = granted(holder.admit(&alice, entry.character_id).unwrap());
        let (entered_tx, entered_rx) = std::sync::mpsc::sync_channel(1);
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        holder.set_lease_barrier(LeaseBarrier {
            entered: entered_tx,
            release: release_rx,
        });
        let old = lease.clone();
        let character_id = entry.character_id;
        let current = lease;
        let locking =
            std::thread::spawn(move || holder.supersede(&current).map(|(next, _)| (holder, next)));
        entered_rx.recv().expect("supersede reached the lease lock");
        let waiter_dir = dir.to_path_buf();
        let waiter_settings = settings.clone();
        let waiting = std::thread::spawn(move || {
            let mut service = open(&waiter_dir, &waiter_settings);
            service.commit_durable_leased(&mint(character_id, 1, "queued"), Some(&old))
        });
        let mut observer = open(dir, settings);
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        while observer.sessions_waiting_on_a_lock().unwrap() == 0 {
            assert!(
                Instant::now() < deadline,
                "queued command did not wait on the lease"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        release_tx.send(()).unwrap();
        let (mut holder, next) = locking.join().unwrap().unwrap();
        let err = waiting.join().unwrap().unwrap_err();
        assert!(matches!(err, PersistError::LeaseLost), "{err}");
        assert_eq!(
            postgres::count_table(settings, "item_instances").unwrap(),
            0
        );
        holder
            .commit_durable_leased(&mint(character_id, 1, "after"), Some(&next))
            .unwrap();
        assert_eq!(
            postgres::count_table(settings, "item_instances").unwrap(),
            1
        );
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn admit_restores_owned_items_facts_and_grants_without_runtime_ids() {
    with_db(|dir, settings| {
        let mut service = open(dir, settings);
        let alice = login("alice");
        let missing = CharacterId::from_raw(99);
        assert!(matches!(
            service.admit(&alice, missing).unwrap(),
            SessionAdmission::NotOwned
        ));
        let entry = service.create_character(&alice, "Alpha").unwrap();
        let id = entry.character_id;
        service
            .commit_durable(&DurableCommand {
                key: "bundle".into(),
                expected_revisions: vec![(id, 1)],
                place_new: vec![place(id, 0)],
                moves: Vec::new(),
                retire: Vec::new(),
                narrative: vec![
                    NarrativeWrite::SetFact {
                        character_id: id,
                        fact_key: "met.inn".into(),
                        value: true,
                    },
                    NarrativeWrite::MarkNpcMet {
                        character_id: id,
                        npc_authored: "npc.inn".into(),
                    },
                    NarrativeWrite::MarkDialogueHeard {
                        character_id: id,
                        npc_content_id: ContentId::from_raw(20_001),
                        beat_id: "intro".into(),
                    },
                ],
                learned: vec![LearnedAbilityWrite {
                    character_id: id,
                    ability_content_id: ContentId::from_raw(40_001),
                }],

                reserved_uses: Vec::new(),
            })
            .unwrap();
        let (lease, restore) = granted(service.admit(&alice, id).unwrap());
        assert_eq!(restore.character.character_id, id);
        assert_eq!(restore.character.persistence_revision, 2);
        assert_eq!(restore.items.len(), 1);
        assert!(restore.items[0].item_instance_id.raw() != 0);
        assert!(
            restore
                .narrative
                .facts
                .get("met.inn")
                .copied()
                .unwrap_or(false)
        );
        assert!(restore.narrative.npcs_met.contains("npc.inn"));
        assert!(
            restore
                .narrative
                .dialogue_heard
                .contains(&(20_001, "intro".into()))
        );
        assert!(restore.narrative.learned_abilities.contains(&40_001));
        let mut snapshot = PersistentCharacterSnapshot::from_character(&restore.character);
        snapshot.restore.point_id = "after-command".into();
        service
            .save_snapshot_leased(snapshot.clone(), Some(&lease))
            .unwrap();
        stale_snapshot(&mut service, &lease, &restore, 2, "older");
        let loaded = service.load_owned_character(&alice, id).unwrap().unwrap();
        assert_eq!(loaded.restore.point_id, "after-command");
        assert!(matches!(
            service.admit(&login("bob"), id).unwrap(),
            SessionAdmission::NotOwned
        ));
        service.release_lease(&lease).unwrap();
        let (_, again) = granted(service.admit(&alice, id).unwrap());
        assert_eq!(again.character.restore.point_id, "after-command");
        assert_eq!(again.items.len(), 1);
        let _ = snapshot;
    });
}

fn stale_snapshot(
    service: &mut PersistenceService,
    lease: &LeaseAuthority,
    restore: &crate::OwnedRestore,
    revision: u64,
    point: &str,
) {
    let mut stale = PersistentCharacterSnapshot::from_character(&restore.character);
    stale.persistence_revision = revision;
    stale.restore.point_id = point.into();
    service.save_snapshot_leased(stale, Some(lease)).unwrap();
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn clock_timestamp_moves_while_now_stays_at_transaction_start() {
    with_db(|dir, settings| {
        let mut service = open(dir, settings);
        let (now_fixed, clock_moved) = service.clock_moved_inside_one_statement().unwrap();
        assert!(now_fixed, "now() must stay at transaction start");
        assert!(
            clock_moved,
            "clock_timestamp() must move during the statement"
        );
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn renewal_extends_a_live_lease_and_a_stale_one_cannot() {
    with_db(|dir, settings| {
        let mut service = open(dir, settings);
        let alice = login("alice");
        let entry = service.create_character(&alice, "Alpha").unwrap();
        let (lease, _) = granted(service.admit(&alice, entry.character_id).unwrap());
        service.renew_lease(&lease).unwrap();
        assert!(matches!(
            open(dir, settings)
                .admit(&alice, entry.character_id)
                .unwrap(),
            SessionAdmission::Held
        ));
        service.expire_lease_for_test(&alice).unwrap();
        assert!(matches!(
            service.renew_lease(&lease),
            Err(PersistError::LeaseLost)
        ));
    });
}

fn drop_item(
    service: &mut PersistenceService,
    id: CharacterId,
    item: ItemInstanceId,
    revision: u64,
) {
    service
        .commit_durable(&DurableCommand {
            key: format!("ground-{revision}"),
            expected_revisions: vec![(id, revision)],
            place_new: Vec::new(),
            moves: vec![MoveItem {
                item_instance_id: item,
                to: LiveDestination::Ground,
            }],
            retire: Vec::new(),
            narrative: Vec::new(),
            learned: Vec::new(),

            reserved_uses: Vec::new(),
        })
        .unwrap();
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn ground_retirement_is_scoped_idempotent_and_does_not_reuse_ids() {
    with_db(|dir, settings| {
        let mut channel_a = open(dir, settings);
        let mut channel_b = open(dir, settings);
        let alice = login("alice");
        let entry = channel_a.create_character(&alice, "Alpha").unwrap();
        let id = entry.character_id;
        let ChannelClaim::Claimed {
            generation: gen_a, ..
        } = channel_a.claim_channel(1, None).unwrap()
        else {
            panic!("channel 1 should be claimed");
        };
        let ChannelClaim::Claimed {
            generation: gen_b, ..
        } = channel_b.claim_channel(2, None).unwrap()
        else {
            panic!("channel 2 should be claimed");
        };
        let first = channel_a
            .commit_durable(&mint(id, 1, "a1"))
            .unwrap()
            .minted_item_ids[0];
        drop_item(&mut channel_a, id, first, 2);
        let second = channel_a
            .commit_durable(&mint(id, 3, "a2"))
            .unwrap()
            .minted_item_ids[0];
        drop_item(&mut channel_a, id, second, 4);
        let kept = channel_b
            .commit_durable(&mint(id, 5, "b1"))
            .unwrap()
            .minted_item_ids[0];
        drop_item(&mut channel_b, id, kept, 6);
        assert_eq!(
            channel_a.item(first).unwrap().unwrap().owner,
            ItemOwner::Ground
        );
        channel_a.expire_channel_for_test(1).unwrap();
        let ChannelClaim::Claimed {
            generation: gen_next,
            retired_ground,
            ..
        } = channel_a.claim_channel(1, Some(1)).unwrap()
        else {
            panic!("expired channel should be claimable");
        };
        assert!(gen_next > gen_a);
        assert_eq!(retired_ground, 1);
        let rest = channel_a.sweep_channel(1, gen_next, None).unwrap();
        assert_eq!(rest, 1);
        assert_eq!(channel_a.sweep_channel(1, gen_next, None).unwrap(), 0);
        assert_eq!(
            channel_a.item(first).unwrap().unwrap().owner,
            ItemOwner::Retired
        );
        assert_eq!(
            channel_a.item(second).unwrap().unwrap().owner,
            ItemOwner::Retired
        );
        assert_eq!(
            channel_b.item(kept).unwrap().unwrap().owner,
            ItemOwner::Ground
        );
        assert!(matches!(
            channel_a.sweep_channel(1, gen_a, None),
            Err(PersistError::Conflict { .. })
        ));
        channel_a.remember_channel_for_test(1, gen_a);
        let stale = channel_a.commit_durable(&DurableCommand {
            key: "stale-write".into(),
            expected_revisions: vec![(id, 7)],
            place_new: Vec::new(),
            moves: vec![MoveItem {
                item_instance_id: kept,
                to: LiveDestination::Ground,
            }],
            retire: Vec::new(),
            narrative: Vec::new(),
            learned: Vec::new(),

            reserved_uses: Vec::new(),
        });
        assert!(
            matches!(stale, Err(PersistError::Conflict { .. })),
            "{stale:?}"
        );
        assert_eq!(
            channel_b.item(kept).unwrap().unwrap().owner,
            ItemOwner::Ground
        );
        let _ = gen_b;
        let fresh = channel_b
            .commit_durable(&mint(id, 7, "fresh-id"))
            .unwrap()
            .minted_item_ids[0];
        assert_ne!(fresh, first);
        assert_ne!(fresh, second);
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn clean_channel_release_keeps_generation_monotonic_and_retires_stamped_ground() {
    with_db(|dir, settings| {
        let mut holder = open(dir, settings);
        let alice = login("alice");
        let id = holder
            .create_character(&alice, "Alpha")
            .unwrap()
            .character_id;
        let ChannelClaim::Claimed {
            generation: first, ..
        } = holder.claim_channel(0, None).unwrap()
        else {
            panic!("channel 0 should be claimed");
        };
        let item = holder
            .commit_durable(&mint(id, 1, "stamped"))
            .unwrap()
            .minted_item_ids[0];
        drop_item(&mut holder, id, item, 2);
        holder.release_channel(0, first).unwrap();
        assert!(matches!(
            holder.renew_channel(0, first),
            Err(PersistError::LeaseLost)
        ));
        assert!(matches!(
            holder.release_channel(0, first),
            Err(PersistError::LeaseLost)
        ));
        drop(holder);

        let mut restarted = open(dir, settings);
        let ChannelClaim::Claimed {
            generation: second,
            retired_ground,
            ..
        } = restarted.claim_channel(0, None).unwrap()
        else {
            panic!("restart after clean release should claim");
        };
        assert!(
            second > first,
            "generation reused after clean release: {first} then {second}"
        );
        assert!(retired_ground >= 1);
        assert_eq!(
            restarted.item(item).unwrap().unwrap().owner,
            ItemOwner::Retired
        );
        let mut stale = open(dir, settings);
        assert!(matches!(
            stale.renew_channel(0, first),
            Err(PersistError::LeaseLost)
        ));
        assert!(matches!(
            stale.release_channel(0, first),
            Err(PersistError::LeaseLost)
        ));

        drop(restarted);
        let mut crashed = open(dir, settings);
        assert!(matches!(
            crashed.claim_channel(0, None).unwrap(),
            ChannelClaim::Busy { generation, .. } if generation == second
        ));
        crashed.expire_channel_for_test(0).unwrap();
        let ChannelClaim::Claimed {
            generation: third, ..
        } = crashed.claim_channel(0, None).unwrap()
        else {
            panic!("expired channel should be claimable");
        };
        assert!(third > second);
        assert!(matches!(
            crashed.renew_channel(0, second),
            Err(PersistError::LeaseLost)
        ));
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn unscoped_ground_is_retired_before_admission_while_another_channel_is_live() {
    with_db(|dir, settings| {
        let mut live_a = open(dir, settings);
        let mut live_b = open(dir, settings);
        let mut starter = open(dir, settings);
        let alice = login("alice");
        let id = live_a
            .create_character(&alice, "Alpha")
            .unwrap()
            .character_id;
        let ChannelClaim::Claimed {
            generation: gen_a, ..
        } = live_a.claim_channel(1, None).unwrap()
        else {
            panic!("channel 1 should be claimed");
        };
        let ChannelClaim::Claimed {
            generation: gen_b, ..
        } = live_b.claim_channel(2, None).unwrap()
        else {
            panic!("channel 2 should be claimed");
        };
        let kept_b = live_b
            .commit_durable(&mint(id, 1, "kept-b"))
            .unwrap()
            .minted_item_ids[0];
        drop_item(&mut live_b, id, kept_b, 2);
        let kept_a = live_a
            .commit_durable(&mint(id, 3, "kept-a"))
            .unwrap()
            .minted_item_ids[0];
        drop_item(&mut live_a, id, kept_a, 4);
        let old = live_a
            .commit_durable(&mint(id, 5, "unscoped"))
            .unwrap()
            .minted_item_ids[0];
        drop_item(&mut live_a, id, old, 6);
        live_a.unstamp_ground_for_test(old).unwrap();
        assert_eq!(live_a.item(old).unwrap().unwrap().owner, ItemOwner::Ground);

        let ChannelClaim::Claimed { retired_ground, .. } = starter.claim_channel(0, None).unwrap()
        else {
            panic!("startup claim should proceed while other channels are live");
        };
        assert!(
            retired_ground >= 1,
            "unscoped ground was not retired before admission"
        );
        assert_eq!(
            starter.item(old).unwrap().unwrap().owner,
            ItemOwner::Retired
        );
        assert_eq!(
            live_a.item(kept_a).unwrap().unwrap().owner,
            ItemOwner::Ground
        );
        assert_eq!(
            live_b.item(kept_b).unwrap().unwrap().owner,
            ItemOwner::Ground
        );
        assert!(matches!(
            starter.admit(&alice, id).unwrap(),
            SessionAdmission::Granted { .. }
        ));
        assert_eq!(
            starter.item(old).unwrap().unwrap().owner,
            ItemOwner::Retired
        );
        assert_eq!(
            live_b.item(kept_b).unwrap().unwrap().owner,
            ItemOwner::Ground
        );
        live_a.renew_channel(1, gen_a).unwrap();
        live_b.renew_channel(2, gen_b).unwrap();
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn process_exit_leaves_a_committed_lease_until_expiry() {
    if std::env::var("P12B_CRASH_CHILD").ok().as_deref() == Some("1") {
        crash_child_admits_and_aborts();
        return;
    }
    with_db(|dir, settings| {
        let mut service = open(dir, settings);
        let alice = login("alice");
        let entry = service.create_character(&alice, "Alpha").unwrap();
        drop(service);
        let ready = dir.join("crash-ready");
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "postgres_tests::process_exit_leaves_a_committed_lease_until_expiry",
                "--exact",
                "--ignored",
                "--test-threads=1",
            ])
            .env("P12B_CRASH_CHILD", "1")
            .env(
                "PURGATORY_TEST_DATABASE_URL",
                std::env::var("PURGATORY_TEST_DATABASE_URL").unwrap(),
            )
            .env("P12B_SCHEMA", &settings.schema)
            .env("P12B_DIR", dir)
            .env("P12B_CHARACTER", entry.character_id.raw().to_string())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + std::time::Duration::from_secs(30);
        while !ready.exists() {
            if let Some(status) = child.try_wait().unwrap() {
                panic!("child exited before admit: {status}");
            }
            assert!(Instant::now() < deadline, "child did not admit");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let status = child.wait().unwrap();
        assert!(
            !status.success(),
            "child must abort after the commit; status {status}. This proves a committed lease survives process death. It does not prove durability across hardware power loss."
        );
        let mut survivor = open(dir, settings);
        assert!(matches!(
            survivor.admit(&alice, entry.character_id).unwrap(),
            SessionAdmission::Held
        ));
        let unresolved = survivor.list_unresolved_leases().unwrap();
        assert_eq!(unresolved.len(), 1);
        let holder = unresolved[0].holder_process_id.clone();
        survivor.expire_lease_for_test(&alice).unwrap();
        assert!(matches!(
            survivor.admit(&alice, entry.character_id).unwrap(),
            SessionAdmission::Unresolved(_)
        ));
        survivor.set_crash_recovery_token_for_test("test-recovery-token");
        let (recovery, _) = survivor
            .begin_crash_recovery(&crate::CrashRecoveryRequest {
                login: alice.clone(),
                character_id: entry.character_id,
                expected_holder_process_id: holder,
                recovery_token: "test-recovery-token".into(),
            })
            .unwrap();
        survivor
            .finish_crash_recovery_settlement(&recovery)
            .unwrap();
        let (lease, _) = granted(survivor.admit(&alice, entry.character_id).unwrap());
        assert!(lease.generation > 1);
    });
}

fn crash_child_admits_and_aborts() {
    let settings = PostgresSettings::for_tests(
        std::env::var("PURGATORY_TEST_DATABASE_URL").unwrap(),
        std::env::var("P12B_SCHEMA").unwrap(),
    )
    .unwrap();
    let dir = PathBuf::from(std::env::var("P12B_DIR").unwrap());
    let character =
        CharacterId::from_raw(std::env::var("P12B_CHARACTER").unwrap().parse().unwrap());
    let mut service = open(&dir, &settings);
    let _ = granted(
        service
            .admit(&login("alice"), character)
            .expect("child admit"),
    );
    std::fs::write(dir.join("crash-ready"), b"ready").unwrap();
    std::process::abort();
}

/// ADR-0087 (accepted): claiming a channel after the prior generation expired
/// settles that channel's expired live orphans exactly once, fenced by generation.
#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn channel_claim_auto_settles_expired_orphans_once() {
    with_db(|dir, settings| {
        let mut crashed = open(dir, settings);
        let ChannelClaim::Claimed { .. } = crashed.claim_channel(2, None).unwrap() else {
            panic!("channel 2 should be claimed");
        };
        let alice = login("alice");
        let entry = crashed.create_character(&alice, "Orphan").unwrap();
        let (lease, _) = granted(crashed.admit(&alice, entry.character_id).unwrap());
        let prior_generation = lease.generation;
        assert_eq!(
            crashed.live_holder(&alice).unwrap().unwrap().holder_channel,
            Some(2)
        );
        // Crash fence: drop the process without releasing the character lease,
        // then expire both the character lease and the channel generation.
        drop(crashed);
        let mut survivor = open(dir, settings);
        survivor.expire_lease_for_test(&alice).unwrap();
        survivor.expire_channel_for_test(2).unwrap();
        assert!(matches!(
            survivor.admit(&alice, entry.character_id).unwrap(),
            SessionAdmission::Unresolved(_)
        ));
        assert_eq!(survivor.list_unresolved_leases().unwrap().len(), 1);

        let ChannelClaim::Claimed { .. } = survivor.claim_channel(2, None).unwrap() else {
            panic!("restarted channel 2 should claim after expiry");
        };
        assert!(
            survivor.list_unresolved_leases().unwrap().is_empty(),
            "auto-settle must clear expired live orphans for the claimed channel"
        );
        let (after, _) = granted(survivor.admit(&alice, entry.character_id).unwrap());
        assert_eq!(
            after.generation,
            prior_generation + 2,
            "settle uses prior+1; next live admit is prior+2"
        );

        // Idempotent without a clean release first: expire channel and reclaim
        // while the character is still live under `after`.
        survivor.expire_channel_for_test(2).unwrap();
        let ChannelClaim::Claimed { .. } = survivor.claim_channel(2, None).unwrap() else {
            panic!("second claim should succeed");
        };
        let unresolved = survivor.list_unresolved_leases().unwrap();
        assert!(
            unresolved.iter().all(|row| !row.expired),
            "second claim must not leave expired orphans: {unresolved:?}"
        );
        assert_eq!(
            unresolved.len(),
            1,
            "live holder remains listed; must not be settled again"
        );
        // Still held by survivor under `after`; no second settlement side effect.
        assert!(matches!(
            survivor.admit(&alice, entry.character_id).unwrap(),
            SessionAdmission::Held
        ));
        assert_eq!(
            survivor
                .list_unresolved_leases()
                .unwrap()
                .iter()
                .find(|row| row.character_id == entry.character_id)
                .map(|row| row.generation),
            Some(after.generation),
            "generation must stay prior+2 across the idempotent reclaim"
        );

        // Foreign expired orphan left after a first settle must not be settled
        // a second time: plant one under a dead holder, reclaim, then reclaim
        // again — generation advances once only.
        let bob = login("bob");
        let bob_entry = survivor.create_character(&bob, "SecondOrphan").unwrap();
        let (bob_lease, _) = granted(survivor.admit(&bob, bob_entry.character_id).unwrap());
        let bob_prior = bob_lease.generation;
        drop(survivor);
        let mut planter = open(dir, settings);
        planter.expire_lease_for_test(&bob).unwrap();
        planter.expire_channel_for_test(2).unwrap();
        let ChannelClaim::Claimed { .. } = planter.claim_channel(2, None).unwrap() else {
            panic!("claim settles bob once");
        };
        assert!(
            planter
                .list_unresolved_leases()
                .unwrap()
                .iter()
                .all(|row| row.character_id != bob_entry.character_id),
            "bob must be settled on first reclaim"
        );
        let (bob_after, _) = granted(planter.admit(&bob, bob_entry.character_id).unwrap());
        assert_eq!(bob_after.generation, bob_prior + 2);
        planter.expire_channel_for_test(2).unwrap();
        // Keep bob live (no clean release); second claim must not touch bob.
        let ChannelClaim::Claimed { .. } = planter.claim_channel(2, None).unwrap() else {
            panic!("second reclaim");
        };
        assert!(matches!(
            planter.admit(&bob, bob_entry.character_id).unwrap(),
            SessionAdmission::Held
        ));
        assert_eq!(
            planter
                .list_unresolved_leases()
                .unwrap()
                .iter()
                .find(|row| row.character_id == bob_entry.character_id)
                .map(|row| row.generation),
            Some(bob_after.generation),
            "foreign settled orphan must refuse a second settle (gen unchanged)"
        );
    });
}

/// ADR-0087: concurrent claims on an expired channel — one Claimed, one Busy,
/// orphan settled once, character generation advances by exactly +2.
#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn concurrent_channel_claims_settle_orphan_once() {
    with_db(|dir, settings| {
        let mut crashed = open(dir, settings);
        let ChannelClaim::Claimed {
            generation: first_channel_gen,
            ..
        } = crashed.claim_channel(2, None).unwrap()
        else {
            panic!("channel 2 should be claimed");
        };
        let alice = login("alice");
        let entry = crashed.create_character(&alice, "Race").unwrap();
        let (lease, _) = granted(crashed.admit(&alice, entry.character_id).unwrap());
        let prior_generation = lease.generation;
        drop(crashed);
        let mut preparer = open(dir, settings);
        preparer.expire_lease_for_test(&alice).unwrap();
        preparer.expire_channel_for_test(2).unwrap();
        drop(preparer);

        let settings_a = settings.clone();
        let settings_b = settings.clone();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let barrier_a = std::sync::Arc::clone(&barrier);
        let barrier_b = std::sync::Arc::clone(&barrier);
        let handle_a = std::thread::spawn(move || {
            let mut a = PersistenceService::open_postgresql(&settings_a).unwrap();
            a.set_durable_content_rules(rules());
            barrier_a.wait();
            a.claim_channel(2, None)
        });
        let handle_b = std::thread::spawn(move || {
            let mut b = PersistenceService::open_postgresql(&settings_b).unwrap();
            b.set_durable_content_rules(rules());
            barrier_b.wait();
            b.claim_channel(2, None)
        });
        let claim_a = handle_a.join().expect("thread a").expect("claim a");
        let claim_b = handle_b.join().expect("thread b").expect("claim b");
        let claimed = matches!(claim_a, ChannelClaim::Claimed { .. }) as u8
            + matches!(claim_b, ChannelClaim::Claimed { .. }) as u8;
        let busy = matches!(claim_a, ChannelClaim::Busy { .. }) as u8
            + matches!(claim_b, ChannelClaim::Busy { .. }) as u8;
        assert_eq!(claimed, 1, "exactly one Claimed: {claim_a:?} / {claim_b:?}");
        assert_eq!(busy, 1, "exactly one Busy: {claim_a:?} / {claim_b:?}");
        let channel_gen = match (&claim_a, &claim_b) {
            (ChannelClaim::Claimed { generation, .. }, _)
            | (_, ChannelClaim::Claimed { generation, .. }) => *generation,
            _ => panic!("expected a Claimed result"),
        };
        assert_eq!(
            channel_gen,
            first_channel_gen + 1,
            "channel generation advances once"
        );

        let mut winner = open(dir, settings);
        assert!(
            winner.list_unresolved_leases().unwrap().is_empty(),
            "orphan settled exactly once across the race"
        );
        let (after, _) = granted(winner.admit(&alice, entry.character_id).unwrap());
        assert_eq!(after.generation, prior_generation + 2);
    });
}

/// ADR-0087: after auto-settlement the crashed holder's leased ops are LeaseLost
/// with no item writes. Keep the crashed store alive while probing.
#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn auto_settle_makes_crashed_holder_ops_lease_lost() {
    with_db(|dir, settings| {
        let mut crashed = open(dir, settings);
        let ChannelClaim::Claimed { .. } = crashed.claim_channel(2, None).unwrap() else {
            panic!("channel 2 should be claimed");
        };
        let alice = login("alice");
        let entry = crashed.create_character(&alice, "Fence").unwrap();
        let (lease, restore) = granted(crashed.admit(&alice, entry.character_id).unwrap());
        let items_before = postgres::count_table(settings, "item_instances").unwrap();
        let seeded = crashed
            .commit_durable_leased(
                &DurableCommand {
                    key: "seed-fence".into(),
                    expected_revisions: vec![(
                        entry.character_id,
                        restore.character.persistence_revision,
                    )],
                    place_new: vec![place(entry.character_id, 0)],
                    moves: Vec::new(),
                    retire: Vec::new(),
                    narrative: Vec::new(),
                    learned: Vec::new(),
                    reserved_uses: Vec::new(),
                },
                Some(&lease),
            )
            .unwrap();
        assert_eq!(seeded.minted_item_ids.len(), 1);
        let items_seeded = postgres::count_table(settings, "item_instances").unwrap();
        assert_eq!(items_seeded, items_before + 1);

        let mut survivor = open(dir, settings);
        survivor.expire_lease_for_test(&alice).unwrap();
        survivor.expire_channel_for_test(2).unwrap();
        let ChannelClaim::Claimed { .. } = survivor.claim_channel(2, None).unwrap() else {
            panic!("survivor claim");
        };
        assert!(survivor.list_unresolved_leases().unwrap().is_empty());

        assert!(matches!(
            crashed.renew_lease(&lease),
            Err(PersistError::LeaseLost)
        ));
        assert!(matches!(
            crashed.save_snapshot_leased(
                PersistentCharacterSnapshot {
                    character_id: entry.character_id,
                    persistence_revision: restore.character.persistence_revision + 1,
                    restore: restore.character.restore.clone(),
                    instance_exit: None,
                    current_health_milli: None,
                    health_revision: 0,
                    ability_cooldowns: None,
                },
                Some(&lease),
            ),
            Err(PersistError::LeaseLost)
        ));
        assert!(matches!(
            crashed.commit_durable_leased(
                &DurableCommand {
                    key: "after-settle".into(),
                    expected_revisions: vec![(
                        entry.character_id,
                        restore.character.persistence_revision + 1
                    )],
                    place_new: vec![place(entry.character_id, 1)],
                    moves: Vec::new(),
                    retire: Vec::new(),
                    narrative: Vec::new(),
                    learned: Vec::new(),
                    reserved_uses: Vec::new(),
                },
                Some(&lease),
            ),
            Err(PersistError::LeaseLost)
        ));
        assert!(matches!(
            crashed.release_lease(&lease),
            Err(PersistError::LeaseLost)
        ));
        assert!(matches!(
            crashed.reclaim_outage_lease(&lease),
            Err(PersistError::LeaseLost)
        ));
        assert_eq!(
            postgres::count_table(settings, "item_instances").unwrap(),
            items_seeded,
            "stale holder writes must not mint items after auto-settle"
        );
    });
}

/// ADR-0087 cheap extras: multiple ch2 orphans settle; other-channel orphan
/// untouched; a recovering-row orphan on ch2 also settles.
#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn auto_settle_multiple_recovering_and_other_channel_untouched() {
    with_db(|dir, settings| {
        let token = "test-recovery-token";
        let alice = login("alice");
        let bob = login("bob");
        let zed = login("zed");

        let mut ch3 = open(dir, settings);
        let ChannelClaim::Claimed { .. } = ch3.claim_channel(3, None).unwrap() else {
            panic!("claim 3");
        };
        let c = ch3.create_character(&zed, "OtherCh").unwrap();
        let _ = granted(ch3.admit(&zed, c.character_id).unwrap());
        drop(ch3);

        let mut ch2 = open(dir, settings);
        let ChannelClaim::Claimed { .. } = ch2.claim_channel(2, None).unwrap() else {
            panic!("claim 2");
        };
        let a = ch2.create_character(&alice, "AliceOne").unwrap();
        let b = ch2.create_character(&bob, "BobTwo").unwrap();
        let _ = granted(ch2.admit(&alice, a.character_id).unwrap());
        let _ = granted(ch2.admit(&bob, b.character_id).unwrap());
        drop(ch2);

        let mut survivor = open(dir, settings);
        survivor.expire_lease_for_test(&alice).unwrap();
        survivor.expire_lease_for_test(&bob).unwrap();
        survivor.expire_lease_for_test(&zed).unwrap();
        survivor.expire_channel_for_test(2).unwrap();
        survivor.expire_channel_for_test(3).unwrap();
        let ChannelClaim::Claimed { .. } = survivor.claim_channel(2, None).unwrap() else {
            panic!("survivor claim 2");
        };
        let unresolved = survivor.list_unresolved_leases().unwrap();
        assert!(
            unresolved
                .iter()
                .any(|row| row.character_id == c.character_id),
            "channel-3 orphan must remain untouched: {unresolved:?}"
        );
        assert!(
            !unresolved
                .iter()
                .any(|row| row.character_id == a.character_id || row.character_id == b.character_id),
            "both channel-2 live orphans must be settled: {unresolved:?}"
        );

        // Recovering-row orphan on channel 2 held by a foreign process.
        let (_alice_live, _) = granted(survivor.admit(&alice, a.character_id).unwrap());
        let alice_holder = survivor.server_process_id().unwrap().to_string();
        drop(survivor);
        let mut recover = open(dir, settings);
        recover.set_crash_recovery_token_for_test(token);
        recover.expire_lease_for_test(&alice).unwrap();
        let _ = recover
            .begin_crash_recovery(&crate::CrashRecoveryRequest {
                login: alice.clone(),
                character_id: a.character_id,
                expected_holder_process_id: alice_holder,
                recovery_token: token.into(),
            })
            .unwrap();
        // Leave the recovering row with recover's process id, then let a
        // different process claim after expiry (auto-settle skips self).
        recover.expire_lease_for_test(&alice).unwrap();
        recover.expire_channel_for_test(2).unwrap();
        drop(recover);
        let mut claimer = open(dir, settings);
        let ChannelClaim::Claimed { .. } = claimer.claim_channel(2, None).unwrap() else {
            panic!("recover claim");
        };
        assert!(
            !claimer
                .list_unresolved_leases()
                .unwrap()
                .iter()
                .any(|row| row.character_id == a.character_id),
            "recovering-row orphan on claimed channel must settle"
        );
    });
}

/// ADR-0087: an unexpired live lease on the channel is not auto-cleared by claim.
#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn channel_claim_does_not_auto_settle_unexpired_live_leases() {
    with_db(|dir, settings| {
        let mut holder = open(dir, settings);
        let ChannelClaim::Claimed { .. } = holder.claim_channel(2, None).unwrap() else {
            panic!("channel 2 should be claimed");
        };
        let alice = login("alice");
        let entry = holder.create_character(&alice, "Live").unwrap();
        let _ = granted(holder.admit(&alice, entry.character_id).unwrap());
        // Channel generation expires while the character lease is still live.
        holder.expire_channel_for_test(2).unwrap();
        let mut other = open(dir, settings);
        let ChannelClaim::Claimed { .. } = other.claim_channel(2, None).unwrap() else {
            panic!("channel 2 reclaim should succeed");
        };
        assert_eq!(
            other.list_unresolved_leases().unwrap().len(),
            1,
            "unexpired live must remain unresolved"
        );
        assert!(
            matches!(
                other.admit(&alice, entry.character_id).unwrap(),
                SessionAdmission::Held
            ),
            "unexpired live lease must stay Held, not auto-settled"
        );
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn randomized_lease_steps_keep_one_authority() {
    with_db(|dir, settings| {
        let mut service = open(dir, settings);
        let alice = login("alice");
        let alpha = service.create_character(&alice, "Alpha").unwrap();
        let beta = service.create_character(&alice, "Beta").unwrap();
        let mut state = 0x12B_u64;
        let mut authority: Option<LeaseAuthority> = None;
        for _ in 0..24 {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            match state % 5 {
                0 | 1 => {
                    let id = if state.is_multiple_of(2) {
                        alpha.character_id
                    } else {
                        beta.character_id
                    };
                    match service.admit(&alice, id).unwrap() {
                        SessionAdmission::Granted {
                            authority: Some(next),
                            ..
                        } => {
                            if let Some(previous) = &authority {
                                assert!(next.generation > previous.generation);
                            }
                            authority = Some(next);
                        }
                        SessionAdmission::Held => {
                            assert!(authority.is_some());
                        }
                        SessionAdmission::Unresolved(_) => {
                            // Expiry without settlement blocks ordinary admit.
                            authority = None;
                        }
                        SessionAdmission::NotOwned => panic!("owned character was refused"),
                        SessionAdmission::Full => panic!("open channel refused for capacity"),
                        SessionAdmission::Granted {
                            authority: None, ..
                        } => {
                            panic!("postgres admit omitted the lease")
                        }
                    }
                }
                2 => {
                    if let Some(current) = authority.clone()
                        && service.renew_lease(&current).is_err()
                    {
                        authority = None;
                    }
                }
                3 => {
                    if let Some(current) = authority.take() {
                        service.release_lease(&current).unwrap();
                    }
                }
                _ => {
                    if authority.is_some() {
                        service.expire_lease_for_test(&alice).unwrap();
                    }
                }
            }
        }
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn expired_channel_cannot_retire_live_ground() {
    with_db(|dir, settings| {
        let mut service = open(dir, settings);
        let alice = login("alice");
        let entry = service.create_character(&alice, "Alpha").unwrap();
        let id = entry.character_id;
        let ChannelClaim::Claimed { .. } = service.claim_channel(1, None).unwrap() else {
            panic!("channel 1 should be claimed");
        };
        let item = service
            .commit_durable(&mint(id, 1, "ground"))
            .unwrap()
            .minted_item_ids[0];
        drop_item(&mut service, id, item, 2);
        service.expire_channel_for_test(1).unwrap();
        let err = service
            .commit_durable(&DurableCommand {
                key: format!("retire-{}", item.raw()),
                expected_revisions: Vec::new(),
                place_new: Vec::new(),
                moves: Vec::new(),
                retire: vec![item],
                narrative: Vec::new(),
                learned: Vec::new(),

                reserved_uses: Vec::new(),
            })
            .unwrap_err();
        assert!(matches!(err, PersistError::Conflict { .. }));
        assert_eq!(
            service.item(item).unwrap().unwrap().owner,
            ItemOwner::Ground
        );
    });
}

fn reserved_inventory(
    item: ItemInstanceId,
    owner: CharacterId,
    revision: u64,
    key: &str,
    slot: u16,
) -> DurableCommand {
    DurableCommand {
        key: key.into(),
        expected_revisions: vec![(owner, revision)],
        place_new: Vec::new(),
        moves: Vec::new(),
        retire: Vec::new(),
        narrative: Vec::new(),
        learned: Vec::new(),
        reserved_uses: vec![ReservedItemUse {
            item_instance_id: item,
            definition_content_id: ContentId::from_raw(30_011),
            quantity: 1,
            outcome: ReservedItemOutcome::Inventory { owner, slot },
        }],
    }
}

fn reserved_retired(item: ItemInstanceId) -> DurableCommand {
    DurableCommand {
        key: format!("retire-{}", item.raw()),
        expected_revisions: Vec::new(),
        place_new: Vec::new(),
        moves: Vec::new(),
        retire: Vec::new(),
        narrative: Vec::new(),
        learned: Vec::new(),
        reserved_uses: vec![ReservedItemUse {
            item_instance_id: item,
            definition_content_id: ContentId::from_raw(30_011),
            quantity: 1,
            outcome: ReservedItemOutcome::Retired,
        }],
    }
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn reserved_ids_stay_disjoint_across_connections_and_restarts() {
    with_db(|dir, settings| {
        let mut first = open(dir, settings);
        let mut second = open(dir, settings);
        let ChannelClaim::Claimed { .. } = first.claim_channel(1, None).unwrap() else {
            panic!("channel 1 should be claimed");
        };
        let ChannelClaim::Claimed { .. } = second.claim_channel(2, None).unwrap() else {
            panic!("channel 2 should be claimed");
        };
        let left = first.reserve_item_ids(4).unwrap();
        let right = second.reserve_item_ids(4).unwrap();
        assert_eq!(left.len(), 4);
        assert_eq!(right.len(), 4);
        assert!(left.iter().all(|id| !right.contains(id)));
        assert!(
            left.windows(2)
                .all(|pair| pair[0].raw() + 1 == pair[1].raw())
        );
        let alice = login("alice");
        let entry = first.create_character(&alice, "Alice").unwrap();
        let minted = first
            .commit_durable(&mint(entry.character_id, 1, "after-reserve"))
            .unwrap()
            .minted_item_ids[0];
        assert!(!left.contains(&minted) && !right.contains(&minted));
        drop(first);
        drop(second);
        let mut restarted = open(dir, settings);
        let ChannelClaim::Claimed { .. } = restarted.claim_channel(3, None).unwrap() else {
            panic!("channel 3 should be claimed while 1 and 2 stay live");
        };
        let again = restarted.reserve_item_ids(4).unwrap();
        assert!(
            again
                .iter()
                .all(|id| !left.contains(id) && !right.contains(id))
        );
        assert!(!again.contains(&minted));
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn reserved_pickup_keeps_its_id_against_retry_expiry_and_reuse() {
    with_db(|dir, settings| {
        let mut service = open(dir, settings);
        let ChannelClaim::Claimed { .. } = service.claim_channel(1, None).unwrap() else {
            panic!("channel 1 should be claimed");
        };
        let alice = login("alice");
        let entry = service.create_character(&alice, "Alice").unwrap();
        let ids = service.reserve_item_ids(3).unwrap();
        let pickup = reserved_inventory(ids[0], entry.character_id, 1, "pickup-visible", 0);
        let first = service.commit_durable(&pickup).unwrap();
        assert_eq!(first.minted_item_ids, vec![ids[0]]);
        let retry = service.commit_durable(&pickup).unwrap();
        assert_eq!(retry, first);
        assert_eq!(
            service.item(ids[0]).unwrap().unwrap().owner,
            ItemOwner::Character {
                character_id: entry.character_id,
                location: CharacterItemLocation::Inventory { slot: 0 },
            }
        );
        let competing = reserved_inventory(ids[0], entry.character_id, 2, "pickup-competitor", 1);
        let err = service.commit_durable(&competing).unwrap_err();
        assert!(err.to_string().contains("already exists"), "{err}");
        let err = service
            .commit_durable(&DurableCommand {
                key: format!("retire-{}", ids[0].raw()),
                expected_revisions: Vec::new(),
                place_new: Vec::new(),
                moves: Vec::new(),
                retire: vec![ids[0]],
                narrative: Vec::new(),
                learned: Vec::new(),
                reserved_uses: Vec::new(),
            })
            .unwrap_err();
        assert!(matches!(err, PersistError::Conflict { .. }), "{err}");
        assert!(matches!(
            service.item(ids[0]).unwrap().unwrap().owner,
            ItemOwner::Character { .. }
        ));

        let retired = service.commit_durable(&reserved_retired(ids[1])).unwrap();
        assert_eq!(retired.minted_item_ids, vec![ids[1]]);
        assert_eq!(
            service.item(ids[1]).unwrap().unwrap().owner,
            ItemOwner::Retired
        );
        let late = reserved_inventory(ids[1], entry.character_id, 2, "pickup-retired", 1);
        let err = service.commit_durable(&late).unwrap_err();
        assert!(err.to_string().contains("retired"), "{err}");

        let unreserved = ItemInstanceId::from_raw(9_000_000);
        let err = service
            .commit_durable(&reserved_inventory(
                unreserved,
                entry.character_id,
                2,
                "pickup-unreserved",
                1,
            ))
            .unwrap_err();
        assert!(err.to_string().contains("not reserved"), "{err}");
        assert!(service.item(unreserved).unwrap().is_none());
        assert!(service.item(ids[2]).unwrap().is_none());

        drop(service);
        let mut restarted = open(dir, settings);
        let ChannelClaim::Claimed { .. } = restarted.claim_channel(2, None).unwrap() else {
            panic!("channel 2 should be claimed while channel 1 stays live");
        };
        let next = restarted.reserve_item_ids(3).unwrap();
        assert!(next.iter().all(|id| !ids.contains(id)));
        let err = restarted
            .commit_durable(&reserved_inventory(
                ids[2],
                entry.character_id,
                2,
                "spend-wasted-after-restart",
                1,
            ))
            .unwrap_err();
        assert!(err.to_string().contains("not reserved"), "{err}");
        assert!(restarted.item(ids[2]).unwrap().is_none());
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn another_channels_unused_id_cannot_be_inserted() {
    with_db(|dir, settings| {
        let mut holder = open(dir, settings);
        let mut other = open(dir, settings);
        let ChannelClaim::Claimed { .. } = holder.claim_channel(1, None).unwrap() else {
            panic!("channel 1 should be claimed");
        };
        let ChannelClaim::Claimed { .. } = other.claim_channel(2, None).unwrap() else {
            panic!("channel 2 should be claimed");
        };
        let alice = login("alice");
        let entry = holder.create_character(&alice, "Alice").unwrap();
        let issued = holder.reserve_item_ids(4).unwrap();
        let stolen = issued[1];
        let err = other.commit_durable(&reserved_inventory(
            stolen,
            entry.character_id,
            1,
            "steal-other-range",
            0,
        ));
        assert!(
            err.is_err(),
            "channel 2 inserted unused id {} from channel 1's range",
            stolen.raw()
        );
        let err = err.unwrap_err();
        assert!(err.to_string().contains("not reserved"), "{err}");
        assert!(other.item(stolen).unwrap().is_none());
        holder
            .commit_durable(&reserved_inventory(
                issued[0],
                entry.character_id,
                1,
                "spend-own-range",
                0,
            ))
            .unwrap();
        assert!(holder.item(issued[0]).unwrap().is_some());
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn unissued_gap_below_the_counter_cannot_be_inserted() {
    with_db(|dir, settings| {
        let mut service = open(dir, settings);
        let ChannelClaim::Claimed { .. } = service.claim_channel(1, None).unwrap() else {
            panic!("channel 1 should be claimed");
        };
        let alice = login("alice");
        let entry = service.create_character(&alice, "Alice").unwrap();
        service.leave_unissued_item_gap_for_test(40).unwrap();
        let gap = ItemInstanceId::from_raw(20);
        let err = service.commit_durable(&reserved_inventory(
            gap,
            entry.character_id,
            1,
            "insert-unissued-gap",
            0,
        ));
        assert!(
            err.is_err(),
            "inserted unissued id {} while the counter was already past it",
            gap.raw()
        );
        let err = err.unwrap_err();
        assert!(err.to_string().contains("not reserved"), "{err}");
        assert!(service.item(gap).unwrap().is_none());
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn previous_channel_generation_cannot_spend_its_unused_ids() {
    with_db(|dir, settings| {
        let mut service = open(dir, settings);
        let ChannelClaim::Claimed { generation, .. } = service.claim_channel(1, None).unwrap()
        else {
            panic!("channel 1 should be claimed");
        };
        let alice = login("alice");
        let entry = service.create_character(&alice, "Alice").unwrap();
        let issued = service.reserve_item_ids(4).unwrap();
        service.expire_channel_for_test(1).unwrap();
        let ChannelClaim::Claimed {
            generation: renewed,
            ..
        } = service.claim_channel(1, None).unwrap()
        else {
            panic!("expired channel 1 should be claimable");
        };
        assert!(renewed > generation);
        let err = service.commit_durable(&reserved_inventory(
            issued[0],
            entry.character_id,
            1,
            "spend-previous-generation",
            0,
        ));
        assert!(
            err.is_err(),
            "generation {renewed} inserted id {} issued to generation {generation}",
            issued[0].raw()
        );
        let err = err.unwrap_err();
        assert!(err.to_string().contains("not reserved"), "{err}");
        assert!(service.item(issued[0]).unwrap().is_none());
        let fresh = service.reserve_item_ids(2).unwrap();
        assert!(fresh.iter().all(|id| !issued.contains(id)));
        service
            .commit_durable(&reserved_inventory(
                fresh[0],
                entry.character_id,
                1,
                "spend-current-generation",
                0,
            ))
            .unwrap();
        assert!(service.item(fresh[0]).unwrap().is_some());
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn fresh_bootstrap_with_legacy_files_does_not_import_or_write() {
    with_db(|dir, settings| {
        let identity =
            br#"{"schema_version":2,"next_character_id":8,"logins":{"zed":[{"character_id":7,"display_name":"Zed"}]}}"#;
        let character = dir.join("char_0000000000000007.json");
        let body = br#"{"schema_version":1,"character_id":7,"persistence_revision":4,"restore":{"map_authored":"map.map2","point_id":"gate"}}"#;
        std::fs::write(dir.join("identity.json"), identity).unwrap();
        std::fs::write(&character, body).unwrap();
        let mut names_before = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<Vec<_>>();
        names_before.sort();
        PersistenceService::bootstrap_postgresql(settings).unwrap();
        let mut service = PersistenceService::open_postgresql(settings).unwrap();
        service.set_durable_content_rules(rules());
        assert_eq!(std::fs::read(dir.join("identity.json")).unwrap(), identity);
        assert_eq!(std::fs::read(&character).unwrap(), body);
        let mut names_after = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<Vec<_>>();
        names_after.sort();
        assert_eq!(names_before, names_after);
        assert!(
            !dir.join("durable_writer.json").exists(),
            "fresh bootstrap wrote durable_writer.json"
        );
        assert!(
            !service.user_registered(&login("zed")).unwrap(),
            "fresh bootstrap imported a legacy character"
        );
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn restart_preserves_ownership_without_a_local_marker() {
    with_db(|dir, settings| {
        PersistenceService::bootstrap_postgresql(settings).unwrap();
        let mut service = PersistenceService::open_postgresql(settings).unwrap();
        service.set_durable_content_rules(rules());
        allow_players(&mut service);
        let alice = login("alice");
        let entry = service.create_character(&alice, "Alice").unwrap();
        let committed = service
            .commit_durable(&DurableCommand {
                key: "owned".into(),
                expected_revisions: vec![(entry.character_id, 1)],
                place_new: vec![place(entry.character_id, 0)],
                moves: Vec::new(),
                retire: Vec::new(),
                narrative: Vec::new(),
                learned: Vec::new(),
                reserved_uses: Vec::new(),
            })
            .unwrap();
        let item = committed.minted_item_ids[0];
        drop(service);
        assert!(!dir.join("durable_writer.json").exists());
        let mut restarted = PersistenceService::open_postgresql(settings).unwrap();
        restarted.set_durable_content_rules(rules());
        assert!(!dir.join("durable_writer.json").exists());
        assert_eq!(
            restarted.roster(&alice).unwrap()[0].character_id,
            entry.character_id
        );
        assert_eq!(
            restarted.item(item).unwrap().unwrap().owner,
            ItemOwner::Character {
                character_id: entry.character_id,
                location: CharacterItemLocation::Inventory { slot: 0 },
            }
        );
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn duplicate_bootstrap_cannot_erase_progress() {
    with_db(|_dir, settings| {
        PersistenceService::bootstrap_postgresql(settings).unwrap();
        let mut service = PersistenceService::open_postgresql(settings).unwrap();
        service.set_durable_content_rules(rules());
        allow_players(&mut service);
        let alice = login("alice");
        let entry = service.create_character(&alice, "Alice").unwrap();
        let committed = service
            .commit_durable(&DurableCommand {
                key: "keep".into(),
                expected_revisions: vec![(entry.character_id, 1)],
                place_new: vec![place(entry.character_id, 0)],
                moves: Vec::new(),
                retire: Vec::new(),
                narrative: Vec::new(),
                learned: Vec::new(),
                reserved_uses: Vec::new(),
            })
            .unwrap();
        let item = committed.minted_item_ids[0];
        drop(service);
        let err = PersistenceService::bootstrap_postgresql(settings).unwrap_err();
        assert!(err.to_string().contains("already bootstrapped"), "{err}");
        let mut again = PersistenceService::open_postgresql(settings).unwrap();
        again.set_durable_content_rules(rules());
        assert_eq!(
            again.roster(&alice).unwrap()[0].character_id,
            entry.character_id
        );
        assert_eq!(
            again.item(item).unwrap().unwrap().owner,
            ItemOwner::Character {
                character_id: entry.character_id,
                location: CharacterItemLocation::Inventory { slot: 0 },
            }
        );
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn wrong_database_identity_fails_closed() {
    with_db(|_dir, settings| {
        PersistenceService::bootstrap_postgresql(settings).unwrap();
        let mut service = PersistenceService::open_postgresql(settings).unwrap();
        service.set_durable_content_rules(rules());
        allow_players(&mut service);
        let alice = login("alice");
        let entry = service.create_character(&alice, "Alice").unwrap();
        drop(service);
        let wrong_id = settings
            .clone()
            .with_deployment_id("other-world".into())
            .unwrap();
        let err = match PersistenceService::open_postgresql(&wrong_id) {
            Ok(_) => panic!("wrong deployment identity opened"),
            Err(err) => err,
        };
        assert!(err.to_string().contains("does not match"), "{err}");
        let mut wrong_schema = settings.clone();
        wrong_schema.schema = format!("{}_missing", settings.schema);
        let err = match PersistenceService::open_postgresql(&wrong_schema) {
            Ok(_) => panic!("missing schema opened"),
            Err(err) => err,
        };
        assert!(err.to_string().contains("not bootstrapped"), "{err}");
        let mut again = PersistenceService::open_postgresql(settings).unwrap();
        assert_eq!(
            again.roster(&alice).unwrap()[0].character_id,
            entry.character_id
        );
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn restored_database_starts_on_another_host_without_a_local_marker() {
    with_db(|_dir, settings| {
        PersistenceService::bootstrap_postgresql(settings).unwrap();
        let mut service = PersistenceService::open_postgresql(settings).unwrap();
        service.set_durable_content_rules(rules());
        allow_players(&mut service);
        let alice = login("alice");
        let entry = service.create_character(&alice, "Alice").unwrap();
        let committed = service
            .commit_durable(&DurableCommand {
                key: "moved".into(),
                expected_revisions: vec![(entry.character_id, 1)],
                place_new: vec![place(entry.character_id, 0)],
                moves: Vec::new(),
                retire: Vec::new(),
                narrative: Vec::new(),
                learned: Vec::new(),
                reserved_uses: Vec::new(),
            })
            .unwrap();
        let item = committed.minted_item_ids[0];
        drop(service);
        let other_host = unique_dir();
        assert!(!other_host.join("durable_writer.json").exists());
        let mut restored = PersistenceService::open_postgresql(settings).unwrap();
        restored.set_durable_content_rules(rules());
        assert!(!other_host.join("durable_writer.json").exists());
        assert_eq!(
            restored.roster(&alice).unwrap()[0].character_id,
            entry.character_id
        );
        assert_eq!(
            restored.item(item).unwrap().unwrap().owner,
            ItemOwner::Character {
                character_id: entry.character_id,
                location: CharacterItemLocation::Inventory { slot: 0 },
            }
        );
        let _ = std::fs::remove_dir_all(other_host);
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn current_health_migration_keeps_existing_rows() {
    with_db(|_dir, settings| {
        let name = postgres::database_name(&settings.url).unwrap();
        assert!(
            !name.eq_ignore_ascii_case("purgatory_dev"),
            "refusing Purgatory_dev"
        );
        let mut client = postgres::install_schema_prefix(settings, 3).unwrap();
        postgres::bootstrap_empty(&mut client, &settings.deployment_id).unwrap();
        let character_id = 1u64.to_be_bytes();
        let item_id = 1u64.to_be_bytes();
        client
            .execute("INSERT INTO dev_users (login) VALUES ($1)", &[&"alice"])
            .unwrap();
        client
            .execute(
                "INSERT INTO characters (
                    character_id, owner_login, display_name, name_key, roster_position,
                    persistence_revision, restore_revision, restore_map_authored, restore_point_id,
                    restore_checkpoint_id, instance_exit_reason
                 ) VALUES ($1, $2, $3, $4, $5, $6, $6, $7, $8, NULL, NULL)",
                &[
                    &character_id.as_slice() as &(dyn ::postgres::types::ToSql + Sync),
                    &"alice",
                    &"Mira",
                    &"mira",
                    &0i32,
                    &1i64,
                    &"map.map2",
                    &"default",
                ],
            )
            .unwrap();
        client
            .execute(
                "INSERT INTO item_instances (
                    item_instance_id, definition_content_id, quantity, state,
                    owner_character_id, location_kind, inventory_slot, equipment_slot
                 ) VALUES ($1, $2, $3, 'live', $4, 'equipped', NULL, 'weapon')",
                &[
                    &item_id.as_slice() as &(dyn ::postgres::types::ToSql + Sync),
                    &30_001i32,
                    &1i32,
                    &character_id.as_slice(),
                ],
            )
            .unwrap();
        let users_before = postgres::count_table(settings, "dev_users").unwrap();
        let characters_before = postgres::count_table(settings, "characters").unwrap();
        let items_before = postgres::count_table(settings, "item_instances").unwrap();
        assert_eq!((users_before, characters_before, items_before), (1, 1, 1));
        let startup = postgres::require_exact_migrations(&mut client).unwrap_err();
        assert!(
            startup
                .to_string()
                .contains("unsupported postgresql migration history"),
            "{startup}"
        );

        postgres::migrate(&mut client).unwrap();
        postgres::require_exact_migrations(&mut client).unwrap();
        assert_eq!(postgres::count_table(settings, "dev_users").unwrap(), 1);
        assert_eq!(postgres::count_table(settings, "characters").unwrap(), 1);
        assert_eq!(
            postgres::count_table(settings, "item_instances").unwrap(),
            1
        );
        let unchanged: i64 = client
            .query_one(
                "SELECT count(*)::bigint FROM characters
                 WHERE current_health IS NULL AND health_revision = 0
                   AND restore_map_authored = 'map.map2' AND restore_point_id = 'default'",
                &[],
            )
            .unwrap()
            .get(0);
        assert_eq!(unchanged, 1);
        let equipped: i64 = client
            .query_one(
                "SELECT count(*)::bigint FROM item_instances
                 WHERE state = 'live' AND location_kind = 'equipped' AND equipment_slot = 'weapon'",
                &[],
            )
            .unwrap()
            .get(0);
        assert_eq!(equipped, 1);

        let mut service = PersistenceService::open_postgresql(settings).unwrap();
        let loaded = service
            .load_owned_character(&login("alice"), CharacterId::from_raw(1))
            .unwrap()
            .unwrap();
        assert_eq!(loaded.current_health_milli, None);
        assert_eq!(loaded.health_revision, 0);
        assert_eq!(loaded.restore.map_authored, "map.map2");
        assert!(service.item(ItemInstanceId::from_raw(1)).unwrap().is_some());
        // Migration 5 leaves existing development characters without an account.
        let unowned: i64 = client
            .query_one(
                "SELECT count(*)::bigint FROM characters WHERE account_id IS NULL",
                &[],
            )
            .unwrap()
            .get(0);
        assert_eq!(unowned, 1);
        assert!(service.dev_login_allowed(&login("alice")).unwrap());
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn account_contract_holds_on_postgresql() {
    with_db(|dir, settings| {
        let mut service = open(dir, settings);
        service
            .with_accounts(|accounts| {
                crate::accounts::contract::run(accounts);
                Ok(())
            })
            .unwrap();
        let mut client = postgres::connect_url(&settings.url).unwrap();
        postgres::prepare_schema(&mut client, &settings.schema, false).unwrap();
        let revoked: Vec<String> = client
            .query(
                "SELECT revoke_reason FROM account_sessions ORDER BY created_at",
                &[],
            )
            .unwrap()
            .iter()
            .map(|row| row.get::<_, Option<String>>(0).unwrap_or_default())
            .collect();
        assert_eq!(revoked, ["refresh_reuse", "logout", ""]);
        let stored: Vec<u8> = client
            .query_one("SELECT token_hash FROM refresh_tokens LIMIT 1", &[])
            .unwrap()
            .get(0);
        assert_eq!(stored.len(), 32, "refresh tokens are stored as hashes");
    });
}

/// Review fix (Phase 2, S9): login attempts are reserved atomically before
/// the password check, so many connections racing on one account cannot
/// check more passwords than the lock policy allows. Before the fix the lock
/// was read first and the failure written after hashing, so every racer
/// passed the read.
#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn concurrent_login_attempts_on_separate_connections_reserve_at_most_the_policy() {
    use crate::accounts::{
        AccountStore, LoginAttempt, LoginLockPolicy, PostgresAccounts, RegisterOutcome,
    };
    const THREADS: usize = 8;
    const ATTEMPTS: usize = 5;
    let policy = LoginLockPolicy {
        max_failures: 5,
        lock_secs: 900,
    };
    with_db(|dir, settings| {
        drop(open(dir, settings));
        let now = crate::accounts::contract::NOW;
        let mut setup = PostgresAccounts::open(settings).unwrap();
        let RegisterOutcome::Created { .. } = setup
            .register(&login("race"), crate::accounts::contract::HASH, now)
            .unwrap()
        else {
            panic!("race was not created");
        };
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(THREADS));
        let workers: Vec<_> = (0..THREADS)
            .map(|_| {
                let settings = settings.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    let mut store = PostgresAccounts::open(&settings).unwrap();
                    barrier.wait();
                    (0..ATTEMPTS)
                        .map(|_| store.begin_login(&login("race"), policy, now).unwrap())
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        let outcomes: Vec<LoginAttempt> = workers
            .into_iter()
            .flat_map(|worker| worker.join().unwrap())
            .collect();
        let reserved: Vec<Option<u64>> = outcomes
            .iter()
            .filter_map(|outcome| match outcome {
                LoginAttempt::Reserved { locks_until, .. } => Some(*locks_until),
                _ => None,
            })
            .collect();
        assert_eq!(
            reserved.len(),
            policy.max_failures as usize,
            "exactly the policy's attempts were let through"
        );
        assert_eq!(
            reserved.iter().filter(|lock| lock.is_some()).count(),
            1,
            "exactly one attempt took the last slot and locked"
        );
        let locked = outcomes
            .iter()
            .filter(|outcome| {
                **outcome
                    == LoginAttempt::Locked {
                        until: now + policy.lock_secs,
                    }
            })
            .count();
        assert_eq!(locked, THREADS * ATTEMPTS - policy.max_failures as usize);
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn runtime_role_registers_accounts_and_characters_name_their_account() {
    use crate::accounts::{AccountStore, RegisterOutcome};
    with_db(|_dir, settings| {
        let roles = postgres::provision_ephemeral_roles(settings).expect("distinct test roles");
        PersistenceService::bootstrap_postgresql(&roles.runtime).expect("migration-role bootstrap");
        let migration = PostgresSettings {
            url: roles.runtime.migration_url.clone().expect("migration url"),
            migration_url: None,
            schema: roles.runtime.schema.clone(),
            deployment_id: roles.runtime.deployment_id.clone(),
        };
        {
            let mut admin = PersistenceService::open_postgresql(&migration).expect("migrator");
            assert!(admin.provision_dev_user(&login("alice")).unwrap());
        }
        let hash = crate::accounts::contract::HASH;
        let now = crate::accounts::contract::NOW;
        // The auth service's own connection, as the runtime role.
        let mut auth = crate::accounts::PostgresAccounts::open(&roles.runtime).unwrap();
        let RegisterOutcome::Created { account_id } =
            auth.register(&login("carol"), hash, now).unwrap()
        else {
            panic!("carol was not created");
        };
        assert_eq!(
            auth.register(&login("alice"), hash, now).unwrap(),
            RegisterOutcome::LoginTaken,
            "a development login cannot be taken over by registration"
        );
        assert_eq!(
            auth.register(&login("dev.probe"), hash, now).unwrap(),
            RegisterOutcome::LoginTaken
        );

        let mut service = PersistenceService::open_postgresql(&roles.runtime).unwrap();
        service.set_durable_content_rules(rules());
        assert!(service.dev_login_allowed(&login("alice")).unwrap());
        assert!(
            !service.dev_login_allowed(&login("carol")).unwrap(),
            "an account name never enters by development login"
        );
        assert!(!service.dev_login_allowed(&login("nobody")).unwrap());
        assert!(service.user_registered(&login("carol")).unwrap());
        let carol = service.create_character(&login("carol"), "Carol").unwrap();
        let dev = service.create_character(&login("alice"), "Alice").unwrap();

        let mut client = postgres::connect_url(&roles.runtime.url).unwrap();
        postgres::prepare_schema(&mut client, &roles.runtime.schema, false).unwrap();
        let account_of = |client: &mut ::postgres::Client, id: CharacterId| -> Option<i64> {
            client
                .query_one(
                    "SELECT account_id FROM characters WHERE character_id = $1",
                    &[&id.raw().to_be_bytes().as_slice()],
                )
                .unwrap()
                .get(0)
        };
        assert_eq!(
            account_of(&mut client, carol.character_id),
            Some(i64::try_from(account_id).unwrap())
        );
        assert_eq!(account_of(&mut client, dev.character_id), None);
        // The pair must match an account row: a character cannot be pointed
        // at another login's account.
        let moved = client.execute(
            "UPDATE characters SET account_id = $1 WHERE character_id = $2",
            &[
                &i64::try_from(account_id).unwrap(),
                &dev.character_id.raw().to_be_bytes().as_slice(),
            ],
        );
        assert!(
            moved.is_err(),
            "foreign key must refuse a mismatched account"
        );
        // The auth service's whole flow works under the narrowed grants.
        {
            use crate::accounts::{LoginAttempt, LoginLockPolicy, RefreshOutcome};
            let policy = LoginLockPolicy {
                max_failures: 5,
                lock_secs: 900,
            };
            assert!(matches!(
                auth.begin_login(&login("carol"), policy, now).unwrap(),
                LoginAttempt::Reserved { .. }
            ));
            assert!(auth.unlock_login(&login("carol")).unwrap());
            auth.open_session(account_id, [7; 16], [70; 32], now)
                .unwrap();
            assert!(matches!(
                auth.rotate_refresh([70; 32], [71; 32], now + 1).unwrap(),
                RefreshOutcome::Rotated { .. }
            ));
            assert_eq!(
                auth.rotate_refresh([70; 32], [72; 32], now + 2).unwrap(),
                RefreshOutcome::Reused
            );
            auth.open_session(account_id, [8; 16], [80; 32], now + 3)
                .unwrap();
            // The game server's only account writes: token admission.
            let admission = crate::accounts::SessionTokenAdmission {
                account_id,
                login: login("carol"),
                session_id: [8; 16],
                token_id: [9; 16],
                keep_until: now + 1_000,
            };
            assert_eq!(
                auth.admit_session_token(&admission, now + 3).unwrap(),
                crate::accounts::TokenAdmission::Admitted
            );
            assert_eq!(
                auth.admit_session_token(&admission, now + 3).unwrap(),
                crate::accounts::TokenAdmission::Replayed
            );
            assert!(auth.revoke_by_refresh([80; 32], now + 4).unwrap());
        }
        // The runtime role cannot write accounts or development users
        // directly, and its UPDATE grants are column-level (review fix,
        // ADR-0079): only lockout counters, revocation and spending.
        for sql in [
            "INSERT INTO dev_users (login) VALUES ('mallory')",
            "INSERT INTO accounts (login, password_hash, created_at) VALUES ('alice', 'xxxxxxxxxxxxxxxxxxxxxxxxx', 0)",
            "DELETE FROM accounts",
            "UPDATE accounts SET password_hash = 'xxxxxxxxxxxxxxxxxxxxxxxxx'",
            "UPDATE accounts SET disabled = false",
            "UPDATE accounts SET login = 'alice'",
            "UPDATE account_sessions SET expires_at = 9223372036854775807",
            "UPDATE account_sessions SET account_id = 1",
            "UPDATE refresh_tokens SET expires_at = 9223372036854775807",
            "UPDATE refresh_tokens SET session_id = session_id",
            "UPDATE consumed_session_tokens SET keep_until = 0",
        ] {
            let err = client.batch_execute(sql).unwrap_err();
            assert!(
                err.to_string()
                    .to_ascii_lowercase()
                    .contains("permission denied")
                    || err
                        .as_db_error()
                        .is_some_and(|db| db.code().code() == "42501"),
                "{sql}: {err}"
            );
        }
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn older_map_or_equipment_write_does_not_raise_stored_health() {
    with_db(|dir, settings| {
        let mut service = open(dir, settings);
        let alice = login("alice");
        let entry = service.create_character(&alice, "Alice").unwrap();
        service
            .save_snapshot(PersistentCharacterSnapshot {
                character_id: entry.character_id,
                persistence_revision: 2,
                restore: RestoreIntent {
                    map_authored: "map.map1".into(),
                    point_id: "default".into(),
                    checkpoint_id: None,
                },
                instance_exit: None,
                current_health_milli: Some(15_000),
                health_revision: 2,
                ability_cooldowns: None,
            })
            .unwrap();
        service
            .save_snapshot(PersistentCharacterSnapshot {
                character_id: entry.character_id,
                persistence_revision: 3,
                restore: RestoreIntent {
                    map_authored: "map.map2".into(),
                    point_id: "default".into(),
                    checkpoint_id: None,
                },
                instance_exit: None,
                current_health_milli: Some(20_000),
                health_revision: 1,
                ability_cooldowns: None,
            })
            .unwrap();
        let loaded = service
            .load_owned_character(&alice, entry.character_id)
            .unwrap()
            .unwrap();
        assert_eq!(loaded.restore.map_authored, "map.map2");
        assert_eq!(loaded.current_health_milli, Some(15_000));
        assert_eq!(loaded.health_revision, 2);

        service
            .commit_durable(&DurableCommand {
                key: "equip-after-health".into(),
                expected_revisions: vec![(entry.character_id, 3)],
                place_new: vec![PlaceNewItem {
                    owner: entry.character_id,
                    definition_content_id: ContentId::from_raw(30_001),
                    quantity: 1,
                    location: CharacterItemLocation::Equipped {
                        slot: DurableEquipmentSlot::Weapon,
                    },
                }],
                moves: Vec::new(),
                retire: Vec::new(),
                narrative: Vec::new(),
                learned: Vec::new(),
                reserved_uses: Vec::new(),
            })
            .unwrap();
        let loaded = service
            .load_owned_character(&alice, entry.character_id)
            .unwrap()
            .unwrap();
        assert_eq!(loaded.persistence_revision, 4);
        assert_eq!(loaded.current_health_milli, Some(15_000));
        assert_eq!(loaded.health_revision, 2);

        service
            .save_snapshot(PersistentCharacterSnapshot {
                character_id: entry.character_id,
                persistence_revision: 2,
                restore: RestoreIntent {
                    map_authored: "map.map1".into(),
                    point_id: "default".into(),
                    checkpoint_id: None,
                },
                instance_exit: None,
                current_health_milli: Some(4_000),
                health_revision: 3,
                ability_cooldowns: None,
            })
            .unwrap();
        let loaded = service
            .load_owned_character(&alice, entry.character_id)
            .unwrap()
            .unwrap();
        assert_eq!(loaded.restore.map_authored, "map.map2");
        assert_eq!(loaded.current_health_milli, Some(4_000));
        assert_eq!(loaded.health_revision, 3);
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn c0_stale_snapshot_returns_success_without_changing_committed_revision() {
    with_db(|dir, settings| {
        let mut service = open(dir, settings);
        let alice = login("alice");
        let entry = service.create_character(&alice, "Alice").unwrap();
        service
            .commit_durable(&DurableCommand {
                key: "c0-stale-advance".into(),
                expected_revisions: vec![(entry.character_id, 1)],
                place_new: vec![place(entry.character_id, 0)],
                moves: Vec::new(),
                retire: Vec::new(),
                narrative: Vec::new(),
                learned: Vec::new(),
                reserved_uses: Vec::new(),
            })
            .unwrap();
        service
            .save_snapshot(PersistentCharacterSnapshot {
                character_id: entry.character_id,
                persistence_revision: 3,
                restore: RestoreIntent {
                    map_authored: "map.map2".into(),
                    point_id: "kept".into(),
                    checkpoint_id: None,
                },
                instance_exit: None,
                current_health_milli: Some(8_000),
                health_revision: 1,
                ability_cooldowns: None,
            })
            .unwrap();
        let before = service
            .load_owned_character(&alice, entry.character_id)
            .unwrap()
            .unwrap();
        let stale_snapshot = PersistentCharacterSnapshot {
            character_id: entry.character_id,
            persistence_revision: 2,
            restore: RestoreIntent {
                map_authored: "map.map1".into(),
                point_id: "stale".into(),
                checkpoint_id: None,
            },
            instance_exit: None,
            current_health_milli: Some(4_000),
            health_revision: 2,
            ability_cooldowns: None,
        };
        let stale_outcome = service
            .save_snapshot_leased_outcome(stale_snapshot.clone(), None)
            .unwrap();
        let stale = service.save_snapshot(stale_snapshot);
        let after = service
            .load_owned_character(&alice, entry.character_id)
            .unwrap()
            .unwrap();
        eprintln!(
            "C0_S2_STORE stale_result={stale:?} revision_before={} revision_after={} restore_before={}/{} restore_after={}/{} health_before={:?} health_after={:?} health_revision_before={} health_revision_after={}",
            before.persistence_revision,
            after.persistence_revision,
            before.restore.map_authored,
            before.restore.point_id,
            after.restore.map_authored,
            after.restore.point_id,
            before.current_health_milli,
            after.current_health_milli,
            before.health_revision,
            after.health_revision
        );
        assert!(
            stale.is_ok(),
            "stale snapshot did not return success: {stale:?}"
        );
        assert!(!stale_outcome.applied);
        assert!(stale_outcome.ignored_stale);
        assert!(stale_outcome.health_applied);
        assert_eq!(after.persistence_revision, before.persistence_revision);
        assert_eq!(after.restore.point_id, "kept");
        assert_eq!(after.restore.map_authored, "map.map2");
        assert_eq!(after.current_health_milli, Some(4_000));
        assert_eq!(after.health_revision, 2);
    });
}

// ---------------------------------------------------------------- Phase 3

fn claimed(service: &mut PersistenceService, channel: i64) -> u64 {
    match service.claim_channel(channel, None).unwrap() {
        ChannelClaim::Claimed { generation, .. } => generation,
        other => panic!("channel {channel} not claimed: {other:?}"),
    }
}

fn lease_move(lease: &LeaseAuthority, from: i64, to: i64) -> crate::LeaseMove {
    crate::LeaseMove {
        login: lease.login.clone(),
        character_id: lease.character_id,
        generation: lease.generation,
        from_channel: from,
        to_channel: to,
        transfer_id: "pending-transfer-test".into(),
    }
}

fn arm_transfer(source: &mut PersistenceService, lease: &LeaseAuthority) {
    assert!(
        source
            .begin_transfer(lease, "pending-transfer-test")
            .unwrap(),
        "source no longer holds the live generation"
    );
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn a_moved_lease_fences_the_source_and_admits_the_target_once() {
    use crate::{LeaseMoveOutcome, LeaseMoveRefusal, TransferAdmission, TransferRefusal};
    with_db(|dir, settings| {
        let mut source = open(dir, settings);
        let mut target = open(dir, settings);
        let mut director = open(dir, settings);
        claimed(&mut source, 1);
        claimed(&mut target, 2);
        let alice = login("alice");
        let entry = source.create_character(&alice, "Alpha").unwrap();
        let (lease, restore) = granted(source.admit(&alice, entry.character_id).unwrap());
        let holder = director.live_holder(&alice).unwrap().unwrap();
        assert_eq!(holder.holder_channel, Some(1));
        assert_eq!(holder.character_id, entry.character_id);
        // The source saves first, then asks for the move.
        let mut snapshot = PersistentCharacterSnapshot::from_character(&restore.character);
        snapshot.persistence_revision = restore.character.persistence_revision + 1;
        snapshot.restore.point_id = "before-move".into();
        source
            .save_snapshot_leased(snapshot.clone(), Some(&lease))
            .unwrap();
        // Wrong source, same channel and a stale generation are refused and
        // change nothing.
        assert_eq!(
            director.move_lease(&lease_move(&lease, 3, 2)).unwrap(),
            LeaseMoveOutcome::Refused(LeaseMoveRefusal::WrongHolder)
        );
        assert_eq!(
            director.move_lease(&lease_move(&lease, 1, 1)).unwrap(),
            LeaseMoveOutcome::Refused(LeaseMoveRefusal::SameChannel)
        );
        let mut stale = lease_move(&lease, 1, 2);
        stale.generation += 1;
        assert_eq!(
            director.move_lease(&stale).unwrap(),
            LeaseMoveOutcome::Refused(LeaseMoveRefusal::LeaseLost)
        );
        assert_eq!(
            director.move_lease(&lease_move(&lease, 1, 9)).unwrap(),
            LeaseMoveOutcome::Refused(LeaseMoveRefusal::TargetDown)
        );
        source.renew_lease(&lease).unwrap();
        arm_transfer(&mut source, &lease);
        let LeaseMoveOutcome::Moved { generation } =
            director.move_lease(&lease_move(&lease, 1, 2)).unwrap()
        else {
            panic!("move refused");
        };
        assert_eq!(generation, lease.generation + 1);
        assert_eq!(
            director
                .live_holder(&alice)
                .unwrap()
                .unwrap()
                .holder_channel,
            Some(2)
        );
        // Every source write is fenced from the move on.
        assert!(matches!(
            source.renew_lease(&lease),
            Err(PersistError::LeaseLost)
        ));
        let mut late = snapshot.clone();
        late.persistence_revision += 1;
        late.restore.point_id = "after-move".into();
        assert!(matches!(
            source.save_snapshot_leased(late, Some(&lease)),
            Err(PersistError::LeaseLost)
        ));
        let err = source
            .commit_durable_leased(&mint(entry.character_id, 2, "fenced"), Some(&lease))
            .unwrap_err();
        assert!(matches!(err, PersistError::LeaseLost), "{err}");
        assert!(matches!(
            source.release_lease(&lease),
            Err(PersistError::LeaseLost)
        ));
        // A login on another channel is still refused while the arrival waits.
        assert!(matches!(
            source.admit(&alice, entry.character_id).unwrap(),
            SessionAdmission::Held
        ));
        // The wrong channel cannot use the ticket; the target can, once.
        assert_eq!(
            source
                .admit_transfer(&alice, entry.character_id, generation, 1)
                .unwrap(),
            TransferAdmission::Refused(TransferRefusal::WrongChannel)
        );
        assert_eq!(
            target
                .admit_transfer(&login("bob"), entry.character_id, generation, 2)
                .unwrap(),
            TransferAdmission::Refused(TransferRefusal::NotOwned)
        );
        let TransferAdmission::Granted { authority, restore } = target
            .admit_transfer(&alice, entry.character_id, generation, 2)
            .unwrap()
        else {
            panic!("arrival refused");
        };
        assert_eq!(authority.generation, generation + 1);
        assert_eq!(restore.character.restore.point_id, "before-move");
        assert_eq!(
            target
                .admit_transfer(&alice, entry.character_id, generation, 2)
                .unwrap(),
            TransferAdmission::Refused(TransferRefusal::Spent)
        );
        // A transferred character must not be recoverable by the source process.
        assert!(matches!(
            source.reclaim_outage_lease(&authority),
            Err(PersistError::LeaseLost)
        ));
        target.reclaim_outage_lease(&authority).unwrap();
        target.renew_lease(&authority).unwrap();
        let committed = target
            .commit_durable_leased(&mint(entry.character_id, 2, "arrived"), Some(&authority))
            .unwrap();
        assert_eq!(committed.revisions, vec![(entry.character_id, 3)]);
        // The new holder can move it on again.
        arm_transfer(&mut target, &authority);
        assert!(matches!(
            director.move_lease(&lease_move(&authority, 2, 1)).unwrap(),
            LeaseMoveOutcome::Moved { .. }
        ));
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn an_unclaimed_arrival_expires_and_the_character_logs_in_anywhere() {
    use crate::{LeaseMoveOutcome, TransferAdmission, TransferRefusal};
    with_db(|dir, settings| {
        let mut source = open(dir, settings);
        let mut target = open(dir, settings);
        let mut director = open(dir, settings);
        claimed(&mut source, 1);
        claimed(&mut target, 2);
        let alice = login("alice");
        let entry = source.create_character(&alice, "Alpha").unwrap();
        let (lease, _) = granted(source.admit(&alice, entry.character_id).unwrap());
        arm_transfer(&mut source, &lease);
        let LeaseMoveOutcome::Moved { generation } =
            director.move_lease(&lease_move(&lease, 1, 2)).unwrap()
        else {
            panic!("move refused");
        };
        // The player never arrives: the arrival window passes.
        director.expire_lease_for_test(&alice).unwrap();
        assert_eq!(
            target
                .admit_transfer(&alice, entry.character_id, generation, 2)
                .unwrap(),
            TransferAdmission::Refused(TransferRefusal::Expired)
        );
        assert!(director.live_holder(&alice).unwrap().is_none());
        let (again, _) = granted(source.admit(&alice, entry.character_id).unwrap());
        assert!(again.generation > generation);
        assert_eq!(
            director
                .live_holder(&alice)
                .unwrap()
                .unwrap()
                .holder_channel,
            Some(1)
        );
        // The late ticket stays dead after the new login.
        assert_eq!(
            target
                .admit_transfer(&alice, entry.character_id, generation, 2)
                .unwrap(),
            TransferAdmission::Refused(TransferRefusal::Spent)
        );
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn concurrent_moves_of_one_lease_admit_exactly_one() {
    use crate::LeaseMoveOutcome;
    with_db(|dir, settings| {
        let mut source = open(dir, settings);
        let mut two = open(dir, settings);
        let mut three = open(dir, settings);
        claimed(&mut source, 1);
        claimed(&mut two, 2);
        claimed(&mut three, 3);
        let alice = login("alice");
        let entry = source.create_character(&alice, "Alpha").unwrap();
        let (lease, _) = granted(source.admit(&alice, entry.character_id).unwrap());
        arm_transfer(&mut source, &lease);
        let mut handles = Vec::new();
        for to in [2, 3, 2, 3] {
            let settings = settings.clone();
            let request = lease_move(&lease, 1, to);
            handles.push(std::thread::spawn(move || {
                let mut director = PersistenceService::open_postgresql(&settings).unwrap();
                director.move_lease(&request).unwrap()
            }));
        }
        let outcomes: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        let moved = outcomes
            .iter()
            .filter(|o| matches!(o, LeaseMoveOutcome::Moved { .. }))
            .count();
        assert_eq!(moved, 1, "{outcomes:?}");
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn the_runtime_role_can_move_and_admit_leases() {
    use crate::{LeaseMoveOutcome, TransferAdmission};
    with_db(|_dir, settings| {
        let roles = postgres::provision_ephemeral_roles(settings).expect("distinct test roles");
        PersistenceService::bootstrap_postgresql(&roles.runtime).expect("migration-role bootstrap");
        let migration = PostgresSettings {
            url: roles.runtime.migration_url.clone().expect("migration url"),
            migration_url: None,
            schema: roles.runtime.schema.clone(),
            deployment_id: roles.runtime.deployment_id.clone(),
        };
        let alice = login("alice");
        {
            let mut admin = PersistenceService::open_postgresql(&migration).expect("migrator");
            assert!(admin.provision_dev_user(&alice).unwrap());
        }
        let mut source = PersistenceService::open_postgresql(&roles.runtime).unwrap();
        let mut target = PersistenceService::open_postgresql(&roles.runtime).unwrap();
        let mut director = PersistenceService::open_postgresql(&roles.runtime).unwrap();
        claimed(&mut source, 1);
        claimed(&mut target, 2);
        let entry = source.create_character(&alice, "Alpha").unwrap();
        let (lease, _) = granted(source.admit(&alice, entry.character_id).unwrap());
        arm_transfer(&mut source, &lease);
        let LeaseMoveOutcome::Moved { generation } =
            director.move_lease(&lease_move(&lease, 1, 2)).unwrap()
        else {
            panic!("move refused");
        };
        assert!(matches!(
            target
                .admit_transfer(&alice, entry.character_id, generation, 2)
                .unwrap(),
            TransferAdmission::Granted { .. }
        ));
        assert_eq!(
            director
                .live_holder(&alice)
                .unwrap()
                .unwrap()
                .holder_channel,
            Some(2)
        );
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn upgrade_from_dev_preserves_continuity_and_rejects_divergent_history() {
    with_db(|_, settings| {
        let mut db = postgres::install_schema_prefix(settings, 6).unwrap();
        db.execute("INSERT INTO dev_users (login) VALUES ('early_user')", &[])
            .unwrap();
        assert!(postgres::require_exact_migrations(&mut db).is_err());
        postgres::migrate(&mut db).unwrap();
        postgres::require_exact_migrations(&mut db).unwrap();
        assert!(
            db.query_opt("SELECT login FROM dev_users WHERE login='early_user'", &[])
                .unwrap()
                .is_some()
        );
        db.execute(
            "UPDATE schema_migrations SET body='divergent branch' WHERE version=5",
            &[],
        )
        .unwrap();
        assert!(postgres::migrate(&mut db).is_err());
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn roster_cards_follow_committed_equipment_and_not_another_account() {
    with_db(|dir, settings| {
        let mut service = open(dir, settings);
        let mut content = rules();
        content
            .insert_item(ItemContentRule {
                content_id: ContentId::from_raw(30_006),
                stack_limit: 1,
                equip_slot: Some(DurableEquipmentSlot::Weapon),
                retired: false,
            })
            .unwrap();
        service.set_durable_content_rules(content);
        let alice = login("alice");
        let bob = login("bob");
        let armed = service.create_character(&alice, "Ada").unwrap();
        let bare = service.create_character(&alice, "Bea").unwrap();
        let placed = service
            .commit_durable(&DurableCommand {
                key: "practice-sword".into(),
                expected_revisions: vec![(armed.character_id, 1)],
                place_new: vec![PlaceNewItem {
                    owner: armed.character_id,
                    definition_content_id: ContentId::from_raw(30_006),
                    quantity: 1,
                    location: CharacterItemLocation::Inventory { slot: 0 },
                }],
                moves: Vec::new(),
                retire: Vec::new(),
                narrative: Vec::new(),
                learned: Vec::new(),
                reserved_uses: Vec::new(),
            })
            .unwrap();
        let item = placed.minted_item_ids[0];
        service
            .commit_durable(&DurableCommand {
                key: "equip-practice-sword".into(),
                expected_revisions: vec![(armed.character_id, 2)],
                place_new: Vec::new(),
                moves: vec![MoveItem {
                    item_instance_id: item,
                    to: LiveDestination::Character {
                        character_id: armed.character_id,
                        location: CharacterItemLocation::Equipped {
                            slot: DurableEquipmentSlot::Weapon,
                        },
                    },
                }],
                retire: Vec::new(),
                narrative: Vec::new(),
                learned: Vec::new(),
                reserved_uses: Vec::new(),
            })
            .unwrap();
        let cards = service.roster_cards(&alice).unwrap();
        assert_eq!(cards[0].character_id, armed.character_id);
        assert_eq!(cards[0].equipped.len(), 1);
        assert_eq!(cards[0].equipped[0].content_id, ContentId::from_raw(30_006));
        assert_eq!(cards[1].character_id, bare.character_id);
        assert!(cards[1].equipped.is_empty());
        assert!(service.roster_cards(&bob).unwrap().is_empty());
        service
            .commit_durable(&DurableCommand {
                key: "unequip-practice-sword".into(),
                expected_revisions: vec![(armed.character_id, 3)],
                place_new: Vec::new(),
                moves: vec![MoveItem {
                    item_instance_id: item,
                    to: LiveDestination::Character {
                        character_id: armed.character_id,
                        location: CharacterItemLocation::Inventory { slot: 0 },
                    },
                }],
                retire: Vec::new(),
                narrative: Vec::new(),
                learned: Vec::new(),
                reserved_uses: Vec::new(),
            })
            .unwrap();
        assert!(service.roster_cards(&alice).unwrap()[0].equipped.is_empty());
    });
}

/// Leaves schema `p12a_lobby` in place for a Lobby process on the same isolated
/// database. It does not drop the schema and refuses a reserved database name.
#[test]
#[ignore = "bootstraps disposable schema p12a_lobby on PURGATORY_TEST_DATABASE_URL and leaves it"]
fn prepare_isolated_lobby_schema() {
    let url = std::env::var("PURGATORY_TEST_DATABASE_URL").expect("test database url");
    let settings =
        PostgresSettings::for_tests(url, "p12a_lobby".to_string()).expect("disposable schema");
    let mut admin = postgres::connect_url(&settings.url).expect("admin connection");
    admin
        .batch_execute("DROP SCHEMA IF EXISTS p12a_lobby CASCADE")
        .expect("drop leftover disposable lobby schema");
    PersistenceService::bootstrap_postgresql(&settings).expect("bootstrap");
    let mut service = PersistenceService::open_postgresql(&settings).expect("open");
    for name in ["dev.l3", "dev.l3b"] {
        let login = DevLogin::parse(name).expect("login");
        service.provision_dev_user(&login).expect("provision");
        assert!(service.user_registered(&login).expect("registered"));
    }
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn one_login_has_one_postgres_occupancy_across_connections() {
    use crate::{AcquireOccupancy, OccupancyRefusal, ReleaseOccupancy};

    with_db(|dir, settings| {
        let mut first = open(dir, settings);
        let mut second = PersistenceService::open_postgresql(settings).unwrap();
        let alice = login("alice");
        let bob = login("bob");
        let granted = first
            .acquire_account_occupancy(
                &alice,
                "attempt-alice-1",
                "credential-alice-1",
                "auth:1",
                true,
            )
            .unwrap();
        let AcquireOccupancy::Granted(grant) = granted else {
            panic!("first grant");
        };
        assert_eq!(grant.generation, 1);
        assert!(!grant.resumed);
        let duplicate = second
            .acquire_account_occupancy(
                &alice,
                "attempt-alice-2",
                "credential-alice-2",
                "auth:2",
                true,
            )
            .unwrap();
        assert!(matches!(
            duplicate,
            AcquireOccupancy::Refused(OccupancyRefusal::AlreadyLoggedIn)
        ));
        let resumed = second
            .acquire_account_occupancy(
                &alice,
                "attempt-alice-1",
                "credential-alice-1",
                "auth:2",
                true,
            )
            .unwrap();
        assert!(matches!(
            resumed,
            AcquireOccupancy::Granted(again) if again.resumed && again.generation == 1
        ));
        let other_account = second
            .acquire_account_occupancy(
                &bob,
                "attempt-bob-0001",
                "credential-bob-001",
                "auth:2",
                true,
            )
            .unwrap();
        assert!(matches!(other_account, AcquireOccupancy::Granted(_)));
        assert!(matches!(
            first.release_account_occupancy(&alice, 0).unwrap(),
            ReleaseOccupancy::Stale
        ));
        assert!(matches!(
            first.release_account_occupancy(&alice, 1).unwrap(),
            ReleaseOccupancy::Released
        ));
        let next = second
            .acquire_account_occupancy(
                &alice,
                "attempt-alice-3",
                "credential-alice-3",
                "auth:2",
                true,
            )
            .unwrap();
        let AcquireOccupancy::Granted(next) = next else {
            panic!("regrant");
        };
        assert!(next.generation > 1);
        assert!(matches!(
            first.release_account_occupancy(&alice, 1).unwrap(),
            ReleaseOccupancy::Stale
        ));
        assert_eq!(
            second.account_occupancy_generation(&alice).unwrap(),
            Some(next.generation)
        );
        let carol = login("carol");
        assert!(matches!(
            first
                .acquire_account_occupancy(
                    &carol,
                    "attempt-carol-1",
                    "credential-carol1",
                    "auth:1",
                    true,
                )
                .unwrap(),
            AcquireOccupancy::Refused(OccupancyRefusal::Unregistered)
        ));
        let zed = login("zed");
        let created = first.create_character(&zed, "Zed").unwrap();
        let admission = first.admit(&zed, created.character_id).unwrap();
        assert!(matches!(admission, SessionAdmission::Granted { .. }));
        assert!(matches!(
            second
                .acquire_account_occupancy(
                    &zed,
                    "attempt-zed-0001",
                    "credential-zed-01",
                    "auth:2",
                    true,
                )
                .unwrap(),
            AcquireOccupancy::Refused(OccupancyRefusal::GameplayUnresolved)
        ));
    });
}

#[test]
#[ignore = "requires no live database; a closed port must not grant occupancy"]
fn account_acquisition_fails_closed_when_postgres_is_unreachable() {
    let settings = PostgresSettings::for_tests(
        "postgres://purgatory_l3:not-a-secret@127.0.0.1:1/purgatory_l3_isolated".to_string(),
        format!("p12a_down_{}", std::process::id()),
    )
    .expect("closed-port settings");
    let opened = PersistenceService::open_postgresql(&settings);
    let Err(err) = opened else {
        panic!("a closed port must not open");
    };
    let text = err.to_string();
    assert!(
        !text.contains("not-a-secret"),
        "connection failure must not echo a secret"
    );
    assert!(
        text.to_ascii_lowercase().contains("connect")
            || text.to_ascii_lowercase().contains("storage")
            || text.to_ascii_lowercase().contains("postgres")
            || text.to_ascii_lowercase().contains("os"),
        "{text}"
    );
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn occupancy_migration_keeps_preexisting_rows_and_a_resumed_grant() {
    use crate::{AcquireOccupancy, OccupancyRefusal};

    with_db(|_dir, settings| {
        let mut client = postgres::connect_url(&settings.url).unwrap();
        postgres::prepare_schema(&mut client, &settings.schema, true).unwrap();
        postgres::migrate_until(&mut client, 8).unwrap();
        client
            .batch_execute(
                "INSERT INTO dev_users (login) VALUES ('kept'), ('busy');
                 INSERT INTO characters (
                    character_id, owner_login, display_name, name_key, roster_position,
                    persistence_revision, restore_revision, restore_map_authored, restore_point_id
                 ) VALUES
                    (decode('0000000000000001','hex'), 'kept', 'Kept', 'kept', 0, 1, 1, 'map.town', 'spawn'),
                    (decode('0000000000000003','hex'), 'busy', 'Busy', 'busy', 0, 1, 1, 'map.town', 'spawn');
                 INSERT INTO item_instances (
                    item_instance_id, definition_content_id, quantity, state,
                    owner_character_id, location_kind, equipment_slot
                 ) VALUES (
                    decode('0000000000000002','hex'), 30001, 1, 'live',
                    decode('0000000000000001','hex'), 'equipped', 'weapon'
                 );
                 INSERT INTO character_leases (
                    owner_login, character_id, generation, expires_at, continuity, holder_process_id
                 ) VALUES
                    ('kept', decode('0000000000000001','hex'), 1, clock_timestamp() - interval '1 hour', 'settled', NULL),
                    ('busy', decode('0000000000000003','hex'), 4, clock_timestamp() + interval '1 hour', 'live', 'channel:1');",
            )
            .unwrap();
        postgres::migrate(&mut client).unwrap();
        let weapons: i64 = client
            .query_one(
                "SELECT count(*)::bigint FROM item_instances WHERE equipment_slot = 'weapon'",
                &[],
            )
            .unwrap()
            .get(0);
        assert_eq!(weapons, 1);
        client
            .execute(
                "INSERT INTO durable_meta (key, value) VALUES
                    ('next_character_id', '100'),
                    ('next_item_instance_id', '100'),
                    ('deployment_id', $1),
                    ('cutover', 'fresh')",
                &[&settings.deployment_id],
            )
            .unwrap();
        drop(client);

        let mut first = PersistenceService::open_postgresql(settings).unwrap();
        let mut second = PersistenceService::open_postgresql(settings).unwrap();
        let kept = login("kept");
        let busy = login("busy");
        let roster = first.roster(&kept).unwrap();
        assert_eq!(roster.len(), 1);
        assert_eq!(roster[0].display_name.as_str(), "Kept");
        let grant = first
            .acquire_account_occupancy(&kept, "attempt-kept-01", "credential-kept", "lobby:a", true)
            .unwrap();
        let AcquireOccupancy::Granted(grant) = grant else {
            panic!("grant");
        };
        assert!(!grant.resumed);
        let resumed = second
            .acquire_account_occupancy(
                &kept,
                "attempt-kept-01",
                "other-credential",
                "lobby:b",
                true,
            )
            .unwrap();
        let AcquireOccupancy::Granted(resumed) = resumed else {
            panic!("resume");
        };
        assert!(resumed.resumed);
        assert_eq!(resumed.holder, "lobby:a");
        assert_eq!(resumed.credential_id, "credential-kept");
        assert_eq!(
            first.account_occupancy_generation(&kept).unwrap(),
            Some(resumed.generation)
        );
        assert!(matches!(
            second
                .acquire_account_occupancy(
                    &kept,
                    "attempt-kept-02",
                    "credential-new",
                    "lobby:b",
                    true,
                )
                .unwrap(),
            AcquireOccupancy::Refused(OccupancyRefusal::AlreadyLoggedIn)
        ));
        assert!(matches!(
            first
                .acquire_account_occupancy(
                    &busy,
                    "attempt-busy-01",
                    "credential-busy",
                    "lobby:a",
                    true,
                )
                .unwrap(),
            AcquireOccupancy::Refused(OccupancyRefusal::GameplayUnresolved)
        ));
        drop(first);
        drop(second);
        let mut restarted = PersistenceService::open_postgresql(settings).unwrap();
        assert_eq!(
            restarted.account_occupancy_generation(&kept).unwrap(),
            Some(grant.generation)
        );
        assert_eq!(restarted.roster(&kept).unwrap().len(), 1);
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn runtime_role_operates_account_occupancy_and_cannot_administer() {
    use crate::{AcquireOccupancy, OccupancyRefusal, ReleaseOccupancy};
    with_db(|_dir, settings| {
        let roles = postgres::provision_ephemeral_roles(settings).expect("distinct test roles");
        PersistenceService::bootstrap_postgresql(&roles.runtime).expect("migration-role bootstrap");
        let migration = PostgresSettings {
            url: roles.runtime.migration_url.clone().expect("migration url"),
            migration_url: None,
            schema: roles.runtime.schema.clone(),
            deployment_id: roles.runtime.deployment_id.clone(),
        };
        let alice = login("alice");
        {
            let mut admin = PersistenceService::open_postgresql(&migration).expect("migrator");
            assert!(admin.provision_dev_user(&alice).unwrap());
        }
        let mut runtime = PersistenceService::open_postgresql(&PostgresSettings {
            url: roles.runtime.url.clone(),
            migration_url: None,
            schema: roles.runtime.schema.clone(),
            deployment_id: roles.runtime.deployment_id.clone(),
        })
        .expect("runtime connection");
        assert!(runtime.provision_dev_user(&login("bob")).is_err());
        assert!(
            postgres::runtime_cannot_create_table(&PostgresSettings {
                url: roles.runtime.url.clone(),
                migration_url: None,
                schema: roles.runtime.schema.clone(),
                deployment_id: roles.runtime.deployment_id.clone(),
            })
            .unwrap()
        );
        assert!(runtime.dev_login_allowed(&alice).unwrap());
        let AcquireOccupancy::Granted(auth) = runtime
            .acquire_account_occupancy(
                &alice,
                "attempt-auth-1",
                "credential-auth-1",
                "auth:planted",
                true,
            )
            .unwrap()
        else {
            panic!("acquire");
        };
        assert!(
            !runtime
                .renew_account_occupancy(&alice, auth.generation, "auth:other")
                .unwrap()
                .extended()
        );
        assert!(
            runtime
                .renew_account_occupancy(&alice, auth.generation, "auth:planted")
                .unwrap()
                .extended()
        );
        let mut content = rules();
        content
            .insert_item(ItemContentRule {
                content_id: ContentId::from_raw(30_006),
                stack_limit: 1,
                equip_slot: Some(DurableEquipmentSlot::Weapon),
                retired: false,
            })
            .unwrap();
        runtime.set_durable_content_rules(content);
        let created = runtime.create_character(&alice, "Ada").unwrap();
        assert_eq!(runtime.roster(&alice).unwrap().len(), 1);
        let placed = runtime
            .commit_durable(&DurableCommand {
                key: "practice-sword".into(),
                expected_revisions: vec![(created.character_id, 1)],
                place_new: vec![PlaceNewItem {
                    owner: created.character_id,
                    definition_content_id: ContentId::from_raw(30_006),
                    quantity: 1,
                    location: CharacterItemLocation::Inventory { slot: 0 },
                }],
                moves: Vec::new(),
                retire: Vec::new(),
                narrative: Vec::new(),
                learned: Vec::new(),
                reserved_uses: Vec::new(),
            })
            .unwrap();
        runtime
            .commit_durable(&DurableCommand {
                key: "equip-practice-sword".into(),
                expected_revisions: vec![(created.character_id, 2)],
                place_new: Vec::new(),
                moves: vec![MoveItem {
                    item_instance_id: placed.minted_item_ids[0],
                    to: LiveDestination::Character {
                        character_id: created.character_id,
                        location: CharacterItemLocation::Equipped {
                            slot: DurableEquipmentSlot::Weapon,
                        },
                    },
                }],
                retire: Vec::new(),
                narrative: Vec::new(),
                learned: Vec::new(),
                reserved_uses: Vec::new(),
            })
            .unwrap();
        let cards = runtime.roster_cards(&alice).unwrap();
        assert_eq!(cards[0].equipped.len(), 1);
        claimed(&mut runtime, 1);
        let (lease, _) = granted(runtime.admit(&alice, created.character_id).unwrap());
        assert!(matches!(
            runtime
                .release_account_occupancy(&alice, auth.generation)
                .unwrap(),
            ReleaseOccupancy::GameplayUnresolved
        ));
        assert!(matches!(
            runtime
                .adopt_gameplay_occupancy(&alice, Some("credential-other"), "channel:dest")
                .unwrap(),
            AcquireOccupancy::Refused(OccupancyRefusal::AlreadyLoggedIn)
        ));
        assert_eq!(
            runtime.account_occupancy_generation(&alice).unwrap(),
            Some(auth.generation)
        );
        let AcquireOccupancy::Granted(channel) = runtime
            .adopt_gameplay_occupancy(&alice, Some("credential-auth-1"), "channel:dest")
            .unwrap()
        else {
            panic!("adopt");
        };
        assert!(channel.generation > auth.generation);
        assert!(matches!(
            runtime
                .release_account_occupancy(&alice, auth.generation)
                .unwrap(),
            ReleaseOccupancy::Stale
        ));
        let mut holder = channel.holder;
        let mut generation = channel.generation;
        for index in 0..10 {
            let next_holder = if index % 2 == 0 {
                "channel:odd"
            } else {
                "channel:even"
            };
            let AcquireOccupancy::Granted(next) = runtime
                .adopt_gameplay_occupancy(&alice, None, next_holder)
                .unwrap()
            else {
                panic!("transfer {index}");
            };
            assert!(matches!(
                runtime
                    .release_account_occupancy(&alice, generation)
                    .unwrap(),
                ReleaseOccupancy::Stale
            ));
            generation = next.generation;
            holder = next.holder;
        }
        assert_eq!(holder, "channel:even");
        runtime.release_lease(&lease).unwrap();
        assert!(matches!(
            runtime
                .release_account_occupancy(&alice, generation)
                .unwrap(),
            ReleaseOccupancy::Released
        ));
        let AcquireOccupancy::Granted(again) = runtime
            .acquire_account_occupancy(
                &alice,
                "attempt-auth-2",
                "credential-auth-2",
                "auth:planted",
                true,
            )
            .unwrap()
        else {
            panic!("relogin");
        };
        assert!(again.generation > generation);
        let _ = runtime
            .release_account_occupancy(&alice, again.generation)
            .unwrap();
        drop(runtime);
        let mut restarted = PersistenceService::open_postgresql(&PostgresSettings {
            url: roles.runtime.url.clone(),
            migration_url: None,
            schema: roles.runtime.schema.clone(),
            deployment_id: roles.runtime.deployment_id.clone(),
        })
        .unwrap();
        assert!(restarted.dev_login_allowed(&alice).unwrap());
        assert_eq!(restarted.roster(&alice).unwrap().len(), 1);
    });
}

#[test]
#[ignore = "spawns auth and lobby against PURGATORY_TEST_DATABASE_URL; not Purgatory_dev"]
fn auth_process_continues_into_lobby_and_a_second_login_waits_for_close() {
    with_db(|_dir, settings| {
        let roles = postgres::provision_ephemeral_roles(settings).expect("distinct test roles");
        PersistenceService::bootstrap_postgresql(&roles.runtime).expect("bootstrap");
        let root = std::env::var_os("PURGATORY_L3RA_BIN")
            .map(std::path::PathBuf::from)
            .or_else(|| {
                std::env::var_os("CARGO_TARGET_DIR")
                    .map(|dir| std::path::PathBuf::from(dir).join("debug"))
            })
            .unwrap_or_else(|| {
                std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("../..")
                    .join("target")
                    .join("debug")
            });
        let exe = |name: &str| {
            let file = if cfg!(windows) {
                format!("{name}.exe")
            } else {
                name.to_string()
            };
            root.join(file)
        };
        let auth_bin = exe("purgatory-auth");
        let lobby_bin = exe("purgatory-lobby");
        assert!(
            auth_bin.is_file() && lobby_bin.is_file(),
            "missing {} (set PURGATORY_L3RA_BIN to the directory with purgatory-auth and purgatory-lobby)",
            auth_bin.display()
        );
        let dir = std::env::temp_dir().join(format!("purgatory-l3ra-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let key = dir.join("auth-key.pem");
        let _ = std::fs::remove_file(&key);
        let generated = std::process::Command::new(&auth_bin)
            .arg("--generate-key")
            .arg(&key)
            .output()
            .expect("generate key");
        assert!(generated.status.success(), "{generated:?}");
        let public = String::from_utf8_lossy(&generated.stdout);
        let public = public
            .lines()
            .find_map(|line| line.strip_prefix("PURGATORY_AUTH_PUBLIC_KEYS="))
            .expect("public key")
            .trim()
            .to_string();
        let auth_port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let lobby_port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let runtime = PostgresSettings {
            url: roles.runtime.url.clone(),
            migration_url: None,
            schema: roles.runtime.schema.clone(),
            deployment_id: roles.runtime.deployment_id.clone(),
        };
        let auth = KillOnDrop(
            std::process::Command::new(&auth_bin)
                .env("PURGATORY_AUTH_BIND", format!("127.0.0.1:{auth_port}"))
                .env("PURGATORY_AUTH_SIGNING_KEY_FILE", &key)
                .env("PURGATORY_AUTH_KEY_ID", "k1")
                .env("PURGATORY_DATABASE_URL", &runtime.url)
                .env("PURGATORY_DATABASE_SCHEMA", &runtime.schema)
                .env("PURGATORY_DEPLOYMENT_ID", &runtime.deployment_id)
                .env_remove("PURGATORY_DATABASE_MIGRATION_URL")
                .env_remove("PURGATORY_DATABASE_ADMIN_URL")
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .expect("spawn auth"),
        );
        let shutdown = dir.join("shutdown");
        let _ = std::fs::remove_file(&shutdown);
        let lobby = KillOnDrop(
            std::process::Command::new(&lobby_bin)
                .env("PURGATORY_LOBBY_BIND", format!("127.0.0.1:{lobby_port}"))
                .env(
                    "PURGATORY_LOBBY_PUBLIC_ADDR",
                    format!("127.0.0.1:{lobby_port}"),
                )
                .env("PURGATORY_AUTH_PUBLIC_KEYS", &public)
                .env("PURGATORY_DATABASE_URL", &runtime.url)
                .env("PURGATORY_DATABASE_SCHEMA", &runtime.schema)
                .env("PURGATORY_DEPLOYMENT_ID", &runtime.deployment_id)
                .env("PURGATORY_SHUTDOWN_FILE", &shutdown)
                .env_remove("PURGATORY_DATABASE_MIGRATION_URL")
                .env_remove("PURGATORY_DATABASE_ADMIN_URL")
                .env_remove("PURGATORY_DIRECTOR_URL")
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .expect("spawn lobby"),
        );
        let http = |port: u16, method: &str, path: &str, body: &str| -> (u16, String) {
            let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            let request = format!(
                "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            use std::io::{Read, Write};
            stream.write_all(request.as_bytes()).unwrap();
            let mut response = String::new();
            let _ = stream.read_to_string(&mut response);
            let status = response
                .split_whitespace()
                .nth(1)
                .unwrap_or("0")
                .parse()
                .unwrap_or(0);
            let json = response
                .split_once("\r\n\r\n")
                .map(|(_, body)| body.to_string())
                .unwrap_or_default();
            (status, json)
        };
        let wait = |port: u16, path: &str| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
            loop {
                if http(port, "GET", path, "").0 == 200 {
                    return;
                }
                if std::time::Instant::now() > deadline {
                    panic!("{path} on {port} did not become ready");
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        };
        wait(auth_port, "/healthz");
        wait(lobby_port, "/health");
        assert_eq!(http(lobby_port, "GET", "/ready", "").0, 200);
        let (status, ready_body) = http(lobby_port, "GET", "/v1/status", "");
        assert_eq!(status, 200, "{ready_body}");
        assert!(
            ready_body.contains("\"character_storage\":\"unknown\"")
                || ready_body.contains("\"character_storage\":\"ready\""),
            "{ready_body}"
        );
        let user = format!("player{}", std::process::id() % 10_000);
        let register = format!(r#"{{"username":"{user}","password":"correct horse battery"}}"#);
        let (status, body) = http(auth_port, "POST", "/v1/register", &register);
        assert_eq!(status, 201, "{body}");
        let (status, login_body) = http(auth_port, "POST", "/v1/login", &register);
        assert_eq!(status, 200, "{login_body}");
        let token = login_body
            .split("\"session_token\":\"")
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .expect("session token")
            .to_string();
        let open = format!(r#"{{"kind":"account","token":"{token}"}}"#);
        let (status, first) = http(lobby_port, "POST", "/v1/sessions", &open);
        assert_eq!(status, 200, "{first}");
        let (status, retried) = http(lobby_port, "POST", "/v1/sessions", &open);
        assert_eq!(status, 200, "{retried}");
        assert_eq!(
            first
                .split("\"session_id\":\"")
                .nth(1)
                .unwrap()
                .split('"')
                .next(),
            retried
                .split("\"session_id\":\"")
                .nth(1)
                .unwrap()
                .split('"')
                .next()
        );
        let session_id = first
            .split("\"session_id\":\"")
            .nth(1)
            .unwrap()
            .split('"')
            .next()
            .unwrap()
            .to_string();
        let generation = first
            .split("\"generation\":")
            .nth(1)
            .unwrap()
            .split([',', '}'])
            .next()
            .unwrap()
            .trim()
            .to_string();
        let roster_path = format!("/v1/sessions/{session_id}/roster?generation={generation}");
        let (status, roster) = http(lobby_port, "GET", &roster_path, "");
        assert_eq!(status, 200, "{roster}");
        assert!(roster.contains("\"characters\""), "{roster}");
        let created = format!(r#"{{"generation":{generation},"name":"Ada"}}"#);
        let create_path = format!("/v1/sessions/{session_id}/characters");
        let (status, created_body) = http(lobby_port, "POST", &create_path, &created);
        assert_eq!(status, 200, "{created_body}");
        let (status, roster) = http(lobby_port, "GET", &roster_path, "");
        assert_eq!(status, 200, "{roster}");
        assert!(roster.contains("Ada"), "{roster}");
        let (status, after) = http(lobby_port, "GET", "/v1/status", "");
        assert_eq!(status, 200, "{after}");
        assert!(after.contains("\"character_storage\":\"ready\""), "{after}");
        let (status, second) = http(auth_port, "POST", "/v1/login", &register);
        assert_eq!(status, 409, "{second}");
        assert!(second.contains("account_already_logged_in"), "{second}");
        let close_path = format!("/v1/sessions/{session_id}?generation={generation}");
        let (status, closed) = http(lobby_port, "DELETE", &close_path, "");
        assert_eq!(status, 204, "{closed}");
        let (status, again) = http(auth_port, "POST", "/v1/login", &register);
        assert_eq!(status, 200, "{again}");
        drop(auth);
        drop(lobby);
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn a_channel_claim_releases_abandoned_occupancy_only_after_settlement() {
    use crate::{AcquireOccupancy, OccupancyRefusal};
    with_db(|dir, settings| {
        let mut crashed = open(dir, settings);
        let mut successor = open(dir, settings);
        let generation = claimed(&mut crashed, 1);
        let alice = login("alice");
        let entry = crashed.create_character(&alice, "Alpha").unwrap();
        let held = crashed
            .acquire_account_occupancy(
                &alice,
                "attempt-crash-01",
                "credential-crash",
                "channel:crashed-holder-01",
                true,
            )
            .unwrap();
        let AcquireOccupancy::Granted(grant) = held else {
            panic!("occupancy grant: {held:?}");
        };
        let adopted = crashed
            .adopt_gameplay_occupancy(&alice, None, "channel:crashed-holder-01")
            .unwrap();
        assert!(
            matches!(adopted, AcquireOccupancy::Granted(_)),
            "{adopted:?}"
        );
        let (lease, _) = granted(
            crashed
                .admit_bound(
                    &alice,
                    entry.character_id,
                    Some(&crate::OccupancyBind {
                        generation: grant.generation,
                        holder: "channel:crashed-holder-01".to_string(),
                    }),
                )
                .unwrap(),
        );
        crashed.release_channel(1, generation).unwrap();
        // The lease is still live. A new claim must not free the account.
        let early = successor.claim_channel(1, None).unwrap();
        assert!(matches!(early, crate::ChannelClaim::Claimed { .. }));
        assert_eq!(
            successor.account_occupancy_generation(&alice).unwrap(),
            Some(grant.generation)
        );
        assert!(matches!(
            successor
                .acquire_account_occupancy(
                    &alice,
                    "attempt-crash-02",
                    "credential-next-2",
                    "auth:other",
                    true,
                )
                .unwrap(),
            AcquireOccupancy::Refused(OccupancyRefusal::GameplayUnresolved)
        ));
        crashed.release_lease(&lease).unwrap();
        // The successor already holds the new generation. Renewal finishes
        // the account once the lease is settled, without a second claim.
        let live = match early {
            crate::ChannelClaim::Claimed { generation, .. } => generation,
            other => panic!("expected claim, got {other:?}"),
        };
        successor.renew_channel(1, live).unwrap();
        assert_eq!(
            successor.account_occupancy_generation(&alice).unwrap(),
            None
        );
        let again = successor
            .acquire_account_occupancy(
                &alice,
                "attempt-crash-03",
                "credential-next-3",
                "auth:fresh",
                true,
            )
            .unwrap();
        assert!(
            matches!(again, AcquireOccupancy::Granted(ref next) if next.generation > grant.generation),
            "{again:?}"
        );
    });
}

fn rewind_occupancy(settings: &PostgresSettings, login: &str, assignment: &str) {
    let mut client = postgres::connect_url(&settings.url).unwrap();
    client
        .batch_execute(&format!(
            "SET search_path TO {}; UPDATE account_occupancy SET {assignment} WHERE owner_login = '{login}'",
            settings.schema
        ))
        .unwrap();
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn gameplay_renewal_survives_the_browsing_cap_and_a_stale_generation_does_not() {
    use crate::{AcquireOccupancy, OccupancyRefusal, RenewOccupancy};

    with_db(|dir, settings| {
        let mut channel = open(dir, settings);
        claimed(&mut channel, 1);
        let alice = login("alice");
        let entry = channel.create_character(&alice, "Alpha").unwrap();
        let bob = login("bob");
        let revoked = channel
            .acquire_account_occupancy(
                &bob,
                "attempt-bob-hex",
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "auth:bob-hex",
                true,
            )
            .unwrap();
        let AcquireOccupancy::Granted(revoked) = revoked else {
            panic!("hex grant: {revoked:?}");
        };
        assert_eq!(
            channel
                .renew_account_occupancy(&bob, revoked.generation, "auth:bob-hex")
                .unwrap(),
            RenewOccupancy::Renewed,
            "a development user stays development when the credential is 32 hex"
        );
        channel
            .release_account_occupancy(&bob, revoked.generation)
            .unwrap();
        let held = channel
            .acquire_account_occupancy(
                &alice,
                "attempt-play-02",
                "credential-play",
                "channel:play-holder-01",
                true,
            )
            .unwrap();
        let AcquireOccupancy::Granted(grant) = held else {
            panic!("dev grant: {held:?}");
        };
        assert_eq!(
            channel
                .renew_account_occupancy(&alice, 0, "channel:play-holder-01")
                .unwrap(),
            RenewOccupancy::StaleGeneration
        );
        assert_eq!(
            channel
                .renew_account_occupancy(&alice, grant.generation, "channel:someone-else")
                .unwrap(),
            RenewOccupancy::WrongHolder
        );
        assert_eq!(
            channel
                .renew_account_occupancy(&login("zed"), 1, "channel:play-holder-01")
                .unwrap(),
            RenewOccupancy::Missing
        );
        let adopted = channel
            .adopt_gameplay_occupancy(&alice, None, "channel:play-holder-01")
            .unwrap();
        let AcquireOccupancy::Granted(adopted) = adopted else {
            panic!("adopt: {adopted:?}");
        };
        let (_lease, _) = granted(channel.admit(&alice, entry.character_id).unwrap());
        assert_eq!(
            channel
                .note_account_liveness(&alice, adopted.generation, "channel:play-holder-01")
                .unwrap(),
            crate::LivenessNote::Stale
        );
        assert_eq!(
            channel.account_occupancy_generation(&alice).unwrap(),
            Some(adopted.generation)
        );
        rewind_occupancy(
            settings,
            "alice",
            "created_at = clock_timestamp() - interval '13 hours'",
        );
        assert_eq!(
            channel
                .renew_account_occupancy(&alice, adopted.generation, "channel:play-holder-01")
                .unwrap(),
            RenewOccupancy::Renewed
        );
        assert!(matches!(
            channel
                .acquire_account_occupancy(
                    &alice,
                    "attempt-play-03",
                    "credential-other",
                    "auth:other",
                    true,
                )
                .unwrap(),
            AcquireOccupancy::Refused(OccupancyRefusal::GameplayUnresolved)
        ));
        channel.release_lease(&_lease).unwrap();
        let resumed = channel
            .resume_frontend_occupancy(
                &alice,
                adopted.generation,
                "channel:play-holder-01",
                "lobby:return-01",
            )
            .unwrap()
            .expect("return to the frontend");
        assert!(resumed > adopted.generation);
        assert_eq!(
            channel
                .renew_account_occupancy(&alice, resumed, "lobby:return-01")
                .unwrap(),
            RenewOccupancy::Renewed
        );
        rewind_occupancy(
            settings,
            "alice",
            "created_at = clock_timestamp() - interval '13 hours'",
        );
        assert_eq!(
            channel
                .renew_account_occupancy(&alice, resumed, "lobby:return-01")
                .unwrap(),
            RenewOccupancy::Expired
        );
        let fresh = channel
            .acquire_account_occupancy(
                &alice,
                "attempt-play-04",
                "credential-fresh",
                "auth:fresh",
                true,
            )
            .unwrap();
        assert!(
            matches!(fresh, AcquireOccupancy::Granted(ref next) if next.generation > resumed),
            "{fresh:?}"
        );
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn credential_kind_keeps_development_and_password_sessions_distinct() {
    use crate::accounts::{AccountStore, PostgresAccounts, RegisterOutcome};
    use crate::lifecycle::CHARACTER_LEASE_RENEWAL;
    use crate::{AcquireOccupancy, CredentialKind, RenewOccupancy};
    use std::time::{SystemTime, UNIX_EPOCH};

    with_db(|_dir, settings| {
        let _roles_live = postgres::provision_ephemeral_roles(settings).expect("roles");
        let roles = &_roles_live;
        PersistenceService::bootstrap_postgresql(&roles.runtime).expect("bootstrap");
        let migration = PostgresSettings {
            url: roles.runtime.migration_url.clone().expect("migration url"),
            migration_url: None,
            schema: roles.runtime.schema.clone(),
            deployment_id: roles.runtime.deployment_id.clone(),
        };
        {
            let mut admin = PersistenceService::open_postgresql(&migration).expect("migrator");
            for name in ["alice", "bob"] {
                assert!(admin.provision_dev_user(&login(name)).unwrap());
            }
        }
        let mut channel = PersistenceService::open_postgresql(&roles.runtime).expect("runtime");
        channel.set_durable_content_rules(rules());
        let mut admin_client = postgres::connect_url(&settings.url).unwrap();
        postgres::prepare_schema(&mut admin_client, &roles.runtime.schema, false).unwrap();

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let hash = crate::accounts::contract::HASH;
        let mut auth = PostgresAccounts::open(&roles.runtime).unwrap();
        let register = |auth: &mut PostgresAccounts, name: &str| -> u64 {
            match auth.register(&login(name), hash, now).unwrap() {
                RegisterOutcome::Created { account_id } => account_id,
                other => panic!("{name} was not created: {other:?}"),
            }
        };
        let dana_id = register(&mut auth, "dana");
        register(&mut auth, "evan");
        let fran_id = register(&mut auth, "fran");
        register(&mut auth, "gina");
        let hank_id = register(&mut auth, "hank");

        let shared: crate::accounts::SessionId = [0xab; 16];
        let shared_hex = crate::hex_id(&shared);
        let dev_hex = purgatory_auth_token::random_id_hex().expect("credential");
        assert_eq!(dev_hex.len(), 32);
        assert_ne!(dev_hex, shared_hex);
        auth.open_session(dana_id, shared, [1; 32], now).unwrap();
        let fran_session: crate::accounts::SessionId = [0x11; 16];
        auth.open_session(fran_id, fran_session, [2; 32], now)
            .unwrap();
        let hank_session: crate::accounts::SessionId = [0x22; 16];
        auth.open_session(hank_id, hank_session, [3; 32], now)
            .unwrap();

        let bob = login("bob");
        let holder = "channel:wave1-dev";
        let granted_dev = channel
            .acquire_account_occupancy(&bob, &dev_hex, &dev_hex, holder, true)
            .unwrap();
        let AcquireOccupancy::Granted(dev_grant) = granted_dev else {
            panic!("dev grant: {granted_dev:?}");
        };
        assert_eq!(
            kind_of(&mut admin_client, "bob"),
            CredentialKind::Development.as_str()
        );
        assert_eq!(
            kind_of(&mut admin_client, "dana"),
            CredentialKind::PasswordSession.as_str()
        );
        let auth_holder = crate::stable_process_holder("auth");
        let dana_generation = channel
            .account_occupancy_generation(&login("dana"))
            .unwrap()
            .expect("dana occupancy");
        assert_eq!(
            channel
                .renew_account_occupancy(&login("dana"), dana_generation, &auth_holder)
                .unwrap(),
            RenewOccupancy::Renewed
        );
        assert_eq!(
            channel
                .renew_account_occupancy(&bob, dev_grant.generation, holder)
                .unwrap(),
            RenewOccupancy::Renewed,
            "the real development generator must not be classified as a password session"
        );

        claimed(&mut channel, 1);
        let entry = channel.create_character(&bob, "Bobby").unwrap();
        let (lease, _) = granted(channel.admit(&bob, entry.character_id).unwrap());
        let adopted = channel
            .adopt_gameplay_occupancy(&bob, Some(&dev_hex), holder)
            .unwrap();
        let AcquireOccupancy::Granted(adopted) = adopted else {
            panic!("adopt: {adopted:?}");
        };
        assert_eq!(adopted.generation, dev_grant.generation);
        assert_eq!(CHARACTER_LEASE_RENEWAL, std::time::Duration::from_secs(10));
        let before_lease: SystemTime = admin_client
            .query_one(
                "SELECT expires_at FROM character_leases WHERE owner_login = 'bob'",
                &[],
            )
            .unwrap()
            .get(0);
        for _ in 0..3 {
            channel.renew_lease(&lease).unwrap();
            assert_eq!(
                channel
                    .renew_account_occupancy(&bob, dev_grant.generation, holder)
                    .unwrap(),
                RenewOccupancy::Renewed
            );
        }
        let after_lease: SystemTime = admin_client
            .query_one(
                "SELECT expires_at FROM character_leases WHERE owner_login = 'bob'",
                &[],
            )
            .unwrap()
            .get(0);
        assert!(after_lease > before_lease);
        channel.release_lease(&lease).unwrap();
        channel
            .release_account_occupancy(&bob, dev_grant.generation)
            .unwrap();
        let dana_live: bool = admin_client
            .query_one(
                "SELECT revoked_at IS NULL FROM account_sessions WHERE session_id = $1",
                &[&shared.as_slice()],
            )
            .unwrap()
            .get(0);
        assert!(
            dana_live,
            "development logout must not revoke another account's password session"
        );
        assert_eq!(
            channel
                .renew_account_occupancy(&login("dana"), dana_generation, &auth_holder)
                .unwrap(),
            RenewOccupancy::Renewed
        );

        let bob_password = channel
            .acquire_account_occupancy(&bob, &shared_hex, &shared_hex, holder, true)
            .unwrap();
        let AcquireOccupancy::Granted(bob_again) = bob_password else {
            panic!("second dev grant: {bob_password:?}");
        };
        assert_eq!(
            channel
                .renew_account_occupancy(&bob, bob_again.generation, holder)
                .unwrap(),
            RenewOccupancy::Renewed
        );
        let gina = channel
            .acquire_account_occupancy(
                &login("gina"),
                &shared_hex,
                &shared_hex,
                &auth_holder,
                false,
            )
            .unwrap();
        let AcquireOccupancy::Granted(gina_grant) = gina else {
            panic!("gina grant: {gina:?}");
        };
        assert_eq!(
            channel
                .renew_account_occupancy(&login("gina"), gina_grant.generation, &auth_holder)
                .unwrap(),
            RenewOccupancy::CredentialInconsistent
        );
        let still_live: bool = admin_client
            .query_one(
                "SELECT revoked_at IS NULL FROM account_sessions WHERE session_id = $1",
                &[&shared.as_slice()],
            )
            .unwrap()
            .get(0);
        assert!(still_live);

        let missing_hex = purgatory_auth_token::random_id_hex().unwrap();
        let evan = channel
            .acquire_account_occupancy(
                &login("evan"),
                &missing_hex,
                &missing_hex,
                &auth_holder,
                false,
            )
            .unwrap();
        let AcquireOccupancy::Granted(evan_grant) = evan else {
            panic!("evan grant: {evan:?}");
        };
        assert_eq!(
            kind_of(&mut admin_client, "evan"),
            CredentialKind::PasswordSession.as_str()
        );
        assert_eq!(
            channel
                .renew_account_occupancy(&login("evan"), evan_grant.generation, &auth_holder)
                .unwrap(),
            RenewOccupancy::CredentialMissing
        );

        admin_client
            .execute(
                "UPDATE account_sessions
                 SET revoked_at = floor(extract(epoch FROM clock_timestamp()))::bigint,
                     revoke_reason = 'logout'
                 WHERE session_id = $1",
                &[&fran_session.as_slice()],
            )
            .unwrap();
        let fran_generation = channel
            .account_occupancy_generation(&login("fran"))
            .unwrap()
            .unwrap();
        assert_eq!(
            channel
                .renew_account_occupancy(&login("fran"), fran_generation, &auth_holder)
                .unwrap(),
            RenewOccupancy::CredentialRevoked
        );

        admin_client
            .execute(
                "UPDATE account_sessions SET created_at = 1, expires_at = 2 WHERE session_id = $1",
                &[&hank_session.as_slice()],
            )
            .unwrap();
        let hank_generation = channel
            .account_occupancy_generation(&login("hank"))
            .unwrap()
            .unwrap();
        assert_eq!(
            channel
                .renew_account_occupancy(&login("hank"), hank_generation, &auth_holder)
                .unwrap(),
            RenewOccupancy::CredentialExpired
        );
    });
}

fn kind_of(client: &mut ::postgres::Client, login_name: &str) -> String {
    client
        .query_one(
            "SELECT credential_kind FROM account_occupancy WHERE owner_login = $1",
            &[&login_name],
        )
        .unwrap()
        .get(0)
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn credential_kind_migration_preserves_rows_and_aborts_when_ambiguous() {
    use crate::CredentialKind;

    with_db(|_dir, settings| {
        let roles = postgres::provision_ephemeral_roles(settings).expect("roles");
        let migration = PostgresSettings {
            url: roles.runtime.migration_url.clone().expect("migration url"),
            migration_url: None,
            schema: roles.runtime.schema.clone(),
            deployment_id: roles.runtime.deployment_id.clone(),
        };
        let mut client = postgres::install_schema_prefix(&migration, 10).unwrap();
        client
            .batch_execute(
                "
                INSERT INTO dev_users (login) VALUES ('kept.dev'), ('kept.pw');
                INSERT INTO characters (
                    character_id, owner_login, display_name, name_key, roster_position,
                    persistence_revision, restore_revision, restore_map_authored, restore_point_id
                ) VALUES (
                    '\\x0102030405060708', 'kept.dev', 'Kept', 'kept', 0,
                    1, 1, 'town', 'gate'
                );
                INSERT INTO item_instances (
                    item_instance_id, definition_content_id, quantity, state,
                    owner_character_id, location_kind, equipment_slot
                ) VALUES (
                    '\\x0102030405060709', 1, 1, 'live',
                    '\\x0102030405060708', 'equipped', 'weapon'
                );
                INSERT INTO item_instances (
                    item_instance_id, definition_content_id, quantity, state,
                    owner_character_id, location_kind, inventory_slot
                ) VALUES (
                    '\\x010203040506070a', 1, 1, 'live',
                    '\\x0102030405060708', 'inventory', 0
                );
                INSERT INTO character_leases (
                    owner_login, character_id, generation, expires_at, continuity, holder_channel
                ) VALUES (
                    'kept.dev', '\\x0102030405060708', 4,
                    clock_timestamp() - interval '1 minute', 'settled', 1
                );
                INSERT INTO accounts (login, password_hash, created_at)
                VALUES ('kept.pw', 'fixture-password-hash-0000', 10);
                INSERT INTO account_occupancy (
                    owner_login, generation, credential_id, attempt_id, holder_process_id,
                    phase, created_at, expires_at, liveness_expires_at
                ) VALUES
                ('kept.dev', 2, 'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb',
                 'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb', 'lobby:kept', 'authenticated',
                 clock_timestamp(), clock_timestamp() + interval '1 hour',
                 clock_timestamp() + interval '1 hour'),
                ('kept.pw', 5, 'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb',
                 'attempt-kept-pw-01', 'auth:kept', 'authenticated',
                 clock_timestamp(), clock_timestamp() + interval '1 hour',
                 clock_timestamp() + interval '1 hour');
                ",
            )
            .unwrap();
        postgres::migrate(&mut client).expect("credential kind migration");
        assert_eq!(
            kind_of(&mut client, "kept.dev"),
            CredentialKind::Development.as_str()
        );
        assert_eq!(
            kind_of(&mut client, "kept.pw"),
            CredentialKind::PasswordSession.as_str(),
            "a password account with no session row stays a password credential"
        );
        let counts: (i64, i64, i64) = {
            let row = client
                .query_one(
                    "SELECT
                        (SELECT count(*) FROM characters),
                        (SELECT count(*) FROM item_instances),
                        (SELECT count(*) FROM character_leases)",
                    &[],
                )
                .unwrap();
            (row.get(0), row.get(1), row.get(2))
        };
        assert_eq!(counts, (1, 2, 1));
        let version: i32 = client
            .query_one("SELECT max(version) FROM schema_migrations", &[])
            .unwrap()
            .get(0);
        assert_eq!(version, 13);
        let unbound: bool = client
            .query_one(
                "SELECT authority_credential_id IS NULL
                    AND authority_occupancy_generation IS NULL
                    AND authority_holder IS NULL
                 FROM character_leases WHERE owner_login = 'kept.dev'",
                &[],
            )
            .unwrap()
            .get(0);
        assert!(
            unbound,
            "the binding migration must not invent authority for an existing lease"
        );
        let runtime_user = postgres::database_user(&roles.runtime.url).unwrap();
        postgres::grant_runtime(&mut client, &migration.schema, &runtime_user).unwrap();
        let mut runtime = postgres::connect_url(&roles.runtime.url).unwrap();
        postgres::prepare_schema(&mut runtime, &migration.schema, false).unwrap();
        assert_eq!(
            kind_of(&mut runtime, "kept.dev"),
            CredentialKind::Development.as_str()
        );
        assert_eq!(runtime_count(&mut runtime, "item_instances"), 2);
    });

    with_db(|_dir, settings| {
        let roles = postgres::provision_ephemeral_roles(settings).expect("roles");
        let migration = PostgresSettings {
            url: roles.runtime.migration_url.clone().expect("migration url"),
            migration_url: None,
            schema: roles.runtime.schema.clone(),
            deployment_id: roles.runtime.deployment_id.clone(),
        };
        let mut client = postgres::install_schema_prefix(&migration, 10).unwrap();
        client
            .batch_execute(
                "
                INSERT INTO dev_users (login) VALUES ('own.pw'), ('other.pw');
                INSERT INTO characters (
                    character_id, owner_login, display_name, name_key, roster_position,
                    persistence_revision, restore_revision, restore_map_authored, restore_point_id
                ) VALUES (
                    '\\x0a0b0c0d0e0f1011', 'own.pw', 'Owner', 'owner', 0,
                    1, 1, 'town', 'gate'
                );
                INSERT INTO accounts (login, password_hash, created_at) VALUES
                    ('own.pw', 'fixture-password-hash-0000', 10),
                    ('other.pw', 'fixture-password-hash-0000', 10);
                INSERT INTO account_sessions (
                    session_id, account_id, created_at, expires_at
                ) VALUES (
                    decode('00112233445566778899aabbccddeeff', 'hex'),
                    (SELECT account_id FROM accounts WHERE login = 'own.pw'),
                    10, 20
                );
                INSERT INTO account_occupancy (
                    owner_login, generation, credential_id, attempt_id, holder_process_id,
                    phase, created_at, expires_at, liveness_expires_at
                ) VALUES (
                    'other.pw', 1, '00112233445566778899aabbccddeeff',
                    'attempt-other-01', 'auth:other', 'authenticated',
                    clock_timestamp(), clock_timestamp() + interval '1 hour',
                    clock_timestamp() + interval '1 hour'
                );
                ",
            )
            .unwrap();
        let failed = postgres::migrate(&mut client);
        assert!(
            failed.is_err(),
            "a credential owned by another account must abort the migration"
        );
        let column: bool = client
            .query_one(
                "SELECT EXISTS (
                    SELECT 1 FROM information_schema.columns
                    WHERE table_schema = current_schema()
                      AND table_name = 'account_occupancy'
                      AND column_name = 'credential_kind'
                 )",
                &[],
            )
            .unwrap()
            .get(0);
        assert!(!column, "a failed migration must not leave the new column");
        let version: i32 = client
            .query_one("SELECT max(version) FROM schema_migrations", &[])
            .unwrap()
            .get(0);
        assert_eq!(version, 10);
        assert_eq!(runtime_count(&mut client, "characters"), 1);
        let credential: String = client
            .query_one(
                "SELECT credential_id FROM account_occupancy WHERE owner_login = 'other.pw'",
                &[],
            )
            .unwrap()
            .get(0);
        assert_eq!(credential, "00112233445566778899aabbccddeeff");
    });
}

fn runtime_count(client: &mut ::postgres::Client, table: &str) -> i64 {
    client
        .query_one(&format!("SELECT count(*) FROM {table}"), &[])
        .unwrap()
        .get(0)
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn frontend_silence_expires_after_the_recovery_window() {
    use crate::{AcquireOccupancy, LivenessNote, ReleaseOccupancy};
    use std::time::{Duration, Instant};

    with_db(|dir, settings| {
        let mut lobby = open(dir, settings);
        let alice = login("alice");
        let held = lobby
            .acquire_account_occupancy(
                &alice,
                "attempt-live-01",
                "credential-live",
                "lobby:live-01",
                true,
            )
            .unwrap();
        let AcquireOccupancy::Granted(grant) = held else {
            panic!("grant: {held:?}");
        };
        assert_eq!(
            lobby
                .note_account_liveness(&alice, grant.generation, "lobby:live-01")
                .unwrap(),
            LivenessNote::Noted
        );
        let started = Instant::now();
        std::thread::sleep(Duration::from_secs(46));
        let elapsed = started.elapsed();
        assert!(
            elapsed >= Duration::from_secs(45) && elapsed < Duration::from_secs(70),
            "recovery wait was {elapsed:?}"
        );
        assert_eq!(
            lobby
                .note_account_liveness(&alice, grant.generation, "lobby:live-01")
                .unwrap(),
            LivenessNote::Stale
        );
        assert!(matches!(
            lobby
                .release_account_occupancy(&alice, grant.generation)
                .unwrap(),
            ReleaseOccupancy::Stale | ReleaseOccupancy::Released
        ));
        let next = lobby
            .acquire_account_occupancy(
                &alice,
                "attempt-live-02",
                "credential-next",
                "auth:next",
                true,
            )
            .unwrap();
        assert!(
            matches!(next, AcquireOccupancy::Granted(ref grant) if grant.generation > 1),
            "{next:?}"
        );
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn postgres_restart_still_releases_the_same_generation() {
    use crate::ReleaseOccupancy;

    with_db(|dir, settings| {
        let mut before = open(dir, settings);
        let alice = login("alice");
        let crate::AcquireOccupancy::Granted(grant) = before
            .acquire_account_occupancy(
                &alice,
                "attempt-restart-1",
                "credential-restart",
                "auth:restart",
                true,
            )
            .unwrap()
        else {
            panic!("grant");
        };
        let data = std::env::var("PURGATORY_TEST_PG_DATA").expect("disposable data directory");
        let ctl = std::env::var("PURGATORY_TEST_PG_CTL").expect("pg_ctl for the disposable server");
        let status = std::process::Command::new(ctl)
            .args(["-D", &data, "-w", "restart"])
            .status()
            .expect("restart postgresql");
        assert!(status.success(), "postgresql restart failed");
        let mut after = open(dir, settings);
        assert!(matches!(
            after
                .release_account_occupancy(&alice, grant.generation)
                .unwrap(),
            ReleaseOccupancy::Released
        ));
        assert_eq!(after.account_occupancy_generation(&alice).unwrap(), None);
    });
}

fn dev_play(
    service: &mut PersistenceService,
    who: &str,
    channel: i64,
    holder: &str,
) -> (LeaseAuthority, crate::OccupancyGrant, u64) {
    use crate::AcquireOccupancy;
    let channel_generation = claimed(service, channel);
    let who = login(who);
    let entry = service
        .create_character(&who, &format!("W{who}"))
        .unwrap_or_else(|err| panic!("create {who}: {err}"));
    let held = service
        .acquire_account_occupancy(
            &who,
            &format!("attempt-{who}-1"),
            &format!("cred-{who}-1"),
            holder,
            true,
        )
        .unwrap();
    let AcquireOccupancy::Granted(grant) = held else {
        panic!("{who} occupancy: {held:?}");
    };
    let (lease, _) = granted(
        service
            .admit_bound(
                &who,
                entry.character_id,
                Some(&crate::OccupancyBind {
                    generation: grant.generation,
                    holder: grant.holder.clone(),
                }),
            )
            .unwrap_or_else(|err| panic!("admit {who}: {err}")),
    );
    (lease, grant, channel_generation)
}

fn lease_row(client: &mut ::postgres::Client, who: &str) -> (i64, String, bool) {
    let row = client
        .query_one(
            "SELECT generation, continuity,
                    authority_credential_id IS NOT NULL
             FROM character_leases WHERE owner_login = $1",
            &[&who],
        )
        .unwrap();
    (row.get(0), row.get(1), row.get(2))
}

fn authority_of(client: &mut ::postgres::Client, who: &str) -> Option<(String, i64, String)> {
    let row = client
        .query_opt(
            "SELECT authority_credential_id, authority_occupancy_generation, authority_holder
             FROM character_leases WHERE owner_login = $1",
            &[&who],
        )
        .unwrap()?;
    let credential: Option<String> = row.get(0);
    let generation: Option<i64> = row.get(1);
    let holder: Option<String> = row.get(2);
    Some((credential?, generation?, holder?))
}

fn character_owner(client: &mut ::postgres::Client, who: &str) -> String {
    client
        .query_one(
            "SELECT owner_login FROM characters WHERE owner_login = $1",
            &[&who],
        )
        .unwrap()
        .get(0)
}

fn session_live(client: &mut ::postgres::Client, id: &[u8]) -> bool {
    client
        .query_one(
            "SELECT revoked_at IS NULL AND expires_at > floor(extract(epoch FROM clock_timestamp()))::bigint
             FROM account_sessions WHERE session_id = $1",
            &[&id],
        )
        .unwrap()
        .get(0)
}

/// Wave 1 matrix. Each label is one required recovery case. Generations and
/// process ids are whatever the stores actually assigned.
#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn gameplay_authority_binding_releases_only_the_matching_world_session() {
    use crate::accounts::{AccountStore, OpenSessionOutcome, PostgresAccounts, RegisterOutcome};
    use crate::{
        AcquireOccupancy, LeaseMoveOutcome, OccupancyBind, ReleaseOccupancy, TransferAdmission,
    };
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    with_db(|_dir, settings| {
        let roles_live = postgres::provision_ephemeral_roles(settings).expect("roles");
        let roles = &roles_live;
        PersistenceService::bootstrap_postgresql(&roles.runtime).expect("bootstrap");
        let migration = PostgresSettings {
            url: roles.runtime.migration_url.clone().expect("migration url"),
            migration_url: None,
            schema: roles.runtime.schema.clone(),
            deployment_id: roles.runtime.deployment_id.clone(),
        };
        {
            let mut admin = PersistenceService::open_postgresql(&migration).expect("migrator");
            for name in [
                "alice", "bob", "zed", "cara", "dina", "faye", "gwen", "hope", "iris", "jade",
                "kira", "lena", "mina", "nora", "opal", "quinn", "ruth", "sara",
            ] {
                assert!(admin.provision_dev_user(&login(name)).unwrap(), "{name}");
            }
        }
        let mut home = PersistenceService::open_postgresql(&roles.runtime).expect("runtime");
        home.set_durable_content_rules(rules());
        let mut other = PersistenceService::open_postgresql(&roles.runtime).expect("successor");
        other.set_durable_content_rules(rules());
        let mut watch = PersistenceService::open_postgresql(&roles.runtime).expect("watcher");
        watch.set_durable_content_rules(rules());
        let mut admin = postgres::connect_url(&settings.url).unwrap();
        postgres::prepare_schema(&mut admin, &roles.runtime.schema, false).unwrap();
        let mut runtime_client = postgres::connect_url(&roles.runtime.url).unwrap();
        postgres::prepare_schema(&mut runtime_client, &roles.runtime.schema, false).unwrap();
        let runtime_user: String = runtime_client
            .query_one("SELECT current_user", &[])
            .unwrap()
            .get(0);
        assert!(
            runtime_user.starts_with("p12a_r_"),
            "recovery must run as the restricted runtime role"
        );
        let version: i32 = admin
            .query_one("SELECT max(version) FROM schema_migrations", &[])
            .unwrap()
            .get(0);
        assert_eq!(version, 13, "admission capacity migration");

        // B1. Settled CH1 lease, newer occupancy held for a different channel.
        let (alice_lease, alice_grant, alice_channel) =
            dev_play(&mut home, "alice", 1, "channel:ch1-origin");
        home.release_lease(&alice_lease).unwrap();
        assert!(matches!(
            home.release_account_occupancy(&login("alice"), alice_grant.generation)
                .unwrap(),
            ReleaseOccupancy::Released
        ));
        let alice_next = home
            .acquire_account_occupancy(
                &login("alice"),
                "attempt-alice-2",
                "cred-alice-2",
                "channel:ch2-session",
                true,
            )
            .unwrap();
        let AcquireOccupancy::Granted(alice_next) = alice_next else {
            panic!("B1 next: {alice_next:?}");
        };
        assert_ne!(alice_next.generation, alice_grant.generation, "B1");
        assert_ne!(alice_next.holder, alice_grant.holder, "B1");
        home.release_channel(1, alice_channel).unwrap();
        let alice_live = claimed(&mut other, 1);
        other.renew_channel(1, alice_live).unwrap();
        assert_eq!(
            watch.account_occupancy_generation(&login("alice")).unwrap(),
            Some(alice_next.generation),
            "B1 must not release the newer channel session"
        );

        // B2. Settled CH1 lease, newer session whose holder is also on CH1.
        let (bob_lease, bob_grant, bob_channel) =
            dev_play(&mut home, "bob", 2, "channel:ch1-first");
        home.release_lease(&bob_lease).unwrap();
        assert!(matches!(
            home.release_account_occupancy(&login("bob"), bob_grant.generation)
                .unwrap(),
            ReleaseOccupancy::Released
        ));
        let bob_next = home
            .acquire_account_occupancy(
                &login("bob"),
                "attempt-bob-2",
                "cred-bob-2",
                "channel:ch1-later",
                true,
            )
            .unwrap();
        let AcquireOccupancy::Granted(bob_next) = bob_next else {
            panic!("B2 next: {bob_next:?}");
        };
        assert_ne!(bob_next.generation, bob_grant.generation, "B2");
        home.release_channel(2, bob_channel).unwrap();
        let bob_live = claimed(&mut other, 2);
        other.renew_channel(2, bob_live).unwrap();
        assert_eq!(
            watch.account_occupancy_generation(&login("bob")).unwrap(),
            Some(bob_next.generation),
            "B2 must not release a newer session on the same channel"
        );

        // B3. A healthy lease survives repeated renewal.
        let (zed_lease, zed_grant, zed_channel) = dev_play(&mut home, "zed", 3, "channel:healthy");
        for _ in 0..3 {
            home.renew_channel(3, zed_channel).unwrap();
        }
        assert_eq!(
            watch.account_occupancy_generation(&login("zed")).unwrap(),
            Some(zed_grant.generation),
            "B3"
        );
        let (zed_next, _) = home
            .supersede_bound(
                &zed_lease,
                Some(&OccupancyBind {
                    generation: zed_grant.generation,
                    holder: zed_grant.holder.clone(),
                }),
            )
            .unwrap();
        assert_ne!(zed_next.generation, zed_lease.generation);
        assert_eq!(
            authority_of(&mut admin, "zed").unwrap().1,
            i64::try_from(zed_grant.generation).unwrap(),
            "reconnect keeps the same world session"
        );

        // B4. The previous process's lease expires after the successor claimed.
        let (cara_lease, cara_grant, cara_channel) =
            dev_play(&mut home, "cara", 4, "channel:cara-holder");
        let _ = cara_lease;
        home.release_channel(4, cara_channel).unwrap();
        let cara_live = claimed(&mut other, 4);
        assert_eq!(
            watch.account_occupancy_generation(&login("cara")).unwrap(),
            Some(cara_grant.generation),
            "B4 claim while the lease is live"
        );
        home.expire_lease_for_test(&login("cara")).unwrap();
        other.renew_channel(4, cara_live).unwrap();
        assert_eq!(
            watch.account_occupancy_generation(&login("cara")).unwrap(),
            None,
            "B4 delayed cleanup releases the matching abandoned session"
        );
        assert!(
            authority_of(&mut admin, "cara").is_none(),
            "B4 binding cleared"
        );

        // B5. Return to character selection keeps the new lobby generation.
        let (dina_lease, dina_grant, dina_channel) =
            dev_play(&mut home, "dina", 5, "channel:dina-play");
        home.release_lease(&dina_lease).unwrap();
        let dina_lobby = home
            .resume_frontend_occupancy(
                &login("dina"),
                dina_grant.generation,
                &dina_grant.holder,
                "lobby:dina-return",
            )
            .unwrap()
            .unwrap_or_else(|err| panic!("B5 resume: {err:?}"));
        assert_ne!(dina_lobby, dina_grant.generation, "B5");
        home.renew_channel(5, dina_channel).unwrap();
        assert_eq!(
            watch.account_occupancy_generation(&login("dina")).unwrap(),
            Some(dina_lobby),
            "B5 lobby session survives the old gameplay binding"
        );

        // B6 and B20 use password accounts. B6 is the auth-held session.
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let mut auth = PostgresAccounts::open(&roles.runtime).unwrap();
        let erin_id = match auth
            .register(&login("erin"), crate::accounts::contract::HASH, now)
            .unwrap()
        {
            RegisterOutcome::Created { account_id } => account_id,
            other => panic!("erin register: {other:?}"),
        };
        let erin_first: crate::accounts::SessionId = [0x61; 16];
        assert!(matches!(
            auth.open_session(erin_id, erin_first, [9; 32], now)
                .unwrap(),
            OpenSessionOutcome::Opened
        ));
        let auth_holder = crate::stable_process_holder("auth");
        let erin_generation = watch
            .account_occupancy_generation(&login("erin"))
            .unwrap()
            .expect("erin occupancy");
        let erin_channel = claimed(&mut home, 6);
        let erin_character = home.create_character(&login("erin"), "Werin").unwrap();
        let (erin_lease, _) = granted(
            home.admit_bound(
                &login("erin"),
                erin_character.character_id,
                Some(&OccupancyBind {
                    generation: erin_generation,
                    holder: auth_holder.clone(),
                }),
            )
            .unwrap(),
        );
        home.release_lease(&erin_lease).unwrap();
        assert!(matches!(
            home.release_account_occupancy(&login("erin"), erin_generation)
                .unwrap(),
            ReleaseOccupancy::Released
        ));
        assert!(
            !session_live(&mut admin, &erin_first),
            "B6 first auth session ended"
        );
        let erin_second: crate::accounts::SessionId = [0x62; 16];
        assert!(matches!(
            auth.open_session(erin_id, erin_second, [8; 32], now)
                .unwrap(),
            OpenSessionOutcome::Opened
        ));
        let erin_auth = watch
            .account_occupancy_generation(&login("erin"))
            .unwrap()
            .expect("B6 second auth session");
        assert_ne!(erin_auth, erin_generation, "B6");
        home.renew_channel(6, erin_channel).unwrap();
        assert_eq!(
            watch.account_occupancy_generation(&login("erin")).unwrap(),
            Some(erin_auth),
            "B6 current auth session"
        );
        assert!(session_live(&mut admin, &erin_second), "B6");

        // B7. Unexpired live lease.
        let (_faye_lease, faye_grant, faye_channel) =
            dev_play(&mut home, "faye", 7, "channel:faye");
        home.renew_channel(7, faye_channel).unwrap();
        assert_eq!(
            watch.account_occupancy_generation(&login("faye")).unwrap(),
            Some(faye_grant.generation),
            "B7"
        );
        assert_eq!(lease_row(&mut admin, "faye").1, "live", "B7");

        // B8. Same process, expired live lease. Expiry alone does not release.
        let (_gwen_lease, gwen_grant, gwen_channel) =
            dev_play(&mut home, "gwen", 8, "channel:gwen");
        home.expire_lease_for_test(&login("gwen")).unwrap();
        home.renew_channel(8, gwen_channel).unwrap();
        assert_eq!(
            watch.account_occupancy_generation(&login("gwen")).unwrap(),
            Some(gwen_grant.generation),
            "B8 expiry alone"
        );
        assert_eq!(
            lease_row(&mut admin, "gwen").1,
            "live",
            "B8 still unresolved"
        );

        // B9. Unexpired recovering lease is not abandoned.
        let (_hope_lease, hope_grant, hope_channel) =
            dev_play(&mut home, "hope", 9, "channel:hope");
        admin
            .execute(
                "UPDATE character_leases
                 SET continuity = 'recovering',
                     expires_at = clock_timestamp() + interval '30 seconds'
                 WHERE owner_login = 'hope'",
                &[],
            )
            .unwrap();
        home.renew_channel(9, hope_channel).unwrap();
        assert_eq!(
            watch.account_occupancy_generation(&login("hope")).unwrap(),
            Some(hope_grant.generation),
            "B9"
        );
        assert_eq!(lease_row(&mut admin, "hope").1, "recovering", "B9");

        // B10. Expired live lease of another process, binding still matches.
        let (_iris_lease, iris_grant, iris_channel) =
            dev_play(&mut home, "iris", 10, "channel:iris");
        home.release_channel(10, iris_channel).unwrap();
        home.expire_lease_for_test(&login("iris")).unwrap();
        let _iris_live = claimed(&mut other, 10);
        assert_eq!(
            watch.account_occupancy_generation(&login("iris")).unwrap(),
            None,
            "B10 claim settles and releases the matching session"
        );
        assert!(authority_of(&mut admin, "iris").is_none(), "B10");
        let _ = iris_grant;

        // B11. A second pass is a no-op, and a new healthy lease is kept.
        other.renew_channel(10, _iris_live).unwrap();
        assert_eq!(
            watch.account_occupancy_generation(&login("iris")).unwrap(),
            None,
            "B11 repeated cleanup"
        );
        let iris_again = other
            .acquire_account_occupancy(
                &login("iris"),
                "attempt-iris-2",
                "cred-iris-2",
                "channel:iris-again",
                true,
            )
            .unwrap();
        let AcquireOccupancy::Granted(iris_again) = iris_again else {
            panic!("B11 grant: {iris_again:?}");
        };
        let iris_character = admin
            .query_one(
                "SELECT character_id FROM characters WHERE owner_login = 'iris'",
                &[],
            )
            .unwrap()
            .get::<_, Vec<u8>>(0);
        let iris_id = purgatory_common::CharacterId::from_raw(u64::from_be_bytes(
            iris_character.as_slice().try_into().unwrap(),
        ));
        let _ = granted(
            other
                .admit_bound(
                    &login("iris"),
                    iris_id,
                    Some(&OccupancyBind {
                        generation: iris_again.generation,
                        holder: iris_again.holder.clone(),
                    }),
                )
                .unwrap(),
        );
        other.renew_channel(10, _iris_live).unwrap();
        assert_eq!(
            watch.account_occupancy_generation(&login("iris")).unwrap(),
            Some(iris_again.generation),
            "B11 new healthy session"
        );

        // B12. Login waits while renewal holds the abandoned session, then grants one row.
        let (_kira_lease, kira_grant, kira_channel) =
            dev_play(&mut home, "kira", 12, "channel:kira");
        home.release_channel(12, kira_channel).unwrap();
        let kira_live = claimed(&mut other, 12);
        home.expire_lease_for_test(&login("kira")).unwrap();
        let (entered_tx, entered_rx) = std::sync::mpsc::sync_channel(1);
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        other.set_recovery_barrier(LeaseBarrier {
            entered: entered_tx,
            release: release_rx,
        });
        let renewing = std::thread::spawn(move || {
            let result = other.renew_channel(12, kira_live);
            (other, result)
        });
        entered_rx
            .recv_timeout(Duration::from_secs(15))
            .expect("B12 renewal reached the recovery barrier");
        let runtime_for_login = roles.runtime.clone();
        let logging_in = std::thread::spawn(move || {
            let mut arriving =
                PersistenceService::open_postgresql(&runtime_for_login).expect("login connection");
            arriving.set_durable_content_rules(rules());
            arriving.acquire_account_occupancy(
                &login("kira"),
                "attempt-kira-2",
                "cred-kira-2",
                "channel:kira-new",
                true,
            )
        });
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while watch.sessions_waiting_on_a_lock().unwrap() == 0 {
            assert!(
                std::time::Instant::now() < deadline,
                "B12 login did not wait"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        release_tx.send(()).unwrap();
        let (mut other, renewed) = renewing.join().unwrap();
        renewed.expect("B12 renewal commits");
        let arrived = logging_in.join().unwrap().unwrap();
        let AcquireOccupancy::Granted(arrived) = arrived else {
            panic!("B12 login: {arrived:?}");
        };
        assert!(arrived.generation > kira_grant.generation, "B12");
        assert_eq!(
            watch.account_occupancy_generation(&login("kira")).unwrap(),
            Some(arrived.generation),
            "B12 one live occupancy"
        );
        let rows: i64 = admin
            .query_one(
                "SELECT count(*) FROM account_occupancy WHERE owner_login = 'kira'",
                &[],
            )
            .unwrap()
            .get(0);
        assert_eq!(rows, 1, "B12");

        // B13. Failure after the recovery statements rolls the settlement back.
        let (_lena_lease, lena_grant, lena_channel) =
            dev_play(&mut home, "lena", 13, "channel:lena");
        home.release_channel(13, lena_channel).unwrap();
        let lena_live = claimed(&mut other, 13);
        home.expire_lease_for_test(&login("lena")).unwrap();
        other.fail_next_recovery_commit();
        let failed = other.renew_channel(13, lena_live).unwrap_err();
        assert!(
            failed
                .to_string()
                .contains("injected recovery interruption"),
            "B13 {failed}"
        );
        assert_eq!(
            watch.account_occupancy_generation(&login("lena")).unwrap(),
            Some(lena_grant.generation),
            "B13 occupancy unchanged"
        );
        assert_eq!(
            lease_row(&mut admin, "lena").1,
            "live",
            "B13 lease unchanged"
        );
        assert!(
            authority_of(&mut admin, "lena").is_some(),
            "B13 binding unchanged"
        );

        // B14. The backend dies before commit. Durable state stays as it was.
        let (_mina_lease, mina_grant, mina_channel) =
            dev_play(&mut home, "mina", 14, "channel:mina");
        home.release_channel(14, mina_channel).unwrap();
        let mut victim = PersistenceService::open_postgresql(&roles.runtime).unwrap();
        victim.set_durable_content_rules(rules());
        let mina_live = claimed(&mut victim, 14);
        home.expire_lease_for_test(&login("mina")).unwrap();
        let mina_pid = victim.backend_pid().unwrap();
        let (mina_entered_tx, mina_entered_rx) = std::sync::mpsc::sync_channel(1);
        let (mina_release_tx, mina_release_rx) = std::sync::mpsc::channel();
        victim.set_recovery_barrier(LeaseBarrier {
            entered: mina_entered_tx,
            release: mina_release_rx,
        });
        let interrupting = std::thread::spawn(move || victim.renew_channel(14, mina_live));
        mina_entered_rx
            .recv_timeout(Duration::from_secs(15))
            .expect("B14 reached the barrier");
        let terminated: bool = admin
            .query_one("SELECT pg_terminate_backend($1)", &[&mina_pid])
            .unwrap()
            .get(0);
        assert!(terminated, "B14");
        mina_release_tx.send(()).unwrap();
        let interrupted = interrupting.join().unwrap();
        assert!(
            interrupted.is_err(),
            "B14 commit must fail: {interrupted:?}"
        );
        assert_eq!(
            watch.account_occupancy_generation(&login("mina")).unwrap(),
            Some(mina_grant.generation),
            "B14 occupancy unchanged"
        );
        assert_eq!(
            lease_row(&mut admin, "mina").1,
            "live",
            "B14 lease unchanged"
        );
        assert!(authority_of(&mut admin, "mina").is_some(), "B14");

        // B15. A newer generation of the same login is not the bound generation.
        let (nora_lease, nora_grant, nora_channel) =
            dev_play(&mut home, "nora", 15, "channel:nora-old");
        home.release_lease(&nora_lease).unwrap();
        assert!(matches!(
            home.release_account_occupancy(&login("nora"), nora_grant.generation)
                .unwrap(),
            ReleaseOccupancy::Released
        ));
        let nora_next = home
            .acquire_account_occupancy(
                &login("nora"),
                "attempt-nora-2",
                "cred-nora-2",
                "channel:nora-new",
                true,
            )
            .unwrap();
        let AcquireOccupancy::Granted(nora_next) = nora_next else {
            panic!("B15: {nora_next:?}");
        };
        assert_ne!(nora_next.generation, nora_grant.generation, "B15");
        home.renew_channel(15, nora_channel).unwrap();
        assert_eq!(
            watch.account_occupancy_generation(&login("nora")).unwrap(),
            Some(nora_next.generation),
            "B15"
        );

        // B16. A concurrent owner change waits, then does not land.
        let (_opal_lease, _opal_grant, opal_channel) =
            dev_play(&mut home, "opal", 16, "channel:opal");
        home.release_channel(16, opal_channel).unwrap();
        let opal_live = claimed(&mut other, 16);
        home.expire_lease_for_test(&login("opal")).unwrap();
        let (opal_entered_tx, opal_entered_rx) = std::sync::mpsc::sync_channel(1);
        let (opal_release_tx, opal_release_rx) = std::sync::mpsc::channel();
        other.set_recovery_barrier(LeaseBarrier {
            entered: opal_entered_tx,
            release: opal_release_rx,
        });
        let opal_renew = std::thread::spawn(move || {
            let result = other.renew_channel(16, opal_live);
            (other, result)
        });
        opal_entered_rx
            .recv_timeout(Duration::from_secs(15))
            .expect("B16 barrier");
        let waiter_url = roles.runtime.url.clone();
        let waiter_schema = roles.runtime.schema.clone();
        let owner_wait = std::thread::spawn(move || {
            let mut client = postgres::connect_url(&waiter_url).unwrap();
            postgres::prepare_schema(&mut client, &waiter_schema, false).unwrap();
            let mut tx = client.transaction().unwrap();
            tx.query_one(
                "SELECT owner_login FROM character_leases WHERE owner_login = 'opal' FOR UPDATE",
                &[],
            )
            .unwrap();
            let owner: String = tx
                .query_one(
                    "SELECT owner_login FROM characters WHERE owner_login = 'opal'",
                    &[],
                )
                .unwrap()
                .get(0);
            let rejected = tx.execute(
                "UPDATE characters SET owner_login = 'missing-owner' WHERE owner_login = 'opal'",
                &[],
            );
            let _ = tx.rollback();
            (owner, rejected.is_err())
        });
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while watch.sessions_waiting_on_a_lock().unwrap() == 0 {
            assert!(
                std::time::Instant::now() < deadline,
                "B16 owner change did not wait"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        opal_release_tx.send(()).unwrap();
        let (mut other, opal_result) = opal_renew.join().unwrap();
        opal_result.expect("B16 recovery");
        let (owner_after_wait, rejected) = owner_wait.join().unwrap();
        assert_eq!(owner_after_wait, "opal", "B16");
        assert!(rejected, "B16 foreign owner is rejected");
        assert_eq!(character_owner(&mut admin, "opal"), "opal", "B16");
        assert_eq!(
            watch.account_occupancy_generation(&login("opal")).unwrap(),
            None,
            "B16 abandoned occupancy released"
        );

        // B17. Transfer keeps the credential and retargets the binding.
        let (quinn_lease, quinn_grant, _) = dev_play(&mut home, "quinn", 17, "channel:src-17");
        let _dest_channel = claimed(&mut home, 18);
        let credential_before = quinn_grant.credential_id.clone();
        arm_transfer(&mut home, &quinn_lease);
        let moved = home.move_lease(&lease_move(&quinn_lease, 17, 18)).unwrap();
        let LeaseMoveOutcome::Moved {
            generation: moved_generation,
        } = moved
        else {
            panic!("B17 move: {moved:?}");
        };
        assert_eq!(
            watch.account_occupancy_generation(&login("quinn")).unwrap(),
            Some(quinn_grant.generation),
            "B17 move does not release the world session"
        );
        let bound = authority_of(&mut admin, "quinn").unwrap();
        assert_eq!(bound.0, credential_before, "B17");
        assert_eq!(
            bound.1,
            i64::try_from(quinn_grant.generation).unwrap(),
            "B17"
        );
        assert_eq!(bound.2, quinn_grant.holder, "B17");
        let adopted = home
            .adopt_gameplay_occupancy(&login("quinn"), Some(&credential_before), "channel:dst-17")
            .unwrap();
        let AcquireOccupancy::Granted(adopted) = adopted else {
            panic!("B17 adopt: {adopted:?}");
        };
        assert_ne!(adopted.generation, quinn_grant.generation, "B17");
        let admitted = home
            .admit_transfer_bound(
                &login("quinn"),
                quinn_lease.character_id,
                moved_generation,
                18,
                Some(&OccupancyBind {
                    generation: adopted.generation,
                    holder: adopted.holder.clone(),
                }),
                None,
            )
            .unwrap();
        assert!(matches!(admitted, TransferAdmission::Granted { .. }), "B17");
        let rebound = authority_of(&mut admin, "quinn").unwrap();
        assert_eq!(rebound.0, credential_before, "B17 credential survives");
        assert_eq!(rebound.1, i64::try_from(adopted.generation).unwrap(), "B17");
        assert_eq!(rebound.2, "channel:dst-17", "B17 release owner");
        assert!(matches!(
            home.release_account_occupancy(&login("quinn"), quinn_grant.generation)
                .unwrap(),
            ReleaseOccupancy::Stale
        ));
        assert_eq!(
            watch.account_occupancy_generation(&login("quinn")).unwrap(),
            Some(adopted.generation),
            "B17"
        );

        // B18. A null binding never authorizes release.
        let ruth_channel = claimed(&mut home, 19);
        let ruth = login("ruth");
        let ruth_character = home.create_character(&ruth, "Wruth").unwrap();
        let ruth_held = home
            .acquire_account_occupancy(&ruth, "attempt-ruth-1", "cred-ruth-1", "channel:ruth", true)
            .unwrap();
        let AcquireOccupancy::Granted(ruth_grant) = ruth_held else {
            panic!("B18 grant: {ruth_held:?}");
        };
        let (ruth_lease, _) = granted(
            home.admit_bound(&ruth, ruth_character.character_id, None)
                .unwrap(),
        );
        assert!(
            authority_of(&mut admin, "ruth").is_none(),
            "B18 unbound admission stores no authority"
        );
        home.release_lease(&ruth_lease).unwrap();
        home.renew_channel(19, ruth_channel).unwrap();
        assert_eq!(
            watch.account_occupancy_generation(&ruth).unwrap(),
            Some(ruth_grant.generation),
            "B18 null binding"
        );

        // B19. Occupancy generation and lease generation are different numbers.
        let sara_channel = claimed(&mut home, 20);
        let sara = login("sara");
        let sara_character = home.create_character(&sara, "Wsara").unwrap();
        let first = home
            .acquire_account_occupancy(
                &sara,
                "attempt-sara-1",
                "cred-sara-1",
                "channel:sara-1",
                true,
            )
            .unwrap();
        let AcquireOccupancy::Granted(first) = first else {
            panic!("B19 first: {first:?}");
        };
        assert!(matches!(
            home.release_account_occupancy(&sara, first.generation)
                .unwrap(),
            ReleaseOccupancy::Released
        ));
        let second = home
            .acquire_account_occupancy(
                &sara,
                "attempt-sara-2",
                "cred-sara-2",
                "channel:sara-2",
                true,
            )
            .unwrap();
        let AcquireOccupancy::Granted(second) = second else {
            panic!("B19 second: {second:?}");
        };
        assert_ne!(second.generation, first.generation, "B19");
        let (sara_lease, _) = granted(
            home.admit_bound(
                &sara,
                sara_character.character_id,
                Some(&OccupancyBind {
                    generation: second.generation,
                    holder: second.holder.clone(),
                }),
            )
            .unwrap(),
        );
        let (lease_generation, _, bound) = lease_row(&mut admin, "sara");
        assert_ne!(
            lease_generation,
            i64::try_from(second.generation).unwrap(),
            "B19 lease generation must not be copied from occupancy"
        );
        assert!(bound, "B19");
        assert_eq!(
            authority_of(&mut admin, "sara").unwrap().1,
            i64::try_from(second.generation).unwrap(),
            "B19 binding stores the occupancy generation"
        );
        home.release_channel(20, sara_channel).unwrap();
        home.expire_lease_for_test(&sara).unwrap();
        let _ = sara_lease;
        let _sara_live = claimed(&mut other, 20);
        assert_eq!(
            watch.account_occupancy_generation(&sara).unwrap(),
            None,
            "B19 recovery matches occupancy generation"
        );

        // B20. The old credential must not revoke the replacement password session.
        let tina_id = match auth
            .register(&login("tina"), crate::accounts::contract::HASH, now)
            .unwrap()
        {
            RegisterOutcome::Created { account_id } => account_id,
            other => panic!("tina register: {other:?}"),
        };
        let tina_old: crate::accounts::SessionId = [0x71; 16];
        let tina_new: crate::accounts::SessionId = [0x72; 16];
        assert_ne!(tina_old, tina_new, "B20");
        assert!(matches!(
            auth.open_session(tina_id, tina_old, [4; 32], now).unwrap(),
            OpenSessionOutcome::Opened
        ));
        let tina_generation = watch
            .account_occupancy_generation(&login("tina"))
            .unwrap()
            .expect("tina");
        let tina_channel = claimed(&mut home, 21);
        let tina_character = home.create_character(&login("tina"), "Wtina").unwrap();
        let (tina_lease, _) = granted(
            home.admit_bound(
                &login("tina"),
                tina_character.character_id,
                Some(&OccupancyBind {
                    generation: tina_generation,
                    holder: auth_holder.clone(),
                }),
            )
            .unwrap(),
        );
        home.release_lease(&tina_lease).unwrap();
        assert!(matches!(
            home.release_account_occupancy(&login("tina"), tina_generation)
                .unwrap(),
            ReleaseOccupancy::Released
        ));
        assert!(
            !session_live(&mut admin, &tina_old),
            "B20 old credential ended"
        );
        assert!(matches!(
            auth.open_session(tina_id, tina_new, [5; 32], now).unwrap(),
            OpenSessionOutcome::Opened
        ));
        let tina_live = watch
            .account_occupancy_generation(&login("tina"))
            .unwrap()
            .expect("B20 replacement");
        assert_ne!(tina_live, tina_generation, "B20");
        home.renew_channel(21, tina_channel).unwrap();
        assert!(
            session_live(&mut admin, &tina_new),
            "B20 old binding must not revoke the new password session"
        );
        assert_eq!(
            watch.account_occupancy_generation(&login("tina")).unwrap(),
            Some(tina_live),
            "B20"
        );

        let plan = runtime_client
            .query(
                "EXPLAIN SELECT owner_login, authority_credential_id,
                        authority_occupancy_generation, authority_holder
                 FROM character_leases
                 WHERE holder_channel = 21
                   AND continuity = 'settled'
                   AND expires_at <= clock_timestamp()
                   AND authority_credential_id IS NOT NULL
                 ORDER BY owner_login
                 FOR UPDATE",
                &[],
            )
            .unwrap()
            .into_iter()
            .map(|row| row.get::<_, String>(0))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            !plan.is_empty() && plan.contains("character_leases"),
            "recovery plan: {plan}"
        );
        eprintln!("PURGATORY recovery plan: {plan}");
        let _ = (zed_channel, other);
    });
}

fn claim_with_capacity(service: &mut PersistenceService, channel: i64, capacity: i64) -> u64 {
    service.set_channel_capacity(capacity);
    claimed(service, channel)
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn login_versus_login_on_the_last_slot() {
    use crate::SessionAdmission;
    with_db(|_dir, settings| {
        let mut home = open(_dir, settings);
        let generation = claim_with_capacity(&mut home, 1, 1);
        let settings = settings.clone();
        let alice = login("alice");
        let bob = login("bob");
        let alpha = home.create_character(&alice, "Alpha").unwrap();
        let beta = home.create_character(&bob, "Beta").unwrap();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let mut handles = Vec::new();
        for (who, character) in [(alice, alpha.character_id), (bob, beta.character_id)] {
            let settings = settings.clone();
            let barrier = std::sync::Arc::clone(&barrier);
            handles.push(std::thread::spawn(move || {
                let mut store = PersistenceService::open_postgresql(&settings).unwrap();
                store.set_holder_channel_for_test(1);
                store.remember_channel_for_test(1, generation);
                barrier.wait();
                store.admit(&who, character).unwrap()
            }));
        }
        let outcomes: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        let granted = outcomes
            .iter()
            .filter(|admission| matches!(admission, SessionAdmission::Granted { .. }))
            .count();
        let full = outcomes
            .iter()
            .filter(|admission| matches!(admission, SessionAdmission::Full))
            .count();
        assert_eq!((granted, full), (1, 1), "{outcomes:?}");
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn transfer_versus_transfer_on_the_last_slot() {
    use crate::LeaseMoveOutcome;
    with_db(|dir, settings| {
        let mut source_a = open(dir, settings);
        let mut source_b = open(dir, settings);
        claim_with_capacity(&mut source_a, 1, 1);
        claim_with_capacity(&mut source_b, 2, 1);
        let mut target = open(dir, settings);
        claim_with_capacity(&mut target, 3, 1);
        let alice = login("alice");
        let bob = login("bob");
        let alpha = source_a.create_character(&alice, "Alpha").unwrap();
        let beta = source_b.create_character(&bob, "Beta").unwrap();
        let (alice_lease, _) = granted(source_a.admit(&alice, alpha.character_id).unwrap());
        let (bob_lease, _) = granted(source_b.admit(&bob, beta.character_id).unwrap());
        arm_transfer(&mut source_a, &alice_lease);
        arm_transfer(&mut source_b, &bob_lease);
        let settings = settings.clone();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let mut handles = Vec::new();
        for (lease, from) in [(alice_lease, 1), (bob_lease, 2)] {
            let settings = settings.clone();
            let barrier = std::sync::Arc::clone(&barrier);
            let request = lease_move(&lease, from, 3);
            handles.push(std::thread::spawn(move || {
                let mut director = PersistenceService::open_postgresql(&settings).unwrap();
                barrier.wait();
                director.move_lease(&request).unwrap()
            }));
        }
        let outcomes: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        let moved = outcomes
            .iter()
            .filter(|outcome| matches!(outcome, LeaseMoveOutcome::Moved { .. }))
            .count();
        let full = outcomes
            .iter()
            .filter(|outcome| {
                matches!(
                    outcome,
                    LeaseMoveOutcome::Refused(crate::LeaseMoveRefusal::ChannelFull)
                )
            })
            .count();
        assert_eq!((moved, full), (1, 1), "{outcomes:?}");
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn transfer_versus_ordinary_login_on_the_last_slot() {
    use crate::{LeaseMoveOutcome, SessionAdmission};
    with_db(|dir, settings| {
        let mut source = open(dir, settings);
        let mut target = open(dir, settings);
        claim_with_capacity(&mut source, 1, 4);
        let target_generation = claim_with_capacity(&mut target, 2, 1);
        let alice = login("alice");
        let bob = login("bob");
        let alpha = source.create_character(&alice, "Alpha").unwrap();
        let beta = target.create_character(&bob, "Beta").unwrap();
        let (lease, _) = granted(source.admit(&alice, alpha.character_id).unwrap());
        arm_transfer(&mut source, &lease);
        let settings = settings.clone();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let move_settings = settings.clone();
        let move_barrier = std::sync::Arc::clone(&barrier);
        let request = lease_move(&lease, 1, 2);
        let mover = std::thread::spawn(move || {
            let mut director = PersistenceService::open_postgresql(&move_settings).unwrap();
            move_barrier.wait();
            director.move_lease(&request).unwrap()
        });
        let login_barrier = barrier;
        let login_settings = settings;
        let joiner = std::thread::spawn(move || {
            let mut store = PersistenceService::open_postgresql(&login_settings).unwrap();
            store.set_holder_channel_for_test(2);
            store.remember_channel_for_test(2, target_generation);
            login_barrier.wait();
            store.admit(&bob, beta.character_id).unwrap()
        });
        let moved = mover.join().unwrap();
        let joined = joiner.join().unwrap();
        let move_won = matches!(moved, LeaseMoveOutcome::Moved { .. });
        let login_won = matches!(joined, SessionAdmission::Granted { .. });
        assert!(move_won ^ login_won, "move={moved:?} login={joined:?}");
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn opposite_direction_transfers_both_commit() {
    use crate::LeaseMoveOutcome;
    with_db(|dir, settings| {
        let mut left = open(dir, settings);
        let mut right = open(dir, settings);
        claimed(&mut left, 1);
        claimed(&mut right, 2);
        let alice = login("alice");
        let bob = login("bob");
        let alpha = left.create_character(&alice, "Alpha").unwrap();
        let beta = right.create_character(&bob, "Beta").unwrap();
        let (alice_lease, _) = granted(left.admit(&alice, alpha.character_id).unwrap());
        let (bob_lease, _) = granted(right.admit(&bob, beta.character_id).unwrap());
        arm_transfer(&mut left, &alice_lease);
        arm_transfer(&mut right, &bob_lease);
        let settings = settings.clone();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let mut handles = Vec::new();
        for (lease, from, to) in [(alice_lease, 1, 2), (bob_lease.clone(), 2, 1)] {
            let settings = settings.clone();
            let barrier = std::sync::Arc::clone(&barrier);
            let request = lease_move(&lease, from, to);
            handles.push(std::thread::spawn(move || {
                let mut director = PersistenceService::open_postgresql(&settings).unwrap();
                barrier.wait();
                director.move_lease(&request).unwrap()
            }));
        }
        let outcomes: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        assert!(
            outcomes
                .iter()
                .all(|outcome| matches!(outcome, LeaseMoveOutcome::Moved { .. })),
            "{outcomes:?}"
        );
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn reservation_expiry_cancel_and_a_late_move_change_nothing() {
    use crate::{
        LeaseMoveOutcome, LeaseMoveRefusal, TransferAdmission, TransferProof, TransferRefusal,
    };
    with_db(|dir, settings| {
        let mut source = open(dir, settings);
        let mut target = open(dir, settings);
        let mut director = open(dir, settings);
        claimed(&mut source, 1);
        claimed(&mut target, 2);
        let alice = login("alice");
        let entry = source.create_character(&alice, "Alpha").unwrap();
        let (lease, _) = granted(source.admit(&alice, entry.character_id).unwrap());
        assert_eq!(
            director.move_lease(&lease_move(&lease, 1, 1)).unwrap(),
            LeaseMoveOutcome::Refused(LeaseMoveRefusal::SameChannel)
        );
        arm_transfer(&mut source, &lease);
        assert_eq!(
            source
                .clear_transfer(&lease, "pending-transfer-test")
                .unwrap(),
            TransferProof::StillHeld
        );
        assert_eq!(
            director.move_lease(&lease_move(&lease, 1, 2)).unwrap(),
            LeaseMoveOutcome::Refused(LeaseMoveRefusal::LeaseLost)
        );
        source.renew_lease(&lease).unwrap();
        arm_transfer(&mut source, &lease);
        let LeaseMoveOutcome::Moved { generation } =
            director.move_lease(&lease_move(&lease, 1, 2)).unwrap()
        else {
            panic!("reservation was not created");
        };
        assert_eq!(target.channel_slot_count(2).unwrap(), 1);
        director.expire_lease_for_test(&alice).unwrap();
        assert_eq!(
            target
                .admit_transfer(&alice, entry.character_id, generation, 2)
                .unwrap(),
            TransferAdmission::Refused(TransferRefusal::Expired)
        );
        assert!(matches!(
            source.renew_lease(&lease),
            Err(PersistError::LeaseLost)
        ));
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn a_restarted_destination_consumes_the_reservation_and_the_old_process_cannot() {
    use crate::{LeaseMoveOutcome, TransferAdmission, TransferRefusal};
    with_db(|dir, settings| {
        let mut source = open(dir, settings);
        let mut old_destination = open(dir, settings);
        let mut restarted = open(dir, settings);
        let mut director = open(dir, settings);
        claimed(&mut source, 1);
        let old_generation = claimed(&mut old_destination, 2);
        let alice = login("alice");
        let entry = source.create_character(&alice, "Alpha").unwrap();
        let (lease, _) = granted(source.admit(&alice, entry.character_id).unwrap());
        arm_transfer(&mut source, &lease);
        let LeaseMoveOutcome::Moved { generation } =
            director.move_lease(&lease_move(&lease, 1, 2)).unwrap()
        else {
            panic!("reservation was not created");
        };
        director.expire_channel_for_test(2).unwrap();
        let new_generation = claimed(&mut restarted, 2);
        assert!(new_generation > old_generation);
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let old_barrier = std::sync::Arc::clone(&barrier);
        let alice_old = alice.clone();
        let character = entry.character_id;
        let old = std::thread::spawn(move || {
            old_barrier.wait();
            old_destination
                .admit_transfer(&alice_old, character, generation, 2)
                .unwrap()
        });
        let new_barrier = barrier;
        let alice_new = alice.clone();
        let new = std::thread::spawn(move || {
            new_barrier.wait();
            restarted
                .admit_transfer(&alice_new, character, generation, 2)
                .unwrap()
        });
        let old_result = old.join().unwrap();
        let new_result = new.join().unwrap();
        assert_eq!(
            old_result,
            TransferAdmission::Refused(TransferRefusal::StaleAuthority)
        );
        assert!(matches!(new_result, TransferAdmission::Granted { .. }));
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn the_same_ticket_does_not_create_a_second_lease() {
    use crate::{LeaseMoveOutcome, TransferAdmission};
    with_db(|dir, settings| {
        let mut source = open(dir, settings);
        let mut target = open(dir, settings);
        let mut director = open(dir, settings);
        claimed(&mut source, 1);
        claimed(&mut target, 2);
        let alice = login("alice");
        let entry = source.create_character(&alice, "Alpha").unwrap();
        let (lease, _) = granted(source.admit(&alice, entry.character_id).unwrap());
        arm_transfer(&mut source, &lease);
        let LeaseMoveOutcome::Moved { generation } =
            director.move_lease(&lease_move(&lease, 1, 2)).unwrap()
        else {
            panic!("reservation was not created");
        };
        let first = target
            .admit_transfer_bound(
                &alice,
                entry.character_id,
                generation,
                2,
                None,
                Some("ticket-jti-0001"),
            )
            .unwrap();
        let TransferAdmission::Granted { authority, .. } = first else {
            panic!("first arrival refused: {first:?}");
        };
        let second = target
            .admit_transfer_bound(
                &alice,
                entry.character_id,
                generation,
                2,
                None,
                Some("ticket-jti-0001"),
            )
            .unwrap();
        let TransferAdmission::Granted {
            authority: again, ..
        } = second
        else {
            panic!("same ticket was refused: {second:?}");
        };
        assert_eq!(again.generation, authority.generation);
        assert_eq!(target.channel_slot_count(2).unwrap(), 1);
        let other = target
            .admit_transfer_bound(
                &alice,
                entry.character_id,
                generation,
                2,
                None,
                Some("ticket-jti-0002"),
            )
            .unwrap();
        assert!(matches!(other, TransferAdmission::Refused(_)));
        assert_eq!(target.channel_slot_count(2).unwrap(), 1);
        // The consumed ticket id must not block the next reservation.
        let mut next = open(dir, settings);
        claimed(&mut next, 3);
        arm_transfer(&mut target, &authority);
        let LeaseMoveOutcome::Moved { generation: hopped } =
            director.move_lease(&lease_move(&authority, 2, 3)).unwrap()
        else {
            panic!("second reservation was not created");
        };
        let hopped_in = next
            .admit_transfer_bound(
                &alice,
                entry.character_id,
                hopped,
                3,
                None,
                Some("ticket-jti-0003"),
            )
            .unwrap();
        assert!(matches!(hopped_in, TransferAdmission::Granted { .. }));
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn a_full_channel_does_not_admit_or_revoke_the_password_session() {
    use crate::accounts::{AccountStore, PostgresAccounts, RegisterOutcome};
    use crate::{AcquireOccupancy, RenewOccupancy, SessionAdmission};
    use std::time::{SystemTime, UNIX_EPOCH};
    with_db(|dir, settings| {
        let mut home = open(dir, settings);
        claim_with_capacity(&mut home, 1, 1);
        let bob = login("bob");
        let bob_character = home.create_character(&bob, "Beta").unwrap();
        assert!(matches!(
            home.admit(&bob, bob_character.character_id).unwrap(),
            SessionAdmission::Granted { .. }
        ));
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let mut auth = PostgresAccounts::open(settings).unwrap();
        let account_id = match auth
            .register(&login("carol"), crate::accounts::contract::HASH, now)
            .unwrap()
        {
            RegisterOutcome::Created { account_id } => account_id,
            other => panic!("carol account: {other:?}"),
        };
        let session = [0x44; 16];
        auth.open_session(account_id, session, [9; 32], now)
            .unwrap();
        let credential = crate::hex_id(&session);
        let carol = login("carol");
        let held = home
            .acquire_account_occupancy(&carol, &credential, &credential, "channel:wave2", false)
            .unwrap();
        let AcquireOccupancy::Granted(grant) = held else {
            panic!("password occupancy: {held:?}");
        };
        let character = home.create_character(&carol, "Alpha").unwrap();
        assert_eq!(
            home.admit(&carol, character.character_id).unwrap(),
            SessionAdmission::Full
        );
        assert_eq!(
            home.renew_account_occupancy(&carol, grant.generation, &grant.holder)
                .unwrap(),
            RenewOccupancy::Renewed
        );
        assert_eq!(
            home.account_occupancy_generation(&carol).unwrap(),
            Some(grant.generation)
        );
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn an_uninstalled_admission_returns_authenticated_without_revoking() {
    use crate::{AcquireOccupancy, RenewOccupancy};
    with_db(|dir, settings| {
        let mut home = open(dir, settings);
        claimed(&mut home, 1);
        let alice = login("alice");
        let entry = home.create_character(&alice, "Alpha").unwrap();
        let held = home
            .acquire_account_occupancy(
                &alice,
                "attempt-wave2-install",
                "cred-wave2-install",
                "channel:wave2",
                true,
            )
            .unwrap();
        let AcquireOccupancy::Granted(grant) = held else {
            panic!("occupancy: {held:?}");
        };
        let (lease, _) = granted(
            home.admit_bound(
                &alice,
                entry.character_id,
                Some(&crate::OccupancyBind {
                    generation: grant.generation,
                    holder: grant.holder.clone(),
                }),
            )
            .unwrap(),
        );
        home.abandon_uninstalled(&lease).unwrap();
        assert_eq!(
            home.renew_account_occupancy(&alice, grant.generation, &grant.holder)
                .unwrap(),
            RenewOccupancy::Renewed
        );
        assert_eq!(
            home.account_occupancy_generation(&alice).unwrap(),
            Some(grant.generation)
        );
        let (again, _) = granted(home.admit(&alice, entry.character_id).unwrap());
        assert!(again.generation > lease.generation);
    });
}

/// Wave 3: time the renewal work before combining any of it. The two renewal
/// calls stay separate transactions. The 10 second interval stays.
#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn renewal_cost_is_measured_without_combining_transactions() {
    use std::time::Instant;

    use crate::{
        AcquireOccupancy, CHARACTER_LEASE_RENEWAL, ChannelClaim, LivenessNote, RenewOccupancy,
        SessionAdmission,
    };

    with_db(|dir, settings| {
        assert_eq!(CHARACTER_LEASE_RENEWAL, std::time::Duration::from_secs(10));
        let mut service = open(dir, settings);
        let alice = login("alice");
        let AcquireOccupancy::Granted(session) = service
            .acquire_account_occupancy(
                &alice,
                "attempt-wave3-renew",
                "credential-wave3-renew",
                "lobby:wave3",
                true,
            )
            .unwrap()
        else {
            panic!("occupancy");
        };
        let started = Instant::now();
        let liveness = service
            .note_account_liveness(&alice, session.generation, &session.holder)
            .unwrap();
        let lobby_us = started.elapsed().as_micros();
        assert_eq!(liveness, LivenessNote::Noted);
        let started = Instant::now();
        assert!(service.dev_login_allowed(&alice).unwrap());
        let credential_us = started.elapsed().as_micros();
        let entry = service.create_character(&alice, "Alice").unwrap();
        let ChannelClaim::Claimed { generation, .. } = service.claim_channel(7, None).unwrap()
        else {
            panic!("channel claim");
        };
        let SessionAdmission::Granted {
            authority: Some(lease),
            ..
        } = service.admit(&alice, entry.character_id).unwrap()
        else {
            panic!("admit");
        };
        let started = Instant::now();
        service.renew_lease(&lease).unwrap();
        let lease_us = started.elapsed().as_micros();
        let AcquireOccupancy::Granted(playing) = service
            .adopt_gameplay_occupancy(&alice, Some(&session.credential_id), "channel:wave3")
            .unwrap()
        else {
            panic!("adopt");
        };
        let started = Instant::now();
        assert_eq!(
            service
                .renew_account_occupancy(&alice, playing.generation, &playing.holder)
                .unwrap(),
            RenewOccupancy::Renewed
        );
        let occupancy_us = started.elapsed().as_micros();
        let started = Instant::now();
        service.orphan_settle_for_measure(7).unwrap();
        let orphan_us = started.elapsed().as_micros();
        let started = Instant::now();
        service.renew_channel(7, generation).unwrap();
        let channel_renew_us = started.elapsed().as_micros();

        let mut worker = PersistenceService::open_postgresql(settings).unwrap();
        let authority = lease.clone();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (job_tx, job_rx) = std::sync::mpsc::channel::<()>();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            ready_tx.send(()).unwrap();
            let _ = job_rx.recv();
            let started = Instant::now();
            worker.renew_lease(&authority).unwrap();
            done_tx.send(started.elapsed().as_micros()).unwrap();
        });
        ready_rx.recv().unwrap();
        let enqueued = Instant::now();
        job_tx.send(()).unwrap();
        let worker_sql_us = done_rx.recv().unwrap();
        let worker_total_us = enqueued.elapsed().as_micros();
        let worker_queue_us = worker_total_us.saturating_sub(worker_sql_us);

        let mut holder = PersistenceService::open_postgresql(settings).unwrap();
        let mut contended = PersistenceService::open_postgresql(settings).unwrap();
        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let hold = std::thread::spawn(move || {
            holder
                .hold_channel_lock_for_measure(7, std::time::Duration::from_millis(200), locked_tx)
                .unwrap();
        });
        locked_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("the channel lock was not taken");
        let started = Instant::now();
        contended.renew_channel(7, generation).unwrap();
        let lock_wait_us = started.elapsed().as_micros();
        hold.join().unwrap();
        assert!(
            lock_wait_us >= 150_000,
            "contended channel renew finished without waiting: {lock_wait_us}us"
        );
        eprintln!(
            "WAVE3_RENEWAL lease_renew_us={lease_us} occupancy_renew_us={occupancy_us} credential_check_us={credential_us} lobby_liveness_us={lobby_us} orphan_settle_us={orphan_us} channel_renew_us={channel_renew_us} lock_wait_us={lock_wait_us} worker_queue_us={worker_queue_us} worker_sql_us={worker_sql_us} lease_renewal_interval_s=10"
        );
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn an_admission_ticket_commits_once_and_replays_without_a_second_lease() {
    use crate::{AcquireOccupancy, SessionAdmission};
    with_db(|dir, settings| {
        let mut channel = open(dir, settings);
        let generation = claimed(&mut channel, 1);
        let alice = login("alice");
        let credential = "ab".repeat(16);
        let entry = channel.create_character(&alice, "Ada").unwrap();
        let grant = channel
            .acquire_account_occupancy(&alice, &credential, &credential, "lobby:entry", true)
            .unwrap();
        let AcquireOccupancy::Granted(_) = grant else {
            panic!("lobby occupancy was not granted");
        };
        let jti = "cd".repeat(16);
        let first = channel
            .admit_entry(
                &alice,
                entry.character_id,
                &jti,
                &credential,
                "channel:entry",
            )
            .unwrap();
        let SessionAdmission::Granted {
            authority: Some(authority),
            ..
        } = first.admission
        else {
            panic!("admission did not commit: {:?}", first.admission);
        };
        assert_eq!(authority.generation, 1);
        assert!(first.occupancy_generation.is_some());
        let replay = channel
            .admit_entry(
                &alice,
                entry.character_id,
                &jti,
                &credential,
                "channel:entry",
            )
            .unwrap();
        let SessionAdmission::Granted {
            authority: Some(again),
            ..
        } = replay.admission
        else {
            panic!("replay did not return the lease");
        };
        assert_eq!(again.generation, authority.generation);
        let other = channel
            .admit_entry(
                &alice,
                entry.character_id,
                &"ef".repeat(16),
                &credential,
                "channel:entry",
            )
            .unwrap();
        assert!(matches!(other.admission, SessionAdmission::Held));
        assert!(other.occupancy_generation.is_none());
        let _ = generation;
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn an_empty_development_login_cannot_occupy_a_password_account() {
    use crate::accounts::{AccountStore, PostgresAccounts, RegisterOutcome};
    use crate::{AcquireOccupancy, OccupancyRefusal};
    use std::time::{SystemTime, UNIX_EPOCH};

    with_db(|dir, settings| {
        let mut channel = open(dir, settings);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let mut auth = PostgresAccounts::open(settings).unwrap();
        let created = auth
            .register(&login("carol"), crate::accounts::contract::HASH, now)
            .unwrap();
        assert!(matches!(created, RegisterOutcome::Created { .. }));
        assert!(!channel.dev_login_allowed(&login("carol")).unwrap());
        let refused = channel
            .acquire_account_occupancy(
                &login("carol"),
                "attempt-empty-pw-01",
                "cred-empty-pw-00001",
                "lobby:empty",
                true,
            )
            .unwrap();
        assert!(
            matches!(
                refused,
                AcquireOccupancy::Refused(
                    OccupancyRefusal::NotDevLogin | OccupancyRefusal::Unregistered
                )
            ),
            "empty development login entered a password account: {refused:?}"
        );
        assert_eq!(
            channel
                .account_occupancy_generation(&login("carol"))
                .unwrap(),
            None
        );
    });
}

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn lobby_release_after_admission_keeps_gameplay_occupancy() {
    use crate::{AcquireOccupancy, ReleaseOccupancy, RenewOccupancy, SessionAdmission};

    with_db(|dir, settings| {
        let mut channel = open(dir, settings);
        let _generation = claimed(&mut channel, 1);
        let alice = login("alice");
        let credential = "ab".repeat(16);
        let entry = channel.create_character(&alice, "Ada").unwrap();
        let grant = channel
            .acquire_account_occupancy(&alice, &credential, &credential, "lobby:entry", true)
            .unwrap();
        let AcquireOccupancy::Granted(lobby) = grant else {
            panic!("lobby occupancy was not granted");
        };
        let admitted = channel
            .admit_entry(
                &alice,
                entry.character_id,
                &"cd".repeat(16),
                &credential,
                "channel:entry",
            )
            .unwrap();
        let SessionAdmission::Granted { .. } = admitted.admission else {
            panic!("admission did not commit: {:?}", admitted.admission);
        };
        let gameplay = admitted.occupancy_generation.expect("adopted generation");
        assert_ne!(gameplay, lobby.generation);
        assert_eq!(
            channel
                .release_account_occupancy(&alice, lobby.generation)
                .unwrap(),
            ReleaseOccupancy::Stale
        );
        assert_eq!(
            channel.release_account_occupancy(&alice, gameplay).unwrap(),
            ReleaseOccupancy::GameplayUnresolved
        );
        assert_eq!(
            channel.account_occupancy_generation(&alice).unwrap(),
            Some(gameplay)
        );
        assert_eq!(
            channel
                .renew_account_occupancy(&alice, gameplay, "channel:entry")
                .unwrap(),
            RenewOccupancy::Renewed
        );
    });
}

struct KillOnDrop(std::process::Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
