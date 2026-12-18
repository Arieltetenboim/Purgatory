    use purgatory_common::{CharacterId, DevLogin, ItemInstanceId};
    use purgatory_persistence::{
        ChannelClaim, CharacterItemLocation, DurableCommand, ItemContentRule,
        ItemOwner, LearnedAbilityWrite, NarrativeWrite, PersistError, PersistenceService,
        PlaceNewItem, PostgresSettings, SessionAdmission, drop_test_schema,
    };
    use std::sync::atomic::{AtomicU64, Ordering};

    fn sword() -> ContentId {
        purgatory_common::ITEM_PRACTICE_SWORD
    }

    fn headwear() -> ContentId {
        ContentId::from_raw(30_001)
    }

    #[test]
    fn leased_drop_does_not_change_world_before_commit() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);
        let actor = owner.entity_of(id).unwrap();
        let item = owned_debug_sword(&mut owner, actor);
        let character = CharacterId::from_raw(4);
        owner.lease_for_test(id, character, 1, "dev.local", 1, &[item]);

        owner.apply_input(InputUpdate::Drop {
            connection_id: id,
            request: DropRequest {
                seq: 1,
                item_instance_id: item,
            },
        });
        assert!(rx.try_recv().is_err(), "no success before the commit settles");
        assert!(owner.world().inventory_contains(actor, item));
        assert!(owner.world().world_drop_entity_for_item(item).is_none());
        let staged = owner.take_durable_commits();
        assert_eq!(staged.len(), 1);
        let retry = owner.durable_retry(staged[0].token).expect("pending command");
        assert_eq!(retry.command.key, staged[0].command.key);
        owner.settle_durable(
            staged[0].token,
            Ok(purgatory_persistence::DurableCommandResult {
                revisions: vec![(character, 2)],
                minted_item_ids: Vec::new(),
            }),
        );
        assert_eq!(recv_item(&mut rx), ServerItem::DropAccepted { seq: 1 });
        assert!(!owner.world().inventory_contains(actor, item));
        assert!(owner.world().world_drop_entity_for_item(item).is_some());
    }

    #[test]
    fn leased_full_inventory_and_wrong_slot_do_not_stage() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);
        let actor = owner.entity_of(id).unwrap();
        let potion_item = owned_item(&mut owner, actor, headwear());
        let mut items = vec![potion_item];
        while owner.world().inventory_count(actor) < purgatory_simulation::INVENTORY_CAPACITY {
            items.push(owned_debug_sword(&mut owner, actor));
        }
        let position = owner.world().transform_of(actor).unwrap().position;
        let address = owner.world().address_of(actor).unwrap();
        let (ground, entity) = owner
            .world_mut()
            .spawn_world_drop_item(address, position, sword(), 1, 1)
            .unwrap();
        let character = CharacterId::from_raw(5);
        owner.lease_for_test(id, character, 1, "dev.local", 1, &items);
        owner.durable_items.insert(ground);
        owner.apply_input(InputUpdate::Pickup {
            connection_id: id,
            request: PickupRequest {
                seq: 1,
                target: wire_id(entity),
            },
        });
        assert_eq!(
            recv_item(&mut rx),
            ServerItem::PickupRejected {
                seq: 1,
                reason: PickupRejectReason::InventoryFull,
            }
        );
        assert!(owner.take_durable_commits().is_empty());
        assert!(owner.world().world_drop_entity_for_item(ground).is_some());

        owner.apply_input(InputUpdate::Equip {
            connection_id: id,
            request: EquipRequest {
                seq: 1,
                slot: purgatory_simulation::EquipmentSlot::Weapon as u8,
                item_instance_id: potion_item,
            },
        });
        assert_eq!(
            recv_equipment(&mut rx),
            ServerEquipment::Rejected {
                seq: 1,
                reason: EquipmentRejectReason::SlotMismatch,
            }
        );
        assert!(owner.take_durable_commits().is_empty());
        assert!(owner.world().inventory_contains(actor, potion_item));
    }

    /// Overlapping durable equip: a second equip while the first item is still
    /// reserved must reject with InvalidRequest and stage nothing extra.
    #[test]
    fn overlapping_equip_while_reserved_is_invalid_request() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);
        let actor = owner.entity_of(id).unwrap();
        let first = owned_debug_sword(&mut owner, actor);
        let second = owned_debug_sword(&mut owner, actor);
        let character = CharacterId::from_raw(41);
        owner.lease_for_test(id, character, 1, "dev.local", 1, &[first, second]);

        owner.apply_input(InputUpdate::Equip {
            connection_id: id,
            request: EquipRequest {
                seq: 1,
                slot: purgatory_simulation::EquipmentSlot::Weapon as u8,
                item_instance_id: first,
            },
        });
        assert_eq!(owner.take_durable_commits().len(), 1);
        assert!(rx.try_recv().is_err(), "no accept before settle");

        owner.apply_input(InputUpdate::Equip {
            connection_id: id,
            request: EquipRequest {
                seq: 2,
                slot: purgatory_simulation::EquipmentSlot::Weapon as u8,
                item_instance_id: second,
            },
        });
        assert_eq!(
            recv_equipment(&mut rx),
            ServerEquipment::Rejected {
                seq: 2,
                reason: EquipmentRejectReason::InvalidRequest,
            }
        );
        assert!(
            owner.take_durable_commits().is_empty(),
            "overlapping equip must not stage a second durable command"
        );
        assert!(owner.world().inventory_contains(actor, first));
        assert!(owner.world().inventory_contains(actor, second));
    }

    #[test]
    fn pending_durable_detach_waits_for_the_outcome() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        owner.attach(id);
        let actor = owner.entity_of(id).unwrap();
        let item = owned_debug_sword(&mut owner, actor);
        let character = CharacterId::from_raw(6);
        owner.lease_for_test(id, character, 1, "dev.local", 1, &[item]);
        owner.apply_input(InputUpdate::Drop {
            connection_id: id,
            request: DropRequest {
                seq: 1,
                item_instance_id: item,
            },
        });
        owner.detach(id);
        assert_eq!(owner.entity_of(id), Some(actor));
        let staged = owner.take_durable_commits();
        owner.settle_durable(
            staged[0].token,
            Ok(purgatory_persistence::DurableCommandResult {
                revisions: vec![(character, 2)],
                minted_item_ids: Vec::new(),
            }),
        );
        assert_eq!(owner.entity_of(id), None);
    }

    fn test_settings() -> PostgresSettings {
        let url = std::env::var("PURGATORY_TEST_DATABASE_URL").unwrap_or_default();
        if url.trim().is_empty() {
            panic!("PURGATORY_TEST_DATABASE_URL is unset, so this PostgreSQL test was not executed");
        }
        static SCHEMA_SEQ: AtomicU64 = AtomicU64::new(0);
        let schema = format!(
            "p12a_{}_{}",
            std::process::id(),
            SCHEMA_SEQ.fetch_add(1, Ordering::Relaxed)
        );
        PostgresSettings::for_tests(url, schema).expect("dedicated test database")
    }

    struct Pg {
        service: PersistenceService,
        owner: GameplayOwner,
        login: DevLogin,
        next_connection: u64,
        settings: PostgresSettings,
        generation: u64,
    }

    fn with_db(test: impl FnOnce(&mut Pg)) {
        let settings = test_settings();
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if let Err(err) = PersistenceService::bootstrap_postgresql(&settings) {
                panic!("postgresql bootstrap failed: {err}");
            }
            let mut service = PersistenceService::open_postgresql(&settings).unwrap();
            let owner = GameplayOwner::new();
            service.set_durable_content_rules(owner.durable_content_rules());
            let claim = service.claim_channel(1, None).unwrap();
            let ChannelClaim::Claimed { generation, .. } = claim else {
                panic!("expected a claimed channel");
            };
            let mut pg = Pg {
                service,
                owner,
                login: DevLogin::parse("dev.local").unwrap(),
                next_connection: 1,
                settings: settings.clone(),
                generation,
            };
            test(&mut pg);
        }));
        let dropped = drop_test_schema(&settings);
        if let Err(err) = dropped {
            eprintln!("PURGATORY postgres test schema cleanup failed: {err}");
        }
        if let Err(panic) = outcome {
            std::panic::resume_unwind(panic);
        }
    }

    struct Entered {
        connection: ConnectionId,
        character: CharacterId,
        lease: purgatory_persistence::LeaseAuthority,
        actor: purgatory_simulation::EntityId,
    }

    impl Pg {
        fn enter(&mut self, name: &str) -> Entered {
            let login = self.login.as_str().to_string();
            self.enter_as(&login, name)
        }

        fn enter_as(&mut self, login: &str, name: &str) -> Entered {
            let login = DevLogin::parse(login).unwrap();
            self.service.provision_dev_user(&login).unwrap();
            let created = self.service.create_character(&login, name).unwrap();
            let admission = self.service.admit(&login, created.character_id).unwrap();
            let SessionAdmission::Granted {
                authority: Some(lease),
                restore,
            } = admission
            else {
                panic!("expected a granted lease");
            };
            let connection = ConnectionId::from_raw(self.next_connection);
            self.next_connection += 1;
            let (tx, _rx) = tokio::sync::mpsc::channel(8);
            self.owner
                .enter_restored(
                    connection,
                    *restore,
                    purgatory_simulation::ChannelId::DEFAULT,
                    Some(lease.clone()),
                    None,
                    Some(tx),
                    None,
                )
                .unwrap();
            let actor = self.owner.entity_of(connection).unwrap();
            Entered {
                connection,
                character: created.character_id,
                lease,
                actor,
            }
        }

        fn seed_item(&mut self, entered: &Entered, definition: ContentId, slot: u16) -> ItemInstanceId {
            let revision = self
                .owner
                .bindings
                .get(&entered.connection)
                .unwrap()
                .committed_revision;
            let command = DurableCommand {
                key: format!("seed-{}-{slot}", entered.character.raw()),
                expected_revisions: vec![(entered.character, revision)],
                place_new: vec![PlaceNewItem {
                    owner: entered.character,
                    definition_content_id: definition,
                    quantity: 1,
                    location: CharacterItemLocation::Inventory { slot },
                }],
                moves: Vec::new(),
                retire: Vec::new(),
                narrative: Vec::new(),
                learned: Vec::new(),
            
                reserved_uses: Vec::new(),};
            let result = self
                .service
                .commit_durable_leased(&command, Some(&entered.lease))
                .unwrap();
            let minted = result.minted_item_ids[0];
            let next = result
                .revisions
                .iter()
                .find(|(id, _)| *id == entered.character)
                .unwrap()
                .1;
            let stack_limit = self
                .owner
                .registry
                .item_by_id(definition)
                .unwrap()
                .stack_limit;
            self.owner
                .world_mut()
                .restore_inventory_item(
                    entered.actor,
                    minted,
                    definition,
                    1,
                    stack_limit,
                    slot,
                )
                .unwrap();
            self.owner.lease_for_test(
                entered.connection,
                entered.character,
                next,
                entered.lease.login.as_str(),
                entered.lease.generation,
                &[minted],
            );
            minted
        }

        fn settle_next(&mut self) -> purgatory_persistence::DurableCommandResult {
            let staged = self.owner.take_durable_commits();
            assert_eq!(staged.len(), 1, "expected one staged command");
            let result = self
                .service
                .commit_durable_leased(&staged[0].command, staged[0].lease.as_ref());
            let ok = result.expect("commit");
            self.owner
                .settle_durable(staged[0].token, Ok(ok.clone()));
            ok
        }
    }

    #[test]
    #[ignore]
    fn postgres_12c_drop_pickup_reclaim_and_competition() {
        with_db(|pg| {
            let a = pg.enter("Mira");
            let item = pg.seed_item(&a, sword(), 0);
            pg.owner.apply_input(InputUpdate::Drop {
                connection_id: a.connection,
                request: DropRequest {
                    seq: 1,
                    item_instance_id: item,
                },
            });
            assert!(pg.owner.world().inventory_contains(a.actor, item));
            pg.settle_next();
            assert_eq!(
                pg.service.read_item(item).unwrap().unwrap().owner,
                ItemOwner::Ground
            );
            assert!(pg.owner.world().world_drop_entity_for_item(item).is_some());

            let b = pg.enter_as("dev.other", "Nia");
            move_player_to_entity(&mut pg.owner, b.connection, a.actor);
            let drop = pg.owner.world().world_drop_entity_for_item(item).unwrap();
            pg.owner.apply_input(InputUpdate::Pickup {
                connection_id: a.connection,
                request: PickupRequest {
                    seq: 1,
                    target: wire_id(drop),
                },
            });
            pg.owner.apply_input(InputUpdate::Pickup {
                connection_id: b.connection,
                request: PickupRequest {
                    seq: 1,
                    target: wire_id(drop),
                },
            });
            let staged = pg.owner.take_durable_commits();
            assert_eq!(staged.len(), 1, "the reserved drop accepts one pickup");
            let result = pg
                .service
                .commit_durable_leased(&staged[0].command, staged[0].lease.as_ref())
                .unwrap();
            pg.owner.settle_durable(staged[0].token, Ok(result));
            assert!(pg.owner.world().inventory_contains(a.actor, item));
            assert!(!pg.owner.world().inventory_contains(b.actor, item));
            match pg.service.read_item(item).unwrap().unwrap().owner {
                ItemOwner::Character { character_id, .. } => assert_eq!(character_id, a.character),
                other => panic!("expected A to own the reclaimed item, got {other:?}"),
            }
        });
    }

    fn move_player_to_entity(
        owner: &mut GameplayOwner,
        connection: ConnectionId,
        target: purgatory_simulation::EntityId,
    ) {
        let actor = owner.entity_of(connection).unwrap();
        let position = owner.world().transform_of(target).unwrap().position;
        let address = owner.world().address_of(target).unwrap();
        let _ = owner.world_mut().set_address(actor, address);
        let _ = owner
            .world_mut()
            .set_transform(actor, purgatory_simulation::Transform::from_position(position));
    }

    #[test]
    #[ignore]
    fn postgres_12c_pickup_expiry_crash_and_lost_reply() {
        with_db(|pg| {
            let a = pg.enter("Mira");
            let item = pg.seed_item(&a, sword(), 0);
            pg.owner.apply_input(InputUpdate::Drop {
                connection_id: a.connection,
                request: DropRequest {
                    seq: 1,
                    item_instance_id: item,
                },
            });
            let staged = pg.owner.take_durable_commits();
            let first = pg
                .service
                .commit_durable_leased(&staged[0].command, staged[0].lease.as_ref())
                .unwrap();
            let second = pg
                .service
                .commit_durable_leased(&staged[0].command, staged[0].lease.as_ref())
                .unwrap();
            assert_eq!(first, second, "a lost reply retries the same command key");
            pg.owner.settle_durable(staged[0].token, Ok(second));
            assert!(pg.owner.world().world_drop_entity_for_item(item).is_some());
            assert_eq!(
                pg.owner
                    .world()
                    .inventory_snapshot(a.actor)
                    .into_iter()
                    .filter(|(_, id, _)| *id == item)
                    .count(),
                0
            );

            let b = pg.enter_as("dev.other", "Nia");
            move_player_to_entity(&mut pg.owner, b.connection, a.actor);
            let drop = pg.owner.world().world_drop_entity_for_item(item).unwrap();
            pg.owner.apply_input(InputUpdate::Pickup {
                connection_id: b.connection,
                request: PickupRequest {
                    seq: 1,
                    target: wire_id(drop),
                },
            });
            assert!(
                !pg.owner.stage_ground_expiry(a.connection, item),
                "expiry loses to a reserved pickup"
            );
            pg.settle_next();
            assert!(pg.owner.world().inventory_contains(b.actor, item));
            assert!(!pg.owner.world().inventory_contains(a.actor, item));

            let crashed = item;
            pg.service.release_lease(&a.lease).unwrap();
            pg.service.release_lease(&b.lease).unwrap();
            pg.service.release_channel(1, pg.generation).unwrap();
            let mut restarted =
                PersistenceService::open_postgresql(&pg.settings).unwrap();
            let claim = restarted.claim_channel(1, None).unwrap();
            assert!(matches!(claim, ChannelClaim::Claimed { .. }));
            match restarted.read_item(crashed).unwrap().unwrap().owner {
                ItemOwner::Character { character_id, .. } => {
                    assert_eq!(character_id, b.character)
                }
                other => panic!("pickup commit must survive restart, got {other:?}"),
            }
            let SessionAdmission::Granted { restore, .. } =
                restarted.admit(&pg.login, a.character).unwrap()
            else {
                panic!("A should be readable after the crash");
            };
            assert!(
                restore
                    .items
                    .iter()
                    .all(|row| row.item_instance_id != crashed),
                "a committed pickup must not remain with A"
            );
            let other = DevLogin::parse("dev.other").unwrap();
            let SessionAdmission::Granted { restore, .. } =
                restarted.admit(&other, b.character).unwrap()
            else {
                panic!("B should be readable after the crash");
            };
            assert_eq!(
                restore
                    .items
                    .iter()
                    .filter(|row| row.item_instance_id == crashed)
                    .count(),
                1
            );
        });
    }

    #[test]
    #[ignore]
    fn postgres_12c_crash_after_drop_retires_ground_without_refund() {
        with_db(|pg| {
            let a = pg.enter("Mira");
            let item = pg.seed_item(&a, sword(), 0);
            pg.owner.apply_input(InputUpdate::Drop {
                connection_id: a.connection,
                request: DropRequest {
                    seq: 1,
                    item_instance_id: item,
                },
            });
            let staged = pg.owner.take_durable_commits();
            pg.service
                .commit_durable_leased(&staged[0].command, staged[0].lease.as_ref())
                .unwrap();
            pg.service.release_lease(&a.lease).unwrap();
            pg.service.release_channel(1, pg.generation).unwrap();
            let mut restarted =
                PersistenceService::open_postgresql(&pg.settings).unwrap();
            let claim = restarted.claim_channel(1, None).unwrap();
            assert!(matches!(claim, ChannelClaim::Claimed { retired_ground, .. } if retired_ground >= 1));
            assert_eq!(
                restarted.read_item(item).unwrap().unwrap().owner,
                ItemOwner::Retired
            );
            let SessionAdmission::Granted { restore, .. } =
                restarted.admit(&pg.login, a.character).unwrap()
            else {
                panic!("expected A after the ground sweep");
            };
            assert!(restore.items.iter().all(|row| row.item_instance_id != item));
        });
    }

    #[test]
    #[ignore]
    fn postgres_12c_rejection_stale_lease_and_isolated_characters() {
        with_db(|pg| {
            let a = pg.enter("Mira");
            let item = pg.seed_item(&a, sword(), 0);
            pg.owner.apply_input(InputUpdate::Drop {
                connection_id: a.connection,
                request: DropRequest {
                    seq: 1,
                    item_instance_id: item,
                },
            });
            let staged = pg.owner.take_durable_commits();
            let mut stale = a.lease.clone();
            stale.generation = stale.generation.saturating_add(1);
            let err = pg
                .service
                .commit_durable_leased(&staged[0].command, Some(&stale))
                .unwrap_err();
            assert!(matches!(err, PersistError::LeaseLost));
            pg.owner.settle_durable(staged[0].token, Err(err));
            assert!(pg.owner.world().inventory_contains(a.actor, item));
            assert!(matches!(
                pg.service.read_item(item).unwrap().unwrap().owner,
                ItemOwner::Character { .. }
            ));

            let mut rules = pg.owner.durable_content_rules();
            rules
                .insert_item(ItemContentRule {
                    content_id: sword(),
                    stack_limit: 1,
                    equip_slot: Some(purgatory_persistence::DurableEquipmentSlot::Weapon),
                    retired: true,
                })
                .unwrap();
            pg.service.set_durable_content_rules(rules);
            pg.owner.apply_input(InputUpdate::Equip {
                connection_id: a.connection,
                request: EquipRequest {
                    seq: 1,
                    slot: purgatory_simulation::EquipmentSlot::Weapon as u8,
                    item_instance_id: item,
                },
            });
            let staged = pg.owner.take_durable_commits();
            assert_eq!(staged.len(), 1);
            let err = pg
                .service
                .commit_durable_leased(&staged[0].command, staged[0].lease.as_ref())
                .unwrap_err();
            assert!(matches!(err, PersistError::ContentRejected { .. }));
            pg.owner.settle_durable(staged[0].token, Err(err));
            assert!(pg.owner.world().inventory_contains(a.actor, item));
            assert!(pg
                .owner
                .world()
                .equipment_slot(a.actor, purgatory_simulation::EquipmentSlot::Weapon)
                .is_none());

            pg.service.release_lease(&a.lease).unwrap();
            let sibling = pg.service.create_character(&pg.login, "Nia").unwrap();
            let SessionAdmission::Granted { restore, .. } =
                pg.service.admit(&pg.login, sibling.character_id).unwrap()
            else {
                panic!("the second character should admit after A releases");
            };
            assert!(restore.items.iter().all(|row| row.item_instance_id != item));
            let sibling_lease = purgatory_persistence::LeaseAuthority {
                login: pg.login.clone(),
                character_id: sibling.character_id,
                generation: 2,
            };
            pg.service.release_lease(&sibling_lease).unwrap();
            let SessionAdmission::Granted { restore, .. } =
                pg.service.admit(&pg.login, a.character).unwrap()
            else {
                panic!("A should still be isolated from Nia");
            };
            assert_eq!(
                restore
                    .items
                    .iter()
                    .filter(|row| row.item_instance_id == item)
                    .count(),
                1
            );
        });
    }

    #[test]
    #[ignore]
    fn postgres_12c_dialogue_choice_commits_item_fact_and_ability_once() {
        with_db(|pg| {
            let a = pg.enter("Mira");
            move_player_to_content(&mut pg.owner, a.connection, "npc.welcome.traveler_stayed");
            let traveler = find_content(&pg.owner, "npc.welcome.traveler_stayed");
            pg.owner.apply_input(InputUpdate::InteractOpen {
                connection_id: a.connection,
                target: wire_id(traveler),
            });
            let actor = a.actor;
            let active = pg.owner.dialogues.active(actor).expect("dialogue opened");
            let beat_id = pg
                .owner
                .registry
                .npc_dialogue_by_id(active.npc_content_id)
                .and_then(|dialogue| dialogue.beat(active.beat_index))
                .expect("authored beat")
                .id
                .clone();
            let plan = super::super::dialogue::ChoicePlan {
                accepted: active,
                choice_index: 0,
                next: None,
                actions: vec![
                    purgatory_content::DialogueAction::GiveItem {
                        item_authored: "item.package".into(),
                        quantity: 1,
                    },
                    purgatory_content::DialogueAction::SetFact {
                        fact: "welcome.workshop.package_at_inn".into(),
                        value: true,
                    },
                    purgatory_content::DialogueAction::GrantAbility {
                        ability_authored: "skill.movement.dash".into(),
                    },
                ],
            };
            pg.owner
                .stage_dialogue(a.connection, plan.clone(), Some(beat_id.clone()));
            pg.owner
                .stage_dialogue(a.connection, plan, Some(beat_id.clone()));
            let staged = pg.owner.take_durable_commits();
            assert_eq!(staged.len(), 1, "a repeated choice does not enqueue twice");
            let first = pg
                .service
                .commit_durable_leased(&staged[0].command, staged[0].lease.as_ref())
                .unwrap();
            let second = pg
                .service
                .commit_durable_leased(&staged[0].command, staged[0].lease.as_ref())
                .unwrap();
            assert_eq!(first, second);
            pg.owner.settle_durable(staged[0].token, Ok(second));
            assert_eq!(pg.owner.world().inventory_count(actor), 1);
            assert!(pg.owner.narrative.fact(actor, "welcome.workshop.package_at_inn"));
            let ability = pg
                .owner
                .registry
                .ability("skill.movement.dash")
                .unwrap()
                .id;
            assert!(pg.owner.world().ability_granted(actor, ability));
            pg.service.release_lease(&a.lease).unwrap();
            let SessionAdmission::Granted { restore, .. } =
                pg.service.admit(&pg.login, a.character).unwrap()
            else {
                panic!("restore after the dialogue commit");
            };
            assert_eq!(restore.items.len(), 1);
            assert_eq!(
                restore.narrative.facts.get("welcome.workshop.package_at_inn"),
                Some(&true)
            );
            assert!(restore.narrative.learned_abilities.contains(&ability.raw().unwrap()));
            assert!(restore.narrative.dialogue_heard.iter().any(|(_, beat)| beat == &beat_id));
        });
    }

    #[test]
    #[ignore]
    fn postgres_12c_reconciled_dialogue_resend_does_not_mint_again() {
        with_db(|pg| {
            let a = pg.enter("Mira");
            let (tx, mut rx) = tokio::sync::mpsc::channel(16);
            pg.owner.bindings.get_mut(&a.connection).unwrap().interact = Some(tx);
            move_player_to_content(&mut pg.owner, a.connection, "npc.welcome.traveler_stayed");
            let traveler = find_content(&pg.owner, "npc.welcome.traveler_stayed");
            pg.owner.apply_input(InputUpdate::InteractOpen {
                connection_id: a.connection,
                target: wire_id(traveler),
            });
            while rx.try_recv().is_ok() {}
            let active = pg.owner.dialogues.active(a.actor).expect("dialogue opened");
            let beat_id = pg
                .owner
                .registry
                .npc_dialogue_by_id(active.npc_content_id)
                .and_then(|dialogue| dialogue.beat(active.beat_index))
                .expect("authored beat")
                .id
                .clone();
            let plan = reward_choice(active);
            pg.owner
                .stage_dialogue(a.connection, plan.clone(), Some(beat_id.clone()));
            let staged = pg.owner.take_durable_commits();
            assert_eq!(staged.len(), 1);
            assert!(matches!(
                staged[0].command.place_new[0].location,
                CharacterItemLocation::Inventory { slot: 0 }
            ));
            let committed = pg
                .service
                .commit_durable_leased(&staged[0].command, staged[0].lease.as_ref())
                .unwrap();
            let minted = committed.minted_item_ids[0];
            let stack_limit = pg
                .owner
                .registry
                .item_by_id(headwear())
                .unwrap()
                .stack_limit;
            let (_, slot) = pg
                .owner
                .world_mut()
                .grant_inventory_item(a.actor, headwear(), 1, stack_limit)
                .unwrap();
            assert_eq!(slot, 0, "the reward slot must be occupied so World apply fails");
            pg.owner.settle_durable(staged[0].token, Ok(committed));
            assert!(
                !pg.owner.world().inventory_contains(a.actor, minted),
                "World apply was supposed to fail after the database commit"
            );
            let restore = pg.service.read_owned_restore(a.character).unwrap();
            let revision = restore.character.persistence_revision;
            assert_eq!(restore.items.len(), 1);
            assert_eq!(
                restore.narrative.facts.get("welcome.workshop.package_at_inn"),
                Some(&true)
            );
            assert!(
                restore
                    .narrative
                    .learned_abilities
                    .contains(&purgatory_common::ABILITY_MOVEMENT_DASH.raw().unwrap())
            );
            assert!(pg.owner.complete_reconcile(a.connection, revision, restore));
            let keys = resend_committed_dialogue_choice(
                &mut pg.owner,
                a.connection,
                a.actor,
                active.session_id,
                active.beat_index.raw(),
                plan,
                beat_id,
            );
            assert!(
                keys.is_empty(),
                "resending the committed choice minted a second reward under revision {revision}: {keys:?}"
            );
            assert!(
                dialogue_outcome_was_truthful(&mut rx, active.session_id),
                "reconcile restored the reward without telling the client the choice was resolved"
            );
            assert_reward_state(&pg.owner, a.actor, minted);
            let stored = pg.service.read_owned_restore(a.character).unwrap();
            assert_eq!(stored.items.len(), 1);
            assert_eq!(stored.items[0].item_instance_id, minted);
            assert_eq!(
                stored.narrative.facts.get("welcome.workshop.package_at_inn"),
                Some(&true)
            );
            assert!(
                stored
                    .narrative
                    .learned_abilities
                    .contains(&purgatory_common::ABILITY_MOVEMENT_DASH.raw().unwrap())
            );
        });
    }

    #[test]
    #[ignore]
    fn postgres_12c_expiry_retires_a_live_drop() {
        with_db(|pg| {
            let a = pg.enter("Mira");
            let item = pg.seed_item(&a, sword(), 0);
            pg.owner.apply_input(InputUpdate::Drop {
                connection_id: a.connection,
                request: DropRequest {
                    seq: 1,
                    item_instance_id: item,
                },
            });
            pg.settle_next();
            assert!(pg.owner.stage_ground_expiry(a.connection, item));
            let drop = pg.owner.world().world_drop_entity_for_item(item).unwrap();
            pg.owner.apply_input(InputUpdate::Pickup {
                connection_id: a.connection,
                request: PickupRequest {
                    seq: 1,
                    target: wire_id(drop),
                },
            });
            pg.settle_next();
            assert!(pg.owner.world().world_drop_entity_for_item(item).is_none());
            assert!(!pg.owner.world().inventory_contains(a.actor, item));
            assert_eq!(
                pg.service.read_item(item).unwrap().unwrap().owner,
                ItemOwner::Retired
            );
        });
    }

    #[test]
    #[ignore]
    fn postgres_12c_restart_does_not_restore_ground_time() {
        with_db(|pg| {
            let a = pg.enter("Mira");
            let item = pg.seed_item(&a, sword(), 0);
            pg.owner.apply_input(InputUpdate::Drop {
                connection_id: a.connection,
                request: DropRequest {
                    seq: 1,
                    item_instance_id: item,
                },
            });
            pg.settle_next();
            pg.owner.advance_ground_clock(Duration::from_secs(100));
            pg.service.release_lease(&a.lease).unwrap();
            pg.service.release_channel(1, pg.generation).unwrap();
            let mut restarted =
                PersistenceService::open_postgresql(&pg.settings).unwrap();
            let claim = restarted.claim_channel(1, None).unwrap();
            assert!(matches!(
                claim,
                ChannelClaim::Claimed {
                    retired_ground, ..
                } if retired_ground >= 1
            ));
            assert_eq!(
                restarted.read_item(item).unwrap().unwrap().owner,
                ItemOwner::Retired
            );
            let SessionAdmission::Granted { restore, .. } =
                restarted.admit(&pg.login, a.character).unwrap()
            else {
                panic!("expected the character after restart");
            };
            assert!(restore.items.iter().all(|row| row.item_instance_id != item));
            assert!(
                GameplayOwner::new()
                    .world()
                    .world_drop_entity_for_item(item)
                    .is_none()
            );
        });
    }

    #[test]
    #[ignore]
    fn postgres_12c_expiry_cannot_retire_a_character_item() {
        with_db(|pg| {
            let a = pg.enter("Mira");
            let item = pg.seed_item(&a, sword(), 0);
            pg.owner.apply_input(InputUpdate::Drop {
                connection_id: a.connection,
                request: DropRequest {
                    seq: 1,
                    item_instance_id: item,
                },
            });
            pg.settle_next();
            let drop = pg.owner.world().world_drop_entity_for_item(item).unwrap();
            pg.owner.apply_input(InputUpdate::Pickup {
                connection_id: a.connection,
                request: PickupRequest {
                    seq: 1,
                    target: wire_id(drop),
                },
            });
            pg.settle_next();
            let err = pg
                .service
                .commit_durable_leased(&super::super::durable_play::retire_command(item), None)
                .unwrap_err();
            assert!(matches!(err, PersistError::Conflict { .. }));
            assert!(pg.owner.world().inventory_contains(a.actor, item));
            assert!(matches!(
                pg.service.read_item(item).unwrap().unwrap().owner,
                ItemOwner::Character { .. }
            ));
        });
    }

    #[test]
    #[ignore]
    fn postgres_12c_equip_and_unequip_round_trip() {
        with_db(|pg| {
            let a = pg.enter("Mira");
            let item = pg.seed_item(&a, sword(), 0);
            pg.owner.apply_input(InputUpdate::Equip {
                connection_id: a.connection,
                request: EquipRequest {
                    seq: 1,
                    slot: purgatory_simulation::EquipmentSlot::Weapon as u8,
                    item_instance_id: item,
                },
            });
            pg.settle_next();
            assert_eq!(
                pg.owner
                    .world()
                    .equipment_slot(a.actor, purgatory_simulation::EquipmentSlot::Weapon),
                Some(sword())
            );
            assert!(matches!(
                pg.service.read_item(item).unwrap().unwrap().owner,
                ItemOwner::Character {
                    location: CharacterItemLocation::Equipped { .. },
                    ..
                }
            ));
            pg.owner.apply_input(InputUpdate::Unequip {
                connection_id: a.connection,
                request: UnequipRequest {
                    seq: 2,
                    slot: purgatory_simulation::EquipmentSlot::Weapon as u8,
                },
            });
            pg.settle_next();
            assert!(pg.owner.world().inventory_contains(a.actor, item));
            assert!(pg
                .owner
                .world()
                .equipment_slot(a.actor, purgatory_simulation::EquipmentSlot::Weapon)
                .is_none());
        });
    }

    fn character_restore(
        character: CharacterId,
        items: Vec<purgatory_persistence::ItemRecord>,
    ) -> purgatory_persistence::OwnedRestore {
        purgatory_persistence::OwnedRestore {
            character: purgatory_persistence::PersistentCharacter::new_default(character),
            items,
            narrative: purgatory_persistence::CharacterNarrativeState::default(),
            ability_cooldowns: Vec::new(),
        }
    }

    fn owned_record(
        character: CharacterId,
        item: ItemInstanceId,
        definition: ContentId,
        location: CharacterItemLocation,
    ) -> purgatory_persistence::ItemRecord {
        purgatory_persistence::ItemRecord {
            item_instance_id: item,
            definition_content_id: definition,
            quantity: 1,
            owner: ItemOwner::Character {
                character_id: character,
                location,
            },
        }
    }

    #[test]
    fn reconnect_clears_world_items_before_the_same_ids_return() {
        let mut owner = GameplayOwner::new();
        let character = CharacterId::from_raw(41);
        let inventory_item = ItemInstanceId::from_raw(9_001);
        let equipped_item = ItemInstanceId::from_raw(9_002);
        let restore = character_restore(
            character,
            vec![
                owned_record(
                    character,
                    inventory_item,
                    headwear(),
                    CharacterItemLocation::Inventory { slot: 0 },
                ),
                owned_record(
                    character,
                    equipped_item,
                    sword(),
                    CharacterItemLocation::Equipped {
                        slot: purgatory_persistence::DurableEquipmentSlot::Weapon,
                    },
                ),
            ],
        );
        let lease = purgatory_persistence::LeaseAuthority {
            login: DevLogin::parse("dev.local").unwrap(),
            character_id: character,
            generation: 1,
        };
        owner
            .enter_restored(
                ConnectionId::from_raw(1),
                restore.clone(),
                purgatory_simulation::ChannelId::DEFAULT,
                Some(lease.clone()),
                None,
                None,
                None,
            )
            .unwrap();
        let first_actor = owner.entity_of(ConnectionId::from_raw(1)).unwrap();
        assert!(owner.world().inventory_contains(first_actor, inventory_item));
        assert_eq!(
            owner
                .world()
                .equipped_instance(first_actor, purgatory_simulation::EquipmentSlot::Weapon),
            Some(equipped_item)
        );
        let address = owner.world().address_of(first_actor).unwrap();
        let position = owner.world().transform_of(first_actor).unwrap().position;
        let (ground, _) = owner
            .world_mut()
            .spawn_world_drop_item(address, position, sword(), 1, 1)
            .unwrap();
        owner
            .prepare_logout(ConnectionId::from_raw(1))
            .expect("logout");
        assert!(
            owner.world().item_record(ground).is_some(),
            "a live ground item stays in World when its owner leaves"
        );
        assert!(
            owner.world().item_record(inventory_item).is_none(),
            "logout must drop the inventory record with the actor"
        );
        assert!(owner.world().item_record(equipped_item).is_none());

        let mut partial = restore.clone();
        partial.items[1].quantity = 0;
        let failed = owner.enter_restored(
            ConnectionId::from_raw(2),
            partial,
            purgatory_simulation::ChannelId::DEFAULT,
            Some(lease.clone()),
            None,
            None,
            None,
        );
        assert!(failed.is_err(), "a partial restore must fail closed");
        assert!(
            owner.world().item_record(inventory_item).is_none(),
            "a failed restore must not leave the first item in World"
        );
        assert!(owner.entity_of(ConnectionId::from_raw(2)).is_none());

        owner
            .enter_restored(
                ConnectionId::from_raw(3),
                restore,
                purgatory_simulation::ChannelId::DEFAULT,
                Some(lease),
                None,
                None,
                None,
            )
            .expect("the same item ids can enter after cleanup");
        let actor = owner.entity_of(ConnectionId::from_raw(3)).unwrap();
        assert!(owner.world().inventory_contains(actor, inventory_item));
        assert_eq!(
            owner
                .world()
                .equipped_instance(actor, purgatory_simulation::EquipmentSlot::Weapon),
            Some(equipped_item)
        );
        assert!(owner.world().ability_granted(
            actor,
            purgatory_common::ABILITY_PRACTICE_SWORD_STRIKE
        ));
    }

    #[test]
    fn confirmed_commit_does_not_release_gameplay_when_world_apply_fails() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);
        let actor = owner.entity_of(id).unwrap();
        let item = owned_debug_sword(&mut owner, actor);
        let character = CharacterId::from_raw(42);
        owner.lease_for_test(id, character, 1, "dev.local", 1, &[item]);
        owner.apply_input(InputUpdate::Drop {
            connection_id: id,
            request: DropRequest {
                seq: 1,
                item_instance_id: item,
            },
        });
        let staged = owner.take_durable_commits();
        assert!(owner.world_mut().retire_inventory_instance(actor, item));
        owner.settle_durable(
            staged[0].token,
            Ok(purgatory_persistence::DurableCommandResult {
                revisions: vec![(character, 2)],
                minted_item_ids: Vec::new(),
            }),
        );
        assert!(rx.try_recv().is_err(), "a failed apply must not report success");
        let other = owned_debug_sword(&mut owner, actor);
        owner.durable_items.insert(other);
        owner.apply_input(InputUpdate::Drop {
            connection_id: id,
            request: DropRequest {
                seq: 2,
                item_instance_id: other,
            },
        });
        assert!(
            owner.take_durable_commits().is_empty(),
            "an inconsistent character must not start another mutation"
        );
        assert!(owner.world().inventory_contains(actor, other));
        let committed = character_restore(character, Vec::new());
        assert!(
            owner.complete_reconcile(id, 2, committed),
            "reconcile applies the committed character"
        );
        let mut accepted = false;
        while let Ok(message) = rx.try_recv() {
            match message {
                ServerControl::Item(ServerItem::DropAccepted { seq: 1 }) => accepted = true,
                ServerControl::Item(ServerItem::DropRejected { .. }) => {
                    panic!("a committed drop was described as rolled back: {message:?}")
                }
                ServerControl::Inventory(_) | ServerControl::AbilityGrants(_) => {}
                other => panic!("unexpected reconcile reply: {other:?}"),
            }
        }
        assert!(
            accepted,
            "reconciliation must resolve the committed drop for the client"
        );
        assert!(
            owner.world().world_drop_entity_for_item(item).is_some(),
            "the committed drop is visible before DropAccepted"
        );
        assert!(owner.live_ground.contains_key(&item));
        assert!(
            owner.world().item_record(other).is_none(),
            "an uncommitted runtime item does not survive reconciliation"
        );
        let fresh = owned_debug_sword(&mut owner, actor);
        owner.durable_items.insert(fresh);
        owner.apply_input(InputUpdate::Drop {
            connection_id: id,
            request: DropRequest {
                seq: 2,
                item_instance_id: fresh,
            },
        });
        assert_eq!(owner.take_durable_commits().len(), 1);
    }

    #[test]
    fn two_unknown_commits_stay_on_the_same_key() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);
        let actor = owner.entity_of(id).unwrap();
        let item = owned_debug_sword(&mut owner, actor);
        let character = CharacterId::from_raw(43);
        owner.lease_for_test(id, character, 1, "dev.local", 1, &[item]);
        owner.apply_input(InputUpdate::Drop {
            connection_id: id,
            request: DropRequest {
                seq: 1,
                item_instance_id: item,
            },
        });
        let staged = owner.take_durable_commits();
        let key = staged[0].command.key.clone();
        let token = staged[0].token;
        owner.settle_durable(
            token,
            Err(PersistError::storage(
                "commit outcome unknown: reply was not observed",
            )),
        );
        owner.settle_durable(
            token,
            Err(PersistError::storage(
                "commit outcome unknown: reply was not observed",
            )),
        );
        let again = owner.take_durable_commits();
        assert_eq!(again.len(), 1, "the same command must be resolved again");
        assert_eq!(again[0].token, token);
        assert_eq!(again[0].command.key, key);
        assert!(rx.try_recv().is_err(), "unknown is not success or failure");
        assert!(owner.world().inventory_contains(actor, item));
        owner.settle_durable(
            token,
            Ok(purgatory_persistence::DurableCommandResult {
                revisions: vec![(character, 2)],
                minted_item_ids: Vec::new(),
            }),
        );
        assert_eq!(recv_item(&mut rx), ServerItem::DropAccepted { seq: 1 });
        assert!(owner.world().world_drop_entity_for_item(item).is_some());
        assert!(owner.take_durable_commits().is_empty());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn spawn_durable_commits_reports_first_unknown_before_a_blocked_retry() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(191);
        enter_leased(&mut owner, id, 191);
        let actor = owner.entity_of(id).unwrap();
        let item = owned_debug_sword(&mut owner, actor);
        owner
            .world_mut()
            .equip_item(actor, item, purgatory_simulation::EquipmentSlot::Weapon)
            .unwrap();
        let character = CharacterId::from_raw(191);
        owner.lease_for_test(id, character, 1, "dev.local", 1, &[item]);
        owner.apply_input(InputUpdate::Unequip {
            connection_id: id,
            request: UnequipRequest {
                seq: 1,
                slot: purgatory_simulation::EquipmentSlot::Weapon as u8,
            },
        });
        let (persist, mut calls) =
            super::super::persist::PersistenceHandle::scripted_durable_for_test();
        let (tx, mut life_rx, _input_rx) = gameplay_channels(8, 8);
        super::super::spawn_durable_commits(&mut owner, &persist, &tx);
        let (first_command, first_reply) = calls.recv().await;
        let key = first_command.key.clone();

        let before = horizontal(&owner, id);
        assert_eq!(
            owner.apply_input(command_update(id, cmd(1, MoveAxis::Right, false, false))),
            SeqDecision::Accept,
            "an ordinary in-flight command must not stop control"
        );
        owner.simulate_tick(tick_dt());
        assert!(horizontal(&owner, id) > before);
        assert!(owner.world_mut().grant_ability(actor, dash_id()));
        let move_seq = owner.last_received(id).unwrap();
        assert_eq!(
            owner.apply_input(command_update(
                id,
                cmd(move_seq.saturating_add(1), MoveAxis::Right, false, false),
            )),
            SeqDecision::Accept
        );
        assert_eq!(
            owner.apply_input(InputUpdate::AbilityActivate {
                connection_id: id,
                request: AbilityActivateRequest {
                    seq: 1,
                    input_epoch: 0,
                    input_sequence: move_seq.saturating_add(1),
                    ability_id: dash_id(),
                    selected: None,
                },
            }),
            SeqDecision::Accept
        );
        owner.simulate_tick(tick_dt());
        assert!(owner.world().player_dash_of(actor).is_some());

        first_reply
            .send(Err(PersistError::storage(
                "commit outcome unknown: reply was not observed",
            )))
            .unwrap();
        let event = tokio::time::timeout(std::time::Duration::from_millis(300), life_rx.recv())
            .await
            .expect("first unknown must reach GameplayOwner before the blocked retry")
            .expect("lifecycle event");
        let token = match event {
            LifecycleCmd::SettleDurable { token, result } => {
                assert!(result
                    .as_ref()
                    .err()
                    .is_some_and(super::super::durable_play::commit_outcome_unknown));
                owner.settle_durable(token, result);
                token
            }
            _ => panic!("unexpected lifecycle event"),
        };
        super::super::spawn_durable_commits(&mut owner, &persist, &tx);
        let (second_command, second_reply) = calls.recv().await;
        assert_eq!(second_command.key, key, "the retry must use the stored key");
        let held = horizontal(&owner, id);
        assert_eq!(
            owner.apply_input(command_update(
                id,
                cmd(move_seq.saturating_add(2), MoveAxis::Right, false, false),
            )),
            SeqDecision::Stale
        );
        assert_eq!(
            owner.apply_input(InputUpdate::AbilityActivate {
                connection_id: id,
                request: AbilityActivateRequest {
                    seq: 2,
                    input_epoch: 0,
                    input_sequence: move_seq.saturating_add(2),
                    ability_id: purgatory_common::ABILITY_PRACTICE_SWORD_STRIKE,
                    selected: None,
                },
            }),
            SeqDecision::Stale
        );
        owner.simulate_tick(tick_dt());
        assert_eq!(horizontal(&owner, id), held);
        assert!(owner.world().player_dash_of(actor).is_none());
        assert!(
            owner
                .world()
                .ability_granted(actor, purgatory_common::ABILITY_PRACTICE_SWORD_STRIKE),
            "the old World grant still exists while the retry is blocked"
        );
        second_reply
            .send(Ok(purgatory_persistence::DurableCommandResult {
                revisions: vec![(character, 2)],
                minted_item_ids: Vec::new(),
            }))
            .unwrap();
        match life_rx.recv().await.expect("stored result") {
            LifecycleCmd::SettleDurable { token: settled, result } => {
                assert_eq!(settled, token);
                owner.settle_durable(settled, result);
            }
            _ => panic!("unexpected lifecycle event"),
        }
        assert!(owner.world().inventory_contains(actor, item));
        assert!(
            owner
                .world()
                .equipped_instance(actor, purgatory_simulation::EquipmentSlot::Weapon)
                .is_none()
        );
        assert!(owner.take_durable_commits().is_empty());
        assert_eq!(
            owner.apply_input(command_update(
                id,
                cmd(move_seq.saturating_add(2), MoveAxis::Right, false, false),
            )),
            SeqDecision::Accept,
            "a definite stored result resumes control"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn spawn_durable_commits_stops_unlanded_strike_after_first_unknown() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(192);
        enter_leased(&mut owner, id, 192);
        let actor = owner.entity_of(id).unwrap();
        let item = owned_debug_sword(&mut owner, actor);
        owner.lease_for_test(id, CharacterId::from_raw(192), 1, "dev.local", 1, &[item]);
        owner.apply_input(InputUpdate::Drop {
            connection_id: id,
            request: DropRequest {
                seq: 1,
                item_instance_id: item,
            },
        });
        let dummy = arm_strike_for_next_tick(&mut owner, id);
        let (persist, mut calls) =
            super::super::persist::PersistenceHandle::scripted_durable_for_test();
        let (tx, mut life_rx, _input_rx) = gameplay_channels(8, 8);
        super::super::spawn_durable_commits(&mut owner, &persist, &tx);
        let (first, reply) = calls.recv().await;
        reply
            .send(Err(PersistError::storage(
                "commit outcome unknown: reply was not observed",
            )))
            .unwrap();
        match tokio::time::timeout(std::time::Duration::from_millis(300), life_rx.recv())
            .await
            .expect("first unknown before blocked retry")
            .expect("lifecycle event")
        {
            LifecycleCmd::SettleDurable { token, result } => owner.settle_durable(token, result),
            _ => panic!("unexpected lifecycle event"),
        }
        super::super::spawn_durable_commits(&mut owner, &persist, &tx);
        let (second, _blocked_reply) = calls.recv().await;
        assert_eq!(second.key, first.key);
        owner.simulate_tick(tick_dt());
        assert_eq!(
            owner.world().health_of(dummy).unwrap().current,
            10.0,
            "a strike due on the first uncertain tick must not land"
        );
    }

    fn settle_stored(owner: &mut GameplayOwner, token: u64, character: CharacterId) {
        owner.settle_durable(
            token,
            Ok(purgatory_persistence::DurableCommandResult {
                revisions: vec![(character, 2)],
                minted_item_ids: Vec::new(),
            }),
        );
    }

    #[test]
    fn player_drop_timer_starts_when_the_ground_item_appears() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(201);
        enter_leased(&mut owner, id, 201);
        let actor = owner.entity_of(id).unwrap();
        let item = owned_debug_sword(&mut owner, actor);
        let character = CharacterId::from_raw(201);
        owner.lease_for_test(id, character, 1, "dev.local", 1, &[item]);
        owner.apply_input(InputUpdate::Drop {
            connection_id: id,
            request: DropRequest {
                seq: 1,
                item_instance_id: item,
            },
        });
        let staged = owner.take_durable_commits();
        owner.advance_ground_clock(Duration::from_secs(200));
        assert!(
            owner.take_durable_commits().is_empty(),
            "the timer must not run before the committed drop is in World"
        );
        settle_stored(&mut owner, staged[0].token, character);
        assert!(owner.world().world_drop_entity_for_item(item).is_some());
        owner.advance_ground_clock(Duration::from_secs(200) - Duration::from_nanos(1));
        assert!(owner.take_durable_commits().is_empty());
        assert!(owner.world().world_drop_entity_for_item(item).is_some());
        owner.detach(id);
        assert!(owner.bindings.is_empty());
        owner.advance_ground_clock(Duration::from_nanos(1));
        let due = owner.take_durable_commits();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].command.key, format!("retire-{}", item.raw()));
        assert!(due[0].lease.is_none());
        settle_stored(&mut owner, due[0].token, character);
        assert!(owner.world().world_drop_entity_for_item(item).is_none());
    }

    #[test]
    fn player_drop_is_collectible_by_anyone_immediately() {
        let mut owner = GameplayOwner::new();
        let dropper = ConnectionId::from_raw(202);
        let other = ConnectionId::from_raw(203);
        enter_leased(&mut owner, dropper, 202);
        enter_leased(&mut owner, other, 203);
        let dropper_actor = owner.entity_of(dropper).unwrap();
        let first = owned_debug_sword(&mut owner, dropper_actor);
        let second = owned_debug_sword(&mut owner, dropper_actor);
        owner.lease_for_test(dropper, CharacterId::from_raw(202), 1, "dev.local", 1, &[first, second]);
        owner.lease_for_test(other, CharacterId::from_raw(203), 1, "dev.other", 1, &[]);
        for (seq, item) in [(1u32, first), (2, second)] {
            owner.apply_input(InputUpdate::Drop {
                connection_id: dropper,
                request: DropRequest {
                    seq,
                    item_instance_id: item,
                },
            });
            let staged = owner.take_durable_commits();
            settle_stored(&mut owner, staged[0].token, CharacterId::from_raw(202));
        }
        move_player_to_entity(&mut owner, other, dropper_actor);
        let other_target = owner.world().world_drop_entity_for_item(first).unwrap();
        owner.apply_input(InputUpdate::Pickup {
            connection_id: other,
            request: PickupRequest {
                seq: 1,
                target: wire_id(other_target),
            },
        });
        assert_eq!(owner.take_durable_commits().len(), 1, "another character");
        let own_target = owner.world().world_drop_entity_for_item(second).unwrap();
        owner.apply_input(InputUpdate::Pickup {
            connection_id: dropper,
            request: PickupRequest {
                seq: 1,
                target: wire_id(own_target),
            },
        });
        assert_eq!(owner.take_durable_commits().len(), 1, "the former owner");
    }

    fn fund_ids(owner: &mut GameplayOwner, start: u64, count: u64) {
        let ids = (start..start + count)
            .map(purgatory_common::ItemInstanceId::from_raw)
            .collect();
        owner.install_reserved_ids_for_test(ids);
    }

    fn settle_ground_retires(owner: &mut GameplayOwner) {
        let staged = owner.take_durable_commits();
        for submit in staged {
            owner.settle_durable(
                submit.token,
                Ok(purgatory_persistence::DurableCommandResult {
                    revisions: Vec::new(),
                    minted_item_ids: Vec::new(),
                }),
            );
        }
    }

    #[test]
    fn monster_loot_opens_to_other_characters_at_40_seconds() {
        let mut owner = GameplayOwner::new();
        fund_ids(&mut owner, 80_000, 2);
        let killer = ConnectionId::from_raw(204);
        let other = ConnectionId::from_raw(205);
        enter_leased(&mut owner, killer, 204);
        enter_leased(&mut owner, other, 205);
        let killer_id = CharacterId::from_raw(204);
        let actor = owner.entity_of(killer).unwrap();
        owner.lease_for_test(killer, killer_id, 1, "dev.local", 1, &[]);
        owner.lease_for_test(other, CharacterId::from_raw(205), 1, "dev.other", 1, &[]);
        let position = owner.world().transform_of(actor).unwrap().position;
        let address = owner.world().address_of(actor).unwrap();
        move_player_to_entity(&mut owner, other, actor);
        let early = owner
            .manifest_monster_loot(killer_id, address, position, sword(), 1)
            .unwrap();
        owner.apply_input(InputUpdate::Pickup {
            connection_id: killer,
            request: PickupRequest {
                seq: 1,
                target: wire_id(owner.world().world_drop_entity_for_item(early).unwrap()),
            },
        });
        assert_eq!(owner.take_durable_commits().len(), 1, "the killer");
        let late = owner
            .manifest_monster_loot(killer_id, address, position, sword(), 1)
            .unwrap();
        let late_entity = owner.world().world_drop_entity_for_item(late).unwrap();
        owner.apply_input(InputUpdate::Pickup {
            connection_id: other,
            request: PickupRequest {
                seq: 1,
                target: wire_id(late_entity),
            },
        });
        assert!(matches!(
            owner.bindings.get(&other).unwrap().last_pickup_result,
            Some(ServerItem::PickupRejected {
                reason: PickupRejectReason::StateBlocked,
                ..
            })
        ));
        assert!(owner.take_durable_commits().is_empty());
        owner.advance_ground_clock(Duration::from_secs(40) - Duration::from_nanos(1));
        owner.apply_input(InputUpdate::Pickup {
            connection_id: other,
            request: PickupRequest {
                seq: 2,
                target: wire_id(late_entity),
            },
        });
        assert!(owner.take_durable_commits().is_empty());
        owner.advance_ground_clock(Duration::from_nanos(1));
        owner.apply_input(InputUpdate::Pickup {
            connection_id: other,
            request: PickupRequest {
                seq: 3,
                target: wire_id(late_entity),
            },
        });
        assert_eq!(owner.take_durable_commits().len(), 1, "public at 40 seconds");
    }

    #[test]
    fn ground_expiry_is_bounded_and_stops_when_channel_authority_is_stale() {
        let mut owner = GameplayOwner::new();
        fund_ids(&mut owner, 81_000, 20);
        let killer = CharacterId::from_raw(206);
        let address = purgatory_common::WorldAddress::DEV;
        let mut items = Vec::new();
        for _ in 0..20 {
            items.push(
                owner
                    .manifest_monster_loot(killer, address, [0.0, 1.0], sword(), 1)
                    .unwrap(),
            );
        }
        owner.advance_ground_clock(Duration::from_secs(200));
        settle_ground_retires(&mut owner);
        let left = items
            .iter()
            .filter(|item| owner.world().world_drop_entity_for_item(**item).is_some())
            .count();
        assert_eq!(left, 12, "one wake retires at most eight ground items");
        settle_ground_retires(&mut owner);
        let left = items
            .iter()
            .filter(|item| owner.world().world_drop_entity_for_item(**item).is_some())
            .count();
        assert_eq!(left, 4);

        let mut stalled = GameplayOwner::new();
        fund_ids(&mut stalled, 81_100, 1);
        let item = stalled
            .manifest_monster_loot(killer, address, [0.0, 1.0], sword(), 1)
            .unwrap();
        stalled.advance_ground_clock(Duration::from_secs(200));
        stalled.set_channel_deadline(Some(
            super::super::lease_clock::LocalLeaseDeadline::from_request(
                tokio::time::Instant::now(),
                Duration::ZERO,
            ),
        ));
        let _ = stalled.take_durable_commits();
        assert!(stalled.world().world_drop_entity_for_item(item).is_some());
    }

    #[test]
    fn deferred_ground_wake_stays_bounded_until_pickups_resolve() {
        const PENDING: usize = 64;
        let mut owner = GameplayOwner::new();
        fund_ids(&mut owner, 82_000, PENDING as u64);
        let killer = CharacterId::from_raw(208);
        let address = purgatory_common::WorldAddress::DEV;
        let mut items = Vec::new();
        for _ in 0..PENDING {
            items.push(
                owner
                    .manifest_monster_loot(killer, address, [0.0, 1.0], sword(), 1)
                    .unwrap(),
            );
        }
        for item in &items {
            owner.reserved_items.insert(*item);
        }
        owner.advance_ground_clock(Duration::from_secs(200));
        let due: Vec<_> = owner.ground_expiry.keys().copied().collect();
        assert_eq!(due.len(), PENDING);
        for (when, raw) in due {
            let item = purgatory_common::ItemInstanceId::from_raw(raw);
            owner.ground_expiry.remove(&(when, raw));
            owner.ground_deferred.push_back(item);
            owner.ground_deferred_member.insert(item);
        }
        assert_eq!(
            owner.ground_deferred.len(),
            PENDING,
            "setup holds every reserved due item on the deferred queue"
        );
        for _ in 0..3 {
            let _ = owner.take_durable_commits();
            assert!(
                owner.ground_wake_ops as usize <= GROUND_RETIRE_BATCH,
                "one wake inspected {} ground items",
                owner.ground_wake_ops
            );
            assert!(
                items.iter().all(|item| owner.world().world_drop_entity_for_item(*item).is_some()),
                "a pending pickup keeps its ground item"
            );
        }
        owner.reserved_items.clear();
        let mut remaining = PENDING;
        for _ in 0..PENDING {
            settle_ground_retires(&mut owner);
            assert!(
                owner.ground_wake_ops as usize <= GROUND_RETIRE_BATCH,
                "one wake inspected {} ground items after reservations cleared",
                owner.ground_wake_ops
            );
            let now = items
                .iter()
                .filter(|item| owner.world().world_drop_entity_for_item(**item).is_some())
                .count();
            assert!(now <= remaining);
            remaining = now;
            if remaining == 0 {
                break;
            }
        }
        assert_eq!(remaining, 0, "deferred items expire after their reservation ends");
    }

    #[test]
    fn one_reserved_deferred_item_does_not_starve_other_ground_expiry() {
        // Phase 0, F3: a reserved item on the deferred queue used to be popped
        // and re-deferred for the whole batch, so nothing else ever expired.
        let mut owner = GameplayOwner::new();
        fund_ids(&mut owner, 82_500, 4);
        let killer = CharacterId::from_raw(210);
        let address = purgatory_common::WorldAddress::DEV;
        let held = owner
            .manifest_monster_loot(killer, address, [0.0, 1.0], sword(), 1)
            .unwrap();
        owner.reserved_items.insert(held);
        owner.advance_ground_clock(Duration::from_secs(200));
        let _ = owner.take_durable_commits();
        assert!(
            owner.ground_deferred_member.contains(&held),
            "setup: the reserved due item waits on the deferred queue"
        );
        let other = owner
            .manifest_monster_loot(killer, address, [0.0, 1.0], sword(), 1)
            .unwrap();
        owner.advance_ground_clock(Duration::from_secs(200));
        settle_ground_retires(&mut owner);
        assert!(
            owner.world().world_drop_entity_for_item(other).is_none(),
            "an unreserved due item expires while another stays reserved"
        );
        assert!(
            owner.world().world_drop_entity_for_item(held).is_some(),
            "the reserved item still waits"
        );
        assert!(owner.ground_wake_ops as usize <= GROUND_RETIRE_BATCH);
    }

    #[test]
    fn a_failed_loot_drop_returns_its_id_and_does_not_block_the_queue() {
        // Phase 0, F6: a non-`SpawnFailed` error used to drop the reserved id
        // and leave the plan at the head of the queue for ever.
        let mut owner = GameplayOwner::new();
        fund_ids(&mut owner, 82_700, 1);
        let killer = CharacterId::from_raw(211);
        let address = purgatory_common::WorldAddress::DEV;
        let bad = purgatory_content::RolledMonsterDrop {
            item: sword(),
            quantity: 0,
        };
        let good = purgatory_content::RolledMonsterDrop {
            item: sword(),
            quantity: 1,
        };
        assert!(
            owner
                .manifest_monster_loot(killer, address, [0.0, 1.0], bad.item, bad.quantity)
                .is_err()
        );
        assert_eq!(owner.id_pool.len(), 1, "an unused reserved id goes back");

        owner.enqueue_monster_loot(PendingMonsterLoot {
            killer,
            address,
            position: [0.0, 1.0],
            remaining: vec![bad],
        });
        owner.enqueue_monster_loot(PendingMonsterLoot {
            killer,
            address,
            position: [0.0, 1.0],
            remaining: vec![good],
        });
        assert!(owner.pending_loot.is_empty(), "the bad plan must not block the next one");
        assert_eq!(owner.loot_abandoned_count(), 1);
        assert!(owner.id_pool.is_empty(), "the good drop used the one id");
        assert!(
            owner
                .world()
                .world_drop_entity_for_item(purgatory_common::ItemInstanceId::from_raw(82_700))
                .is_some()
        );
    }

    #[test]
    fn a_duplicate_reserved_id_is_discarded_and_the_drop_uses_the_next_id() {
        // Review-fix branch (2aa8cc6), ported at the merge: a reserved id that
        // is already live in World is the id's fault, not the drop's. The id
        // is discarded and the same drop takes the next one instead of being
        // abandoned.
        let mut owner = GameplayOwner::new();
        let connection = ConnectionId::from_raw(212);
        owner.attach(connection);
        let actor = owner.entity_of(connection).unwrap();
        let killer = CharacterId::from_raw(212);
        let address = owner.world().address_of(actor).unwrap();
        let taken = purgatory_common::ItemInstanceId::from_raw(82_800);
        owner
            .world_mut()
            .restore_inventory_item(actor, taken, sword(), 1, 1, 0)
            .unwrap();
        let next = purgatory_common::ItemInstanceId::from_raw(82_801);
        owner.id_pool.push_back(taken);
        owner.id_pool.push_back(next);
        owner.pending_loot.push_back(PendingMonsterLoot {
            killer,
            address,
            position: [0.0, 1.0],
            remaining: vec![purgatory_content::RolledMonsterDrop {
                item: sword(),
                quantity: 1,
            }],
        });
        owner.flush_pending_monster_loot();
        assert_eq!(owner.pending_loot_len(), 0);
        assert_eq!(owner.loot_abandoned_count(), 0, "the drop was not abandoned");
        assert!(owner.world().world_drop_entity_for_item(next).is_some());
        assert!(
            !owner.id_pool.contains(&taken),
            "an id that is already live in World is not put back in the pool"
        );
        assert!(owner.world().inventory_contains(actor, taken));
    }

    #[test]
    fn removing_one_ground_item_does_not_scan_its_deadline_bucket() {
        let mut owner = GameplayOwner::new();
        fund_ids(&mut owner, 83_000, 64);
        let killer = CharacterId::from_raw(209);
        let address = purgatory_common::WorldAddress::DEV;
        let mut items = Vec::new();
        for _ in 0..64 {
            items.push(
                owner
                    .manifest_monster_loot(killer, address, [0.0, 1.0], sword(), 1)
                    .unwrap(),
            );
        }
        owner.ground_remove_ops = 0;
        owner.forget_ground_item(items[0]);
        assert!(
            owner.ground_remove_ops <= 1,
            "removing one item visited {} same-deadline entries",
            owner.ground_remove_ops
        );
        assert!(owner.world().world_drop_entity_for_item(items[1]).is_some());
        owner.advance_ground_clock(Duration::from_secs(200));
        settle_ground_retires(&mut owner);
        assert!(
            owner.world().world_drop_entity_for_item(items[0]).is_some(),
            "forgetting the timer leaves that drop unscheduled"
        );
        let left = items
            .iter()
            .filter(|item| owner.world().world_drop_entity_for_item(**item).is_some())
            .count();
        assert_eq!(left, 64 - GROUND_RETIRE_BATCH);
    }

    #[test]
    fn dev_spawned_world_item_expires_with_ordinary_ground() {
        let mut owner = GameplayOwner::new();
        fund_ids(&mut owner, 84_000, 1);
        let connection = ConnectionId::from_raw(1);
        owner.attach(connection);
        let before: Vec<_> = owner.world().iter().collect();
        owner
            .handle_dev_spawn_item(connection, purgatory_common::ITEM_SMALL_POTION, 1)
            .expect("dev spawn");
        let item = owner
            .world()
            .iter()
            .find_map(|id| {
                if before.contains(&id) {
                    None
                } else {
                    owner.world().item_instance_at_world_drop(id)
                }
            })
            .expect("dev spawn creates a world drop");
        owner.advance_ground_clock(Duration::from_secs(200) - Duration::from_nanos(1));
        let _ = owner.take_durable_commits();
        assert!(owner.world().world_drop_entity_for_item(item).is_some());
        owner.advance_ground_clock(Duration::from_nanos(1));
        let staged = owner.take_durable_commits();
        assert_eq!(staged.len(), 1, "expiry retires the reserved visible id");
        assert_eq!(
            staged[0].command.reserved_uses[0].item_instance_id,
            item
        );
        assert!(owner.world().world_drop_entity_for_item(item).is_some());
        owner.settle_durable(
            staged[0].token,
            Ok(purgatory_persistence::DurableCommandResult {
                revisions: Vec::new(),
                minted_item_ids: vec![item],
            }),
        );
        assert!(
            owner.world().world_drop_entity_for_item(item).is_none(),
            "a developer-spawned world item expires after 200 seconds"
        );
    }

    #[test]
    fn monster_loot_pickup_replaces_the_visible_id() {
        let mut owner = GameplayOwner::new();
        let visible_id = purgatory_common::ItemInstanceId::from_raw(86_001);
        owner.install_reserved_ids_for_test(vec![visible_id]);
        let id = ConnectionId::from_raw(210);
        enter_leased(&mut owner, id, 210);
        let actor = owner.entity_of(id).unwrap();
        let character = CharacterId::from_raw(210);
        owner.lease_for_test(id, character, 1, "dev.local", 1, &[]);
        let position = owner.world().transform_of(actor).unwrap().position;
        let address = owner.world().address_of(actor).unwrap();
        let visible = owner
            .manifest_monster_loot(character, address, position, sword(), 1)
            .unwrap();
        assert_eq!(visible, visible_id);
        let drop = owner.world().world_drop_entity_for_item(visible).unwrap();
        owner.apply_input(InputUpdate::Pickup {
            connection_id: id,
            request: PickupRequest {
                seq: 1,
                target: wire_id(drop),
            },
        });
        let staged = owner.take_durable_commits();
        assert_eq!(staged.len(), 1);
        assert!(staged[0].command.place_new.is_empty());
        assert_eq!(
            staged[0].command.reserved_uses[0].item_instance_id,
            visible
        );
        let minted = purgatory_common::ItemInstanceId::from_raw(900_001);
        owner.settle_durable(
            staged[0].token,
            Ok(purgatory_persistence::DurableCommandResult {
                revisions: vec![(character, 2)],
                minted_item_ids: vec![minted],
            }),
        );
        assert!(
            owner.world().inventory_contains(actor, visible),
            "pickup replaced visible {} with {}",
            visible.raw(),
            minted.raw()
        );
        assert!(owner.world().item_record(minted).is_none());
    }

    #[test]
    fn dev_spawned_pickup_replaces_the_visible_id() {
        let mut owner = GameplayOwner::new();
        let visible_id = purgatory_common::ItemInstanceId::from_raw(86_002);
        owner.install_reserved_ids_for_test(vec![visible_id]);
        let id = ConnectionId::from_raw(211);
        enter_leased(&mut owner, id, 211);
        let actor = owner.entity_of(id).unwrap();
        let character = CharacterId::from_raw(211);
        owner.lease_for_test(id, character, 1, "dev.local", 1, &[]);
        owner
            .handle_dev_spawn_item(id, purgatory_common::ITEM_SMALL_POTION, 1)
            .expect("dev spawn");
        let visible = owner
            .world()
            .iter()
            .find_map(|entity| owner.world().item_instance_at_world_drop(entity))
            .expect("dev spawn creates a world drop");
        assert_eq!(visible, visible_id);
        let drop = owner.world().world_drop_entity_for_item(visible).unwrap();
        owner.apply_input(InputUpdate::Pickup {
            connection_id: id,
            request: PickupRequest {
                seq: 1,
                target: wire_id(drop),
            },
        });
        let staged = owner.take_durable_commits();
        assert_eq!(staged.len(), 1);
        assert!(staged[0].command.place_new.is_empty());
        assert_eq!(
            staged[0].command.reserved_uses[0].item_instance_id,
            visible
        );
        let minted = purgatory_common::ItemInstanceId::from_raw(900_002);
        owner.settle_durable(
            staged[0].token,
            Ok(purgatory_persistence::DurableCommandResult {
                revisions: vec![(character, 2)],
                minted_item_ids: vec![minted],
            }),
        );
        assert!(
            owner.world().inventory_contains(actor, visible),
            "dev-spawn pickup replaced visible {} with {}",
            visible.raw(),
            minted.raw()
        );
        assert!(owner.world().item_record(minted).is_none());
    }

    #[test]
    fn allocator_failure_does_not_manifest_an_unreserved_item() {
        let mut owner = GameplayOwner::new();
        let before = owner.world().iter().count();
        let killer = CharacterId::from_raw(212);
        let err = owner
            .manifest_monster_loot(
                killer,
                purgatory_common::WorldAddress::DEV,
                [0.0, 1.0],
                sword(),
                1,
            )
            .expect_err("an empty pool must not epoch-mint");
        assert!(matches!(err, ItemRuntimeError::SpawnFailed));
        assert_eq!(owner.world().iter().count(), before);
        let connection = ConnectionId::from_raw(212);
        owner.attach(connection);
        let spawn = owner.handle_dev_spawn_item(connection, purgatory_common::ITEM_SMALL_POTION, 1);
        assert!(
            spawn.expect_err("dev spawn").contains("no reserved item id"),
            "dev spawn must not epoch-mint"
        );
        assert_eq!(owner.world().iter().count(), before + 1);
    }

    #[test]
    fn simulate_tick_does_not_request_item_ids() {
        let mut owner = GameplayOwner::new();
        assert!(owner.begin_id_replenish().is_some());
        let requests = owner.id_reserve_requests;
        owner.simulate_tick(purgatory_simulation::TICK_DURATION.as_secs_f32());
        assert_eq!(owner.id_reserve_requests, requests);
        assert!(owner.id_pool.is_empty());
        assert!(owner.begin_id_replenish().is_none(), "a request is already in flight");
    }

    #[test]
    fn pending_reserved_pickup_blocks_expiry_and_keeps_the_visible_id() {
        let mut owner = GameplayOwner::new();
        let visible_id = purgatory_common::ItemInstanceId::from_raw(86_010);
        owner.install_reserved_ids_for_test(vec![visible_id]);
        let id = ConnectionId::from_raw(213);
        enter_leased(&mut owner, id, 213);
        let actor = owner.entity_of(id).unwrap();
        let character = CharacterId::from_raw(213);
        owner.lease_for_test(id, character, 1, "dev.local", 1, &[]);
        let position = owner.world().transform_of(actor).unwrap().position;
        let address = owner.world().address_of(actor).unwrap();
        let visible = owner
            .manifest_monster_loot(character, address, position, sword(), 1)
            .unwrap();
        let drop = owner.world().world_drop_entity_for_item(visible).unwrap();
        owner.apply_input(InputUpdate::Pickup {
            connection_id: id,
            request: PickupRequest {
                seq: 1,
                target: wire_id(drop),
            },
        });
        owner.advance_ground_clock(Duration::from_secs(200));
        let staged = owner.take_durable_commits();
        assert_eq!(staged.len(), 1, "expiry waits while pickup is pending");
        assert!(staged[0].command.retire.is_empty());
        assert_eq!(staged[0].command.reserved_uses[0].item_instance_id, visible);
        owner.settle_durable(
            staged[0].token,
            Ok(purgatory_persistence::DurableCommandResult {
                revisions: vec![(character, 2)],
                minted_item_ids: vec![visible],
            }),
        );
        assert!(owner.world().inventory_contains(actor, visible));
        assert!(owner.world().item_record(visible_id).is_some());
        owner.advance_ground_clock(Duration::from_secs(200));
        assert!(owner.take_durable_commits().is_empty());
    }

    #[test]
    fn pending_pickup_blocks_expiry_and_a_committed_item_stays() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(207);
        enter_leased(&mut owner, id, 207);
        let actor = owner.entity_of(id).unwrap();
        let item = owned_debug_sword(&mut owner, actor);
        let character = CharacterId::from_raw(207);
        owner.lease_for_test(id, character, 1, "dev.local", 1, &[item]);
        owner.apply_input(InputUpdate::Drop {
            connection_id: id,
            request: DropRequest {
                seq: 1,
                item_instance_id: item,
            },
        });
        let staged = owner.take_durable_commits();
        settle_stored(&mut owner, staged[0].token, character);
        owner.advance_ground_clock(Duration::from_secs(200) - Duration::from_nanos(1));
        let drop = owner.world().world_drop_entity_for_item(item).unwrap();
        owner.apply_input(InputUpdate::Pickup {
            connection_id: id,
            request: PickupRequest {
                seq: 1,
                target: wire_id(drop),
            },
        });
        let pickup = owner.take_durable_commits();
        assert_eq!(pickup.len(), 1);
        owner.advance_ground_clock(Duration::from_nanos(1));
        assert!(
            owner.take_durable_commits().is_empty(),
            "expiry must wait while the pickup result is unknown"
        );
        settle_stored(&mut owner, pickup[0].token, character);
        assert!(owner.world().inventory_contains(actor, item));
        owner.advance_ground_clock(Duration::from_secs(200));
        assert!(owner.take_durable_commits().is_empty());
        assert!(owner.world().inventory_contains(actor, item));
    }

    #[test]
    fn file_mode_ground_expires_with_nobody_connected() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(208);
        owner.attach(id);
        let actor = owner.entity_of(id).unwrap();
        let item = owned_debug_sword(&mut owner, actor);
        owner.apply_input(InputUpdate::Drop {
            connection_id: id,
            request: DropRequest {
                seq: 1,
                item_instance_id: item,
            },
        });
        assert!(owner.world().world_drop_entity_for_item(item).is_some());
        owner.detach(id);
        owner.advance_ground_clock(Duration::from_secs(200) - Duration::from_nanos(1));
        let _ = owner.take_durable_commits();
        assert!(owner.world().world_drop_entity_for_item(item).is_some());
        owner.advance_ground_clock(Duration::from_nanos(1));
        assert!(owner.take_durable_commits().is_empty());
        assert!(owner.world().world_drop_entity_for_item(item).is_none());
    }

    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn unknown_commit_blocks_control_until_the_stored_key_is_applied() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(91);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        enter_leased(&mut owner, id, 91);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);
        let actor = owner.entity_of(id).unwrap();
        let item = owned_debug_sword(&mut owner, actor);
        owner
            .world_mut()
            .equip_item(actor, item, purgatory_simulation::EquipmentSlot::Weapon)
            .unwrap();
        let character = CharacterId::from_raw(91);
        owner.lease_for_test(id, character, 1, "dev.local", 1, &[item]);
        assert!(
            owner
                .world()
                .ability_granted(actor, purgatory_common::ABILITY_PRACTICE_SWORD_STRIKE),
            "the equipped sword grants its strike before the unequip"
        );
        owner.apply_input(InputUpdate::Unequip {
            connection_id: id,
            request: UnequipRequest {
                seq: 1,
                slot: purgatory_simulation::EquipmentSlot::Weapon as u8,
            },
        });
        let staged = owner.take_durable_commits();
        let key = staged[0].command.key.clone();
        let token = staged[0].token;
        let before = horizontal(&owner, id);
        assert_eq!(
            owner.apply_input(command_update(
                id,
                cmd(1, MoveAxis::Right, false, false),
            )),
            SeqDecision::Accept,
            "a command that is still waiting for its reply must not pause movement"
        );
        owner.simulate_tick(tick_dt());
        assert!(
            horizontal(&owner, id) > before,
            "pending unequip paused ordinary movement"
        );
        assert!(owner.world_mut().grant_ability(actor, dash_id()));
        let move_seq = owner.last_received(id).unwrap();
        assert_eq!(
            owner.apply_input(command_update(
                id,
                cmd(move_seq.saturating_add(1), MoveAxis::Right, false, false),
            )),
            SeqDecision::Accept
        );
        assert_eq!(
            owner.apply_input(InputUpdate::AbilityActivate {
                connection_id: id,
                request: AbilityActivateRequest {
                    seq: 1,
                    input_epoch: 0,
                    input_sequence: move_seq.saturating_add(1),
                    ability_id: dash_id(),
                    selected: None,
                },
            }),
            SeqDecision::Accept,
            "Dash was rejected while the unequip reply was still in flight"
        );
        owner.simulate_tick(tick_dt());
        assert!(owner.world().player_dash_of(actor).is_some());
        let held = horizontal(&owner, id);

        let unknown = || {
            Err(PersistError::storage(
                "commit outcome unknown: the database connection is closed",
            ))
        };
        owner.settle_durable(token, unknown());
        owner.settle_durable(token, unknown());
        let again = owner.take_durable_commits();
        assert_eq!(again.len(), 1, "a prolonged outage must retry the same command");
        assert_eq!(again[0].token, token);
        assert_eq!(again[0].command.key, key);
        assert_eq!(
            owner.apply_input(command_update(
                id,
                cmd(move_seq.saturating_add(2), MoveAxis::Right, false, false),
            )),
            SeqDecision::Stale,
            "movement used World state while the unequip commit was unknown"
        );
        assert_eq!(
            owner.apply_input(InputUpdate::AbilityActivate {
                connection_id: id,
                request: AbilityActivateRequest {
                    seq: 2,
                    input_epoch: 0,
                    input_sequence: move_seq.saturating_add(2),
                    ability_id: purgatory_common::ABILITY_PRACTICE_SWORD_STRIKE,
                    selected: None,
                },
            }),
            SeqDecision::Stale,
            "the equipped sword's strike was used after its unequip may have committed"
        );
        owner.settle_durable(token, unknown());
        owner.simulate_tick(tick_dt());
        assert_eq!(
            horizontal(&owner, id),
            held,
            "held movement or Dash continued while the commit reply was unknown"
        );
        assert!(owner.world().player_dash_of(actor).is_none());
        assert!(
            owner
                .world()
                .ability_granted(actor, purgatory_common::ABILITY_PRACTICE_SWORD_STRIKE),
            "World still shows the old grant; control must not use it until the key resolves"
        );
        let resolved = owner.take_durable_commits();
        assert_eq!(resolved.len(), 1);
        assert_eq!(resolved[0].command.key, key);

        let mut wind = GameplayOwner::new();
        let wind_id = ConnectionId::from_raw(92);
        enter_leased(&mut wind, wind_id, 92);
        let wind_actor = wind.entity_of(wind_id).unwrap();
        let wind_item = owned_debug_sword(&mut wind, wind_actor);
        wind.lease_for_test(wind_id, CharacterId::from_raw(92), 1, "dev.local", 1, &[wind_item]);
        wind.apply_input(InputUpdate::Drop {
            connection_id: wind_id,
            request: DropRequest {
                seq: 1,
                item_instance_id: wind_item,
            },
        });
        let wind_staged = wind.take_durable_commits();
        let wind_key = wind_staged[0].command.key.clone();
        let dummy = arm_strike_for_next_tick(&mut wind, wind_id);
        wind.settle_durable(wind_staged[0].token, unknown());
        wind.settle_durable(wind_staged[0].token, unknown());
        wind.simulate_tick(tick_dt());
        assert_eq!(
            wind.world().health_of(dummy).unwrap().current,
            10.0,
            "a scheduled strike landed while the commit reply was unknown"
        );
        let wind_again = wind.take_durable_commits();
        assert_eq!(wind_again[0].command.key, wind_key);

        owner.settle_durable(
            token,
            Ok(purgatory_persistence::DurableCommandResult {
                revisions: vec![(character, 2)],
                minted_item_ids: Vec::new(),
            }),
        );
        owner.settle_durable(
            token,
            Ok(purgatory_persistence::DurableCommandResult {
                revisions: vec![(character, 2)],
                minted_item_ids: Vec::new(),
            }),
        );
        assert!(owner.world().inventory_contains(actor, item));
        assert!(
            owner
                .world()
                .equipped_instance(actor, purgatory_simulation::EquipmentSlot::Weapon)
                .is_none()
        );
        assert!(
            !owner
                .world()
                .ability_granted(actor, purgatory_common::ABILITY_PRACTICE_SWORD_STRIKE),
            "the committed unequip was applied more than once or not at all"
        );
        assert!(owner.take_durable_commits().is_empty());
        let resumed = owner.last_received(id).unwrap().saturating_add(1);
        assert_eq!(
            owner.apply_input(command_update(
                id,
                cmd(resumed, MoveAxis::Right, false, false),
            )),
            SeqDecision::Accept,
            "control did not resume after the stored unequip was applied"
        );
        while rx.try_recv().is_ok() {}
        owner.apply_input(InputUpdate::AbilityActivate {
            connection_id: id,
            request: AbilityActivateRequest {
                seq: 2,
                input_epoch: 0,
                input_sequence: resumed,
                ability_id: purgatory_common::ABILITY_PRACTICE_SWORD_STRIKE,
                selected: None,
            },
        });
        assert_eq!(
            recv_ability(&mut rx),
            ServerAbility::Rejected {
                seq: 2,
                reason: AbilityCommandReject::NotGranted,
            }
        );
    }

    impl Pg {
        fn place_item(
            &mut self,
            entered: &Entered,
            definition: ContentId,
            slot: u16,
            nonce: u64,
        ) -> ItemInstanceId {
            let (revision, lease) = {
                let binding = self.owner.bindings.get(&entered.connection).unwrap();
                (
                    binding.committed_revision,
                    binding.authority.clone().unwrap(),
                )
            };
            let command = DurableCommand {
                key: format!("place-{}-{nonce}", entered.character.raw()),
                expected_revisions: vec![(entered.character, revision)],
                place_new: vec![PlaceNewItem {
                    owner: entered.character,
                    definition_content_id: definition,
                    quantity: 1,
                    location: CharacterItemLocation::Inventory { slot },
                }],
                moves: Vec::new(),
                retire: Vec::new(),
                narrative: Vec::new(),
                learned: Vec::new(),
            
                reserved_uses: Vec::new(),};
            let result = self
                .service
                .commit_durable_leased(&command, Some(&lease))
                .unwrap();
            let minted = result.minted_item_ids[0];
            let next = result
                .revisions
                .iter()
                .find(|(id, _)| *id == entered.character)
                .unwrap()
                .1;
            let stack_limit = self
                .owner
                .registry
                .item_by_id(definition)
                .unwrap()
                .stack_limit;
            self.owner
                .world_mut()
                .restore_inventory_item(
                    entered.actor,
                    minted,
                    definition,
                    1,
                    stack_limit,
                    slot,
                )
                .unwrap();
            self.owner.lease_for_test(
                entered.connection,
                entered.character,
                next,
                lease.login.as_str(),
                lease.generation,
                &[minted],
            );
            minted
        }
    }

    fn db_location(pg: &mut Pg, item: ItemInstanceId) -> CharacterItemLocation {
        match pg.service.read_item(item).unwrap().unwrap().owner {
            ItemOwner::Character { location, .. } => location,
            other => panic!("expected character ownership, got {other:?}"),
        }
    }

    fn world_location(
        owner: &GameplayOwner,
        item: ItemInstanceId,
    ) -> purgatory_simulation::ItemLocation {
        owner.world().item_record(item).unwrap().location
    }

    #[test]
    #[ignore]
    fn postgres_12c_c2_entry_and_reconnect_deliver_owner_inventory_baseline() {
        with_db(|pg| {
            let a = pg.enter("Mira");
            let bag = pg.place_item(&a, headwear(), 0, 1);
            pg.owner.prepare_logout(a.connection).unwrap();
            pg.service.release_lease(&a.lease).unwrap();

            let admission = pg.service.admit(&pg.login, a.character).unwrap();
            let SessionAdmission::Granted {
                authority: Some(lease),
                restore,
            } = admission
            else {
                panic!("expected the released character to admit");
            };
            let connection = ConnectionId::from_raw(pg.next_connection);
            pg.next_connection += 1;
            let (tx, mut rx) = tokio::sync::mpsc::channel(8);
            pg.owner
                .enter_restored(
                    connection,
                    *restore,
                    purgatory_simulation::ChannelId::DEFAULT,
                    Some(lease),
                    None,
                    Some(tx),
                    None,
                )
                .unwrap();
            let mut baseline = None;
            while let Ok(message) = rx.try_recv() {
                if let ServerControl::Inventory(snapshot) = message {
                    baseline = Some(snapshot);
                }
            }
            let baseline = baseline.expect("entry baseline");
            assert!(
                baseline
                    .entries
                    .iter()
                    .any(|entry| entry.item_instance_id == bag)
            );

            let (authority, _) = pg.owner.stop_for_reconnect(a.character).unwrap();
            let (next, again) = pg.service.supersede(&authority).unwrap();
            let reconnected = ConnectionId::from_raw(pg.next_connection);
            pg.next_connection += 1;
            let (tx, mut rx) = tokio::sync::mpsc::channel(1);
            tx.try_send(ServerControl::AbilityGrants(
                purgatory_protocol::ServerAbilityGrants {
                    abilities: Vec::new(),
                },
            ))
            .unwrap();
            pg.owner
                .enter_restored(
                    reconnected,
                    again,
                    purgatory_simulation::ChannelId::DEFAULT,
                    Some(next),
                    None,
                    Some(tx),
                    None,
                )
                .unwrap();
            assert!(
                pg.owner
                    .bindings
                    .get(&reconnected)
                    .unwrap()
                    .inventory_sync_pending
            );
            let _ = rx.try_recv();
            pg.owner.simulate_tick(tick_dt());
            let mut recovered = None;
            while let Ok(message) = rx.try_recv() {
                if let ServerControl::Inventory(snapshot) = message {
                    recovered = Some(snapshot);
                }
            }
            let recovered = recovered.expect("reconnect baseline after saturation");
            assert!(
                recovered
                    .entries
                    .iter()
                    .any(|entry| entry.item_instance_id == bag)
            );
            assert!(rx.try_recv().is_err());
        });
    }

    #[test]
    #[ignore]
    fn postgres_12c_logout_after_a_pending_drop_releases_the_lease() {
        // Phase 0, F4: logout during a pending command saves and releases once
        // the command settles, so the next login is granted at once.
        with_db(|pg| {
            let a = pg.enter("Lior");
            let item = pg.seed_item(&a, sword(), 0);
            pg.owner.apply_input(InputUpdate::Drop {
                connection_id: a.connection,
                request: DropRequest {
                    seq: 1,
                    item_instance_id: item,
                },
            });
            assert_eq!(
                pg.owner.prepare_logout(a.connection).unwrap_err(),
                EnterError::Pending
            );
            pg.settle_next();
            let (authority, snapshot) = pg
                .owner
                .prepare_logout(a.connection)
                .unwrap()
                .expect("leased handoff after the command settled");
            pg.service
                .save_snapshot_leased(snapshot, Some(&authority))
                .unwrap();
            pg.service.release_lease(&authority).unwrap();
            let admission = pg.service.admit(&pg.login, a.character).unwrap();
            assert!(
                matches!(
                    admission,
                    SessionAdmission::Granted {
                        authority: Some(_),
                        ..
                    }
                ),
                "the released character must admit without waiting for expiry"
            );
        });
    }

    #[test]
    #[ignore]
    fn postgres_12c_reconnect_keeps_committed_items() {
        with_db(|pg| {
            let a = pg.enter("Mira");
            let bag = pg.place_item(&a, headwear(), 0, 1);
            let weapon = pg.place_item(&a, sword(), 1, 2);
            pg.owner.apply_input(InputUpdate::Equip {
                connection_id: a.connection,
                request: EquipRequest {
                    seq: 1,
                    slot: purgatory_simulation::EquipmentSlot::Weapon as u8,
                    item_instance_id: weapon,
                },
            });
            pg.settle_next();
            let bag_owner = pg.service.read_item(bag).unwrap().unwrap().owner;
            let weapon_owner = pg.service.read_item(weapon).unwrap().unwrap().owner;

            pg.owner.prepare_logout(a.connection).unwrap();
            assert!(pg.owner.world().item_record(bag).is_none());
            assert!(pg.owner.world().item_record(weapon).is_none());
            pg.service.release_lease(&a.lease).unwrap();

            let admission = pg.service.admit(&pg.login, a.character).unwrap();
            let SessionAdmission::Granted {
                authority: Some(lease),
                restore,
            } = admission
            else {
                panic!("expected the released character to admit");
            };
            let mut partial = restore.clone();
            partial.items[1].quantity = 0;
            let failed = pg.owner.enter_restored(
                ConnectionId::from_raw(pg.next_connection),
                *partial,
                purgatory_simulation::ChannelId::DEFAULT,
                Some(lease.clone()),
                None,
                None,
                None,
            );
            pg.next_connection += 1;
            assert!(failed.is_err());
            assert!(pg.owner.world().item_record(bag).is_none());
            assert_eq!(pg.service.read_item(bag).unwrap().unwrap().owner, bag_owner);
            assert_eq!(
                pg.service.read_item(weapon).unwrap().unwrap().owner,
                weapon_owner
            );

            let connection = ConnectionId::from_raw(pg.next_connection);
            pg.next_connection += 1;
            pg.owner
                .enter_restored(
                    connection,
                    *restore,
                    purgatory_simulation::ChannelId::DEFAULT,
                    Some(lease.clone()),
                    None,
                    None,
                    None,
                )
                .unwrap();
            let actor = pg.owner.entity_of(connection).unwrap();
            assert!(pg.owner.world().inventory_contains(actor, bag));
            assert_eq!(
                pg.owner
                    .world()
                    .equipped_instance(actor, purgatory_simulation::EquipmentSlot::Weapon),
                Some(weapon)
            );
            assert!(pg.owner.world().ability_granted(
                actor,
                purgatory_common::ABILITY_PRACTICE_SWORD_STRIKE
            ));

            let (authority, _) = pg.owner.stop_for_reconnect(a.character).unwrap();
            let (next, again) = pg.service.supersede(&authority).unwrap();
            let reconnected = ConnectionId::from_raw(pg.next_connection);
            pg.owner
                .enter_restored(
                    reconnected,
                    again,
                    purgatory_simulation::ChannelId::DEFAULT,
                    Some(next),
                    None,
                    None,
                    None,
                )
                .unwrap();
            let actor = pg.owner.entity_of(reconnected).unwrap();
            assert!(pg.owner.world().inventory_contains(actor, bag));
            assert_eq!(
                pg.owner
                    .world()
                    .equipped_instance(actor, purgatory_simulation::EquipmentSlot::Weapon),
                Some(weapon)
            );
            assert_eq!(pg.service.read_item(bag).unwrap().unwrap().owner, bag_owner);
            assert_eq!(
                pg.service.read_item(weapon).unwrap().unwrap().owner,
                weapon_owner
            );
        });
    }

    #[test]
    #[ignore]
    fn postgres_12c_equipment_replacement_matches_world_and_database() {
        with_db(|pg| {
            let a = pg.enter("Mira");
            let first = pg.place_item(&a, sword(), 0, 1);
            let second = pg.place_item(&a, sword(), 1, 2);
            pg.owner.apply_input(InputUpdate::Equip {
                connection_id: a.connection,
                request: EquipRequest {
                    seq: 1,
                    slot: purgatory_simulation::EquipmentSlot::Weapon as u8,
                    item_instance_id: first,
                },
            });
            pg.settle_next();
            pg.owner.apply_input(InputUpdate::Equip {
                connection_id: a.connection,
                request: EquipRequest {
                    seq: 2,
                    slot: purgatory_simulation::EquipmentSlot::Weapon as u8,
                    item_instance_id: second,
                },
            });
            pg.settle_next();
            assert_eq!(
                db_location(pg, first),
                CharacterItemLocation::Inventory { slot: 1 }
            );
            assert_eq!(
                world_location(&pg.owner, first),
                purgatory_simulation::ItemLocation::Inventory {
                    owner: a.actor,
                    slot: 1
                }
            );
            assert_eq!(
                db_location(pg, second),
                CharacterItemLocation::Equipped {
                    slot: purgatory_persistence::DurableEquipmentSlot::Weapon,
                }
            );
            assert!(pg.owner.world().ability_granted(
                a.actor,
                purgatory_common::ABILITY_PRACTICE_SWORD_STRIKE
            ));

            let mut incoming = None;
            let mut nonce = 10u64;
            for slot in 0..purgatory_simulation::INVENTORY_CAPACITY as u16 {
                if slot == 1 {
                    continue;
                }
                let definition = if slot == 4 { sword() } else { headwear() };
                let item = pg.place_item(&a, definition, slot, nonce);
                nonce += 1;
                if slot == 4 {
                    incoming = Some(item);
                }
            }
            let incoming = incoming.unwrap();
            assert_eq!(
                pg.owner.world().inventory_count(a.actor),
                purgatory_simulation::INVENTORY_CAPACITY
            );
            pg.owner.apply_input(InputUpdate::Equip {
                connection_id: a.connection,
                request: EquipRequest {
                    seq: 3,
                    slot: purgatory_simulation::EquipmentSlot::Weapon as u8,
                    item_instance_id: incoming,
                },
            });
            pg.settle_next();
            assert_eq!(
                db_location(pg, second),
                CharacterItemLocation::Inventory { slot: 4 }
            );
            assert_eq!(
                world_location(&pg.owner, second),
                purgatory_simulation::ItemLocation::Inventory {
                    owner: a.actor,
                    slot: 4
                }
            );
            assert_eq!(
                db_location(pg, incoming),
                CharacterItemLocation::Equipped {
                    slot: purgatory_persistence::DurableEquipmentSlot::Weapon,
                }
            );
            assert_eq!(
                world_location(&pg.owner, incoming),
                purgatory_simulation::ItemLocation::Equipped {
                    owner: a.actor,
                    slot: purgatory_simulation::EquipmentSlot::Weapon,
                }
            );
            assert_eq!(
                pg.owner.world().inventory_count(a.actor),
                purgatory_simulation::INVENTORY_CAPACITY
            );
            assert!(pg.owner.world().ability_granted(
                a.actor,
                purgatory_common::ABILITY_PRACTICE_SWORD_STRIKE
            ));
        });
    }

    #[test]
    #[ignore]
    fn postgres_12c_failed_apply_reconciles_without_a_success_reply() {
        with_db(|pg| {
            let a = pg.enter("Mira");
            let (tx, mut rx) = tokio::sync::mpsc::channel(8);
            pg.owner.bindings.get_mut(&a.connection).unwrap().interact = Some(tx);
            let dropped = pg.place_item(&a, sword(), 0, 1);
            let kept = pg.place_item(&a, headwear(), 1, 2);
            pg.owner.apply_input(InputUpdate::Drop {
                connection_id: a.connection,
                request: DropRequest {
                    seq: 1,
                    item_instance_id: dropped,
                },
            });
            let staged = pg.owner.take_durable_commits();
            let committed = pg
                .service
                .commit_durable_leased(&staged[0].command, staged[0].lease.as_ref())
                .unwrap();
            assert!(pg
                .owner
                .world_mut()
                .retire_inventory_instance(a.actor, dropped));
            pg.owner.settle_durable(staged[0].token, Ok(committed));
            assert!(rx.try_recv().is_err());
            pg.owner.apply_input(InputUpdate::Drop {
                connection_id: a.connection,
                request: DropRequest {
                    seq: 2,
                    item_instance_id: kept,
                },
            });
            assert!(pg.owner.take_durable_commits().is_empty());
            let restore = pg.service.read_owned_restore(a.character).unwrap();
            let revision = restore.character.persistence_revision;
            assert!(pg
                .owner
                .complete_reconcile(a.connection, revision, restore));
            let mut accepted = false;
            while let Ok(message) = rx.try_recv() {
                match message {
                    ServerControl::Item(ServerItem::DropAccepted { seq: 1 }) => accepted = true,
                    ServerControl::Item(ServerItem::DropRejected { .. }) => {
                        panic!("a committed drop was described as rolled back: {message:?}")
                    }
                    ServerControl::Inventory(_) | ServerControl::AbilityGrants(_) => {}
                    other => panic!("unexpected reconcile reply: {other:?}"),
                }
            }
            assert!(accepted, "reconcile must resolve the committed drop");
            let manifested = pg.owner.world().world_drop_entity_for_item(dropped);
            assert!(
                manifested.is_some(),
                "a committed drop must be visible before DropAccepted"
            );
            assert_eq!(
                pg.owner
                    .world()
                    .item_instance_at_world_drop(manifested.unwrap()),
                Some(dropped),
                "the ground item keeps its original instance id"
            );
            assert!(pg.owner.world().inventory_contains(a.actor, kept));
            assert_eq!(
                pg.service.read_item(dropped).unwrap().unwrap().owner,
                ItemOwner::Ground
            );
            pg.owner
                .advance_ground_clock(Duration::from_secs(200) - Duration::from_nanos(1));
            assert!(
                pg.owner.take_durable_commits().is_empty(),
                "the drop stays until 200 seconds"
            );
            assert!(pg.owner.world().world_drop_entity_for_item(dropped).is_some());
            pg.owner.advance_ground_clock(Duration::from_nanos(1));
            let retiring = pg.owner.take_durable_commits();
            assert_eq!(retiring.len(), 1);
            assert_eq!(retiring[0].command.key, format!("retire-{}", dropped.raw()));
            assert!(retiring[0].lease.is_none());
            let retired = pg
                .service
                .commit_durable_leased(&retiring[0].command, retiring[0].lease.as_ref())
                .unwrap();
            pg.owner.settle_durable(retiring[0].token, Ok(retired));
            assert!(pg.owner.world().world_drop_entity_for_item(dropped).is_none());
            assert_eq!(
                pg.service.read_item(dropped).unwrap().unwrap().owner,
                ItemOwner::Retired
            );
            assert!(matches!(
                pg.service.read_item(kept).unwrap().unwrap().owner,
                ItemOwner::Character {
                    location: CharacterItemLocation::Inventory { slot: 1 },
                    ..
                }
            ));
            pg.owner.apply_input(InputUpdate::Drop {
                connection_id: a.connection,
                request: DropRequest {
                    seq: 2,
                    item_instance_id: kept,
                },
            });
            assert_eq!(pg.owner.take_durable_commits().len(), 1);
        });
    }

    #[test]
    #[ignore]
    fn postgres_12c_unknown_outcome_resolves_the_stored_key() {
        with_db(|pg| {
            let a = pg.enter("Mira");
            let item = pg.place_item(&a, sword(), 0, 1);
            pg.owner.apply_input(InputUpdate::Drop {
                connection_id: a.connection,
                request: DropRequest {
                    seq: 1,
                    item_instance_id: item,
                },
            });
            let staged = pg.owner.take_durable_commits();
            let key = staged[0].command.key.clone();
            let stored = pg
                .service
                .commit_durable_leased(&staged[0].command, staged[0].lease.as_ref())
                .unwrap();
            let unknown = || {
                Err(PersistError::storage(
                    "commit outcome unknown: reply was not observed",
                ))
            };
            pg.owner.settle_durable(staged[0].token, unknown());
            pg.owner.settle_durable(staged[0].token, unknown());
            let again = pg.owner.take_durable_commits();
            assert_eq!(again.len(), 1);
            assert_eq!(again[0].command.key, key);
            let resolved = pg
                .service
                .commit_durable_leased(&again[0].command, again[0].lease.as_ref())
                .unwrap();
            assert_eq!(resolved, stored);
            pg.owner.settle_durable(again[0].token, Ok(resolved));
            assert!(pg.owner.world().world_drop_entity_for_item(item).is_some());
            assert!(!pg.owner.world().inventory_contains(a.actor, item));
            assert_eq!(
                pg.service.read_item(item).unwrap().unwrap().owner,
                ItemOwner::Ground
            );
            let other = pg.place_item(&a, headwear(), 0, 2);
            pg.owner.apply_input(InputUpdate::Drop {
                connection_id: a.connection,
                request: DropRequest {
                    seq: 2,
                    item_instance_id: other,
                },
            });
            let next = pg.owner.take_durable_commits();
            assert_eq!(next.len(), 1);
            assert_ne!(next[0].command.key, key);
        });
    }

    fn fail_committed_drop(owner: &mut GameplayOwner, id: ConnectionId) -> CharacterId {
        let actor = owner.entity_of(id).unwrap();
        let item = owned_debug_sword(owner, actor);
        let character = owner.bindings.get(&id).unwrap().character_id.unwrap();
        owner.lease_for_test(id, character, 1, "dev.local", 1, &[item]);
        owner.apply_input(InputUpdate::Drop {
            connection_id: id,
            request: DropRequest {
                seq: 1,
                item_instance_id: item,
            },
        });
        let staged = owner.take_durable_commits();
        assert!(owner.world_mut().retire_inventory_instance(actor, item));
        owner.settle_durable(
            staged[0].token,
            Ok(purgatory_persistence::DurableCommandResult {
                revisions: vec![(character, 2)],
                minted_item_ids: Vec::new(),
            }),
        );
        character
    }

    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn inconsistent_character_blocks_new_effects_until_restore_or_stop() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(80);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        enter_leased(&mut owner, id, 80);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);
        let actor = owner.entity_of(id).unwrap();
        let pos = owner.world().transform_of(actor).unwrap().position;
        let address = owner.world().address_of(actor).unwrap();
        let landed = owner
            .world_mut()
            .spawn(
                RuntimeSpawnRequest::transient_at(address)
                    .with_transform(Transform::from_position([pos[0] + 1.0, pos[1]]))
                    .with_health(Health::full(10.0))
                    .visible(),
            )
            .unwrap();
        activate_strike(&mut owner, id, 1, None);
        tick_ability(&mut owner, 8);
        let landed_health = owner.world().health_of(landed).unwrap().current;
        assert!(
            (landed_health - 5.0).abs() < 1e-4,
            "strike did not land before the failed apply: {landed_health}"
        );
        let actor = owner.entity_of(id).unwrap();
        assert!(owner.world_mut().grant_ability(actor, dash_id()));
        let move_seq = owner.last_received(id).unwrap().saturating_add(1);
        owner.apply_input(command_update(
            id,
            cmd(move_seq, MoveAxis::Right, false, false),
        ));
        owner.apply_input(InputUpdate::AbilityActivate {
            connection_id: id,
            request: AbilityActivateRequest {
                seq: 2,
                input_epoch: 0,
                input_sequence: move_seq,
                ability_id: dash_id(),
                selected: None,
            },
        });
        owner.simulate_tick(tick_dt());
        assert!(owner.world().player_dash_of(actor).is_some());
        let held = horizontal(&owner, id);
        let character = fail_committed_drop(&mut owner, id);
        assert_eq!(
            owner.apply_input(command_update(
                id,
                cmd(move_seq.saturating_add(1), MoveAxis::Right, false, false),
            )),
            SeqDecision::Stale,
            "movement input was accepted while the character was inconsistent"
        );
        assert_eq!(
            owner.apply_input(InputUpdate::AbilityActivate {
                connection_id: id,
                request: AbilityActivateRequest {
                    seq: 4,
                    input_epoch: 0,
                    input_sequence: move_seq.saturating_add(1),
                    ability_id: dash_id(),
                    selected: None,
                },
            }),
            SeqDecision::Stale,
            "ability activation was accepted while the character was inconsistent"
        );
        owner.simulate_tick(tick_dt());
        assert_eq!(
            horizontal(&owner, id),
            held,
            "held movement or Dash continued while reconciliation was outstanding"
        );
        assert_eq!(owner.world().health_of(landed).unwrap().current, landed_health);

        let mut wind = GameplayOwner::new();
        let wind_id = ConnectionId::from_raw(81);
        enter_leased(&mut wind, wind_id, 81);
        let pending = arm_strike_for_next_tick(&mut wind, wind_id);
        fail_committed_drop(&mut wind, wind_id);
        wind.simulate_tick(tick_dt());
        assert_eq!(
            wind.world().health_of(pending).unwrap().current,
            10.0,
            "a scheduled strike landed while reconciliation was outstanding"
        );
        wind.lose_authority(wind_id);
        wind.simulate_tick(tick_dt());
        assert_eq!(wind.world().health_of(pending).unwrap().current, 10.0);
        assert_eq!(
            wind.apply_input(command_update(
                wind_id,
                cmd(2, MoveAxis::Right, false, false),
            )),
            SeqDecision::Stale
        );

        let bad = character_restore(
            character,
            vec![owned_record(
                character,
                ItemInstanceId::from_raw(9_991),
                ContentId::from_raw(9_999_991),
                CharacterItemLocation::Inventory { slot: 0 },
            )],
        );
        assert!(!owner.complete_reconcile(id, 2, bad));
        assert_eq!(
            owner.apply_input(command_update(
                id,
                cmd(move_seq.saturating_add(1), MoveAxis::Right, false, false),
            )),
            SeqDecision::Stale,
            "a failed reconciliation read restored control"
        );
        while let Ok(message) = rx.try_recv() {
            assert!(
                !matches!(
                    message,
                    ServerControl::Item(ServerItem::DropRejected {
                        reason: DropRejectReason::StateBlocked,
                        ..
                    })
                ),
                "a committed drop was described as rolled back: {message:?}"
            );
        }
        assert!(owner.complete_reconcile(id, 2, character_restore(character, Vec::new())));
        assert_eq!(
            owner.apply_input(command_update(
                id,
                cmd(move_seq.saturating_add(1), MoveAxis::Right, false, false),
            )),
            SeqDecision::Accept
        );
        owner.lose_authority(id);
        let stopped = horizontal(&owner, id);
        owner.simulate_tick(tick_dt());
        assert_eq!(horizontal(&owner, id), stopped);
        assert_eq!(owner.world().health_of(landed).unwrap().current, landed_health);
    }

    fn next_item(rx: &mut tokio::sync::mpsc::Receiver<ServerControl>) -> ServerItem {
        loop {
            match rx.try_recv().expect("duplicate request disappeared") {
                ServerControl::Item(event) => {
                    assert!(
                        !matches!(
                            event,
                            ServerItem::DropRejected {
                                reason: DropRejectReason::StateBlocked,
                                ..
                            } | ServerItem::PickupRejected {
                                reason: PickupRejectReason::StateBlocked,
                                ..
                            }
                        ),
                        "a committed operation was described as rolled back: {event:?}"
                    );
                    return event;
                }
                ServerControl::Inventory(_) | ServerControl::AbilityGrants(_) => continue,
                other => panic!("expected an item resolution, got {other:?}"),
            }
        }
    }

    fn next_equipment(rx: &mut tokio::sync::mpsc::Receiver<ServerControl>) -> ServerEquipment {
        loop {
            match rx.try_recv().expect("duplicate request disappeared") {
                ServerControl::Equipment(event) => {
                    assert!(
                        !matches!(
                            event,
                            ServerEquipment::Rejected {
                                reason: EquipmentRejectReason::StateBlocked,
                                ..
                            }
                        ),
                        "a committed operation was described as rolled back: {event:?}"
                    );
                    return event;
                }
                ServerControl::Inventory(_) | ServerControl::AbilityGrants(_) => continue,
                other => panic!("expected an equipment resolution, got {other:?}"),
            }
        }
    }

    #[test]
    fn reconciled_client_retry_resolves_the_committed_operation() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);
        let actor = owner.entity_of(id).unwrap();
        let item = owned_debug_sword(&mut owner, actor);
        let character = CharacterId::from_raw(90);
        owner.lease_for_test(id, character, 1, "dev.local", 1, &[item]);
        owner.apply_input(InputUpdate::Drop {
            connection_id: id,
            request: DropRequest {
                seq: 1,
                item_instance_id: item,
            },
        });
        let staged = owner.take_durable_commits();
        assert!(owner.world_mut().retire_inventory_instance(actor, item));
        owner.settle_durable(
            staged[0].token,
            Ok(purgatory_persistence::DurableCommandResult {
                revisions: vec![(character, 2)],
                minted_item_ids: Vec::new(),
            }),
        );
        assert!(owner.complete_reconcile(id, 2, character_restore(character, Vec::new())));
        owner.apply_input(InputUpdate::Drop {
            connection_id: id,
            request: DropRequest {
                seq: 1,
                item_instance_id: item,
            },
        });
        assert_eq!(next_item(&mut rx), ServerItem::DropAccepted { seq: 1 });
        owner.apply_input(InputUpdate::Drop {
            connection_id: id,
            request: DropRequest {
                seq: 1,
                item_instance_id: item,
            },
        });
        assert_eq!(next_item(&mut rx), ServerItem::DropAccepted { seq: 1 });
        while rx.try_recv().is_ok() {}

        let address = owner.world().address_of(actor).unwrap();
        let position = owner.world().transform_of(actor).unwrap().position;
        let (ground, entity) = owner
            .world_mut()
            .spawn_world_drop_item(address, position, sword(), 1, 1)
            .unwrap();
        owner.durable_items.insert(ground);
        owner.apply_input(InputUpdate::Pickup {
            connection_id: id,
            request: PickupRequest {
                seq: 1,
                target: wire_id(entity),
            },
        });
        let staged = owner.take_durable_commits();
        assert!(owner.world_mut().destroy_world_drop_item(ground));
        owner.settle_durable(
            staged[0].token,
            Ok(purgatory_persistence::DurableCommandResult {
                revisions: vec![(character, 3)],
                minted_item_ids: Vec::new(),
            }),
        );
        assert!(owner.complete_reconcile(
            id,
            3,
            character_restore(
                character,
                vec![owned_record(
                    character,
                    ground,
                    sword(),
                    CharacterItemLocation::Inventory { slot: 0 },
                )],
            ),
        ));
        match next_item(&mut rx) {
            ServerItem::PickupAccepted {
                seq: 1,
                item_instance_id,
                ..
            } => assert_eq!(item_instance_id, ground),
            other => panic!("reconcile did not resolve the committed pickup: {other:?}"),
        }
        while rx.try_recv().is_ok() {}
        owner.apply_input(InputUpdate::Pickup {
            connection_id: id,
            request: PickupRequest {
                seq: 1,
                target: wire_id(entity),
            },
        });
        match next_item(&mut rx) {
            ServerItem::PickupAccepted {
                seq: 1,
                item_instance_id,
                ..
            } => assert_eq!(item_instance_id, ground),
            other => panic!("pickup retry was not the committed result: {other:?}"),
        }
        while rx.try_recv().is_ok() {}

        let weapon = owned_debug_sword(&mut owner, actor);
        owner.durable_items.insert(weapon);
        owner.apply_input(InputUpdate::Equip {
            connection_id: id,
            request: EquipRequest {
                seq: 1,
                slot: purgatory_simulation::EquipmentSlot::Weapon as u8,
                item_instance_id: weapon,
            },
        });
        let staged = owner.take_durable_commits();
        assert!(owner.world_mut().retire_inventory_instance(actor, weapon));
        owner.settle_durable(
            staged[0].token,
            Ok(purgatory_persistence::DurableCommandResult {
                revisions: vec![(character, 4)],
                minted_item_ids: Vec::new(),
            }),
        );
        assert!(owner.complete_reconcile(
            id,
            4,
            character_restore(
                character,
                vec![owned_record(
                    character,
                    weapon,
                    sword(),
                    CharacterItemLocation::Equipped {
                        slot: purgatory_persistence::DurableEquipmentSlot::Weapon,
                    },
                )],
            ),
        ));
        assert_eq!(
            next_equipment(&mut rx),
            ServerEquipment::Accepted { seq: 1 }
        );
        while rx.try_recv().is_ok() {}
        owner.apply_input(InputUpdate::Equip {
            connection_id: id,
            request: EquipRequest {
                seq: 1,
                slot: purgatory_simulation::EquipmentSlot::Weapon as u8,
                item_instance_id: weapon,
            },
        });
        assert_eq!(
            next_equipment(&mut rx),
            ServerEquipment::Accepted { seq: 1 }
        );
    }

    fn reward_choice(active: super::super::dialogue::ActiveDialogue) -> super::super::dialogue::ChoicePlan {
        super::super::dialogue::ChoicePlan {
            accepted: active,
            choice_index: 0,
            next: None,
            actions: vec![
                purgatory_content::DialogueAction::GiveItem {
                    item_authored: "item.package".into(),
                    quantity: 1,
                },
                purgatory_content::DialogueAction::SetFact {
                    fact: "welcome.workshop.package_at_inn".into(),
                    value: true,
                },
                purgatory_content::DialogueAction::GrantAbility {
                    ability_authored: "skill.movement.dash".into(),
                },
            ],
        }
    }

    fn resend_committed_dialogue_choice(
        owner: &mut GameplayOwner,
        id: ConnectionId,
        actor: purgatory_simulation::EntityId,
        session_id: u32,
        beat_index: u32,
        plan: super::super::dialogue::ChoicePlan,
        beat_id: String,
    ) -> Vec<String> {
        let still_on_choice = owner.dialogues.active(actor).is_some_and(|active| {
            active.session_id == session_id && active == plan.accepted
        });
        if still_on_choice {
            owner.stage_dialogue(id, plan, Some(beat_id));
        }
        owner.apply_input(InputUpdate::DialogueChoose {
            connection_id: id,
            request: DialogueChoose {
                session_id,
                beat_index,
                choice_index: 0,
            },
        });
        owner
            .take_durable_commits()
            .into_iter()
            .filter(|submit| !submit.command.place_new.is_empty() || !submit.command.learned.is_empty())
            .map(|submit| submit.command.key)
            .collect()
    }

    fn dialogue_outcome_was_truthful(
        rx: &mut tokio::sync::mpsc::Receiver<ServerControl>,
        session_id: u32,
    ) -> bool {
        let mut truthful = false;
        while let Ok(message) = rx.try_recv() {
            match message {
                ServerControl::DialogueChoiceAccepted(accepted)
                    if accepted.session_id == session_id && accepted.choice_index == 0 =>
                {
                    truthful = true;
                }
                ServerControl::Interact(ServerInteract::Closed {
                    session_id: closed, ..
                }) if closed == session_id => {
                    truthful = true;
                }
                ServerControl::Inventory(_)
                | ServerControl::AbilityGrants(_)
                | ServerControl::DialogueLine(_)
                | ServerControl::Interact(ServerInteract::Opened { .. }) => {}
                other => panic!("unexpected dialogue reconcile reply: {other:?}"),
            }
        }
        truthful
    }

    fn assert_reward_state(
        owner: &GameplayOwner,
        actor: purgatory_simulation::EntityId,
        minted: ItemInstanceId,
    ) {
        assert_eq!(owner.world().inventory_count(actor), 1);
        assert!(owner.world().inventory_contains(actor, minted));
        assert!(owner.narrative.fact(actor, "welcome.workshop.package_at_inn"));
        assert!(owner.world().ability_granted(actor, dash_id()));
    }

    fn reward_restore(
        character: CharacterId,
        minted: ItemInstanceId,
        beat_id: &str,
    ) -> purgatory_persistence::OwnedRestore {
        let mut narrative = purgatory_persistence::CharacterNarrativeState::default();
        narrative
            .facts
            .insert("welcome.workshop.package_at_inn".into(), true);
        narrative
            .learned_abilities
            .insert(purgatory_common::ABILITY_MOVEMENT_DASH.raw().unwrap());
        narrative
            .dialogue_heard
            .insert((20_001, beat_id.to_string()));
        let mut restore = character_restore(
            character,
            vec![owned_record(
                character,
                minted,
                purgatory_common::ITEM_PACKAGE,
                CharacterItemLocation::Inventory { slot: 0 },
            )],
        );
        restore.narrative = narrative;
        restore
    }

    #[test]
    fn reconciled_dialogue_resend_does_not_mint_a_second_reward() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(93);
        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);
        let character = CharacterId::from_raw(93);
        owner.lease_for_test(id, character, 1, "dev.local", 1, &[]);
        move_player_to_content(&mut owner, id, "npc.welcome.traveler_stayed");
        let traveler = find_content(&owner, "npc.welcome.traveler_stayed");
        owner.apply_input(InputUpdate::InteractOpen {
            connection_id: id,
            target: wire_id(traveler),
        });
        while rx.try_recv().is_ok() {}
        let actor = owner.entity_of(id).unwrap();
        let active = owner.dialogues.active(actor).expect("dialogue opened");
        let beat_id = owner
            .registry
            .npc_dialogue_by_id(active.npc_content_id)
            .and_then(|dialogue| dialogue.beat(active.beat_index))
            .expect("authored beat")
            .id
            .clone();
        let plan = reward_choice(active);
        owner.stage_dialogue(id, plan.clone(), Some(beat_id.clone()));
        let staged = owner.take_durable_commits();
        assert_eq!(staged.len(), 1);
        assert!(staged[0].command.key.contains("-r1-"));
        let stack_limit = owner.registry.item_by_id(headwear()).unwrap().stack_limit;
        let (_, slot) = owner
            .world_mut()
            .grant_inventory_item(actor, headwear(), 1, stack_limit)
            .unwrap();
        assert_eq!(slot, 0);
        let minted = ItemInstanceId::from_raw(77_001);
        owner.settle_durable(
            staged[0].token,
            Ok(purgatory_persistence::DurableCommandResult {
                revisions: vec![(character, 2)],
                minted_item_ids: vec![minted],
            }),
        );
        assert!(!owner.world().inventory_contains(actor, minted));
        assert!(owner.complete_reconcile(id, 2, reward_restore(character, minted, &beat_id)));
        let revision = owner.bindings.get(&id).unwrap().committed_revision;
        assert_eq!(revision, 2);
        let keys = resend_committed_dialogue_choice(
            &mut owner,
            id,
            actor,
            active.session_id,
            active.beat_index.raw(),
            plan,
            beat_id,
        );
        assert!(
            keys.iter().all(|key| !key.contains(&format!("-r{revision}-"))),
            "resending the committed choice minted a second reward under revision {revision}: {keys:?}"
        );
        assert!(
            keys.is_empty(),
            "resending the committed choice minted a second reward under revision {revision}: {keys:?}"
        );
        assert!(
            dialogue_outcome_was_truthful(&mut rx, active.session_id),
            "reconcile restored the reward without a truthful client outcome"
        );
        assert_reward_state(&owner, actor, minted);
    }

    #[test]
    fn logout_drops_departed_character_ids_and_keeps_live_ground() {
        let mut owner = GameplayOwner::new();
        let mut departed = Vec::new();
        for index in 0..24u64 {
            let connection = ConnectionId::from_raw(300 + index);
            let character = CharacterId::from_raw(800 + index);
            let item = ItemInstanceId::from_raw(40_000 + index);
            let lease = purgatory_persistence::LeaseAuthority {
                login: DevLogin::parse("dev.local").unwrap(),
                character_id: character,
                generation: 1,
            };
            owner
                .enter_restored(
                    connection,
                    character_restore(
                        character,
                        vec![owned_record(
                            character,
                            item,
                            sword(),
                            CharacterItemLocation::Inventory { slot: 0 },
                        )],
                    ),
                    purgatory_simulation::ChannelId::DEFAULT,
                    Some(lease),
                    None,
                    None,
                    None,
                )
                .unwrap();
            assert!(
                owner.durable_items.contains(&item),
                "leased entry did not register the character item"
            );
            departed.push((connection, item));
        }
        let actor = owner.entity_of(ConnectionId::from_raw(300)).unwrap();
        let address = owner.world().address_of(actor).unwrap();
        let position = owner.world().transform_of(actor).unwrap().position;
        let (ground, _) = owner
            .world_mut()
            .spawn_world_drop_item(address, position, sword(), 1, 1)
            .unwrap();
        owner.durable_items.insert(ground);
        for (connection, item) in &departed {
            owner.prepare_logout(*connection).unwrap();
            assert!(owner.world().item_record(*item).is_none());
            assert!(
                !owner.durable_items.contains(item),
                "character item {} remained registered after logout",
                item.raw()
            );
        }
        assert!(owner.durable_items.contains(&ground));
        assert!(owner.world().item_record(ground).is_some());
        assert_eq!(owner.durable_items.len(), 1);
    }

    #[test]
    #[ignore]
    fn postgres_12c_reserved_loot_pickup_keeps_the_visible_id() {
        with_db(|pg| {
            let ids = pg.service.reserve_item_ids(2).unwrap();
            pg.owner.install_reserved_ids_for_test(ids.clone());
            let hero = pg.enter("Mira");
            let actor = hero.actor;
            let position = pg.owner.world().transform_of(actor).unwrap().position;
            let address = pg.owner.world().address_of(actor).unwrap();
            let visible = pg
                .owner
                .manifest_monster_loot(hero.character, address, position, sword(), 1)
                .unwrap();
            assert_eq!(visible, ids[0]);
            let drop = pg.owner.world().world_drop_entity_for_item(visible).unwrap();
            pg.owner.apply_input(InputUpdate::Pickup {
                connection_id: hero.connection,
                request: PickupRequest {
                    seq: 1,
                    target: wire_id(drop),
                },
            });
            let committed = pg.settle_next();
            assert_eq!(committed.minted_item_ids, vec![visible]);
            assert!(pg.owner.world().inventory_contains(actor, visible));
            assert_eq!(
                pg.service.read_item(visible).unwrap().unwrap().owner,
                ItemOwner::Character {
                    character_id: hero.character,
                    location: CharacterItemLocation::Inventory { slot: 0 },
                }
            );

            let other = pg
                .owner
                .manifest_monster_loot(hero.character, address, position, sword(), 1)
                .unwrap();
            assert_eq!(other, ids[1]);
            pg.owner.advance_ground_clock(Duration::from_secs(200));
            let staged = pg.owner.take_durable_commits();
            assert_eq!(staged.len(), 1);
            assert_eq!(staged[0].command.reserved_uses[0].item_instance_id, other);
            let retired = pg
                .service
                .commit_durable(&staged[0].command)
                .expect("reserved expiry");
            pg.owner.settle_durable(staged[0].token, Ok(retired));
            assert_eq!(
                pg.service.read_item(other).unwrap().unwrap().owner,
                ItemOwner::Retired
            );
            assert!(pg.owner.world().world_drop_entity_for_item(other).is_none());
            let late = DurableCommand {
                key: format!("late-pickup-{}", other.raw()),
                expected_revisions: vec![(hero.character, committed.revisions[0].1)],
                place_new: Vec::new(),
                moves: Vec::new(),
                retire: Vec::new(),
                narrative: Vec::new(),
                learned: Vec::new(),
                reserved_uses: vec![purgatory_persistence::ReservedItemUse {
                    item_instance_id: other,
                    definition_content_id: sword(),
                    quantity: 1,
                    outcome: purgatory_persistence::ReservedItemOutcome::Inventory {
                        owner: hero.character,
                        slot: 1,
                    },
                }],
            };
            let err = pg
                .service
                .commit_durable_leased(&late, Some(&hero.lease))
                .unwrap_err();
            assert!(err.to_string().contains("retired"), "{err}");
        });
    }

    #[test]
    #[ignore]
    fn postgres_12c_monster_death_pickup_survives_restart() {
        with_db(|pg| {
            let hero = pg.enter("Mira");
            let batch = pg
                .owner
                .begin_id_replenish()
                .expect("the live channel asks for a reserved range");
            let ids = pg.service.reserve_item_ids(batch).unwrap();
            let visible = ids[0];
            pg.owner.install_reserved_ids(ids);
            pg.owner.set_monster_drops_for_test(
                purgatory_common::MONSTER_DEV_GUARANTEED_DROP,
                vec![purgatory_content::MonsterDropEntry {
                    item: purgatory_common::ITEM_DEV_SAMPLE_SCRAP,
                    chance_bps: purgatory_content::DROP_CHANCE_BPS_MAX,
                    quantity_min: 2,
                    quantity_max: 2,
                }],
            );
            pg.owner.apply_input(InputUpdate::DevSpawnMonster {
                connection_id: hero.connection,
                monster_content_id: purgatory_common::MONSTER_DEV_GUARANTEED_DROP,
            });
            let creature = *pg.owner.dev_spawned_monsters.last().unwrap();
            let mut health = pg.owner.world().health_of(creature).unwrap();
            health.current = 1.0;
            assert!(pg.owner.world_mut().set_health(creature, health));
            assert!(pg.owner.world_mut().apply_player_damage(hero.actor, creature, 5.0));
            pg.owner
                .simulate_tick(purgatory_simulation::TICK_DURATION.as_secs_f32());
            let record = pg.owner.world().item_record(visible).expect("manifested scrap");
            assert_eq!(record.definition, purgatory_common::ITEM_DEV_SAMPLE_SCRAP);
            assert_eq!(record.quantity, 2);
            assert_eq!(
                pg.owner.monster_loot_killer(visible),
                Some(hero.character)
            );
            let drop = pg.owner.world().world_drop_entity_for_item(visible).unwrap();
            let x = pg.owner.world().transform_of(drop).unwrap().position[0];
            assert!(pg.owner.set_player_x(hero.connection, x));
            pg.owner.apply_input(InputUpdate::Pickup {
                connection_id: hero.connection,
                request: PickupRequest {
                    seq: 1,
                    target: wire_id(drop),
                },
            });
            let committed = pg.settle_next();
            assert_eq!(committed.minted_item_ids, vec![visible]);
            let stored = pg.service.read_item(visible).unwrap().unwrap();
            assert_eq!(stored.definition_content_id, purgatory_common::ITEM_DEV_SAMPLE_SCRAP);
            assert_eq!(stored.quantity, 2);
            assert_eq!(
                stored.owner,
                ItemOwner::Character {
                    character_id: hero.character,
                    location: CharacterItemLocation::Inventory { slot: 0 },
                }
            );
            let character = hero.character;
            commit_logout(pg, &hero);
            let returned = restart(pg, character);
            assert!(pg.owner.world().inventory_contains(returned.actor, visible));
            assert_eq!(pg.owner.world().item_record(visible).unwrap().quantity, 2);
            assert!(pg.owner.world().world_drop_entity_for_item(visible).is_none());
            assert_eq!(pg.service.read_item(visible).unwrap().unwrap().quantity, 2);
        });
    }

    fn commit_logout(pg: &mut Pg, entered: &Entered) {
        let Some((authority, snapshot)) = pg.owner.prepare_logout(entered.connection).unwrap()
        else {
            panic!("expected a leased logout snapshot");
        };
        pg.service
            .complete_logout_handoff(&authority, snapshot)
            .unwrap();
    }

    fn restart(pg: &mut Pg, character: CharacterId) -> Entered {
        pg.owner = GameplayOwner::new();
        let admission = pg.service.admit(&pg.login, character).unwrap();
        let SessionAdmission::Granted {
            authority: Some(lease),
            restore,
        } = admission
        else {
            panic!("expected the released character to admit");
        };
        let connection = ConnectionId::from_raw(pg.next_connection);
        pg.next_connection += 1;
        pg.owner
            .enter_restored(
                connection,
                *restore,
                purgatory_simulation::ChannelId::DEFAULT,
                Some(lease.clone()),
                None,
                None,
                None,
            )
            .unwrap();
        let actor = pg.owner.entity_of(connection).unwrap();
        Entered {
            connection,
            character,
            lease,
            actor,
        }
    }

    fn live_hp(owner: &GameplayOwner, actor: purgatory_simulation::EntityId) -> f32 {
        owner.world().health_of(actor).unwrap().current
    }

    #[test]
    #[ignore]
    fn postgres_12c_damaged_health_survives_logout_restart_map_and_equipment() {
        with_db(|pg| {
            let first = pg.enter("Mira");
            assert!((live_hp(&pg.owner, first.actor) - PLAYER_HEALTH_MAX).abs() < 1e-3);
            assert!(pg.owner.world_mut().apply_damage(first.actor, 5.0));
            let damaged = live_hp(&pg.owner, first.actor);
            assert!(
                damaged < PLAYER_HEALTH_MAX - 1.0,
                "damage did not stick: {damaged}"
            );
            let character = first.character;
            commit_logout(pg, &first);

            let returned = restart(pg, character);
            assert!((live_hp(&pg.owner, returned.actor) - damaged).abs() < 1e-3);
            pg.owner.note_persistent_restore(
                returned.connection,
                purgatory_common::RestoreIntent {
                    map_authored: "map.map2".into(),
                    point_id: "default".into(),
                    checkpoint_id: None,
                },
            );
            commit_logout(pg, &returned);

            let traveled = restart(pg, character);
            assert!((live_hp(&pg.owner, traveled.actor) - damaged).abs() < 1e-3);
            assert_eq!(
                pg.owner.bindings[&traveled.connection].restore.map_authored,
                "map.map2"
            );
            let weapon = pg.place_item(&traveled, sword(), 0, 1);
            pg.owner.apply_input(InputUpdate::Equip {
                connection_id: traveled.connection,
                request: EquipRequest {
                    seq: 1,
                    slot: purgatory_simulation::EquipmentSlot::Weapon as u8,
                    item_instance_id: weapon,
                },
            });
            pg.settle_next();
            commit_logout(pg, &traveled);

            let equipped = restart(pg, character);
            assert!((live_hp(&pg.owner, equipped.actor) - damaged).abs() < 1e-3);
            assert_eq!(
                pg.owner.world().equipped_instance(
                    equipped.actor,
                    purgatory_simulation::EquipmentSlot::Weapon,
                ),
                Some(weapon)
            );
        });
    }

    #[test]
    #[ignore]
    fn postgres_12c_respawn_commits_half_health_after_a_dead_login() {
        with_db(|pg| {
            let first = pg.enter("Mira");
            let max = pg.owner.world().health_of(first.actor).unwrap().max;
            assert!(pg.owner.world_mut().set_health(
                first.actor,
                Health {
                    current: 0.0,
                    max,
                }
            ));
            let character = first.character;
            commit_logout(pg, &first);

            let dead = restart(pg, character);
            assert_eq!(live_hp(&pg.owner, dead.actor), 0.0);
            pg.owner.apply_input(InputUpdate::Respawn {
                connection_id: dead.connection,
            });
            let half = Health::respawn_current(max);
            assert!((live_hp(&pg.owner, dead.actor) - half).abs() < 1e-3);
            commit_logout(pg, &dead);

            let revived = restart(pg, character);
            assert!((live_hp(&pg.owner, revived.actor) - half).abs() < 1e-3);
            let stored = pg
                .service
                .load_owned_character(&pg.login, character)
                .unwrap()
                .unwrap();
            assert_eq!(
                stored.current_health_milli,
                Some(purgatory_persistence::health_milli(half, max))
            );
        });
    }

    #[test]
    #[ignore]
    fn postgres_12c_raised_health_survives_the_same_snapshot_path() {
        with_db(|pg| {
            let first = pg.enter("Mira");
            let max = pg.owner.world().health_of(first.actor).unwrap().max;
            assert!(pg.owner.world_mut().set_health(
                first.actor,
                Health {
                    current: 8.0,
                    max,
                }
            ));
            let character = first.character;
            commit_logout(pg, &first);

            let wounded = restart(pg, character);
            assert!((live_hp(&pg.owner, wounded.actor) - 8.0).abs() < 1e-3);
            assert!(pg.owner.world_mut().set_health(
                wounded.actor,
                Health {
                    current: 16.0,
                    max,
                }
            ));
            commit_logout(pg, &wounded);

            let healed = restart(pg, character);
            assert!((live_hp(&pg.owner, healed.actor) - 16.0).abs() < 1e-3);
        });
    }

    fn attach_snapshot_worker(pg: &mut Pg) -> super::super::persist::PersistenceHandle {
        let handle =
            super::super::persist::PersistenceHandle::spawn_postgresql_for_test(&pg.settings)
                .expect("snapshot worker");
        pg.owner.set_persist(handle.clone());
        handle
    }

    fn wait_adopted_snapshot(
        pg: &mut Pg,
        connection: ConnectionId,
        character: CharacterId,
        revision: u64,
    ) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            pg.owner.adopt_snapshot_reports();
            let session = pg.owner.bindings[&connection].committed_revision;
            let stored = pg
                .service
                .load_owned_character(&pg.login, character)
                .unwrap()
                .unwrap()
                .persistence_revision;
            if session == revision && stored == revision {
                return;
            }
            if std::time::Instant::now() > deadline {
                panic!(
                    "snapshot {revision} was not both committed and adopted; database={stored} session={session}"
                );
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// Phase 3 review: a channel change saves under the lease, then the
    /// Director refuses. The thawed character's next durable command must
    /// expect the saved revision and commit (it was `StateBlocked` before).
    #[test]
    #[ignore]
    fn postgres_12c_refused_channel_change_thaws_at_the_saved_revision() {
        with_db(|pg| {
            let hero = pg.enter("Mira");
            let weapon = pg.seed_item(&hero, sword(), 0);
            let (authority, snapshot) = pg.owner.freeze_for_transfer(hero.connection).unwrap();
            let saved = snapshot.persistence_revision;
            pg.service
                .save_snapshot_leased(snapshot, Some(&authority))
                .expect("handoff save under the lease");
            // The Director refuses (channel full); nothing moved.
            pg.owner
                .complete_transfer_stop(hero.connection, false, Some(saved))
                .unwrap();
            let stored = pg
                .service
                .load_owned_character(&pg.login, hero.character)
                .unwrap()
                .unwrap()
                .persistence_revision;
            assert_eq!(stored, saved);

            pg.owner.apply_input(InputUpdate::Equip {
                connection_id: hero.connection,
                request: EquipRequest {
                    seq: 1,
                    slot: purgatory_simulation::EquipmentSlot::Weapon as u8,
                    item_instance_id: weapon,
                },
            });
            let staged = pg.owner.take_durable_commits();
            assert_eq!(staged.len(), 1, "equip is staged after the thaw");
            assert_eq!(
                staged[0].command.expected_revisions,
                vec![(hero.character, saved)],
                "equip expects the revision the handoff save committed"
            );
            let equipped = pg
                .service
                .commit_durable_leased(&staged[0].command, staged[0].lease.as_ref())
                .expect("equip after a refused channel change");
            pg.owner.settle_durable(staged[0].token, Ok(equipped));
            assert_eq!(
                pg.owner.world().equipped_instance(
                    hero.actor,
                    purgatory_simulation::EquipmentSlot::Weapon,
                ),
                Some(weapon)
            );
        });
    }

    /// Damage, then a portal save, each followed by a durable command in the
    /// same session. Reconnecting is not part of this test.
    #[test]
    #[ignore]
    fn postgres_12c_same_session_snapshot_then_equip_and_drop() {
        with_db(|pg| {
            let hero = pg.enter("Mira");
            let weapon = pg.seed_item(&hero, sword(), 0);
            let spare = pg.seed_item(&hero, sword(), 1);
            let _worker = attach_snapshot_worker(pg);
            assert!(pg.owner.world_mut().apply_damage(hero.actor, 5.0));
            let damaged = live_hp(&pg.owner, hero.actor);
            pg.owner.simulate_tick(1.0 / 30.0);
            let hp_revision = pg.owner.bindings[&hero.connection].persistence_revision;
            wait_adopted_snapshot(pg, hero.connection, hero.character, hp_revision);

            pg.owner.apply_input(InputUpdate::Equip {
                connection_id: hero.connection,
                request: EquipRequest {
                    seq: 1,
                    slot: purgatory_simulation::EquipmentSlot::Weapon as u8,
                    item_instance_id: weapon,
                },
            });
            let staged = pg.owner.take_durable_commits();
            assert_eq!(staged.len(), 1, "equip must be staged in the same session");
            assert_eq!(
                staged[0].command.expected_revisions,
                vec![(hero.character, hp_revision)],
                "equip must expect the committed HP snapshot revision"
            );
            let equipped = pg
                .service
                .commit_durable_leased(&staged[0].command, staged[0].lease.as_ref())
                .expect("equip after a committed HP snapshot");
            pg.owner
                .settle_durable(staged[0].token, Ok(equipped));
            assert_eq!(
                pg.owner.world().equipped_instance(
                    hero.actor,
                    purgatory_simulation::EquipmentSlot::Weapon,
                ),
                Some(weapon),
                "equip must land in World"
            );

            pg.owner.note_persistent_restore(
                hero.connection,
                purgatory_common::RestoreIntent {
                    map_authored: "map.map2".into(),
                    point_id: "default".into(),
                    checkpoint_id: None,
                },
            );
            let portal_revision = pg.owner.bindings[&hero.connection].persistence_revision;
            wait_adopted_snapshot(pg, hero.connection, hero.character, portal_revision);
            let row = pg
                .service
                .load_owned_character(&pg.login, hero.character)
                .unwrap()
                .unwrap();
            assert_eq!(row.restore.map_authored, "map.map2");
            let max = pg.owner.world().health_of(hero.actor).unwrap().max;
            assert_eq!(
                row.current_health_milli,
                Some(purgatory_persistence::health_milli(damaged, max))
            );

            pg.owner.apply_input(InputUpdate::Drop {
                connection_id: hero.connection,
                request: DropRequest {
                    seq: 1,
                    item_instance_id: spare,
                },
            });
            let staged = pg.owner.take_durable_commits();
            assert_eq!(staged.len(), 1, "drop must be staged in the same session");
            assert_eq!(
                staged[0].command.expected_revisions,
                vec![(hero.character, portal_revision)],
                "drop must expect the committed portal snapshot revision"
            );
            let dropped = pg
                .service
                .commit_durable_leased(&staged[0].command, staged[0].lease.as_ref())
                .expect("drop after a committed portal snapshot");
            pg.owner.settle_durable(staged[0].token, Ok(dropped));
            assert!(
                pg.owner.world().world_drop_entity_for_item(spare).is_some(),
                "drop must land in World"
            );
            assert!(!pg.owner.world().inventory_contains(hero.actor, spare));
            assert!((live_hp(&pg.owner, hero.actor) - damaged).abs() < 1e-3);
            assert_eq!(
                pg.owner.bindings[&hero.connection].restore.map_authored,
                "map.map2"
            );
        });
    }

    fn revision_owner() -> (
        GameplayOwner,
        ConnectionId,
        CharacterId,
        purgatory_common::ItemInstanceId,
    ) {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        owner.attach(id);
        let actor = owner.entity_of(id).unwrap();
        let item = owned_debug_sword(&mut owner, actor);
        let character = CharacterId::from_raw(4);
        owner.lease_for_test(id, character, 1, "dev.local", 1, &[item]);
        (owner, id, character, item)
    }

    fn queue_health_snapshot(owner: &mut GameplayOwner, id: ConnectionId) {
        let actor = owner.entity_of(id).unwrap();
        assert!(owner.world_mut().apply_damage(actor, 5.0));
        owner.simulate_tick(1.0 / 30.0);
    }

    fn stage_one_drop(
        owner: &mut GameplayOwner,
        id: ConnectionId,
        seq: u32,
        item: purgatory_common::ItemInstanceId,
    ) {
        owner.apply_input(InputUpdate::Drop {
            connection_id: id,
            request: DropRequest {
                seq,
                item_instance_id: item,
            },
        });
    }

    fn report(character: CharacterId, revision: u64, committed: bool) -> super::super::persist::SaveReport {
        super::super::persist::SaveReport {
            character_id: character,
            revision,
            committed,
            applied: committed,
            health_applied: false,
        }
    }

    #[test]
    fn queued_snapshot_is_not_a_commit_and_the_next_command_uses_the_report() {
        let (mut owner, id, character, item) = revision_owner();
        let persist = super::super::persist::PersistenceHandle::queue_only_for_test(8);
        owner.set_persist(persist.clone());
        queue_health_snapshot(&mut owner, id);
        assert_eq!(owner.bindings[&id].committed_revision, 1);
        assert_eq!(
            owner.bindings[&id]
                .snapshots
                .queued
                .iter()
                .copied()
                .collect::<Vec<_>>(),
            vec![2]
        );
        stage_one_drop(&mut owner, id, 1, item);
        assert!(
            owner.take_durable_commits().is_empty(),
            "a queued snapshot must hold the command"
        );
        persist.push_save_report_for_test(report(character, 2, true));
        let staged = owner.take_durable_commits();
        assert_eq!(staged.len(), 1);
        assert_eq!(staged[0].command.expected_revisions, vec![(character, 2)]);
        assert!(staged[0].command.key.contains("-r2-"));
        assert_eq!(owner.bindings[&id].committed_revision, 2);
        assert!(owner.bindings[&id].snapshots.queued.is_empty());
    }

    #[test]
    fn deferred_snapshot_is_not_a_commit_until_the_parked_revision_is_reported() {
        let (mut owner, id, character, item) = revision_owner();
        let persist = super::super::persist::PersistenceHandle::queue_only_for_test(1);
        let filler = PersistentCharacterSnapshot::from_character(
            &PersistentCharacter::new_default(CharacterId::from_raw(99)),
        );
        assert_eq!(persist.try_save(filler), SaveHandoff::Accepted);
        owner.set_persist(persist.clone());
        queue_health_snapshot(&mut owner, id);
        assert_eq!(owner.bindings[&id].committed_revision, 1);
        assert_eq!(owner.bindings[&id].snapshots.deferred, Some(2));
        assert!(owner.bindings[&id].snapshots.queued.is_empty());
        owner.note_persistent_restore(
            id,
            purgatory_common::RestoreIntent {
                map_authored: "map.map2".into(),
                point_id: "default".into(),
                checkpoint_id: None,
            },
        );
        assert_eq!(
            owner.bindings[&id].snapshots.deferred,
            Some(3),
            "a newer deferred snapshot replaces the parked one"
        );
        assert_eq!(owner.bindings[&id].committed_revision, 1);
        stage_one_drop(&mut owner, id, 1, item);
        assert!(owner.take_durable_commits().is_empty());
        persist.push_save_report_for_test(report(character, 3, true));
        let staged = owner.take_durable_commits();
        assert_eq!(staged[0].command.expected_revisions, vec![(character, 3)]);
        assert_eq!(owner.bindings[&id].committed_revision, 3);
        assert_eq!(owner.bindings[&id].snapshots.deferred, None);
    }

    #[test]
    fn successful_unapplied_snapshot_report_does_not_advance_committed_revision() {
        let (mut owner, id, character, _) = revision_owner();
        let persist = super::super::persist::PersistenceHandle::queue_only_for_test(8);
        owner.set_persist(persist.clone());
        queue_health_snapshot(&mut owner, id);
        persist.push_save_report_for_test(super::super::persist::SaveReport {
            character_id: character,
            revision: 2,
            committed: true,
            applied: false,
            health_applied: true,
        });
        owner.adopt_snapshot_reports();
        assert_eq!(owner.bindings[&id].committed_revision, 1);
        assert!(owner.bindings[&id].snapshots.queued.is_empty());
        persist.push_save_report_for_test(report(character, 2, true));
        owner.adopt_snapshot_reports();
        assert_eq!(owner.bindings[&id].committed_revision, 2);
    }

    #[test]
    fn failed_snapshot_does_not_advance_committed_revision() {
        let (mut owner, id, character, item) = revision_owner();
        let persist = super::super::persist::PersistenceHandle::queue_only_for_test(8);
        owner.set_persist(persist.clone());
        queue_health_snapshot(&mut owner, id);
        stage_one_drop(&mut owner, id, 1, item);
        persist.push_save_report_for_test(report(character, 2, false));
        let staged = owner.take_durable_commits();
        assert_eq!(staged.len(), 1);
        assert_eq!(staged[0].command.expected_revisions, vec![(character, 1)]);
        assert!(staged[0].command.key.contains("-r1-"));
        assert_eq!(owner.bindings[&id].committed_revision, 1);
        assert!(owner.bindings[&id].snapshots.queued.is_empty());
    }

    #[test]
    fn closed_snapshot_handoff_does_not_block_or_advance() {
        let (mut owner, id, _, item) = revision_owner();
        owner.set_persist(super::super::persist::PersistenceHandle::closed_for_test());
        queue_health_snapshot(&mut owner, id);
        assert_eq!(owner.bindings[&id].committed_revision, 1);
        assert_eq!(owner.bindings[&id].persistence_revision, 2);
        assert!(owner.bindings[&id].snapshots.queued.is_empty());
        assert_eq!(owner.bindings[&id].snapshots.deferred, None);
        stage_one_drop(&mut owner, id, 1, item);
        let staged = owner.take_durable_commits();
        assert_eq!(staged[0].command.expected_revisions, vec![(CharacterId::from_raw(4), 1)]);
    }

    #[test]
    fn command_submitted_before_the_snapshot_is_not_rewritten_when_the_snapshot_is_overtaken() {
        let (mut owner, id, character, first) = revision_owner();
        let actor = owner.entity_of(id).unwrap();
        let second = owned_debug_sword(&mut owner, actor);
        owner.durable_items.insert(second);
        let persist = super::super::persist::PersistenceHandle::queue_only_for_test(8);
        owner.set_persist(persist.clone());
        stage_one_drop(&mut owner, id, 1, first);
        let staged = owner.take_durable_commits();
        assert_eq!(staged[0].command.expected_revisions, vec![(character, 1)]);
        queue_health_snapshot(&mut owner, id);
        owner.note_persistent_restore(
            id,
            purgatory_common::RestoreIntent {
                map_authored: "map.map2".into(),
                point_id: "default".into(),
                checkpoint_id: None,
            },
        );
        assert_eq!(
            owner.bindings[&id]
                .snapshots
                .queued
                .iter()
                .copied()
                .collect::<Vec<_>>(),
            vec![2, 3]
        );
        owner.settle_durable(
            staged[0].token,
            Ok(purgatory_persistence::DurableCommandResult {
                revisions: vec![(character, 2)],
                minted_item_ids: Vec::new(),
            }),
        );
        assert_eq!(staged[0].command.expected_revisions, vec![(character, 1)]);
        assert_eq!(owner.bindings[&id].committed_revision, 2);
        persist.push_save_report_for_test(report(character, 2, true));
        owner.adopt_snapshot_reports();
        assert_eq!(
            owner.bindings[&id].committed_revision, 2,
            "an overtaken snapshot does not move the committed revision"
        );
        assert_eq!(
            owner.bindings[&id]
                .snapshots
                .queued
                .iter()
                .copied()
                .collect::<Vec<_>>(),
            vec![3]
        );
        stage_one_drop(&mut owner, id, 2, second);
        assert!(owner.take_durable_commits().is_empty());
        persist.push_save_report_for_test(report(character, 3, true));
        let next = owner.take_durable_commits();
        assert_eq!(next[0].command.expected_revisions, vec![(character, 3)]);
        assert_eq!(owner.bindings[&id].committed_revision, 3);
    }

    #[test]
    fn logout_while_dead_snapshots_zero_health() {
        let (mut owner, id, _character, _item) = revision_owner();
        let actor = owner.entity_of(id).unwrap();
        let max = owner.world().health_of(actor).unwrap().max;
        assert!(owner.world_mut().set_health(
            actor,
            Health {
                current: 0.0,
                max,
            },
        ));
        let (_, snapshot) = owner
            .prepare_logout(id)
            .unwrap()
            .expect("leased logout snapshot");
        assert_eq!(
            snapshot.current_health_milli,
            Some(purgatory_persistence::health_milli(0.0, max))
        );
        assert!(snapshot.health_revision >= 1);
    }

    #[test]
    fn enter_restored_applies_stored_dead_health() {
        use purgatory_persistence::{CharacterNarrativeState, OwnedRestore, PersistentCharacter};
        let mut owner = GameplayOwner::new();
        let connection = ConnectionId::from_raw(2);
        let mut character = PersistentCharacter::new_default(CharacterId::from_raw(22));
        let max = purgatory_simulation::PLAYER_HEALTH_MAX;
        character.current_health_milli = Some(purgatory_persistence::health_milli(0.0, max));
        character.health_revision = 4;
        owner
            .enter_restored(
                connection,
                OwnedRestore {
                    character: character.clone(),
                    items: Vec::new(),
                    narrative: CharacterNarrativeState::default(),
                    ability_cooldowns: Vec::new(),
                },
                purgatory_simulation::ChannelId::DEFAULT,
                None,
                None,
                None,
                None,
            )
            .unwrap();
        let actor = owner.entity_of(connection).unwrap();
        assert_eq!(owner.world().health_of(actor).unwrap().current, 0.0);
        assert!(owner.world().health_of(actor).unwrap().is_dead());
        assert_eq!(
            owner.bindings[&connection].health_revision,
            character.health_revision
        );
    }

    #[test]
    fn respawn_tick_queues_half_health_snapshot() {
        let (mut owner, id, _character, _item) = revision_owner();
        let persist = super::super::persist::PersistenceHandle::queue_only_for_test(8);
        owner.set_persist(persist);
        let actor = owner.entity_of(id).unwrap();
        let max = owner.world().health_of(actor).unwrap().max;
        assert!(owner.world_mut().set_health(
            actor,
            Health {
                current: 0.0,
                max,
            },
        ));
        owner.handle_respawn(id);
        let half = Health::respawn_current(max);
        assert!((owner.world().health_of(actor).unwrap().current - half).abs() < 1e-3);
        let revision_before = owner.bindings[&id].health_revision;
        owner.simulate_tick(1.0 / 30.0);
        assert_eq!(
            owner.bindings[&id].stored_health_milli,
            Some(purgatory_persistence::health_milli(half, max))
        );
        assert!(
            owner.bindings[&id].health_revision > revision_before,
            "respawn HP must bump health_revision"
        );
        let (_, logout) = owner
            .prepare_logout(id)
            .unwrap()
            .expect("logout snapshot");
        assert_eq!(
            logout.current_health_milli,
            Some(purgatory_persistence::health_milli(half, max))
        );
    }

    #[test]
    fn stale_health_revision_does_not_overwrite_newer_respawn_hp() {
        use purgatory_common::RestoreIntent;
        use purgatory_persistence::PersistentCharacterSnapshot;
        let mut service = PersistenceService::unit_fixture();
        let login = DevLogin::parse("dev.local").unwrap();
        assert!(service.provision_dev_user(&login).unwrap());
        let entry = service.create_character(&login, "Mira").unwrap();
        let max = purgatory_simulation::PLAYER_HEALTH_MAX;
        let max_milli = purgatory_persistence::health_milli(max, max);
        let half = Health::respawn_current(max);
        let half_milli = purgatory_persistence::health_milli(half, max);
        let restore = RestoreIntent {
            map_authored: "map.map1".into(),
            point_id: "default".into(),
            checkpoint_id: None,
        };
        service
            .save_snapshot(PersistentCharacterSnapshot {
                character_id: entry.character_id,
                persistence_revision: 2,
                restore: restore.clone(),
                instance_exit: None,
                current_health_milli: Some(half_milli),
                health_revision: 3,
                ability_cooldowns: None,
            })
            .unwrap();
        service
            .save_snapshot(PersistentCharacterSnapshot {
                character_id: entry.character_id,
                persistence_revision: 3,
                restore: restore.clone(),
                instance_exit: None,
                current_health_milli: Some(max_milli),
                health_revision: 2,
                ability_cooldowns: None,
            })
            .unwrap();
        let loaded = service
            .load_owned_character(&login, entry.character_id)
            .unwrap()
            .unwrap();
        assert_eq!(loaded.current_health_milli, Some(half_milli));
        assert_eq!(loaded.health_revision, 3);
    }

    fn arm_cooldown(
        owner: &mut GameplayOwner,
        actor: purgatory_simulation::EntityId,
        ability: ContentId,
        remaining_ticks: u64,
    ) {
        let ready_at = owner
            .world()
            .simulation_tick()
            .saturating_add_ticks(remaining_ticks);
        assert!(owner.world_mut().set_ability_cooldown(actor, ability, ready_at));
        assert!(!owner.world().ability_cooldown_ready(actor, ability));
    }

    fn remaining_cooldown_ticks(
        owner: &GameplayOwner,
        actor: purgatory_simulation::EntityId,
        ability: ContentId,
    ) -> u64 {
        let ready = owner
            .world()
            .ability_cooldown_ready_at(actor, ability)
            .expect("cooldown present");
        ready
            .get()
            .saturating_sub(owner.world().simulation_tick().get())
    }

    #[test]
    #[ignore]
    fn postgres_12c_c7r_short_and_long_cooldowns_survive_reconnect() {
        with_db(|pg| {
            let first = pg.enter("Mira");
            arm_cooldown(&mut pg.owner, first.actor, basic_strike_id(), 12);
            arm_cooldown(&mut pg.owner, first.actor, dash_id(), 60);
            let character = first.character;
            commit_logout(pg, &first);

            let again = restart(pg, character);
            let short = remaining_cooldown_ticks(&pg.owner, again.actor, basic_strike_id());
            let long = remaining_cooldown_ticks(&pg.owner, again.actor, dash_id());
            assert!(
                (1..=12).contains(&short),
                "short cooldown should still be active after reconnect: {short}"
            );
            assert!(
                (50..=60).contains(&long),
                "long cooldown should still be active after reconnect: {long}"
            );
        });
    }

    #[test]
    #[ignore]
    fn postgres_12c_c7r_offline_expiry_clears_ready_cooldowns() {
        with_db(|pg| {
            let first = pg.enter("Mira");
            let ability = dash_id().raw().unwrap();
            let past = purgatory_persistence::DurableAbilityCooldown {
                ability_content_id: ability,
                ready_at_unix_ms: 1,
            };
            let future = purgatory_persistence::DurableAbilityCooldown {
                ability_content_id: basic_strike_id().raw().unwrap(),
                ready_at_unix_ms: super::super::cooldown_continuity::unix_now_ms()
                    .saturating_add(60_000),
            };
            let mut snapshot = PersistentCharacterSnapshot::from_character(
                &pg.service
                    .load_owned_character(&pg.login, first.character)
                    .unwrap()
                    .unwrap(),
            );
            snapshot.persistence_revision = snapshot.persistence_revision.saturating_add(1);
            snapshot.ability_cooldowns = Some(vec![past, future]);
            pg.service
                .save_snapshot_leased(snapshot, Some(&first.lease))
                .unwrap();
            pg.owner.prepare_logout(first.connection).unwrap();
            pg.service.release_lease(&first.lease).unwrap();

            let again = restart(pg, first.character);
            assert!(
                pg.owner
                    .world()
                    .ability_cooldown_ready(again.actor, dash_id()),
                "expired durable cooldown must not restore"
            );
            assert!(
                !pg.owner
                    .world()
                    .ability_cooldown_ready(again.actor, basic_strike_id()),
                "unexpired durable cooldown must restore"
            );
        });
    }

    #[test]
    #[ignore]
    fn postgres_12c_c7r_disconnect_and_clean_restart_keep_cooldowns() {
        with_db(|pg| {
            let first = pg.enter("Mira");
            arm_cooldown(&mut pg.owner, first.actor, dash_id(), 90);
            let character = first.character;
            // Network disconnect / clean stop uses the same leased logout save.
            commit_logout(pg, &first);

            // Clean server restart: drop World, reopen admission against durable rows.
            let settings = pg.settings.clone();
            pg.service = PersistenceService::open_postgresql(&settings).unwrap();
            pg.service
                .set_durable_content_rules(GameplayOwner::new().durable_content_rules());
            let restored = restart(pg, character);
            let remaining = remaining_cooldown_ticks(&pg.owner, restored.actor, dash_id());
            assert!(
                (70..=90).contains(&remaining),
                "clean restart must restore remaining cooldown: {remaining}"
            );
        });
    }

    #[test]
    #[ignore]
    fn postgres_12c_c7r_character_cooldowns_are_isolated() {
        with_db(|pg| {
            let mira = pg.enter("Mira");
            let nia = pg.enter_as("dev.other", "Nia");
            arm_cooldown(&mut pg.owner, mira.actor, dash_id(), 120);
            assert!(pg.owner.world().ability_cooldown_ready(nia.actor, dash_id()));
            let mira_id = mira.character;
            let nia_id = nia.character;
            commit_logout(pg, &mira);
            pg.owner.prepare_logout(nia.connection).unwrap();
            pg.service.release_lease(&nia.lease).unwrap();

            let mira_back = restart(pg, mira_id);
            let nia_login = DevLogin::parse("dev.other").unwrap();
            let admission = pg.service.admit(&nia_login, nia_id).unwrap();
            let SessionAdmission::Granted {
                authority: Some(lease),
                restore,
            } = admission
            else {
                panic!("expected nia grant");
            };
            let connection = ConnectionId::from_raw(pg.next_connection);
            pg.next_connection += 1;
            pg.owner
                .enter_restored(
                    connection,
                    *restore,
                    purgatory_simulation::ChannelId::DEFAULT,
                    Some(lease.clone()),
                    None,
                    None,
                    None,
                )
                .unwrap();
            let nia_actor = pg.owner.entity_of(connection).unwrap();
            assert!(
                !pg.owner
                    .world()
                    .ability_cooldown_ready(mira_back.actor, dash_id())
            );
            assert!(
                pg.owner.world().ability_cooldown_ready(nia_actor, dash_id()),
                "sibling character must not inherit cooldowns"
            );
            let _ = lease;
        });
    }

    #[test]
    #[ignore]
    fn postgres_12c_c7r_injected_final_save_failure_keeps_cooldowns_after_lease_expiry() {
        with_db(|pg| {
            let first = pg.enter("Mira");
            arm_cooldown(&mut pg.owner, first.actor, dash_id(), 600);
            let character = first.character;
            let Some((authority, snapshot)) = pg.owner.prepare_logout(first.connection).unwrap()
            else {
                panic!("expected leased logout");
            };
            pg.service.fail_next_snapshot_save_for_test().unwrap();
            let err = pg
                .service
                .complete_logout_handoff(&authority, snapshot.clone())
                .expect_err("injected snapshot failure must fail the handoff");
            assert!(
                err.to_string().contains("injected character snapshot save failure")
                    || err.to_string().contains("final character snapshot was not applied"),
                "unexpected handoff error: {err}"
            );
            assert!(
                matches!(
                    pg.service.admit(&pg.login, character).unwrap(),
                    SessionAdmission::Held
                ),
                "failed handoff must keep the lease"
            );
            // Lease expiry alone is not settlement and not crash proof.
            pg.service.expire_lease_for_test(&pg.login).unwrap();
            assert!(
                matches!(
                    pg.service.admit(&pg.login, character).unwrap(),
                    SessionAdmission::Unresolved(_)
                ),
                "ordinary admit must stay blocked while continuity is unresolved"
            );
            // Same-process outage recovery: reclaim + settle pending absolute deadlines.
            pg.service
                .complete_logout_handoff(&authority, snapshot)
                .unwrap();
            let again = restart(pg, character);
            assert!(
                !pg.owner
                    .world()
                    .ability_cooldown_ready(again.actor, dash_id()),
                "staged cooldowns must survive lease expiry after a failed final snapshot"
            );
            let remaining = remaining_cooldown_ticks(&pg.owner, again.actor, dash_id());
            assert!(
                (500..=600).contains(&remaining),
                "remaining cooldown after recovery: {remaining}"
            );
        });
    }

    #[test]
    #[ignore]
    fn postgres_12c_c7r_ignored_stale_final_handoff_does_not_release_lease() {
        with_db(|pg| {
            let first = pg.enter("Mira");
            arm_cooldown(&mut pg.owner, first.actor, dash_id(), 450);
            let Some((authority, snapshot)) = pg.owner.prepare_logout(first.connection).unwrap()
            else {
                panic!("expected leased logout");
            };
            // Commit a newer revision first so the logout snapshot becomes stale.
            let mut newer = snapshot.clone();
            newer.persistence_revision = newer.persistence_revision.saturating_add(1);
            pg.service
                .save_snapshot_leased_outcome(newer, Some(&authority))
                .unwrap();
            let err = pg
                .service
                .complete_logout_handoff(&authority, snapshot.clone())
                .expect_err("ignored-stale final handoff must not release");
            assert!(
                err.to_string()
                    .contains("final character snapshot was not applied"),
                "unexpected handoff error: {err}"
            );
            assert!(matches!(
                pg.service.admit(&pg.login, first.character).unwrap(),
                SessionAdmission::Held
            ));
            let holder = pg
                .service
                .server_process_id()
                .expect("process id")
                .to_string();
            pg.service.expire_lease_for_test(&pg.login).unwrap();
            assert!(matches!(
                pg.service.admit(&pg.login, first.character).unwrap(),
                SessionAdmission::Unresolved(_)
            ));
            // Outage settlement with a restore-advancing snapshot that keeps staged CDs.
            let mut settled = snapshot;
            settled.persistence_revision = settled.persistence_revision.saturating_add(2);
            pg.service
                .complete_logout_handoff(&authority, settled)
                .unwrap();
            let again = restart(pg, first.character);
            assert!(
                !pg.owner
                    .world()
                    .ability_cooldown_ready(again.actor, dash_id()),
                "stale final handoff must still leave staged cooldowns durable"
            );
            let _ = holder;
        });
    }

    #[test]
    #[ignore]
    fn postgres_12c_c7r_equal_revision_conflicting_cooldown_snapshot_does_not_clear() {
        with_db(|pg| {
            let first = pg.enter("Mira");
            arm_cooldown(&mut pg.owner, first.actor, dash_id(), 600);
            let Some((authority, snapshot)) = pg.owner.prepare_logout(first.connection).unwrap()
            else {
                panic!("expected leased logout");
            };
            pg.service
                .save_final_character_handoff(&authority, snapshot.clone())
                .unwrap();
            let mut conflicting = snapshot.clone();
            conflicting.ability_cooldowns = Some(Vec::new());
            let outcome = pg
                .service
                .save_snapshot_leased_outcome(conflicting, Some(&authority))
                .unwrap();
            assert!(outcome.applied, "equal-revision same restore stays applied");
            assert!(!outcome.ignored_stale);
            pg.service.release_lease(&authority).unwrap();
            let restored = restart(pg, first.character);
            assert!(
                !pg.owner
                    .world()
                    .ability_cooldown_ready(restored.actor, dash_id()),
                "equal-revision empty cooldown payload must not clear durable state"
            );
        });
    }

    #[test]
    #[ignore]
    fn postgres_12c_c7r_retry_after_injected_failure_restores_remaining_cooldown() {
        with_db(|pg| {
            let first = pg.enter("Mira");
            arm_cooldown(&mut pg.owner, first.actor, dash_id(), 540);
            let character = first.character;
            let Some((authority, snapshot)) = pg.owner.prepare_logout(first.connection).unwrap()
            else {
                panic!("expected leased logout");
            };
            pg.service.fail_next_snapshot_save_for_test().unwrap();
            assert!(pg
                .service
                .complete_logout_handoff(&authority, snapshot.clone())
                .is_err());
            // Successful retry of the same final handoff.
            pg.service
                .complete_logout_handoff(&authority, snapshot)
                .unwrap();
            let again = restart(pg, character);
            let remaining = remaining_cooldown_ticks(&pg.owner, again.actor, dash_id());
            assert!(
                (500..=540).contains(&remaining),
                "successful retry must restore remaining cooldown: {remaining}"
            );
        });
    }

    #[test]
    #[ignore]
    fn postgres_12c_c7r_failed_and_stale_cooldown_saves_block_reset_exploit() {
        with_db(|pg| {
            let first = pg.enter("Mira");
            arm_cooldown(&mut pg.owner, first.actor, dash_id(), 180);
            let Some((authority, snapshot)) = pg.owner.prepare_logout(first.connection).unwrap()
            else {
                panic!("expected leased logout");
            };
            assert!(
                snapshot
                    .ability_cooldowns
                    .as_ref()
                    .is_some_and(|rows| !rows.is_empty()),
                "logout snapshot must capture cooldowns before handoff"
            );
            pg.service.fail_next_snapshot_save_for_test().unwrap();
            assert!(pg
                .service
                .complete_logout_handoff(&authority, snapshot.clone())
                .is_err());
            let held = pg.service.admit(&pg.login, first.character).unwrap();
            assert!(
                matches!(held, SessionAdmission::Held),
                "failed logout save must keep the lease and block re-entry"
            );

            // Conflicting empty rewrite while the lease is still held must not
            // clear cooldowns staged by the failed handoff attempt. After the
            // injected failure the character revision was not advanced, so an
            // older-or-equal empty payload is either ignored or an idempotent
            // restore ack that no longer replaces cooldown rows.
            let mut conflicting = snapshot.clone();
            conflicting.persistence_revision =
                conflicting.persistence_revision.saturating_sub(1);
            conflicting.ability_cooldowns = Some(Vec::new());
            let outcome = pg
                .service
                .save_snapshot_leased_outcome(conflicting, Some(&authority))
                .unwrap();
            assert!(
                outcome.ignored_stale || outcome.applied,
                "conflicting empty save must commit without storage failure"
            );

            // Successful completion after the injected failure.
            pg.service
                .complete_logout_handoff(&authority, snapshot)
                .unwrap();

            let again = restart(pg, first.character);
            assert!(
                !pg.owner
                    .world()
                    .ability_cooldown_ready(again.actor, dash_id()),
                "conflicting empty cooldown save must not reset the committed cooldown"
            );
        });
    }

    #[test]
    #[ignore]
    fn postgres_12c_c7r_respawn_and_map_transition_keep_live_cooldowns() {
        with_db(|pg| {
            let entered = pg.enter("Mira");
            arm_cooldown(&mut pg.owner, entered.actor, dash_id(), 75);
            assert!(pg.owner.world_mut().set_health(
                entered.actor,
                Health {
                    current: 0.0,
                    max: PLAYER_HEALTH_MAX,
                },
            ));
            pg.owner.handle_respawn(entered.connection);
            assert_eq!(
                remaining_cooldown_ticks(&pg.owner, entered.actor, dash_id()),
                75,
                "ordinary respawn must keep the live cooldown"
            );

            let before = remaining_cooldown_ticks(&pg.owner, entered.actor, dash_id());
            let map = pg.owner.registry.map("map.map2").expect("MAP2");
            let map_id = pg.owner.registry.map_id(map.content_id).expect("MAP2 id");
            let address = purgatory_simulation::WorldAddress::new(
                map_id,
                purgatory_simulation::ChannelId::DEFAULT,
                purgatory_simulation::InstanceId::DEFAULT,
            );
            assert!(pg.owner.set_entity_address(entered.connection, address));
            assert_eq!(
                remaining_cooldown_ticks(&pg.owner, entered.actor, dash_id()),
                before,
                "map/channel address change must keep the same live entity cooldown"
            );
            assert_eq!(pg.owner.entity_of(entered.connection), Some(entered.actor));
        });
    }

    #[test]
    #[ignore]
    fn postgres_12c_c7r_cooldown_survives_ability_ungrant_and_regrant() {
        with_db(|pg| {
            let first = pg.enter("Mira");
            assert!(pg.owner.world_mut().grant_learned_ability(first.actor, dash_id()));
            arm_cooldown(&mut pg.owner, first.actor, dash_id(), 150);
            // Capture while granted, then prove restore still arms the timer even
            // before a later re-grant path (rows are ability-identity keyed).
            let character = first.character;
            commit_logout(pg, &first);
            let again = restart(pg, character);
            assert!(
                !pg.owner
                    .world()
                    .ability_cooldown_ready(again.actor, dash_id())
            );
            assert!(pg.owner.world_mut().grant_learned_ability(again.actor, dash_id()));
            assert!(
                !pg.owner
                    .world()
                    .ability_cooldown_ready(again.actor, dash_id()),
                "re-grant must not clear a durable remaining cooldown"
            );
        });
    }

    #[test]
    #[ignore]
    fn postgres_12c_c7r_ordinary_login_cannot_authorize_crash_recovery() {
        with_db(|pg| {
            let first = pg.enter("Mira");
            arm_cooldown(&mut pg.owner, first.actor, dash_id(), 200);
            let character = first.character;
            let Some((authority, snapshot)) = pg.owner.prepare_logout(first.connection).unwrap()
            else {
                panic!("expected leased logout");
            };
            pg.service.fail_next_cooldown_replace_for_test().unwrap();
            assert!(pg
                .service
                .complete_logout_handoff(&authority, snapshot)
                .is_err());
            let holder = pg
                .service
                .server_process_id()
                .expect("process id")
                .to_string();
            pg.service.expire_lease_for_test(&pg.login).unwrap();
            // Ownership + expiry alone never mint recovery authority.
            let err = pg
                .service
                .begin_crash_recovery(&purgatory_persistence::CrashRecoveryRequest {
                    login: pg.login.clone(),
                    character_id: character,
                    expected_holder_process_id: holder.clone(),
                    recovery_token: "player-guess".into(),
                })
                .expect_err("ordinary login must not authorize crash recovery");
            assert!(
                err.to_string().contains("crash recovery token rejected"),
                "unexpected: {err}"
            );
            assert!(matches!(
                pg.service.admit(&pg.login, character).unwrap(),
                SessionAdmission::Unresolved(_)
            ));
            let _ = holder;
        });
    }

    #[test]
    #[ignore]
    fn postgres_12c_c7r_foreign_process_cannot_bypass_unresolved_continuity() {
        with_db(|pg| {
            let first = pg.enter("Mira");
            arm_cooldown(&mut pg.owner, first.actor, dash_id(), 240);
            let character = first.character;
            let Some((authority, snapshot)) = pg.owner.prepare_logout(first.connection).unwrap()
            else {
                panic!("expected leased logout");
            };
            pg.service.fail_next_cooldown_replace_for_test().unwrap();
            assert!(pg
                .service
                .complete_logout_handoff(&authority, snapshot.clone())
                .is_err());
            pg.service.expire_lease_for_test(&pg.login).unwrap();
            let settings = pg.settings.clone();
            let mut foreign = PersistenceService::open_postgresql(&settings).unwrap();
            foreign.set_durable_content_rules(GameplayOwner::new().durable_content_rules());
            assert!(
                matches!(
                    foreign.admit(&pg.login, character).unwrap(),
                    SessionAdmission::Unresolved(_)
                ),
                "another process must not ordinary-admit unresolved continuity"
            );
            assert!(foreign.reclaim_outage_lease(&authority).is_err());
            // Same process still settles pending absolute deadlines.
            pg.service
                .complete_logout_handoff(&authority, snapshot)
                .unwrap();
            let again = restart(pg, character);
            assert!(!pg
                .owner
                .world()
                .ability_cooldown_ready(again.actor, dash_id()));
        });
    }

    #[test]
    #[ignore]
    fn postgres_12c_c7r_expired_recovery_authority_cannot_grant_gameplay() {
        with_db(|pg| {
            let first = pg.enter("Mira");
            let character = first.character;
            let holder = pg
                .service
                .server_process_id()
                .expect("process id")
                .to_string();
            pg.owner.prepare_logout(first.connection).unwrap();
            pg.service.expire_lease_for_test(&pg.login).unwrap();
            pg.service.set_crash_recovery_token_for_test("op-token");
            let (recovery, _) = pg
                .service
                .begin_crash_recovery(&purgatory_persistence::CrashRecoveryRequest {
                    login: pg.login.clone(),
                    character_id: character,
                    expected_holder_process_id: holder,
                    recovery_token: "op-token".into(),
                })
                .unwrap();
            // Recovery authority is settlement-only: ordinary commit must fail.
            let mint = DurableCommand {
                key: "c7r-recovery-must-not-write".into(),
                expected_revisions: vec![(character, 1)],
                place_new: vec![PlaceNewItem {
                    owner: character,
                    definition_content_id: purgatory_common::ITEM_DEV_SAMPLE_SCRAP,
                    quantity: 1,
                    location: CharacterItemLocation::Inventory { slot: 0 },
                }],
                moves: Vec::new(),
                retire: Vec::new(),
                narrative: Vec::new(),
                learned: Vec::new(),
                reserved_uses: Vec::new(),
            };
            let as_lease = purgatory_persistence::LeaseAuthority {
                login: recovery.login.clone(),
                character_id: recovery.character_id,
                generation: recovery.generation,
            };
            let err = pg
                .service
                .commit_durable_leased(&mint, Some(&as_lease))
                .expect_err("recovering authority must not commit ordinary gameplay");
            assert!(
                matches!(err, PersistError::LeaseLost),
                "expected LeaseLost for recovering gen, got {err}"
            );
            pg.service.expire_lease_for_test(&pg.login).unwrap();
            assert!(matches!(
                pg.service.admit(&pg.login, character).unwrap(),
                SessionAdmission::Unresolved(_)
            ));
            // Interrupted recovery cannot overwrite a newer recovery generation.
            let older = recovery.clone();
            let recovering_holder = pg
                .service
                .list_unresolved_leases()
                .unwrap()
                .into_iter()
                .next()
                .unwrap()
                .holder_process_id;
            let (newer, _) = pg
                .service
                .begin_crash_recovery(&purgatory_persistence::CrashRecoveryRequest {
                    login: pg.login.clone(),
                    character_id: character,
                    expected_holder_process_id: recovering_holder,
                    recovery_token: "op-token".into(),
                })
                .unwrap();
            assert!(newer.generation > older.generation);
            assert!(pg
                .service
                .finish_crash_recovery_settlement(&older)
                .is_err());
            pg.service
                .finish_crash_recovery_settlement(&newer)
                .unwrap();
            let _ = restart(pg, character);
        });
    }

    #[test]
    #[ignore]
    fn postgres_12c_c7r_crash_recovery_preserves_durable_cooldowns_and_economy() {
        with_db(|pg| {
            let first = pg.enter("Mira");
            arm_cooldown(&mut pg.owner, first.actor, dash_id(), 300);
            let character = first.character;
            let Some((authority, snapshot)) = pg.owner.prepare_logout(first.connection).unwrap()
            else {
                panic!("expected leased logout");
            };
            // Stage cooldowns, then fail snapshot so continuity stays live.
            pg.service.fail_next_snapshot_save_for_test().unwrap();
            assert!(pg
                .service
                .complete_logout_handoff(&authority, snapshot)
                .is_err());
            let holder = pg
                .service
                .server_process_id()
                .expect("process id")
                .to_string();
            let before = owned_item_ids(pg, character);
            pg.service.expire_lease_for_test(&pg.login).unwrap();
            // Simulate foreign restart after confirmed process death: open a new
            // service identity and use operator crash recovery.
            let settings = pg.settings.clone();
            let mut survivor = PersistenceService::open_postgresql(&settings).unwrap();
            survivor.set_durable_content_rules(GameplayOwner::new().durable_content_rules());
            survivor.set_crash_recovery_token_for_test("op-token");
            let (recovery, restore) = survivor
                .begin_crash_recovery(&purgatory_persistence::CrashRecoveryRequest {
                    login: pg.login.clone(),
                    character_id: character,
                    expected_holder_process_id: holder,
                    recovery_token: "op-token".into(),
                })
                .unwrap();
            assert!(
                restore
                    .ability_cooldowns
                    .iter()
                    .any(|row| row.ability_content_id == dash_id().raw().unwrap()),
                "crash recovery must load already-staged durable cooldowns"
            );
            survivor
                .replace_ability_cooldowns_recovery(
                    character,
                    &restore.ability_cooldowns,
                    &recovery,
                )
                .unwrap();
            survivor
                .finish_crash_recovery_settlement(&recovery)
                .unwrap();
            pg.service = survivor;
            let again = restart(pg, character);
            assert!(!pg
                .owner
                .world()
                .ability_cooldown_ready(again.actor, dash_id()));
            assert_eq!(owned_item_ids(pg, character), before);
        });
    }

    #[test]
    #[ignore]
    fn postgres_12c_c9_pending_handoff_retries_without_new_commands() {
        with_db(|pg| {
            // Worker must own the lease holder identity; a second PersistenceService
            // process id cannot reclaim this process's pending handoff.
            let handle =
                super::super::persist::PersistenceHandle::spawn_postgresql_for_test(&pg.settings)
                    .expect("worker");
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let login = pg.login.clone();
            pg.service.provision_dev_user(&login).unwrap();
            let created = pg.service.create_character(&login, "Mira").unwrap();
            let character = created.character_id;
            let admission = runtime
                .block_on(handle.admit_bound(login.clone(), character, None))
                .expect("worker admit");
            let SessionAdmission::Granted {
                authority: Some(lease),
                restore,
            } = admission
            else {
                panic!("expected worker-granted lease: {admission:?}");
            };
            let connection = ConnectionId::from_raw(pg.next_connection);
            pg.next_connection += 1;
            pg.owner
                .enter_restored(
                    connection,
                    *restore,
                    purgatory_simulation::ChannelId::DEFAULT,
                    Some(lease.clone()),
                    None,
                    None,
                    None,
                )
                .unwrap();
            let actor = pg.owner.entity_of(connection).unwrap();
            arm_cooldown(&mut pg.owner, actor, dash_id(), 420);
            let Some((authority, snapshot)) = pg.owner.prepare_logout(connection).unwrap() else {
                panic!("expected leased logout");
            };
            handle
                .remember_pending_handoff(authority.clone(), snapshot.clone())
                .expect("reserve pending");
            assert_eq!(handle.pending_handoff_count(), 1);
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
            while handle.pending_handoff_count() > 0 && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            assert_eq!(
                handle.pending_handoff_count(),
                0,
                "idle worker must settle pending handoffs without new commands"
            );
            assert!(
                handle.diagnostics().pending_retry_attempts > 0,
                "normal-operation retry must be observed"
            );
            // Re-open admission through the test service after worker settlement.
            pg.service = PersistenceService::open_postgresql(&pg.settings).unwrap();
            pg.service
                .set_durable_content_rules(GameplayOwner::new().durable_content_rules());
            let again = restart(pg, character);
            assert!(
                !pg.owner
                    .world()
                    .ability_cooldown_ready(again.actor, dash_id()),
                "settled pending handoff must restore cooldowns"
            );
            runtime.block_on(handle.shutdown(std::time::Duration::from_secs(2), None));
        });
    }

    #[test]
    #[ignore]
    fn postgres_12c_c9_settlement_boundaries_keep_unresolved_until_release() {
        with_db(|pg| {
            let first = pg.enter("Mira");
            arm_cooldown(&mut pg.owner, first.actor, dash_id(), 360);
            let character = first.character;
            let Some((authority, snapshot)) = pg.owner.prepare_logout(first.connection).unwrap()
            else {
                panic!("expected leased logout");
            };
            // Boundary 1→2: cooldowns committed, snapshot not yet applied.
            if let Some(cooldowns) = snapshot.ability_cooldowns.as_ref() {
                pg.service
                    .replace_ability_cooldowns_leased(character, cooldowns, &authority)
                    .unwrap();
            }
            assert!(
                matches!(
                    pg.service.admit(&pg.login, character).unwrap(),
                    SessionAdmission::Held
                ),
                "cooldown-only stage must not settle continuity"
            );
            // Boundary 2→3: snapshot applied, lease not released.
            let outcome = pg
                .service
                .save_snapshot_leased_outcome(snapshot.clone(), Some(&authority))
                .unwrap();
            assert!(outcome.permits_lease_release());
            assert!(
                matches!(
                    pg.service.admit(&pg.login, character).unwrap(),
                    SessionAdmission::Held
                ),
                "applied snapshot without release must keep continuity live"
            );
            // Boundary 3→4: release settles.
            pg.service.release_lease(&authority).unwrap();
            let again = restart(pg, character);
            assert!(!pg
                .owner
                .world()
                .ability_cooldown_ready(again.actor, dash_id()));
            // Repeated settlement with the old authority must not corrupt.
            assert!(pg
                .service
                .complete_logout_handoff(&authority, snapshot)
                .is_err());
        });
    }

    #[test]
    #[ignore]
    fn postgres_12c_c9_authority_loss_still_returns_recoverable_handoff() {
        with_db(|pg| {
            let first = pg.enter("Mira");
            arm_cooldown(&mut pg.owner, first.actor, dash_id(), 300);
            let character = first.character;
            pg.owner.lose_authority(first.connection);
            let Some((authority, snapshot)) = pg.owner.prepare_logout(first.connection).unwrap()
            else {
                panic!("authority loss must still return leased handoff for same-process reclaim");
            };
            assert!(
                snapshot
                    .ability_cooldowns
                    .as_ref()
                    .is_some_and(|rows| !rows.is_empty()),
                "authority-loss logout must capture cooldowns"
            );
            pg.service
                .complete_logout_handoff(&authority, snapshot)
                .unwrap();
            let again = restart(pg, character);
            assert!(!pg
                .owner
                .world()
                .ability_cooldown_ready(again.actor, dash_id()));
        });
    }

    #[test]
    #[ignore]
    fn postgres_12c_c9_pending_capacity_replace_at_limit() {
        with_db(|pg| {
            let handle =
                super::super::persist::PersistenceHandle::spawn_postgresql_for_test(&pg.settings)
                    .expect("worker");
            handle.set_max_pending_handoffs_for_test(1);
            let mira = pg.enter("Mira");
            let Some((a1, s1)) = pg.owner.prepare_logout(mira.connection).unwrap() else {
                panic!("expected mira handoff");
            };
            handle
                .remember_pending_handoff(a1.clone(), s1.clone())
                .unwrap();
            let other_id = CharacterId::from_raw(u64::MAX - 7);
            let mut other_character =
                purgatory_persistence::PersistentCharacter::new_default(other_id);
            other_character.persistence_revision = 1;
            let other_authority = purgatory_persistence::LeaseAuthority {
                login: pg.login.clone(),
                character_id: other_id,
                generation: 1,
            };
            let other_snapshot =
                purgatory_persistence::PersistentCharacterSnapshot::from_character(
                    &other_character,
                );
            let err = handle
                .remember_pending_handoff(other_authority, other_snapshot)
                .expect_err("second character must be refused at capacity");
            assert!(err.to_string().contains("capacity exhausted"), "{err}");
            let mut newer = s1.clone();
            newer.persistence_revision = newer.persistence_revision.saturating_add(1);
            handle
                .remember_pending_handoff(a1.clone(), newer)
                .unwrap();
            assert_eq!(handle.pending_handoff_count(), 1);
            pg.service
                .complete_logout_handoff(&a1, s1)
                .expect("settle mira with matching holder");
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(handle.shutdown(std::time::Duration::from_secs(2), None));
        });
    }

    fn stored_character(
        pg: &mut Pg,
        character: CharacterId,
    ) -> purgatory_persistence::PersistentCharacter {
        pg.service
            .load_owned_character(&pg.login, character)
            .unwrap()
            .unwrap()
    }

    fn owned_item_ids(pg: &mut Pg, character: CharacterId) -> Vec<ItemInstanceId> {
        pg.service
            .read_owned_restore(character)
            .unwrap()
            .items
            .into_iter()
            .map(|item| item.item_instance_id)
            .collect()
    }

    fn wait_saved_count(
        worker: &super::super::persist::PersistenceHandle,
        minimum: usize,
        label: &str,
    ) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            if worker.saved_ids_for_test().len() >= minimum {
                return;
            }
            if std::time::Instant::now() > deadline {
                panic!(
                    "{label}: snapshot worker did not report {minimum} successful save(s); saved={:?}",
                    worker.saved_ids_for_test()
                );
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    fn spawn_place_new_drop(
        pg: &mut Pg,
        entered: &Entered,
    ) -> purgatory_simulation::EntityId {
        let address = pg.owner.world().address_of(entered.actor).unwrap();
        let position = pg.owner.world().transform_of(entered.actor).unwrap().position;
        let (_item, entity) = pg
            .owner
            .world_mut()
            .spawn_world_drop_item(address, position, sword(), 1, 1)
            .unwrap();
        entity
    }

    /// Control: an unknown place_new commit retried under the original key
    /// returns the stored result and keeps one item instance.
    #[test]
    #[ignore]
    fn postgres_12c_c0_unknown_place_new_retry_keeps_the_original_key() {
        with_db(|pg| {
            let hero = pg.enter("Mira");
            let drop = spawn_place_new_drop(pg, &hero);
            pg.owner.apply_input(InputUpdate::Pickup {
                connection_id: hero.connection,
                request: PickupRequest {
                    seq: 1,
                    target: wire_id(drop),
                },
            });
            let staged = pg.owner.take_durable_commits();
            assert_eq!(staged.len(), 1);
            assert_eq!(staged[0].command.place_new.len(), 1);
            let original_key = staged[0].command.key.clone();
            let token = staged[0].token;
            let committed = pg
                .service
                .commit_durable_leased(&staged[0].command, staged[0].lease.as_ref())
                .expect("place_new commit");
            assert_eq!(committed.minted_item_ids.len(), 1);
            let unknown = PersistError::storage(
                "commit outcome unknown: reply was not observed",
            );
            let after_commit = owned_item_ids(pg, hero.character);
            let revision_after_commit = stored_character(pg, hero.character).persistence_revision;
            pg.owner.settle_durable(token, Err(unknown));
            let retry = pg.owner.take_durable_commits();
            assert_eq!(retry.len(), 1, "unknown outcome must retry the pending command");
            eprintln!(
                "C0_S1_CONTROL original_key={original_key} retry_key={} items_after_commit={after_commit:?} revision_after_commit={revision_after_commit}",
                retry[0].command.key
            );
            assert_eq!(retry[0].token, token);
            assert_eq!(
                retry[0].command.key, original_key,
                "retry without a snapshot must keep the original command key"
            );
            let stored = pg
                .service
                .commit_durable_leased(&retry[0].command, retry[0].lease.as_ref())
                .expect("same-key retry must return the stored place_new result");
            let after_retry = owned_item_ids(pg, hero.character);
            eprintln!(
                "C0_S1_CONTROL retry_minted={:?} items_after_retry={after_retry:?} revision_after_retry={}",
                stored.minted_item_ids,
                stored_character(pg, hero.character).persistence_revision
            );
            assert_eq!(after_retry, after_commit);
            assert_eq!(after_retry.len(), 1);
            pg.owner.settle_durable(token, Ok(stored));
            assert_eq!(owned_item_ids(pg, hero.character).len(), 1);
        });
    }

    /// S1 diagnostic: withhold a committed place_new result, let a health
    /// snapshot adopt a newer session revision, then retry the unresolved command.
    #[test]
    #[ignore]
    fn postgres_12c_c0_unknown_place_new_retry_after_health_snapshot() {
        with_db(|pg| {
            let hero = pg.enter("Mira");
            let worker = attach_snapshot_worker(pg);
            let drop = spawn_place_new_drop(pg, &hero);
            pg.owner.apply_input(InputUpdate::Pickup {
                connection_id: hero.connection,
                request: PickupRequest {
                    seq: 1,
                    target: wire_id(drop),
                },
            });
            let staged = pg.owner.take_durable_commits();
            assert_eq!(staged.len(), 1, "place_new pickup must stage");
            assert_eq!(
                staged[0].command.place_new.len(),
                1,
                "world pickup must create the item through place_new"
            );
            let original_key = staged[0].command.key.clone();
            let original_expected = staged[0].command.expected_revisions.clone();
            let original_command = staged[0].command.clone();
            let token = staged[0].token;
            let session_before = pg.owner.bindings[&hero.connection].committed_revision;
            let committed = pg
                .service
                .commit_durable_leased(&staged[0].command, staged[0].lease.as_ref())
                .expect("place_new commit");
            assert_eq!(committed.minted_item_ids.len(), 1);
            let unknown = PersistError::storage(
                "commit outcome unknown: reply was not observed",
            );
            let items_after_commit = owned_item_ids(pg, hero.character);
            let revision_after_commit = stored_character(pg, hero.character).persistence_revision;
            assert_eq!(
                items_after_commit.len(),
                1,
                "the withheld place_new commit must already own one item"
            );
            pg.owner.settle_durable(token, Err(unknown));
            assert!(pg.owner.world_mut().apply_damage(hero.actor, 5.0));
            pg.owner.simulate_tick(1.0 / 30.0);
            wait_saved_count(&worker, 1, "S1 health snapshot");
            pg.owner.adopt_snapshot_reports();
            let session_after_snapshot = pg.owner.bindings[&hero.connection].committed_revision;
            let stored_after_snapshot = stored_character(pg, hero.character);
            let retry = pg.owner.take_durable_commits();
            assert_eq!(retry.len(), 1, "the unresolved command must be retried");
            let retry_key = retry[0].command.key.clone();
            let retry_expected = retry[0].command.expected_revisions.clone();
            let retry_result = pg
                .service
                .commit_durable_leased(&retry[0].command, retry[0].lease.as_ref());
            let items_after_retry = owned_item_ids(pg, hero.character);
            let revision_after_retry = stored_character(pg, hero.character).persistence_revision;
            let retry_summary = match &retry_result {
                Ok(result) => format!(
                    "ok minted={:?} revisions={:?}",
                    result.minted_item_ids, result.revisions
                ),
                Err(err) => format!("err {err}"),
            };
            eprintln!(
                "C0_S1 original_key={original_key} original_expected={original_expected:?} session_before={session_before} items_after_commit={items_after_commit:?} revision_after_commit={revision_after_commit} session_after_snapshot={session_after_snapshot} db_revision_after_snapshot={} db_health_revision={} saved={:?} retry_key={retry_key} retry_expected={retry_expected:?} retry={retry_summary} items_after_retry={items_after_retry:?} revision_after_retry={revision_after_retry}",
                stored_after_snapshot.persistence_revision,
                stored_after_snapshot.health_revision,
                worker.saved_ids_for_test()
            );
            match retry_result {
                Ok(result) => pg.owner.settle_durable(token, Ok(result)),
                Err(err) => pg.owner.settle_durable(token, Err(err)),
            }
            let items_after_settle = owned_item_ids(pg, hero.character);
            let world_items = pg.owner.world().inventory_snapshot(hero.actor);
            eprintln!(
                "C0_S1 items_after_settle={items_after_settle:?} world_inventory={world_items:?} last_pickup={:?} session_after_settle={}",
                pg.owner.bindings[&hero.connection].last_pickup_result,
                pg.owner.bindings[&hero.connection].committed_revision
            );
            assert_eq!(
                retry_key, original_key,
                "unknown place_new retry changed command key from {original_key} to {retry_key}; items after commit {items_after_commit:?}, items after retry {items_after_retry:?}"
            );
            assert_eq!(retry_expected, original_expected);
            assert_eq!(retry[0].command.place_new, original_command.place_new);
            assert_eq!(retry[0].command.moves, original_command.moves);
            assert_eq!(retry[0].command.retire, original_command.retire);
            assert_eq!(retry[0].command.reserved_uses, original_command.reserved_uses);
            assert_eq!(
                items_after_retry, items_after_commit,
                "unknown place_new retry changed owned items from {items_after_commit:?} to {items_after_retry:?}"
            );
            assert_eq!(items_after_retry.len(), 1);
            assert_eq!(items_after_settle, items_after_commit);
            assert_eq!(items_after_settle.len(), 1);
            let minted = items_after_commit[0];
            assert!(
                pg.owner.world().inventory_contains(hero.actor, minted),
                "resolved pickup must place the committed item in World"
            );
            assert!(
                pg.owner
                    .world()
                    .world_drop_entity_for_item(minted)
                    .is_none()
            );
            assert!(matches!(
                pg.owner.bindings[&hero.connection].last_pickup_result,
                Some(ServerItem::PickupAccepted { seq: 1, .. })
            ));
            assert_eq!(
                pg.service.read_item(minted).unwrap().unwrap().owner,
                ItemOwner::Character {
                    character_id: hero.character,
                    location: CharacterItemLocation::Inventory { slot: 0 },
                }
            );
            let _ = revision_after_retry;
        });
    }

    /// Session-side observation of retry alignment after a successful snapshot report.
    #[test]
    fn c0_unknown_retry_key_after_successful_snapshot_report() {
        let (mut owner, id, character, item) = revision_owner();
        let persist = super::super::persist::PersistenceHandle::queue_only_for_test(8);
        owner.set_persist(persist.clone());
        stage_one_drop(&mut owner, id, 1, item);
        let staged = owner.take_durable_commits();
        assert_eq!(staged.len(), 1);
        let original_key = staged[0].command.key.clone();
        let token = staged[0].token;
        owner.settle_durable(
            token,
            Err(PersistError::storage(
                "commit outcome unknown: reply was not observed",
            )),
        );
        persist.push_save_report_for_test(report(character, 2, true));
        let retry = owner.take_durable_commits();
        assert_eq!(retry.len(), 1);
        eprintln!(
            "C0_S1_UNIT original_key={original_key} retry_key={} retry_expected={:?} session={}",
            retry[0].command.key,
            retry[0].command.expected_revisions,
            owner.bindings[&id].committed_revision
        );
        assert_eq!(
            retry[0].command.key, original_key,
            "unknown retry key changed from {original_key} to {} after a successful snapshot report",
            retry[0].command.key
        );
        assert_eq!(retry[0].command.expected_revisions, vec![(character, 1)]);
    }

    /// S2 diagnostic: a queued snapshot that the database later ignores as stale
    /// still reports success. Compare the session revision with the committed row.
    #[test]
    #[ignore]
    fn postgres_12c_c0_stale_snapshot_success_and_session_revision() {
        with_db(|pg| {
            let hero = pg.enter("Mira");
            let worker = attach_snapshot_worker(pg);
            let session_before = pg.owner.bindings[&hero.connection].committed_revision;
            let db_before = stored_character(pg, hero.character);
            let stall = worker.stall_next_command_save();
            assert!(pg.owner.world_mut().apply_damage(hero.actor, 5.0));
            pg.owner.simulate_tick(1.0 / 30.0);
            let snapshot_revision = pg.owner.bindings[&hero.connection].persistence_revision;
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
            while !stall.entered() {
                if std::time::Instant::now() > deadline {
                    panic!("snapshot save stall was not entered");
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            let queued = pg.owner.bindings[&hero.connection]
                .snapshots
                .queued
                .iter()
                .copied()
                .collect::<Vec<_>>();
            let mut revision = stored_character(pg, hero.character).persistence_revision;
            for slot in 0..2u16 {
                let command = DurableCommand {
                    key: format!("c0-s2-advance-{}-{slot}", hero.character.raw()),
                    expected_revisions: vec![(hero.character, revision)],
                    place_new: vec![PlaceNewItem {
                        owner: hero.character,
                        definition_content_id: sword(),
                        quantity: 1,
                        location: CharacterItemLocation::Inventory { slot },
                    }],
                    moves: Vec::new(),
                    retire: Vec::new(),
                    narrative: Vec::new(),
                    learned: Vec::new(),
                    reserved_uses: Vec::new(),
                };
                let committed = pg
                    .service
                    .commit_durable_leased(&command, Some(&hero.lease))
                    .unwrap_or_else(|err| panic!("advance commit at revision {revision}: {err}"));
                revision = committed
                    .revisions
                    .iter()
                    .find(|(id, _)| *id == hero.character)
                    .unwrap()
                    .1;
            }
            let db_advanced = stored_character(pg, hero.character);
            let session_while_stalled = pg.owner.bindings[&hero.connection].committed_revision;
            stall.release();
            wait_saved_count(&worker, 1, "S2 stale snapshot");
            let db_after_stale = stored_character(pg, hero.character);
            pg.owner.adopt_snapshot_reports();
            let session_after = pg.owner.bindings[&hero.connection].committed_revision;
            let items = owned_item_ids(pg, hero.character);
            eprintln!(
                "C0_S2 session_before={session_before} db_before={} health_before={:?} snapshot_revision={snapshot_revision} queued={queued:?} session_while_stalled={session_while_stalled} db_advanced={} restore_advanced={}/{} health_advanced={:?} health_revision_advanced={} saved={:?} db_after_stale={} restore_after={}/{} health_after={:?} health_revision_after={} session_after={session_after} items={items:?}",
                db_before.persistence_revision,
                db_before.current_health_milli,
                db_advanced.persistence_revision,
                db_advanced.restore.map_authored,
                db_advanced.restore.point_id,
                db_advanced.current_health_milli,
                db_advanced.health_revision,
                worker.saved_ids_for_test(),
                db_after_stale.persistence_revision,
                db_after_stale.restore.map_authored,
                db_after_stale.restore.point_id,
                db_after_stale.current_health_milli,
                db_after_stale.health_revision,
            );
            assert_eq!(
                db_after_stale.persistence_revision, db_advanced.persistence_revision,
                "stale snapshot changed the committed database revision"
            );
            assert!(
                snapshot_revision < db_advanced.persistence_revision,
                "diagnostic did not make snapshot {snapshot_revision} older than database revision {}",
                db_advanced.persistence_revision
            );
            assert_eq!(
                session_after, session_while_stalled,
                "ignored stale snapshot advanced session committed_revision from {session_while_stalled} to {session_after}; database revision is {}",
                db_after_stale.persistence_revision
            );
            assert_eq!(session_after, session_before);
            assert_ne!(
                session_after, db_after_stale.persistence_revision,
                "session must not adopt the newer database revision from an ignored snapshot"
            );
            assert_eq!(db_after_stale.current_health_milli, Some(15_000));
            assert_eq!(db_after_stale.health_revision, 1);
            assert_eq!(db_after_stale.restore.map_authored, "map.map1");
            assert_eq!(db_after_stale.restore.point_id, "default");
        });
    }

    fn traveler_dialogue(
        pg: &Pg,
    ) -> (purgatory_common::ContentId, String, purgatory_content::DialogueBeatIndex) {
        let dialogue = pg
            .owner
            .registry
            .npc_dialogue("npc.welcome.traveler_stayed")
            .expect("traveler dialogue");
        (
            dialogue.content_id,
            dialogue.beats[0].id.clone(),
            purgatory_content::DialogueBeatIndex::from_raw(0),
        )
    }

    fn commit_private_narrative(
        pg: &mut Pg,
        entered: &Entered,
        fact: &str,
        npc: &str,
        learn_dash: bool,
    ) {
        let (npc_id, beat_id, _) = traveler_dialogue(pg);
        let revision = pg
            .owner
            .bindings
            .get(&entered.connection)
            .unwrap()
            .committed_revision;
        let lease = pg
            .owner
            .bindings
            .get(&entered.connection)
            .unwrap()
            .authority
            .clone()
            .unwrap();
        let dash = pg
            .owner
            .registry
            .ability("skill.movement.dash")
            .unwrap()
            .id;
        let command = DurableCommand {
            key: format!("c3-narrative-{}-{fact}", entered.character.raw()),
            expected_revisions: vec![(entered.character, revision)],
            place_new: Vec::new(),
            moves: Vec::new(),
            retire: Vec::new(),
            narrative: vec![
                NarrativeWrite::SetFact {
                    character_id: entered.character,
                    fact_key: fact.into(),
                    value: true,
                },
                NarrativeWrite::MarkNpcMet {
                    character_id: entered.character,
                    npc_authored: npc.into(),
                },
                NarrativeWrite::MarkDialogueHeard {
                    character_id: entered.character,
                    npc_content_id: npc_id,
                    beat_id,
                },
            ],
            learned: if learn_dash {
                vec![LearnedAbilityWrite {
                    character_id: entered.character,
                    ability_content_id: dash,
                }]
            } else {
                Vec::new()
            },
            reserved_uses: Vec::new(),
        };
        let result = pg
            .service
            .commit_durable_leased(&command, Some(&lease))
            .unwrap();
        let next = result
            .revisions
            .iter()
            .find(|(id, _)| *id == entered.character)
            .unwrap()
            .1;
        if let Some(binding) = pg.owner.bindings.get_mut(&entered.connection) {
            binding.committed_revision = next;
            binding.persistence_revision = next;
        }
    }

    fn admit_character(
        pg: &mut Pg,
        login: &str,
        character: CharacterId,
    ) -> (
        Entered,
        tokio::sync::mpsc::Receiver<ServerControl>,
    ) {
        let login = DevLogin::parse(login).unwrap();
        let admission = pg.service.admit(&login, character).unwrap();
        let SessionAdmission::Granted {
            authority: Some(lease),
            restore,
        } = admission
        else {
            panic!("expected granted admission for {character:?}");
        };
        let connection = ConnectionId::from_raw(pg.next_connection);
        pg.next_connection += 1;
        let (tx, rx) = tokio::sync::mpsc::channel(16);
        pg.owner
            .enter_restored(
                connection,
                *restore,
                purgatory_simulation::ChannelId::DEFAULT,
                Some(lease.clone()),
                None,
                Some(tx),
                None,
            )
            .unwrap();
        let actor = pg.owner.entity_of(connection).unwrap();
        (
            Entered {
                connection,
                character,
                lease,
                actor,
            },
            rx,
        )
    }

    fn inventory_ids(owner: &GameplayOwner, actor: purgatory_simulation::EntityId) -> Vec<ItemInstanceId> {
        owner
            .world()
            .inventory_snapshot(actor)
            .into_iter()
            .map(|(_, item, _)| item)
            .collect()
    }

    fn channel_inventory_ids(
        rx: &mut tokio::sync::mpsc::Receiver<ServerControl>,
    ) -> Vec<ItemInstanceId> {
        let mut ids = Vec::new();
        while let Ok(message) = rx.try_recv() {
            if let ServerControl::Inventory(snapshot) = message {
                ids = snapshot
                    .entries
                    .iter()
                    .map(|entry| entry.item_instance_id)
                    .collect();
            }
        }
        ids
    }

    #[test]
    #[ignore]
    fn postgres_12c_c3_same_account_characters_stay_isolated_across_switch() {
        with_db(|pg| {
            let first = pg.enter("Mira");
            let bag = pg.place_item(&first, headwear(), 0, 1);
            let weapon = pg.place_item(&first, sword(), 1, 2);
            pg.owner.apply_input(InputUpdate::Equip {
                connection_id: first.connection,
                request: EquipRequest {
                    seq: 1,
                    slot: purgatory_simulation::EquipmentSlot::Weapon as u8,
                    item_instance_id: weapon,
                },
            });
            pg.settle_next();
            commit_private_narrative(
                pg,
                &first,
                "c3.mira.fact",
                "npc.welcome.traveler_stayed",
                true,
            );
            assert!(pg.owner.world_mut().apply_damage(first.actor, 4.0));
            let mira_hp = live_hp(&pg.owner, first.actor);
            let sibling = pg.service.create_character(&pg.login, "Nia").unwrap();
            assert!(matches!(
                pg.service.admit(&pg.login, sibling.character_id).unwrap(),
                SessionAdmission::Held
            ));
            let mira = first.character;
            commit_logout(pg, &first);

            let (second, mut second_rx) = admit_character(pg, "dev.local", sibling.character_id);
            assert!(inventory_ids(&pg.owner, second.actor).is_empty());
            assert!(!pg.owner.world().inventory_contains(second.actor, bag));
            assert!(!pg.owner.world().inventory_contains(second.actor, weapon));
            assert!(
                pg.owner
                    .world()
                    .equipped_instance(second.actor, purgatory_simulation::EquipmentSlot::Weapon)
                    .is_none()
            );
            assert!(!pg.owner.world().ability_granted(second.actor, dash_id()));
            assert!(!pg.owner.narrative.fact(second.actor, "c3.mira.fact"));
            assert!(!pg.owner.narrative.npc_met(second.actor, "npc.welcome.traveler_stayed"));
            let (npc_id, _, beat_index) = traveler_dialogue(pg);
            assert!(!pg.owner.narrative.dialogue_heard(second.actor, npc_id, beat_index));
            assert!((live_hp(&pg.owner, second.actor) - mira_hp).abs() > 1.0);
            let second_seen = channel_inventory_ids(&mut second_rx);
            assert!(!second_seen.contains(&bag) && !second_seen.contains(&weapon));

            let nia_bag = pg.place_item(&second, headwear(), 0, 3);
            commit_private_narrative(
                pg,
                &second,
                "c3.nia.fact",
                "npc.welcome.workshop_craftsperson",
                false,
            );
            assert!(pg.owner.world_mut().apply_damage(second.actor, 7.0));
            let nia_hp = live_hp(&pg.owner, second.actor);
            let nia = second.character;
            commit_logout(pg, &second);

            let (mira_back, mut mira_rx) = admit_character(pg, "dev.local", mira);
            assert!(pg.owner.world().inventory_contains(mira_back.actor, bag));
            assert_eq!(
                pg.owner.world().equipped_instance(
                    mira_back.actor,
                    purgatory_simulation::EquipmentSlot::Weapon,
                ),
                Some(weapon)
            );
            assert!(!pg.owner.world().inventory_contains(mira_back.actor, nia_bag));
            assert!(pg.owner.world().ability_granted(mira_back.actor, dash_id()));
            assert!(pg.owner.narrative.fact(mira_back.actor, "c3.mira.fact"));
            assert!(!pg.owner.narrative.fact(mira_back.actor, "c3.nia.fact"));
            assert!(pg.owner.narrative.npc_met(mira_back.actor, "npc.welcome.traveler_stayed"));
            assert!(!pg
                .owner
                .narrative
                .npc_met(mira_back.actor, "npc.welcome.workshop_craftsperson"));
            assert!(pg.owner.narrative.dialogue_heard(mira_back.actor, npc_id, beat_index));
            assert!((live_hp(&pg.owner, mira_back.actor) - mira_hp).abs() < 1e-3);
            let mira_seen = channel_inventory_ids(&mut mira_rx);
            assert!(mira_seen.contains(&bag));
            assert!(!mira_seen.contains(&nia_bag));
            commit_logout(pg, &mira_back);

            let (nia_back, mut nia_rx) = admit_character(pg, "dev.local", nia);
            assert!(pg.owner.world().inventory_contains(nia_back.actor, nia_bag));
            assert!(!pg.owner.world().inventory_contains(nia_back.actor, bag));
            assert!(!pg.owner.world().inventory_contains(nia_back.actor, weapon));
            assert!(!pg.owner.world().ability_granted(nia_back.actor, dash_id()));
            assert!(pg.owner.narrative.fact(nia_back.actor, "c3.nia.fact"));
            assert!(!pg.owner.narrative.fact(nia_back.actor, "c3.mira.fact"));
            assert!(pg.owner.narrative.npc_met(nia_back.actor, "npc.welcome.workshop_craftsperson"));
            assert!(!pg.owner.narrative.npc_met(nia_back.actor, "npc.welcome.traveler_stayed"));
            assert!((live_hp(&pg.owner, nia_back.actor) - nia_hp).abs() < 1e-3);
            let nia_seen = channel_inventory_ids(&mut nia_rx);
            assert!(nia_seen.contains(&nia_bag));
            assert!(!nia_seen.contains(&bag) && !nia_seen.contains(&weapon));
        });
    }

    #[test]
    #[ignore]
    fn postgres_12c_c3_simultaneous_accounts_and_reconnect_stay_isolated() {
        with_db(|pg| {
            let alice = pg.enter_as("c3.alice", "AliceOne");
            let bob = pg.enter_as("c3.bob", "BobOne");
            let alice_bag = pg.place_item(&alice, headwear(), 0, 11);
            let bob_weapon = pg.place_item(&bob, sword(), 0, 12);
            pg.owner.apply_input(InputUpdate::Equip {
                connection_id: bob.connection,
                request: EquipRequest {
                    seq: 1,
                    slot: purgatory_simulation::EquipmentSlot::Weapon as u8,
                    item_instance_id: bob_weapon,
                },
            });
            pg.settle_next();
            commit_private_narrative(
                pg,
                &alice,
                "c3.alice.fact",
                "npc.welcome.traveler_stayed",
                true,
            );
            commit_private_narrative(
                pg,
                &bob,
                "c3.bob.fact",
                "npc.welcome.workshop_craftsperson",
                false,
            );
            assert!(pg.owner.world_mut().apply_damage(alice.actor, 3.0));
            assert!(pg.owner.world_mut().apply_damage(bob.actor, 6.0));
            let alice_hp = live_hp(&pg.owner, alice.actor);
            let bob_hp = live_hp(&pg.owner, bob.actor);
            assert!((alice_hp - bob_hp).abs() > 1.0);

            assert!(pg.owner.world().inventory_contains(alice.actor, alice_bag));
            assert!(!pg.owner.world().inventory_contains(alice.actor, bob_weapon));
            assert!(pg.owner.world().inventory_contains(bob.actor, bob_weapon)
                || pg.owner.world().equipped_instance(
                    bob.actor,
                    purgatory_simulation::EquipmentSlot::Weapon,
                ) == Some(bob_weapon));
            assert!(!pg.owner.world().inventory_contains(bob.actor, alice_bag));
            assert_ne!(
                pg.owner.world().equipped_instance(
                    alice.actor,
                    purgatory_simulation::EquipmentSlot::Weapon,
                ),
                Some(bob_weapon)
            );

            let (alice_tx, mut alice_rx) = tokio::sync::mpsc::channel(16);
            let (bob_tx, mut bob_rx) = tokio::sync::mpsc::channel(16);
            pg.owner.bindings.get_mut(&alice.connection).unwrap().interact = Some(alice_tx);
            pg.owner.bindings.get_mut(&bob.connection).unwrap().interact = Some(bob_tx);
            pg.owner.send_inventory_snapshot(alice.connection);
            pg.owner.send_inventory_snapshot(bob.connection);
            pg.owner.send_ability_grants(alice.connection);
            pg.owner.send_ability_grants(bob.connection);
            let alice_seen = channel_inventory_ids(&mut alice_rx);
            let bob_seen = channel_inventory_ids(&mut bob_rx);
            assert!(alice_seen.contains(&alice_bag));
            assert!(!alice_seen.contains(&bob_weapon));
            assert!(bob_seen.contains(&bob_weapon) || bob_seen.is_empty());
            assert!(!bob_seen.contains(&alice_bag));

            let bob_login = DevLogin::parse("c3.bob").unwrap();
            assert!(matches!(
                pg.service.admit(&bob_login, alice.character).unwrap(),
                SessionAdmission::NotOwned
            ));
            assert!(
                pg.service
                    .load_owned_character(&bob_login, alice.character)
                    .unwrap()
                    .is_none()
            );
            let alice_login = DevLogin::parse("c3.alice").unwrap();
            assert!(matches!(
                pg.service.admit(&alice_login, bob.character).unwrap(),
                SessionAdmission::NotOwned
            ));

            let alice_character = alice.character;
            let bob_character = bob.character;
            commit_logout(pg, &alice);
            let (alice_again, mut alice_again_rx) =
                admit_character(pg, "c3.alice", alice_character);
            assert!(pg.owner.world().inventory_contains(alice_again.actor, alice_bag));
            assert!(!pg.owner.world().inventory_contains(alice_again.actor, bob_weapon));
            assert!(pg.owner.narrative.fact(alice_again.actor, "c3.alice.fact"));
            assert!(!pg.owner.narrative.fact(alice_again.actor, "c3.bob.fact"));
            assert!((live_hp(&pg.owner, alice_again.actor) - alice_hp).abs() < 1e-3);
            assert!((live_hp(&pg.owner, bob.actor) - bob_hp).abs() < 1e-3);
            let restored = channel_inventory_ids(&mut alice_again_rx);
            assert!(restored.contains(&alice_bag));
            assert!(!restored.contains(&bob_weapon));
            assert!(pg.owner.entity_of(alice.connection).is_none());

            commit_logout(pg, &bob);
            let (bob_again, mut bob_again_rx) = admit_character(pg, "c3.bob", bob_character);
            assert_eq!(
                pg.owner.world().equipped_instance(
                    bob_again.actor,
                    purgatory_simulation::EquipmentSlot::Weapon,
                ),
                Some(bob_weapon)
            );
            assert!(!pg.owner.world().inventory_contains(bob_again.actor, alice_bag));
            assert!(pg.owner.narrative.fact(bob_again.actor, "c3.bob.fact"));
            assert!(!pg.owner.narrative.fact(bob_again.actor, "c3.alice.fact"));
            assert!(!pg.owner.world().ability_granted(bob_again.actor, dash_id()));
            assert!((live_hp(&pg.owner, bob_again.actor) - bob_hp).abs() < 1e-3);
            let bob_restored = channel_inventory_ids(&mut bob_again_rx);
            assert!(!bob_restored.contains(&alice_bag));
        });
    }

    #[test]
    #[ignore]
    fn postgres_12c_c3_reconnect_does_not_replay_previous_session_notices() {
        with_db(|pg| {
            let alice = pg.enter_as("c3.alice", "AliceTwo");
            let bag = pg.place_item(&alice, headwear(), 0, 21);
            let (tx, mut rx) = tokio::sync::mpsc::channel(8);
            pg.owner.bindings.get_mut(&alice.connection).unwrap().interact = Some(tx.clone());
            fill_interact(&tx, 8);
            pg.owner.apply_input(InputUpdate::Pickup {
                connection_id: alice.connection,
                request: PickupRequest {
                    seq: 1,
                    target: WireEntityId {
                        index: u32::MAX,
                        generation: 1,
                    },
                },
            });
            assert!(
                !pg.owner
                    .bindings
                    .get(&alice.connection)
                    .unwrap()
                    .pending_owner_notices
                    .is_empty()
            );
            let character = alice.character;
            let previous = alice.connection;
            commit_logout(pg, &alice);
            assert!(pg.owner.entity_of(previous).is_none());
            let (again, mut again_rx) = admit_character(pg, "c3.alice", character);
            let mut saw_old_reject = false;
            let mut saw_bag = false;
            while let Ok(message) = again_rx.try_recv() {
                match message {
                    ServerControl::Item(ServerItem::PickupRejected { seq: 1, .. }) => {
                        saw_old_reject = true;
                    }
                    ServerControl::Inventory(snapshot) => {
                        saw_bag = snapshot
                            .entries
                            .iter()
                            .any(|entry| entry.item_instance_id == bag);
                    }
                    _ => {}
                }
            }
            assert!(!saw_old_reject, "previous-session private outcome survived reconnect");
            assert!(saw_bag, "reconnect must deliver the restored owner inventory");
            assert!(
                pg.owner
                    .bindings
                    .get(&again.connection)
                    .unwrap()
                    .pending_owner_notices
                    .is_empty()
            );
            let _ = drain_interact(&mut rx);
        });
    }

    fn activate_current_portal(
        owner: &mut GameplayOwner,
        connection: ConnectionId,
        map_authored: &str,
    ) {
        let actor = owner.entity_of(connection).expect("actor");
        let address = owner.world().address_of(actor).expect("address");
        let portal = find_portal_at(owner, map_authored, "portal.001", address);
        let x = owner
            .world()
            .transform_of(portal)
            .expect("portal transform")
            .position[0];
        assert!(owner.set_player_x(connection, x));
        owner.apply_input(InputUpdate::PortalActivate {
            connection_id: connection,
            target: wire_id(portal),
        });
    }

    fn release_portal_reentry(owner: &mut GameplayOwner, connection: ConnectionId) {
        let epoch = owner.bindings[&connection].input.input_epoch;
        owner.apply_input(command_update(
            connection,
            latch_cmd(epoch, 1, false),
        ));
        expire_input_gate(owner);
    }

    struct C4Owned<'a> {
        bag: ItemInstanceId,
        weapon: ItemInstanceId,
        reward: ItemInstanceId,
        beat_id: &'a str,
        damaged: f32,
    }

    fn assert_owned_character_state(
        pg: &mut Pg,
        actor: purgatory_simulation::EntityId,
        character: CharacterId,
        owned: C4Owned<'_>,
        weapon_equipped: bool,
    ) {
        let C4Owned {
            bag,
            weapon,
            reward,
            beat_id,
            damaged,
        } = owned;
        assert!(
            pg.owner.world().inventory_contains(actor, bag),
            "inventory item identity must stay on the character"
        );
        assert!(
            pg.owner.world().inventory_contains(actor, reward),
            "dialogue reward identity must stay on the character"
        );
        if weapon_equipped {
            assert_eq!(
                pg.owner
                    .world()
                    .equipped_instance(actor, purgatory_simulation::EquipmentSlot::Weapon),
                Some(weapon),
                "equipped weapon must stay equipped"
            );
            assert!(!pg.owner.world().inventory_contains(actor, weapon));
        } else {
            assert!(pg.owner.world().inventory_contains(actor, weapon));
        }
        assert_eq!(
            pg.service.read_item(bag).unwrap().unwrap().owner,
            ItemOwner::Character {
                character_id: character,
                location: CharacterItemLocation::Inventory { slot: 1 },
            }
        );
        match pg.service.read_item(reward).unwrap().unwrap().owner {
            ItemOwner::Character {
                character_id,
                location: CharacterItemLocation::Inventory { .. },
            } if character_id == character => {}
            other => panic!("reward ownership changed: {other:?}"),
        }
        if weapon_equipped {
            assert_eq!(
                pg.service.read_item(weapon).unwrap().unwrap().owner,
                ItemOwner::Character {
                    character_id: character,
                    location: CharacterItemLocation::Equipped {
                        slot: purgatory_persistence::DurableEquipmentSlot::Weapon,
                    },
                }
            );
        }
        assert!(
            pg.owner
                .narrative
                .fact(actor, "welcome.workshop.package_at_inn")
        );
        assert!(
            pg.owner
                .narrative
                .npc_met(actor, "npc.welcome.traveler_stayed")
        );
        let dash = pg
            .owner
            .registry
            .ability("skill.movement.dash")
            .expect("dash")
            .id;
        assert!(pg.owner.world().ability_granted(actor, dash));
        if weapon_equipped {
            assert!(pg.owner.world().ability_granted(
                actor,
                purgatory_common::ABILITY_PRACTICE_SWORD_STRIKE
            ));
        }
        assert!((live_hp(&pg.owner, actor) - damaged).abs() < 1e-3);
        let stored = pg.service.read_owned_restore(character).unwrap();
        assert_eq!(
            stored.narrative.facts.get("welcome.workshop.package_at_inn"),
            Some(&true)
        );
        assert!(
            stored
                .narrative
                .npcs_met
                .contains("npc.welcome.traveler_stayed")
        );
        assert!(
            stored
                .narrative
                .learned_abilities
                .contains(&dash.raw().expect("dash id"))
        );
        assert!(
            stored
                .narrative
                .dialogue_heard
                .iter()
                .any(|(_, beat)| beat == beat_id)
        );
        let mut ids: Vec<_> = stored
            .items
            .iter()
            .map(|item| item.item_instance_id)
            .collect();
        ids.sort_by_key(|id| id.raw());
        let mut expected = vec![bag, weapon, reward];
        expected.sort_by_key(|id| id.raw());
        assert_eq!(ids, expected, "durable item identities must stay owned");
    }

    /// Actual portal travel and the existing DEV channel change must keep
    /// character-owned durable state, a valid restore location, and later
    /// durable commands in the same session.
    #[test]
    #[ignore]
    fn postgres_12c_c4_portal_and_channel_preserve_character_owned_state() {
        with_db(|pg| {
            let mut hero = pg.enter("Mira");
            let weapon = pg.place_item(&hero, sword(), 0, 1);
            let bag = pg.place_item(&hero, headwear(), 1, 2);
            pg.owner.apply_input(InputUpdate::Equip {
                connection_id: hero.connection,
                request: EquipRequest {
                    seq: 1,
                    slot: purgatory_simulation::EquipmentSlot::Weapon as u8,
                    item_instance_id: weapon,
                },
            });
            pg.settle_next();

            move_player_to_content(
                &mut pg.owner,
                hero.connection,
                "npc.welcome.traveler_stayed",
            );
            let traveler = find_content(&pg.owner, "npc.welcome.traveler_stayed");
            pg.owner.apply_input(InputUpdate::InteractOpen {
                connection_id: hero.connection,
                target: wire_id(traveler),
            });
            let active = pg
                .owner
                .dialogues
                .active(hero.actor)
                .expect("dialogue opened");
            let session_id = active.session_id;
            let beat_id = pg
                .owner
                .registry
                .npc_dialogue_by_id(active.npc_content_id)
                .and_then(|dialogue| dialogue.beat(active.beat_index))
                .expect("authored beat")
                .id
                .clone();
            let plan = super::super::dialogue::ChoicePlan {
                accepted: active,
                choice_index: 0,
                next: None,
                actions: vec![
                    purgatory_content::DialogueAction::GiveItem {
                        item_authored: "item.package".into(),
                        quantity: 1,
                    },
                    purgatory_content::DialogueAction::SetFact {
                        fact: "welcome.workshop.package_at_inn".into(),
                        value: true,
                    },
                    purgatory_content::DialogueAction::MarkNpcMet {
                        npc_authored: "npc.welcome.traveler_stayed".into(),
                    },
                    purgatory_content::DialogueAction::GrantAbility {
                        ability_authored: "skill.movement.dash".into(),
                    },
                ],
            };
            pg.owner
                .stage_dialogue(hero.connection, plan, Some(beat_id.clone()));
            let committed = pg.settle_next();
            assert_eq!(committed.minted_item_ids.len(), 1);
            let reward = committed.minted_item_ids[0];
            pg.owner.apply_input(InputUpdate::InteractClose {
                connection_id: hero.connection,
                session_id,
            });
            expire_dialogue_reopen_cooldown(&mut pg.owner);

            let _worker = attach_snapshot_worker(pg);
            assert!(pg.owner.world_mut().apply_damage(hero.actor, 5.0));
            let damaged = live_hp(&pg.owner, hero.actor);
            pg.owner.simulate_tick(1.0 / 30.0);
            let hp_revision = pg.owner.bindings[&hero.connection].persistence_revision;
            wait_adopted_snapshot(pg, hero.connection, hero.character, hp_revision);

            activate_current_portal(&mut pg.owner, hero.connection, MAP1_AUTHORED);
            assert_eq!(
                pg.owner.world().address_of(hero.actor).unwrap().map,
                purgatory_simulation::MapId::from_raw(2),
                "portal must arrive on map.map2"
            );
            assert_eq!(
                pg.owner.bindings[&hero.connection].restore.map_authored,
                MAP2_AUTHORED
            );
            assert_eq!(
                pg.owner.bindings[&hero.connection].restore.point_id,
                "default"
            );
            let portal_revision = pg.owner.bindings[&hero.connection].persistence_revision;
            wait_adopted_snapshot(pg, hero.connection, hero.character, portal_revision);
            let row = pg
                .service
                .load_owned_character(&pg.login, hero.character)
                .unwrap()
                .unwrap();
            assert_eq!(row.restore.map_authored, MAP2_AUTHORED);
            assert_eq!(row.restore.point_id, "default");
            let max = pg.owner.world().health_of(hero.actor).unwrap().max;
            assert_eq!(
                row.current_health_milli,
                Some(purgatory_persistence::health_milli(damaged, max))
            );
            assert_owned_character_state(
                pg,
                hero.actor,
                hero.character,
                C4Owned {
                    bag,
                    weapon,
                    reward,
                    beat_id: &beat_id,
                    damaged,
                },
                true,
            );

            expire_input_gate(&mut pg.owner);
            pg.owner.apply_input(InputUpdate::Unequip {
                connection_id: hero.connection,
                request: UnequipRequest {
                    seq: 2,
                    slot: purgatory_simulation::EquipmentSlot::Weapon as u8,
                },
            });
            pg.settle_next();
            assert!(pg.owner.world().inventory_contains(hero.actor, weapon));
            pg.owner.apply_input(InputUpdate::Equip {
                connection_id: hero.connection,
                request: EquipRequest {
                    seq: 3,
                    slot: purgatory_simulation::EquipmentSlot::Weapon as u8,
                    item_instance_id: weapon,
                },
            });
            pg.settle_next();
            assert_eq!(
                pg.owner
                    .world()
                    .equipped_instance(hero.actor, purgatory_simulation::EquipmentSlot::Weapon),
                Some(weapon)
            );

            let character = hero.character;
            commit_logout(pg, &hero);
            hero = restart(pg, character);
            assert_eq!(
                pg.owner.bindings[&hero.connection].restore.map_authored,
                MAP2_AUTHORED
            );
            assert_eq!(
                pg.owner.bindings[&hero.connection].restore.point_id,
                "default"
            );
            assert_eq!(
                pg.owner.world().address_of(hero.actor).unwrap().map,
                purgatory_simulation::MapId::from_raw(2)
            );
            assert_eq!(
                pg.owner
                    .world()
                    .transform_of(hero.actor)
                    .unwrap()
                    .position,
                authored_default(&pg.owner, MAP2_AUTHORED),
                "portal restore must land on the map.map2 default point"
            );
            assert_owned_character_state(
                pg,
                hero.actor,
                hero.character,
                C4Owned {
                    bag,
                    weapon,
                    reward,
                    beat_id: &beat_id,
                    damaged,
                },
                true,
            );
            let _worker = attach_snapshot_worker(pg);
            pg.owner.apply_input(InputUpdate::Unequip {
                connection_id: hero.connection,
                request: UnequipRequest {
                    seq: 1,
                    slot: purgatory_simulation::EquipmentSlot::Weapon as u8,
                },
            });
            pg.settle_next();
            pg.owner.apply_input(InputUpdate::Equip {
                connection_id: hero.connection,
                request: EquipRequest {
                    seq: 2,
                    slot: purgatory_simulation::EquipmentSlot::Weapon as u8,
                    item_instance_id: weapon,
                },
            });
            pg.settle_next();

            let map_before_channel = pg.owner.world().address_of(hero.actor).unwrap().map;
            pg.owner.apply_input(InputUpdate::DevSetChannel {
                connection_id: hero.connection,
                channel: 1,
            });
            let after_channel = pg.owner.world().address_of(hero.actor).unwrap();
            assert_eq!(after_channel.map, map_before_channel);
            assert_eq!(
                after_channel.channel,
                purgatory_simulation::ChannelId::from_raw(1)
            );
            assert_eq!(
                pg.owner.bindings[&hero.connection].restore.map_authored,
                MAP2_AUTHORED
            );
            assert_owned_character_state(
                pg,
                hero.actor,
                hero.character,
                C4Owned {
                    bag,
                    weapon,
                    reward,
                    beat_id: &beat_id,
                    damaged,
                },
                true,
            );

            expire_input_gate(&mut pg.owner);
            pg.owner.apply_input(InputUpdate::Drop {
                connection_id: hero.connection,
                request: DropRequest {
                    seq: 1,
                    item_instance_id: bag,
                },
            });
            pg.settle_next();
            assert!(!pg.owner.world().inventory_contains(hero.actor, bag));
            assert!(pg.owner.world().world_drop_entity_for_item(bag).is_some());
            pg.owner.apply_input(InputUpdate::Unequip {
                connection_id: hero.connection,
                request: UnequipRequest {
                    seq: 3,
                    slot: purgatory_simulation::EquipmentSlot::Weapon as u8,
                },
            });
            pg.settle_next();
            pg.owner.apply_input(InputUpdate::Equip {
                connection_id: hero.connection,
                request: EquipRequest {
                    seq: 4,
                    slot: purgatory_simulation::EquipmentSlot::Weapon as u8,
                    item_instance_id: weapon,
                },
            });
            pg.settle_next();

            release_portal_reentry(&mut pg.owner, hero.connection);
            activate_current_portal(&mut pg.owner, hero.connection, MAP2_AUTHORED);
            let returned = pg.owner.world().address_of(hero.actor).unwrap();
            assert_eq!(returned.map, purgatory_simulation::MapId::from_raw(1));
            assert_eq!(
                returned.channel,
                purgatory_simulation::ChannelId::from_raw(1),
                "portal travel must keep the current channel"
            );
            let return_revision = pg.owner.bindings[&hero.connection].persistence_revision;
            wait_adopted_snapshot(pg, hero.connection, hero.character, return_revision);
            assert_eq!(
                pg.owner.bindings[&hero.connection].restore.map_authored,
                MAP1_AUTHORED
            );
            let row = pg
                .service
                .load_owned_character(&pg.login, hero.character)
                .unwrap()
                .unwrap();
            assert_eq!(row.restore.map_authored, MAP1_AUTHORED);
            assert_eq!(row.restore.point_id, "default");
            assert_eq!(
                row.current_health_milli,
                Some(purgatory_persistence::health_milli(damaged, max))
            );
            assert_eq!(
                pg.owner
                    .world()
                    .equipped_instance(hero.actor, purgatory_simulation::EquipmentSlot::Weapon),
                Some(weapon)
            );
            assert!(pg.owner.world().inventory_contains(hero.actor, reward));
            assert!(!pg.owner.world().inventory_contains(hero.actor, bag));
            assert!(
                pg.owner
                    .narrative
                    .fact(hero.actor, "welcome.workshop.package_at_inn")
            );
            assert!((live_hp(&pg.owner, hero.actor) - damaged).abs() < 1e-3);

            let character = hero.character;
            commit_logout(pg, &hero);
            let restored = restart(pg, character);
            assert_eq!(
                pg.owner.bindings[&restored.connection].restore.map_authored,
                MAP1_AUTHORED
            );
            assert_eq!(
                pg.owner.bindings[&restored.connection].restore.point_id,
                "default"
            );
            assert_eq!(
                pg.owner.world().address_of(restored.actor).unwrap().map,
                purgatory_simulation::MapId::from_raw(1)
            );
            assert_eq!(
                pg.owner.world().address_of(restored.actor).unwrap().channel,
                purgatory_simulation::ChannelId::DEFAULT,
                "restore placement uses the default channel"
            );
            let expected = authored_default(&pg.owner, MAP1_AUTHORED);
            let position = pg
                .owner
                .world()
                .transform_of(restored.actor)
                .unwrap()
                .position;
            assert_eq!(position, expected, "restore must land on the authored default point");
            assert_eq!(
                pg.owner
                    .world()
                    .equipped_instance(restored.actor, purgatory_simulation::EquipmentSlot::Weapon),
                Some(weapon)
            );
            assert!(pg.owner.world().inventory_contains(restored.actor, reward));
            assert!(!pg.owner.world().inventory_contains(restored.actor, bag));
            assert!(
                pg.owner
                    .narrative
                    .fact(restored.actor, "welcome.workshop.package_at_inn")
            );
            assert!(
                pg.owner
                    .narrative
                    .npc_met(restored.actor, "npc.welcome.traveler_stayed")
            );
            let dash = pg
                .owner
                .registry
                .ability("skill.movement.dash")
                .expect("dash")
                .id;
            assert!(pg.owner.world().ability_granted(restored.actor, dash));
            assert!((live_hp(&pg.owner, restored.actor) - damaged).abs() < 1e-3);
            match pg.service.read_item(weapon).unwrap().unwrap().owner {
                ItemOwner::Character {
                    character_id,
                    location:
                        CharacterItemLocation::Equipped {
                            slot: purgatory_persistence::DurableEquipmentSlot::Weapon,
                        },
                } if character_id == character => {}
                other => panic!("equipped weapon was not restored: {other:?}"),
            }
            match pg.service.read_item(reward).unwrap().unwrap().owner {
                ItemOwner::Character {
                    character_id,
                    location: CharacterItemLocation::Inventory { .. },
                } if character_id == character => {}
                other => panic!("reward identity was not restored: {other:?}"),
            }
        });
    }

    /// Phase 12 C6 measured persistence load. Prints ladder evidence; not a
    /// capacity claim. Reuses GameplayOwner, PersistenceHandle diagnostics, and
    /// the disposable PostgreSQL harness already used by 12C tests.
    #[test]
    #[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
    fn postgres_12c_c6_measured_persistence_load() {
        for characters in [1u32, 8, 32] {
            with_db(|pg| c6_run_ladder(pg, characters));
        }
    }

    fn c6_percentile_us(sorted: &[u64], pct: u8) -> u64 {
        if sorted.is_empty() {
            return 0;
        }
        let rank = ((u64::from(pct) * (sorted.len() as u64 - 1)) / 100) as usize;
        sorted[rank.min(sorted.len() - 1)]
    }

    fn c6_wait_adopted_snapshot(
        pg: &mut Pg,
        login: &DevLogin,
        connection: ConnectionId,
        character: CharacterId,
        revision: u64,
    ) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            pg.owner.adopt_snapshot_reports();
            let session = pg.owner.bindings[&connection].committed_revision;
            let stored = pg
                .service
                .load_owned_character(login, character)
                .unwrap()
                .unwrap()
                .persistence_revision;
            if session == revision && stored == revision {
                return;
            }
            if std::time::Instant::now() > deadline {
                panic!(
                    "C6 snapshot {revision} was not both committed and adopted; database={stored} session={session}"
                );
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    fn c6_run_ladder(pg: &mut Pg, characters: u32) {
        let cycles = 12u32;
        let worker = attach_snapshot_worker(pg);
        let mut heroes = Vec::with_capacity(characters as usize);
        let mut weapons = Vec::with_capacity(characters as usize);
        let mut ack_keys: Vec<(String, DurableCommand)> = Vec::new();
        let mut command_us = Vec::new();
        let mut tick_us = Vec::new();
        let mut equipped = vec![false; characters as usize];
        let mut equip_seq = vec![0u32; characters as usize];

        for index in 0..characters {
            let login = format!("c6.u{index:02}");
            let name = format!("C6{index:02}");
            let hero = pg.enter_as(&login, &name);
            let weapon = pg.seed_item(&hero, sword(), 0);
            heroes.push(hero);
            weapons.push(weapon);
        }

        let load_started = std::time::Instant::now();
        for cycle in 0..cycles {
            for (index, hero) in heroes.iter().enumerate() {
                let weapon = weapons[index];
                equip_seq[index] = equip_seq[index].saturating_add(1);
                let seq = equip_seq[index];
                if equipped[index] {
                    pg.owner.apply_input(InputUpdate::Unequip {
                        connection_id: hero.connection,
                        request: UnequipRequest {
                            seq: seq as u32,
                            slot: purgatory_simulation::EquipmentSlot::Weapon as u8,
                        },
                    });
                } else {
                    pg.owner.apply_input(InputUpdate::Equip {
                        connection_id: hero.connection,
                        request: EquipRequest {
                            seq: seq as u32,
                            slot: purgatory_simulation::EquipmentSlot::Weapon as u8,
                            item_instance_id: weapon,
                        },
                    });
                }
                let staged = pg.owner.take_durable_commits();
                assert_eq!(staged.len(), 1, "characters={characters} cycle={cycle} index={index}");
                let command = staged[0].command.clone();
                let started = std::time::Instant::now();
                let result = pg
                    .service
                    .commit_durable_leased(&command, staged[0].lease.as_ref())
                    .expect("durable command under load");
                let us = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
                command_us.push(us);
                pg.owner
                    .settle_durable(staged[0].token, Ok(result.clone()));
                ack_keys.push((command.key.clone(), command));
                equipped[index] = !equipped[index];
            }

            // Adjust HP without applying combat damage so Hurt oneshots do not
            // occupy the action slot and block the next equip/unequip.
            for hero in &heroes {
                let max = pg.owner.world().health_of(hero.actor).unwrap().max;
                let current = pg.owner.world().health_of(hero.actor).unwrap().current;
                let next = (current - 0.5).clamp(1.0, max);
                assert!(pg.owner.world_mut().set_health(
                    hero.actor,
                    Health {
                        current: next,
                        max,
                    }
                ));
            }
            let tick_started = std::time::Instant::now();
            pg.owner.simulate_tick(1.0 / 30.0);
            let tick = u64::try_from(tick_started.elapsed().as_micros()).unwrap_or(u64::MAX);
            tick_us.push(tick);
            for (index, hero) in heroes.iter().enumerate() {
                let revision = pg.owner.bindings[&hero.connection].persistence_revision;
                let login = DevLogin::parse(&format!("c6.u{index:02}")).unwrap();
                c6_wait_adopted_snapshot(pg, &login, hero.connection, hero.character, revision);
            }

            if cycle == cycles / 2 {
                let reconnect = (characters / 2).max(1).min(characters);
                for index in 0..reconnect as usize {
                    let character = heroes[index].character;
                    let weapon = weapons[index];
                    let was_equipped = equipped[index];
                    let login = DevLogin::parse(&format!("c6.u{index:02}")).unwrap();
                    commit_logout(pg, &heroes[index]);
                    let admission = pg.service.admit(&login, character).unwrap();
                    let SessionAdmission::Granted {
                        authority: Some(lease),
                        restore,
                    } = admission
                    else {
                        panic!("reconnect admit failed for character {character:?}");
                    };
                    let connection = ConnectionId::from_raw(pg.next_connection);
                    pg.next_connection += 1;
                    pg.owner
                        .enter_restored(
                            connection,
                            *restore,
                            purgatory_simulation::ChannelId::DEFAULT,
                            Some(lease.clone()),
                            None,
                            None,
                            None,
                        )
                        .unwrap();
                    let actor = pg.owner.entity_of(connection).unwrap();
                    heroes[index] = Entered {
                        connection,
                        character,
                        lease,
                        actor,
                    };
                    equip_seq[index] = 0;
                    if was_equipped {
                        assert_eq!(
                            pg.owner.world().equipped_instance(
                                heroes[index].actor,
                                purgatory_simulation::EquipmentSlot::Weapon,
                            ),
                            Some(weapon),
                            "reconnect lost equipped weapon"
                        );
                    } else {
                        assert!(
                            pg.owner
                                .world()
                                .inventory_contains(heroes[index].actor, weapon),
                            "reconnect lost inventory weapon"
                        );
                    }
                }
            }
        }

        // Pressure the bounded save queue while durable commits continue.
        let pressure_before = worker.diagnostics();
        for burst in 0..96u32 {
            for hero in &heroes {
                let actor = hero.actor;
                let max = pg.owner.world().health_of(actor).unwrap().max;
                let current = pg.owner.world().health_of(actor).unwrap().current;
                let next = (current - 0.25).clamp(1.0, max);
                assert!(pg.owner.world_mut().set_health(
                    actor,
                    Health {
                        current: next,
                        max,
                    }
                ));
            }
            let tick_started = std::time::Instant::now();
            pg.owner.simulate_tick(1.0 / 30.0);
            tick_us.push(u64::try_from(tick_started.elapsed().as_micros()).unwrap_or(u64::MAX));
            if burst % 8 == 7 {
                pg.owner.adopt_snapshot_reports();
            }
        }
        let pressure_after = worker.diagnostics();
        assert!(
            pressure_after.enqueue_accepted >= pressure_before.enqueue_accepted
                || pressure_after.deferred_latest > pressure_before.deferred_latest
                || pressure_after.queue_full > pressure_before.queue_full,
            "save path produced no enqueue or deferred activity under pressure"
        );

        // Recovery: stop pressure, drain snapshot reports, confirm no save failures.
        let drain_deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            pg.owner.adopt_snapshot_reports();
            let parked = heroes.iter().any(|hero| {
                worker
                    .parked_snapshot_revision(hero.character)
                    .is_some()
            });
            if !parked || std::time::Instant::now() > drain_deadline {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        pg.owner.adopt_snapshot_reports();
        let recovery = worker.diagnostics();
        assert_eq!(
            recovery.save_failures, 0,
            "save failures after load stopped: {recovery:?}"
        );
        assert_eq!(
            recovery.worker_closed, 0,
            "worker closed under measured load: {recovery:?}"
        );

        // Committed-state integrity: acknowledged keys replay without minting again.
        let mut replayed = 0u64;
        for (key, command) in &ack_keys {
            let character = command
                .expected_revisions
                .first()
                .map(|(id, _)| *id)
                .expect("durable command names a character");
            let lease = heroes
                .iter()
                .find(|h| h.character == character)
                .map(|h| h.lease.clone());
            let first = pg
                .service
                .commit_durable_leased(command, lease.as_ref())
                .unwrap_or_else(|err| panic!("ack replay failed key={key}: {err}"));
            let second = pg
                .service
                .commit_durable_leased(command, lease.as_ref())
                .unwrap_or_else(|err| panic!("ack second replay failed key={key}: {err}"));
            assert_eq!(
                first.minted_item_ids, second.minted_item_ids,
                "ack replay diverged for key={key}"
            );
            assert_eq!(
                first.revisions, second.revisions,
                "ack revision diverged for key={key}"
            );
            assert!(
                first.minted_item_ids.is_empty(),
                "equip/unequip ack replay minted items for key={key}: {:?}",
                first.minted_item_ids
            );
            replayed += 1;
        }

        for (index, hero) in heroes.iter().enumerate() {
            let login = DevLogin::parse(&format!("c6.u{index:02}")).unwrap();
            let stored = pg
                .service
                .load_owned_character(&login, hero.character)
                .unwrap()
                .unwrap();
            let weapon = weapons[index];
            let owner = pg.service.read_item(weapon).unwrap().unwrap().owner;
            match owner {
                ItemOwner::Character {
                    character_id,
                    location: CharacterItemLocation::Equipped { .. },
                } if character_id == hero.character && equipped[index] => {}
                ItemOwner::Character {
                    character_id,
                    location: CharacterItemLocation::Inventory { .. },
                } if character_id == hero.character && !equipped[index] => {}
                other => panic!(
                    "weapon ownership corrupt after load characters={characters} index={index} equipped={} owner={other:?} revision={}",
                    equipped[index], stored.persistence_revision
                ),
            }
        }

        command_us.sort_unstable();
        tick_us.sort_unstable();
        let duration_ms = load_started.elapsed().as_millis();
        let commands = command_us.len() as u64;
        let throughput = if duration_ms == 0 {
            0.0
        } else {
            (commands as f64) * 1000.0 / duration_ms as f64
        };
        eprintln!(
            "C6_MEASURED characters={characters} cycles={cycles} duration_ms={duration_ms} commands={commands} throughput_cmd_per_s={throughput:.2} durable_us_p50={} durable_us_p95={} durable_us_p99={} durable_us_max={} tick_us_p50={} tick_us_p95={} tick_us_p99={} tick_us_max={} tick_budget_us=33333 enqueue_accepted={} queue_full={} deferred_latest={} coalesced_replaced={} coalesced_stale_ignored={} save_failures={} worker_closed={} ack_replayed={replayed} pressure_queue_full_delta={} pressure_deferred_delta={} debug_or_current_profile not_a_capacity_claim",
            c6_percentile_us(&command_us, 50),
            c6_percentile_us(&command_us, 95),
            c6_percentile_us(&command_us, 99),
            command_us.last().copied().unwrap_or(0),
            c6_percentile_us(&tick_us, 50),
            c6_percentile_us(&tick_us, 95),
            c6_percentile_us(&tick_us, 99),
            tick_us.last().copied().unwrap_or(0),
            recovery.enqueue_accepted,
            recovery.queue_full,
            recovery.deferred_latest,
            recovery.coalesced_replaced,
            recovery.coalesced_stale_ignored,
            recovery.save_failures,
            recovery.worker_closed,
            recovery.queue_full.saturating_sub(pressure_before.queue_full),
            recovery
                .deferred_latest
                .saturating_sub(pressure_before.deferred_latest),
        );

        assert!(
            c6_percentile_us(&tick_us, 99) < 33_333,
            "tick p99 crossed the 33.33 ms wall interval under characters={characters}"
        );
        assert!(
            recovery.queue_full == 0 || recovery.deferred_latest > 0,
            "queue_full without deferred coalescing breaks the bounded-queue contract"
        );

        // Stop the worker before with_db drops the schema so leftover saves do
        // not race the next ladder step.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("c6 shutdown runtime");
        let _ = runtime.block_on(worker.shutdown(std::time::Duration::from_secs(2), None));
    }
