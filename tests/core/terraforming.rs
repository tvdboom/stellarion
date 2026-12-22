use super::*;

fn prepared_model(level: usize) -> (GameModel, PlanetId) {
    let mut model = started_model(2);
    let home = model.players[0].home_planet;
    model.players[0].resources = Resources::new(10_000, 10_000, 10_000);
    model.map.get_mut(home).army.insert(Unit::Building(Building::Terraformer), level);
    model.map.get_mut(home).army.insert(Unit::Building(Building::Reactor), 5);
    (model, home)
}

fn order(model: &mut GameModel, commands: Vec<TurnCommand>) {
    let turn = model.turn;
    resolve_turn(
        model,
        &[TurnSubmission::new(1, turn, commands), TurnSubmission::new(2, turn, vec![])],
    )
    .unwrap();
}

#[test]
fn every_terraformer_level_uses_energy_and_finishes_after_the_committed_duration() {
    for level in 1..=Building::MAX_LEVEL {
        let (mut model, home) = prepared_model(level);
        let original = model.map.get(home).clone();
        let target = PlanetKind::PLANETS.into_iter().find(|kind| *kind != original.kind).unwrap();
        let command = TurnCommand::StartTerraforming {
            planet_id: home,
            target,
        };
        let before = model.players[0].resources;
        let duration = [4, 4, 3, 3, 2][level - 1];
        let energy = [6, 5, 4, 3, 2][level - 1];
        let preview = preview_commands(&model, 1, std::slice::from_ref(&command)).unwrap();
        assert_eq!(preview.players[0].resources, before);
        assert_eq!(EnergyGrid::for_world(&preview.map, preview.map.get(home)).demand, energy);
        assert_eq!(preview.map.get(home).resource_production(), Resources::default());
        assert_eq!(preview.rng, model.rng);
        assert_eq!(preview.map.get(home).kind, original.kind);
        assert_eq!(preview.map.get(home).resources, original.resources);
        assert_eq!(preview.map.get(home).terraforming.unwrap().completion_turn(), 1 + duration);
        assert!(preview_commands(&model, 1, &[command.clone(), command.clone()]).is_err());

        order(&mut model, vec![command]);
        assert_eq!(model.players[0].resources, before);
        let mut replay =
            PersistedGame::from_json(PersistedGame::new(model.clone()).to_json().unwrap())
                .unwrap()
                .state;
        let completion_turn = 1 + duration;
        while model.turn < completion_turn {
            let planet = model.map.get(home);
            assert_eq!(planet.resources, original.resources);
            assert_eq!(planet.image, original.image);
            assert_eq!(planet.kind, original.kind);
            assert!(planet.terraforming_completion.is_none());
            assert_eq!(EnergyGrid::for_world(&model.map, planet).demand, energy);
            empty_turn(&mut model);
            empty_turn(&mut replay);
            assert_eq!(model.players[0].resources, before);
        }
        let result = model.map.get(home);
        assert_eq!(result.kind, target);
        assert!(target.indices().contains(&result.image));
        assert_eq!(result.diameter, original.diameter);
        assert_eq!(result.position, original.position);
        assert_eq!(result.name, original.name);
        assert_eq!(result.surface_build_order, original.surface_build_order);
        assert_eq!(result.owned, original.owned);
        assert!(result.terraforming.is_none());
        assert_eq!(EnergyGrid::for_world(&model.map, result).demand, 3);
        let completion = result.terraforming_completion.unwrap();
        assert_eq!(completion.turn, completion_turn);
        assert_eq!(completion.ordered_turn, 1);
        assert_eq!(completion.previous_image, original.image);
        assert_eq!(result.resources, replay.map.get(home).resources);
        assert_eq!(result.image, replay.map.get(home).image);
        assert_eq!(result.temperature, replay.map.get(home).temperature);
        assert_eq!(result.terraforming_completion, replay.map.get(home).terraforming_completion);
        let before = model.players[0].resources;
        let new_production = result.resource_production();
        empty_turn(&mut model);
        assert_eq!(model.players[0].resources, before + new_production);
        assert!(model.map.get(home).terraforming_completion.is_none());
    }
}

#[test]
fn every_planet_type_can_convert_to_every_other_type_using_the_normal_distribution() {
    let (model, home) = prepared_model(5);
    let factor = model.map.resource_factors()[home];
    for source in PlanetKind::PLANETS {
        for target in PlanetKind::PLANETS.into_iter().filter(|target| *target != source) {
            let mut model = model.clone();
            let planet = model.map.get_mut(home);
            planet.kind = source;
            planet.image = source.indices()[0];
            order(
                &mut model,
                vec![TurnCommand::StartTerraforming {
                    planet_id: home,
                    target,
                }],
            );
            assert_eq!(model.map.get(home).kind, source);
            assert!(model.map.get(home).terraforming.is_some());
            empty_turn(&mut model);
            let planet = model.map.get(home);
            assert_eq!(planet.kind, target);
            assert!(planet.terraforming.is_none());
            assert_eq!(planet.terraforming_completion.unwrap().turn, 3);
            assert!(target.indices().contains(&planet.image));
            let [metal, crystal, deut] = match target {
                PlanetKind::Dry | PlanetKind::Metallic => [(30, 40), (10, 20), (10, 20)],
                PlanetKind::Gas => [(10, 20), (10, 20), (30, 40)],
                PlanetKind::Ice => [(10, 20), (30, 40), (10, 20)],
                PlanetKind::Water => [(20, 30), (20, 30), (10, 20)],
                _ => unreachable!(),
            };
            for (resource, (low, high)) in [
                (planet.resources.metal, metal),
                (planet.resources.crystal, crystal),
                (planet.resources.deuterium, deut),
            ] {
                assert!(((low as f32 * factor).round() as usize * 10
                    ..=(high as f32 * factor).round() as usize * 10)
                    .contains(&resource));
            }
        }
    }
}

#[test]
fn fastest_project_draws_energy_in_both_resolutions_then_stops() {
    let mut model = started_model(2);
    let planet = model
        .map
        .planets
        .iter_mut()
        .find(|planet| !planet.is_moon() && planet.owned.is_none())
        .unwrap();
    planet.colonize(1);
    planet.army.clear();
    planet.army.insert(Unit::Building(Building::Terraformer), 5);
    let planet_id = planet.id;
    let target = PlanetKind::PLANETS.into_iter().find(|kind| *kind != planet.kind).unwrap();
    let player = &model.players[0];
    assert_eq!(player.energy_grid(&model.map).balance(), 0);
    let production = player.raw_resource_production(&model.map);
    let before = player.resources;
    let powered_production = production.scaled_percent(80);

    order(
        &mut model,
        vec![TurnCommand::StartTerraforming {
            planet_id,
            target,
        }],
    );
    assert!(model.map.get(planet_id).terraforming.is_some());
    assert_eq!(model.players[0].energy_grid(&model.map).balance(), -2);
    assert_eq!(model.players[0].resources, before + powered_production);

    empty_turn(&mut model);
    assert!(model.map.get(planet_id).terraforming.is_none());
    assert_eq!(model.players[0].energy_grid(&model.map).balance(), 0);
    assert_eq!(model.players[0].resources, before + powered_production + powered_production);

    empty_turn(&mut model);
    assert_eq!(
        model.players[0].resources,
        before + powered_production + powered_production + production
    );
}

#[test]
fn terraforming_rejects_invalid_orders_and_locks_local_operations() {
    let (mut model, home) = prepared_model(1);
    let planet = model.map.get(home);
    let target = PlanetKind::PLANETS.into_iter().find(|kind| *kind != planet.kind).unwrap();
    let command = TurnCommand::StartTerraforming {
        planet_id: home,
        target,
    };
    for invalid in [
        TurnCommand::StartTerraforming {
            planet_id: home,
            target: planet.kind,
        },
        TurnCommand::StartTerraforming {
            planet_id: home,
            target: PlanetKind::Blue,
        },
        TurnCommand::StartTerraforming {
            planet_id: model.players[1].home_planet,
            target,
        },
    ] {
        assert!(preview_commands(&model, 1, &[invalid]).is_err());
    }
    let mut invalid = model.clone();
    invalid.map.get_mut(home).army.remove(&Unit::Building(Building::Terraformer));
    invalid.map.get_mut(home).buy.push(Unit::Building(Building::Terraformer));
    assert!(preview_commands(&invalid, 1, std::slice::from_ref(&command)).is_err());
    invalid = model.clone();
    invalid.players[0].resources = Resources::default();
    assert!(preview_commands(&invalid, 1, std::slice::from_ref(&command)).is_ok());
    let buy = TurnCommand::BuyUnits {
        planet_id: home,
        unit: Unit::Building(Building::MetalMine),
        count: 1,
    };
    assert!(preview_commands(&model, 1, &[command.clone(), buy.clone()]).is_err());
    order(&mut model, vec![command]);
    assert!(preview_commands(&model, 1, &[buy]).is_err());
    assert!(preview_commands(
        &model,
        1,
        &[TurnCommand::SetMineMode {
            planet_id: home,
            resource: ResourceName::Metal,
            mode: MineMode::Intensive
        }]
    )
    .is_err());
    assert!(serde_json::from_value::<TurnCommand>(
        serde_json::json!({"kind": "cancel_terraforming", "planet_id": home})
    )
    .is_err());
}

#[test]
fn terraforming_pauses_queued_construction_and_allows_only_deployment_from_the_world() {
    let (mut model, home) = prepared_model(4);
    let target =
        PlanetKind::PLANETS.into_iter().find(|kind| *kind != model.map.get(home).kind).unwrap();
    let colony = model
        .map
        .planets
        .iter()
        .find(|planet| !planet.is_moon() && planet.owned.is_none())
        .unwrap()
        .id;
    model.map.get_mut(colony).colonize(1);
    let fighter = Unit::Ship(Ship::LightFighter);
    let mine = Unit::Building(Building::MetalMine);
    model.map.get_mut(home).army.insert(fighter, 2);
    order(
        &mut model,
        vec![
            TurnCommand::BuyUnits {
                planet_id: home,
                unit: mine,
                count: 1,
            },
            TurnCommand::StartTerraforming {
                planet_id: home,
                target,
            },
        ],
    );
    assert_eq!(model.map.get(home).army.amount(&mine), 1);
    assert_eq!(model.map.get(home).buy, vec![mine]);
    let destination = model.players[1].home_planet;
    let departure = |destination, objective| TurnCommand::SendMission {
        mission_id: 9922,
        origin: home,
        destination,
        objective,
        army: Army::from([(fighter, 1)]),
        bombing: BombingRaid::None,
        combat_probes: false,
        battle_plan: BattlePlan::default(),
        deep_cover: false,
        jump_gate: false,
    };
    assert!(preview_commands(&model, 1, &[departure(destination, Icon::Attack)]).is_err());
    let projected = preview_commands(&model, 1, &[departure(colony, Icon::Deploy)]).unwrap();
    assert_eq!(projected.map.get(home).army.amount(&fighter), 1);
    empty_turn(&mut model);
    assert!(model.map.get(home).terraforming.is_some());
    assert_eq!(model.map.get(home).army.amount(&mine), 1);
    empty_turn(&mut model);
    assert!(model.map.get(home).terraforming.is_none());
    assert_eq!(model.map.get(home).army.amount(&mine), 1);
    empty_turn(&mut model);
    assert_eq!(model.map.get(home).army.amount(&mine), 2);
}

#[test]
fn destruction_or_loss_of_control_or_infrastructure_stops_the_conversion() {
    let (mut model, home) = prepared_model(4);
    let target =
        PlanetKind::PLANETS.into_iter().find(|kind| *kind != model.map.get(home).kind).unwrap();
    order(
        &mut model,
        vec![TurnCommand::StartTerraforming {
            planet_id: home,
            target,
        }],
    );
    let original = model.map.get(home).clone();
    for damage in 0..3 {
        let mut planet = original.clone();
        match damage {
            0 => planet.destroy(),
            1 => {
                planet.controlled = Some(2);
            },
            _ => {
                planet.army.remove(&Unit::Building(Building::Terraformer));
            },
        }
        advance_terraforming(&mut planet, model.turn + 1, 1.0, &mut model.rng.next_rng());
        assert_eq!(planet.kind, original.kind);
        assert_eq!(planet.resources, original.resources);
        assert!(planet.terraforming.is_none());
        assert!(planet.terraforming_completion.is_none());
    }
}
